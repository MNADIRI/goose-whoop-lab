import json, sys, math, datetime as dt, collections
import numpy as np
runs = json.load(open(sys.argv[1]))
for r in runs: r["d"] = dt.datetime.fromisoformat(r["date"])
runs.sort(key=lambda r: r["d"])
def vo2(v): return -4.60 + 0.182258*v + 0.000104*v*v
def frac(t): return 0.8 + 0.1894393*math.exp(-0.012778*t) + 0.2989558*math.exp(-0.1932605*t)
def vdot(dm, ts): t = ts/60; return vo2(dm/t)/frac(t)
def rtime(v, d):
    lo, hi = d/600*60, d/60*60
    for _ in range(80):
        m=(lo+hi)/2
        if vdot(d, m) > v: lo = m
        else: hi = m
    return (lo+hi)/2
def hms(s): s=int(round(s)); return f"{s//3600}:{s//60%60:02d}:{s%60:02d}" if s>=3600 else f"{s//60}:{s%60:02d}"
km = lambda r: (r.get("dist_csv") or 0)/1000
today = dt.datetime(2026, 12, 1)
last = runs[-1]["d"]
# 1. recent window: 120 days before the last run
win = [r for r in runs if (last - r["d"]).days <= 120]
best_eff = []
for r in win:
    for D in ("3000", "5000", "10000"):
        b = r.get("best", {}).get(D)
        if b: best_eff.append(vdot(int(D), b))
v_best = float(np.percentile(best_eff, 95))  # top training efforts (sub-maximal)
# 2. habitual steady-run pace (runs 6-11 km, moving pace), assumed ~80-85 % of VO2max (no HR in the export)
steady = [r["moving_csv"]/km(r) for r in win if 6 <= km(r) <= 11 and r.get("moving_csv")]
p = float(np.median(steady)); v = 1000/p*60
v_steady_lo, v_steady_hi = vo2(v)/0.85, vo2(v)/0.80
pre_break = float(np.median([v_best, v_steady_lo, v_steady_hi]))
days_off = (today - last).days
# detraining: ~-1 % VDOT per week off beyond 2 weeks, capped at -8 % (Mujika & Padilla 2000), strength/tennis kept
loss = min(0.08, max(0, days_off/7 - 2) * 0.012)
current = pre_break * (1 - loss)
# recent volume: last 10 weeks with running before the break
recent = [r for r in runs if (last - r["d"]).days <= 70]
weeks = 10
wk_km = sum(km(r) for r in recent)/weeks
wk_min = sum((r.get("moving_csv") or 0) for r in recent)/60/weeks
pbs = {}
for D, nm in (("5000","5 km"),("10000","10 km"),("21097","Semi")):
    b = [(r["best"][D], r) for r in runs if D in r.get("best", {})]
    t, r = min(b, key=lambda x: x[0]); pbs[nm] = {"time_s": round(t), "date": r["d"].date().isoformat(), "vdot": round(vdot(int(D), t), 1), "kind": "meilleur passage GPS"}
# official race time, from the activity title (Strava's track was the cool-down)
pbs["20 km de Bruxelles 2024"] = {"time_s": 4790, "date": "2024-05-26", "vdot": round(vdot(20000, 4790), 1), "kind": "chrono officiel"}
peak = pbs["20 km de Bruxelles 2024"]["vdot"]  # the official race, not a GPS segment
hist = {
    "source": "Strava", "imported": today.date().isoformat(), "runs": len(runs), "total_km": round(sum(km(r) for r in runs)),
    "first_run": runs[0]["d"].date().isoformat(), "last_run": last.date().isoformat(), "days_since_last_run": days_off,
    "current_vdot": round(current, 1), "current_range": [round(current - 2, 1), round(current + 2, 1)],
    "pre_break_vdot": round(pre_break, 1), "detraining_pct": round(100*loss, 1),
    "peak_vdot": peak, "peak_label": "20 km de Bruxelles 2024 en 1:19:50",
    "recent_weekly_km": round(wk_km, 1), "recent_weekly_min": round(wk_min), "recent_longest_km": round(max(km(r) for r in recent), 1),
    "habitual_pace_s_km": round(p), "pbs": pbs,
    "years": {str(y): round(sum(km(r) for r in runs if r["d"].year == y)) for y in range(runs[0]["d"].year, last.year+1)},
    "notes": [
        "Pas de fréquence cardiaque dans l'export : niveau estimé sur les allures, FC seuil à fixer par le test.",
        "Sorties 2026 presque toutes à allure moyenne régulière (4'35-4'50/km) : peu de vrai facile, peu d'intensité.",
        "Plus longue sortie en 2026 : 10,4 km ; plusieurs coupures longues (jusqu'à 4 mois) dans l'historique.",
    ],
}
json.dump(hist, open(sys.argv[2], "w"), ensure_ascii=False, indent=1)
print(json.dumps(hist, ensure_ascii=False, indent=1))
print("VDOT best-efforts p95", round(v_best,1), "steady pace", hms(p), "->", round(v_steady_lo,1), "-", round(v_steady_hi,1))
for v_ in (current, pre_break, peak):
    print(f"VDOT {v_:.1f}: 5k {hms(rtime(v_,5000))} 10k {hms(rtime(v_,10000))} 20k {hms(rtime(v_,20000))} semi {hms(rtime(v_,21097.5))}")
print("1:15 needs", round(vdot(20000, 4500), 1))
