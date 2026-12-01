"""Personal session classifier from the app's sport dataset (human-validated labels).

Reads whoop-lab/sport/sessions.jsonl, trains a multinomial logistic regression on the engine's
session features (Rust/core/src/sport.rs FEATURES), evaluates it leave-one-session-out against the
deployed predictions stored with each session. Writes to models/ only when the
candidate beats the deployed baseline on macro recall and preserves accuracy.
Other fits remain in candidates/ for offline review. The app installs
the newest file of that folder at its next dataset export (sport.install_model) and every later
prediction records the model version.

  python -I train.py ~/Library/Mobile\\ Documents/com~apple~CloudDocs/whoop-lab/sport
"""
import json
import os
import sys
import time

import numpy as np

CLASSES = ["course", "tennis", "musculation", "autre"]
FEATURES = ["dur_min", "hrr_mean", "hrr_p90", "steps_pm", "cad_spm", "run_frac", "walk_frac", "dyn_mean", "dyn_cv", "grav_var",
            "active_alt", "imu_cov", "strokes_pm", "sets_per_10min", "periodic_frac", "gyro_p95"]


def fit(X, y, l2=1.0, iters=3000, lr=0.1):
    n, d = X.shape
    k = len(CLASSES)
    W, b = np.zeros((k, d)), np.zeros(k)
    Y = np.eye(k)[y]
    for _ in range(iters):
        Z = X @ W.T + b
        P = np.exp(Z - Z.max(1, keepdims=True))
        P /= P.sum(1, keepdims=True)
        G = (P - Y) / n
        W -= lr * (G.T @ X + l2 * W / n)
        b -= lr * G.sum(0)
    return W, b


def main(root):
    rows = [json.loads(l) for l in open(os.path.join(root, "sessions.jsonl"))]
    rows = [r for r in rows if r.get("label_status") in ("confirmed", "corrected", "manual") and r.get("label_type") in CLASSES and r.get("features_json")]
    if len(rows) < 8 or len({r["label_type"] for r in rows}) < 2:
        sys.exit(f"{len(rows)} labelled sessions: need >= 8 over >= 2 classes")
    X = np.array([[float(r["features_json"].get(f, 0.0)) for f in FEATURES] for r in rows])
    if not np.isfinite(X).all():
        sys.exit("non-finite features: repair the dataset before training")
    y = np.array([CLASSES.index(r["label_type"]) for r in rows])
    baseline = np.array([r.get("predicted_type") for r in rows])
    predictions = np.empty_like(y)
    for i in range(len(rows)):
        tr = np.arange(len(rows)) != i
        mu, sd = X[tr].mean(0), X[tr].std(0) + 1e-6
        W, b = fit((X[tr] - mu) / sd, y[tr])
        predictions[i] = np.argmax(((X[i] - mu) / sd) @ W.T + b)
    candidate_ok = predictions == y
    deployed_ok = baseline == np.asarray(CLASSES)[y]
    loso = float(candidate_ok.mean())
    recalls = {}
    for idx, label in enumerate(CLASSES):
        mask = y == idx
        if mask.any():
            recalls[label] = {"n": int(mask.sum()), "candidate": float(candidate_ok[mask].mean()),
                              "deployed": float(deployed_ok[mask].mean())}
    complete = all(recalls.get(k, {}).get("n", 0) >= 2 for k in CLASSES)
    improved = sum(r["candidate"] - r["deployed"] for r in recalls.values()) > 0
    promote = complete and all(p in CLASSES for p in baseline) and improved and loso >= deployed_ok.mean()
    mu, sd = X.mean(0), X.std(0) + 1e-6
    W, b = fit((X - mu) / sd, y)
    version = time.strftime("personal-logreg-%Y%m%d-%H%M%S") + f"-{time.time_ns() % 1_000_000_000:09d}"
    model = {"version": version, "kind": "logreg", "params": {"features": FEATURES, "classes": CLASSES, "mean": mu.tolist(), "std": sd.tolist(), "weights": W.tolist(), "bias": b.tolist()},
             "metrics": {"n_sessions": len(rows), "loso_accuracy": round(loso, 3), "deployed_accuracy": round(float(deployed_ok.mean()), 3), "recall_by_class": recalls}}
    folder = os.path.join(root, "models" if promote else "candidates")
    os.makedirs(folder, exist_ok=True)
    out = os.path.join(folder, version + ".json")
    with open(out + ".tmp", "w") as stream:
        json.dump(model, stream, indent=1)
    os.replace(out + ".tmp", out)
    print(f"{len(rows)} sessions | leave-one-session-out {loso:.0%} vs deployed {deployed_ok.mean():.0%} -> {out}")



if __name__ == "__main__":
    main(sys.argv[1])
