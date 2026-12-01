import json, sys, math, datetime as dt, collections
import numpy as np
runs = json.load(open(sys.argv[1]))
for r in runs: r["d"] = dt.datetime.fromisoformat(r["date"])
runs.sort(key=lambda r: r["d"])
def vo2(v): return -4.60 + 0.182258*v + 0.000104*v*v
def frac(t): return 0.8 + 0.1894393*math.exp(-0.012778*t) + 0.2989558*math.exp(-0.1932605*t)
def vdot(dm, ts): t = ts/60; return vo2(dm/t)/frac(t)
def pace(s): s=int(round(s)); return f"{s//60}'{s%60:02d}"
def hms(s): s=int(round(s)); return f"{s//3600}:{s//60%60:02d}:{s%60:02d}" if s>=3600 else f"{s//60}:{s%60:02d}"
km = lambda r: (r.get("dist_csv") or 0)/1000
print("== Volume par année")
by_y = collections.defaultdict(list)
for r in runs: by_y[r["d"].year].append(r)
for y, rs in sorted(by_y.items()):
    dist = sum(km(r) for r in rs); mv = sum((r.get("moving_csv") or 0) for r in rs)
    weeks = len({r["d"].isocalendar()[:2] for r in rs})
    print(y, f"{len(rs):3d} sorties {dist:7.1f} km  {mv/3600:5.1f} h  allure moy {pace(mv/max(dist,0.01))}  semaines actives {weeks}  km/sem active {dist/max(weeks,1):5.1f}  plus longue {max(km(r) for r in rs):.1f} km")
print("\n== Volume mensuel, 24 derniers mois")
by_m = collections.defaultdict(list)
for r in runs: by_m[(r["d"].year, r["d"].month)].append(r)
last = runs[-1]["d"]
for (y, m), rs in sorted(by_m.items()):
    if (last.year - y) * 12 + last.month - m > 24: continue
    dist = sum(km(r) for r in rs); mv = sum((r.get("moving_csv") or 0) for r in rs)
    print(f"{y}-{m:02d} {len(rs):3d} sorties {dist:6.1f} km  allure {pace(mv/max(dist,0.01))}/km  plus longue {max(km(r) for r in rs):5.1f}")
print("\n== Meilleurs efforts (GPS) : record absolu et meilleur par année, VDOT")
names = {"400":"400 m","1000":"1 km","1609":"1 mile","3000":"3 km","5000":"5 km","10000":"10 km","15000":"15 km","20000":"20 km","21097":"semi"}
for D, nm in names.items():
    best = [(r["best"][D], r) for r in runs if "best" in r and D in r["best"]]
    if not best: continue
    t, r = min(best, key=lambda x: x[0])
    line = f"{nm:7s} record {hms(t):>8s} ({pace(t/int(D)*1000)}/km) le {r['d']:%d/%m/%Y} VDOT {vdot(int(D), t):.1f} | "
    peryear = []
    for y in sorted(by_y):
        bb = [x for x in best if x[1]["d"].year == y]
        if bb:
            tt, rr = min(bb, key=lambda x: x[0]); peryear.append(f"{y}:{hms(tt)}")
    print(line + " ".join(peryear))
print("\n== Courses (compétition) et sorties >= 15 km")
for r in runs:
    if r["race"] or km(r) >= 15:
        mv = r.get("moving_csv") or 0; el = r.get("elapsed_csv") or 0
        print(f"{r['d']:%d/%m/%Y} {r['name'][:38]:38s} {km(r):5.2f} km  temps {hms(el)} (mvt {hms(mv)})  {pace(el/max(km(r),0.01))}/km  D+ {r.get('elev_csv') or 0:.0f}  VDOT(écoulé) {vdot(km(r)*1000, el):.1f}{'  [COURSE]' if r['race'] else ''}")
print("\n== VDOT glissant : meilleur effort 3-21 km sur 90 jours, par trimestre")
pts = []
for r in runs:
    for D in ("3000","5000","10000","15000","20000","21097"):
        if "best" in r and D in r["best"]: pts.append((r["d"], vdot(int(D), r["best"][D]), D))
q = collections.defaultdict(list)
for d, v, D in pts: q[(d.year, (d.month-1)//3+1)].append((v, D))
for k in sorted(q): v, D = max(q[k]); print(f"{k[0]} T{k[1]}: VDOT max {v:.1f} ({names[D]})  médiane {np.median([x[0] for x in q[k]]):.1f}  n={len(q[k])}")
print("\n== 2026 : chaque sortie")
for r in runs:
    if r["d"].year == 2026:
        mv = r.get("moving_csv") or 0
        b5 = r.get("best", {}).get("5000"); b1 = r.get("best", {}).get("1000")
        print(f"{r['d']:%d/%m %H:%M} {km(r):5.2f} km mvt {hms(mv):>7s} {pace(mv/max(km(r),0.01))}/km  GAP {pace(1000/r['gap_ms']) if r.get('gap_ms') else '-'}  D+ {r.get('elev_csv') or 0:.0f}  best1k {hms(b1) if b1 else '-'} best5k {hms(b5) if b5 else '-'}  {r['name'][:30]}")
print("\n== Régularité des 1 km (CV) sur les sorties > 8 km de 2025-2026")
for r in runs:
    if r["d"].year >= 2025 and km(r) >= 8 and len(r.get("splits", [])) >= 6:
        s = np.array(r["splits"][:-1]); print(f"{r['d']:%d/%m/%Y} {km(r):5.1f} km  1er/2e moitié {pace(np.mean(s[:len(s)//2]))} / {pace(np.mean(s[len(s)//2:]))}  CV {100*np.std(s)/np.mean(s):.1f}%")
print("\n== Dernière sortie", runs[-1]["d"], "; jours sans courir jusqu'au 1/12/2026:", (dt.datetime(2026,12,1)-runs[-1]["d"]).days)
gaps = [(runs[i]["d"]-runs[i-1]["d"]).days for i in range(1,len(runs))]
print("plus longues coupures (j):", sorted(gaps)[-6:])
