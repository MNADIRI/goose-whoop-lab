"""Parse every Strava run (GPX / TCX / FIT, plain or gzipped) into per-run stats and best efforts."""
import csv, gzip, io, json, math, sys, re, datetime as dt
import xml.etree.ElementTree as ET
import numpy as np, fitparse

root = sys.argv[1]; out = sys.argv[2]
rows = list(csv.reader(open(f"{root}/activities.csv", encoding="utf-8")))
h, data = rows[0], rows[1:]
MONTHS = {"janv.":1,"févr.":2,"mars":3,"avr.":4,"mai":5,"juin":6,"juil.":7,"août":8,"sept.":9,"oct.":10,"nov.":11,"déc.":12}
def pdate(s):
    m = re.match(r"(\d+) (\S+) (\d{4}), (\d+):(\d+):(\d+)", s)
    d, mo, y, H, M, Sx = m.groups()
    return dt.datetime(int(y), MONTHS[mo], int(d), int(H), int(M), int(Sx))
def fnum(x):
    try: return float(x.replace(",", "."))
    except: return None

def hav(a, b, c, d):
    R = 6371000.0
    p1, p2 = math.radians(a), math.radians(c)
    dp, dl = p2 - p1, math.radians(d - b)
    x = math.sin(dp/2)**2 + math.cos(p1)*math.cos(p2)*math.sin(dl/2)**2
    return 2*R*math.asin(math.sqrt(x))

def load(path):
    raw = open(path, "rb").read()
    if path.endswith(".gz"): raw = gzip.decompress(raw)
    pts = []  # (t seconds, lat, lon, ele)
    if ".fit" in path:
        ff = fitparse.FitFile(io.BytesIO(raw))
        for r in ff.get_messages("record"):
            v = r.get_values()
            if v.get("position_lat") is None or v.get("timestamp") is None: continue
            pts.append((v["timestamp"].timestamp(), v["position_lat"] * 180 / 2**31, v["position_long"] * 180 / 2**31, v.get("enhanced_altitude") or v.get("altitude")))
        return pts
    txt = raw.decode("utf-8", "ignore").strip()
    tree = ET.fromstring(txt)
    def tag(e): return e.tag.split("}")[-1]
    if ".gpx" in path:
        for p in tree.iter():
            if tag(p) != "trkpt": continue
            t = e = None
            for c in p:
                if tag(c) == "time": t = c.text
                if tag(c) == "ele": e = float(c.text)
            if t: pts.append((dt.datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp(), float(p.get("lat")), float(p.get("lon")), e))
    else:
        for p in tree.iter():
            if tag(p) != "Trackpoint": continue
            t = la = lo = e = None
            for c in p.iter():
                k = tag(c)
                if k == "Time": t = c.text
                elif k == "LatitudeDegrees": la = float(c.text)
                elif k == "LongitudeDegrees": lo = float(c.text)
                elif k == "AltitudeMeters": e = float(c.text)
            if t and la is not None: pts.append((dt.datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp(), la, lo, e))
    return pts

TARGETS = [400, 1000, 1609, 3000, 5000, 10000, 15000, 20000, 21097]
def analyse(pts):
    if len(pts) < 30: return None
    t = np.array([p[0] for p in pts]); t -= t[0]
    d = [0.0]
    for i in range(1, len(pts)):
        step = hav(pts[i-1][1], pts[i-1][2], pts[i][1], pts[i][2])
        dt_ = max(t[i] - t[i-1], 1e-6)
        if step / dt_ > 8.0: step = 0.0  # GPS jump
        d.append(d[-1] + step)
    d = np.array(d)
    moving = np.sum(np.diff(t)[np.diff(d) / np.maximum(np.diff(t), 1e-6) > 1.0])
    best = {}
    for D in TARGETS:
        if d[-1] < D * 0.999: continue
        j, bt = 0, None
        for i in range(len(d)):
            while j < len(d) and d[j] - d[i] < D: j += 1
            if j >= len(d): break
            # interpolate the exact crossing
            frac = (D - (d[j-1] - d[i])) / max(d[j] - d[j-1], 1e-6)
            tt = (t[j-1] - t[i]) + frac * (t[j] - t[j-1])
            if bt is None or tt < bt: bt = tt
        if bt and D / bt < 7.0: best[D] = round(float(bt), 1)
    ele = [p[3] for p in pts if p[3] is not None]
    gain = float(np.sum(np.clip(np.diff(np.convolve(ele, np.ones(5)/5, "valid")), 0, None))) if len(ele) > 10 else None
    # pace variability: 1-km splits
    splits = []
    k = 1000
    last_t = 0.0
    for i in range(1, len(d)):
        if d[i] >= k:
            splits.append(float(t[i] - last_t)); last_t = t[i]; k += 1000
    return {"gps_dist": float(d[-1]), "elapsed": float(t[-1]), "moving": float(moving), "best": best, "gain": gain, "splits": splits}

runs = []
for r in data:
    if r[3] != "Course à pied": continue
    rec = {"id": r[0], "date": pdate(r[1]).isoformat(), "name": r[2], "desc": r[4], "elapsed_csv": fnum(r[5]), "moving_csv": fnum(r[16]),
           "dist_csv": fnum(r[17]), "elev_csv": fnum(r[20]), "gap_ms": fnum(r[90]) if len(r) > 90 else None,
           "race": (r[95] if len(r) > 95 else "") in ("1", "1.0", "true"), "long": (r[96] if len(r) > 96 else "") in ("1", "1.0", "true"),
           "file": r[12], "commute": r[9] in ("true", "1")}
    if r[12]:
        try:
            a = analyse(load(f"{root}/{r[12]}"))
            if a: rec.update(a)
        except Exception as e:
            rec["err"] = str(e)
    runs.append(rec)
json.dump(runs, open(out, "w"), indent=0, default=str)
print(len(runs), "runs;", sum(1 for x in runs if "best" in x), "with tracks;", sum(1 for x in runs if "err" in x), "errors")
