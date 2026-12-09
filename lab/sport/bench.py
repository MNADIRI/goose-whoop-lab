"""Offline bench of the sport engine on the real strap history.

1. Builds a database from the whoop-lab raw export (R18 frames only: what the replay reads).
2. Decodes it with the Rust core and replays the online engine minute by minute
   (`sport::tests::replay_real_day`, R18 only: the live IMU is not in the export).
3. Scores the sessions it opens against the labels exported by the app (sport/sessions.jsonl and
   sport/annotations.jsonl): sessions confirmed / corrected / started by hand are the truth, auto
   sessions deleted or rejected are known false positives.

Usage:
    python3 bench.py [--source DIR] [--work DIR] [--from YYYY-MM-DD] [--to YYYY-MM-DD]

8 Dec 2026, 11 Nov - 7 Dec: before 12 found / 1 missed / 2 false, 3 needless alerts, strength
confirmed 11-26 min after its start; after 13 / 0 / 2, no needless alert, 11-22 min (one 32).
"""

from __future__ import annotations

import argparse
import datetime as dt
import glob
import json
import os
import sqlite3
import subprocess
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
CORE = HERE.parent.parent / "Rust" / "core"
TZ = dt.timezone(dt.timedelta(hours=1))


def build(source: Path, db_path: Path, day_from: str) -> int:
    if db_path.exists():
        db_path.unlink()
    db = sqlite3.connect(db_path)
    db.executescript(
        """CREATE TABLE decoded_frames (frame_id TEXT PRIMARY KEY, payload_hex TEXT, header_crc_valid INTEGER,
               payload_crc_valid INTEGER, packet_type INTEGER, raw_len INTEGER);
           CREATE TABLE raw_evidence (evidence_id TEXT, captured_at TEXT, payload_hex TEXT);"""
    )
    n = 0
    stamp = day_from.replace("-", "")
    for path in sorted(glob.glob(str(source / "raw" / "*.tsv.deflate"))):
        if os.path.basename(path) < stamp:
            continue
        rows = []
        for line in zlib.decompress(Path(path).read_bytes(), -zlib.MAX_WBITS).decode().splitlines():
            parts = line.split("\t")
            if len(parts) != 4:
                continue
            frame = bytes.fromhex(parts[3])
            # aa | version | length (2) | ... 8-byte header, payload, 4-byte CRC; R18 = type 47
            if len(frame) < 13 or frame[0] != 0xAA or frame[8] != 47:
                continue
            payload = frame[8:-4]
            rows.append((parts[1], payload.hex(), payload[0], len(frame)))
        db.executemany("INSERT OR IGNORE INTO decoded_frames VALUES (?, ?, 1, 1, ?, ?)", rows)
        n += len(rows)
    db.commit()
    return n


def cargo(test: str, env: dict) -> None:
    subprocess.run(
        ["cargo", "test", "--release", "--lib", test, "--", "--ignored", "--nocapture"],
        cwd=CORE, env={**os.environ, **env}, check=True, stdout=subprocess.DEVNULL,
    )


def score(source: Path, replay: dict) -> None:
    label = lambda t: dt.datetime.fromtimestamp(t, TZ).strftime("%d/%m %H:%M")
    sessions = [json.loads(l) for l in open(source / "sport" / "sessions.jsonl")]
    notes = [json.loads(l) for l in open(source / "sport" / "annotations.jsonl")]
    truth = [(s["start_ts"], s["end_ts"]) for s in sessions
             if s["source"] != "auto_heat" and s["label_status"] in ("confirmed", "corrected", "manual")]
    labelled_until = max(n["ts"] for n in notes)
    found = [s for s in replay["sessions"] if s["status"] == "ended"]
    overlap = lambda a, b, c, d: min(b, d) - max(a, c) > 0
    tp = fp = unknown = 0
    for s in found:
        hit = any(overlap(s["start_ts"], s["end_ts"], a, b) for a, b in truth)
        kind = "?" if s["start_ts"] > labelled_until else ("ok" if hit else "FP")
        tp += kind == "ok"
        fp += kind == "FP"
        unknown += kind == "?"
        print(f"{kind:3} {label(s['start_ts'])} - {label(s['end_ts'])[6:]} {s['predicted_type']}")
    missed = [label(a) for a, b in truth if not any(overlap(s["start_ts"], s["end_ts"], a, b) for s in found)]
    alerts = [e["ts"] for e in replay["events"] if e["event"] == "start"]
    needless = 0
    for t in alerts:
        owner = [s for s in replay["sessions"] if s["start_ts"] - 60 <= t <= (s["end_ts"] or 9e12) + 60]
        first = owner and min(alerts, key=lambda x: abs(x - t)) == t and all(not (owner[0]["start_ts"] - 60 <= x < t) for x in alerts)
        if not owner or owner[0]["status"] != "ended" or not first:
            needless += 1
        else:
            print(f"alert {label(t)}: {(t - owner[0]['start_ts']) // 60} min after the start")
    print(f"found {tp}, false {fp}, unlabelled {unknown}, missed {len(missed)} {missed}, needless alerts {needless}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--source", type=Path, default=Path.home() / "Library/Mobile Documents/com~apple~CloudDocs/whoop-lab")
    ap.add_argument("--work", type=Path, default=HERE / "data" / "bench")
    ap.add_argument("--from", dest="day_from", default="2026-11-10")
    ap.add_argument("--to", dest="day_to", default=None)
    a = ap.parse_args()
    a.work.mkdir(parents=True, exist_ok=True)
    db = a.work / "bench.sqlite"
    print("frames", build(a.source, db, a.day_from))
    cargo("bench_ingest", {"GOOSE_DB": str(db)})
    first = int(dt.datetime.fromisoformat(a.day_from).replace(tzinfo=TZ).timestamp())
    last = sqlite3.connect(db).execute("SELECT MAX(ts) FROM whoop5_r18").fetchone()[0]
    if a.day_to:
        last = min(last, int(dt.datetime.fromisoformat(a.day_to).replace(tzinfo=TZ).timestamp()))
    out = a.work / "replay.json"
    cargo("replay_real_day", {"GOOSE_DB": str(db), "GOOSE_FROM": str(first), "GOOSE_TO": str(last), "GOOSE_OUT": str(out)})
    score(a.source, json.load(open(out)))


if __name__ == "__main__":
    main()
