//! Strap wear and battery, from the strap's own events (packet 48, table `whoop5_events`).
//!
//! Wear (docs/STRAP_BEHAVIOR_AUDIT.md §1, §7.3): the strap records no R18 second between
//! WRIST_OFF (10) and WRIST_ON (9) — on 11 Nov the 36-min gap matched the two events. A hole in
//! the 1 Hz history is therefore either the strap off the wrist (an explained gap) or seconds not
//! recorded / not received yet (an unexplained gap). R18 byte 81 bits 0-1 are NOT a wear flag
//! (audit §5: they toggle 16 406 times, 3 % of sleep) and are not used here.
//!
//! Charging (CHARGING_ON 7 / OFF 8, EXTERNAL_5V 5 / 6, BATTERY_PACK 21 / 22) is reported apart:
//! with the battery pack the strap is charged on the wrist and keeps recording (13 Nov: heart rate
//! 53-60 bpm during the charge), so charging does not mean "not worn".
//!
//! Battery: BATTERY_LEVEL (3) carries the state of charge and the pack voltage (decoded in
//! `whoop5_records::decode_event`), EXTENDED_BATTERY_INFORMATION (63) a battery temperature
//! candidate. The autonomy is the discharge slope since the last end of charge (audit §6:
//! 0.47 %/h, about 8.9 days per charge on 10-11 Nov).

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::GooseResult;

pub const WRIST_ON: u16 = 9;
pub const WRIST_OFF: u16 = 10;
const CHARGE_START: [u16; 3] = [5, 7, 21];
const CHARGE_END: [u16; 3] = [6, 8, 22];
const BATTERY_LEVEL: u16 = 3;
const EXTENDED_BATTERY: u16 = 63;
/// an off-wrist period with no WRIST_ON is closed by the first recorded second after it, and never
/// held open longer than this (a lost WRIST_ON must not swallow days)
const MAX_OPEN_S: i64 = 24 * 3600;
/// a gap between two R18 seconds shorter than this is ordinary jitter, not a hole
const MIN_GAP_S: i64 = 60;
/// discharge slope: at least this span and this many readings since the end of the last charge
const MIN_SLOPE_SPAN_S: i64 = 6 * 3600;
const MIN_SLOPE_POINTS: usize = 3;
/// battery readings looked at (the strap keeps months of events: audit §7.5)
const BATTERY_LOOKBACK_S: i64 = 14 * 86_400;

/// Events of the given ids in [from, to), oldest first, as (ts, event_id).
pub fn load_events(conn: &Connection, ids: &[u16], from: i64, to: i64) -> GooseResult<Vec<(i64, u16)>> {
    crate::whoop5_store::ensure_tables(conn)?;
    let list = ids.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let sql = format!("SELECT ts, event_id FROM whoop5_events WHERE event_id IN ({list}) AND ts >= ?1 AND ts < ?2 ORDER BY ts, subseconds");
    let v = conn.prepare(&sql)?.query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    Ok(v)
}

/// Periods opened by an event of `open` and closed by the next event of `close`. A period left
/// open is closed by `fallback_end(start)` (first recorded second after it, the analysis end, ...),
/// capped at MAX_OPEN_S. Repeated opens keep the first; a close with nothing open is ignored.
pub fn periods(events: &[(i64, u16)], open: &[u16], close: &[u16], fallback_end: impl Fn(i64) -> i64) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut start: Option<i64> = None;
    for &(ts, id) in events {
        if open.contains(&id) {
            start.get_or_insert(ts);
        } else if close.contains(&id) {
            if let Some(s) = start.take() {
                if ts > s {
                    out.push((s, ts.min(s + MAX_OPEN_S)));
                }
            }
        }
    }
    if let Some(s) = start {
        let e = fallback_end(s).min(s + MAX_OPEN_S);
        if e > s {
            out.push((s, e));
        }
    }
    out
}

/// Seconds of `periods` inside [from, to), overlaps counted once.
pub fn overlap_s(periods: &[(i64, i64)], from: i64, to: i64) -> i64 {
    let mut clipped: Vec<(i64, i64)> = periods.iter().map(|&(a, b)| (a.max(from), b.min(to))).filter(|(a, b)| b > a).collect();
    clipped.sort_unstable();
    let mut total = 0;
    let mut cur: Option<(i64, i64)> = None;
    for (a, b) in clipped {
        cur = match cur {
            Some((ca, cb)) if a <= cb => Some((ca, cb.max(b))),
            Some((ca, cb)) => {
                total += cb - ca;
                Some((a, b))
            }
            None => Some((a, b)),
        };
    }
    total + cur.map_or(0, |(a, b)| b - a)
}

/// Wear of one local day [day_start, min(now, day_start + 1 day)), from the sorted timestamps of
/// its recorded R18 seconds and the strap events. `None` when nothing of the day has elapsed.
pub fn day_wear(conn: &Connection, day_start: i64, day_end: i64, now: i64, recorded: &[i64]) -> GooseResult<Option<Value>> {
    let end = now.min(day_end);
    if end <= day_start {
        return Ok(None);
    }
    // events from the day before too: an off-wrist period can start before midnight
    let ids = [WRIST_ON, WRIST_OFF, CHARGE_START[0], CHARGE_START[1], CHARGE_START[2], CHARGE_END[0], CHARGE_END[1], CHARGE_END[2]];
    let events = load_events(conn, &ids, day_start - MAX_OPEN_S, end)?;
    Ok(Some(wear_summary(&events, recorded, day_start, end)))
}

/// Pure part of `day_wear` (testable without a database).
pub fn wear_summary(events: &[(i64, u16)], recorded: &[i64], from: i64, to: i64) -> Value {
    let next_recorded = |t: i64| recorded.iter().copied().find(|r| *r > t).unwrap_or(to);
    let off = periods(events, &[WRIST_OFF], &[WRIST_ON], next_recorded);
    let charging = periods(events, &CHARGE_START, &CHARGE_END, |_| to);
    let span = to - from;
    let worn_s = recorded.iter().filter(|t| **t >= from && **t < to).count() as i64;
    let off_s = overlap_s(&off, from, to);
    // holes in the recorded seconds (from the start of the span, between seconds, to its end)
    // that no off-wrist period explains
    let mut holes = Vec::new();
    let mut prev = from - 1;
    for &t in recorded.iter().filter(|t| **t >= from && **t < to).chain(std::iter::once(&to)) {
        if t - prev > MIN_GAP_S {
            holes.push((prev + 1, t));
        }
        prev = t;
    }
    let unexplained_s: i64 = holes.iter().map(|&(a, b)| b - a - overlap_s(&off, a, b)).sum();
    let episodes: Vec<Value> = off
        .iter()
        .filter(|(a, b)| *b > from && *a < to)
        .take(20)
        .map(|(a, b)| json!({"start": a, "end": b, "min": ((b - a) as f64 / 60.0).round()}))
        .collect();
    let min = |s: i64| (s as f64 / 60.0).round();
    json!({
        "span_min": min(span),
        "worn_min": min(worn_s),
        "off_wrist_min": min(off_s),
        "off_wrist_episodes": episodes,
        "charging_min": min(overlap_s(&charging, from, to)),
        "unrecorded_min": min(unexplained_s),
        "worn_pct": if span > 0 { (1000.0 * worn_s as f64 / span as f64).round() / 10.0 } else { 0.0 },
        "source": "R18 recorded seconds + strap events WRIST_OFF/ON (10/9) and charging (5-8, 21, 22)",
        "note": "off wrist = between WRIST_OFF and WRIST_ON (no R18 is recorded then); unrecorded = holes no off-wrist period explains (sync pending, lost data, missing event); charging can happen on the wrist with the battery pack",
        "status": "EXPERIMENTAL",
    })
}

/// Battery state and estimated autonomy at `now`, from BATTERY_LEVEL and charging events.
pub fn battery(conn: &Connection, now: i64) -> GooseResult<Value> {
    crate::whoop5_store::ensure_tables(conn)?;
    let from = now - BATTERY_LOOKBACK_S;
    let readings: Vec<(i64, f64, Option<f64>)> = {
        let mut st = conn.prepare("SELECT ts, decoded_json FROM whoop5_events WHERE event_id = ?1 AND ts >= ?2 AND ts <= ?3 ORDER BY ts")?;
        let rows = st.query_map(params![BATTERY_LEVEL, from, now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut v = Vec::new();
        for row in rows {
            let (ts, j) = row?;
            let d: Value = serde_json::from_str(&j).unwrap_or(Value::Null);
            if let Some(pct) = d["battery_pct"].as_f64() {
                v.push((ts, pct, d["voltage_mv"].as_f64()));
            }
        }
        v
    };
    let temp: Option<(i64, f64)> = {
        let mut st = conn.prepare("SELECT ts, decoded_json FROM whoop5_events WHERE event_id = ?1 AND ts >= ?2 AND ts <= ?3 ORDER BY ts DESC LIMIT 1")?;
        let mut rows = st.query(params![EXTENDED_BATTERY, from, now])?;
        match rows.next()? {
            Some(r) => {
                let d: Value = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(Value::Null);
                d["battery_temp_c_candidate"].as_f64().filter(|t| (0.0..=60.0).contains(t)).map(|t| (r.get::<_, i64>(0).unwrap_or(0), t))
            }
            None => None,
        }
    };
    let charge_events = load_events(conn, &[CHARGE_START, CHARGE_END].concat(), from, now + 1)?;
    Ok(battery_summary(&readings, &charge_events, temp, now))
}

/// Pure part of `battery`. `readings` = (ts, state of charge %, voltage mV), oldest first.
pub fn battery_summary(readings: &[(i64, f64, Option<f64>)], charge_events: &[(i64, u16)], temp: Option<(i64, f64)>, now: i64) -> Value {
    let Some(&(last_ts, last_pct, last_mv)) = readings.last() else {
        return json!({"available": false, "status": "UNAVAILABLE"});
    };
    let charging = charge_events.last().is_some_and(|(_, id)| CHARGE_START.contains(id));
    let last_charge_end = charge_events.iter().rev().find(|(_, id)| CHARGE_END.contains(id)).map(|(t, _)| *t);
    // discharge readings: after the last end of charge (or all of them when none is known), and
    // only the falling run that ends with the latest reading (a rise = a charge without its event)
    let mut run: Vec<(f64, f64)> = Vec::new();
    for &(ts, pct, _) in readings.iter().filter(|(ts, _, _)| last_charge_end.is_none_or(|e| *ts >= e)) {
        if run.last().is_some_and(|(_, p)| pct > *p + 0.5) {
            run.clear();
        }
        run.push((ts as f64, pct));
    }
    let slope_pct_h = if !charging && run.len() >= MIN_SLOPE_POINTS && (run[run.len() - 1].0 - run[0].0) as i64 >= MIN_SLOPE_SPAN_S {
        let n = run.len() as f64;
        let (mx, my) = (run.iter().map(|p| p.0).sum::<f64>() / n, run.iter().map(|p| p.1).sum::<f64>() / n);
        let sxx: f64 = run.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let sxy: f64 = run.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        (sxx > 0.0).then(|| -sxy / sxx * 3600.0).filter(|s| *s > 0.0)
    } else {
        None
    };
    let hours_left = slope_pct_h.map(|s| (last_pct - s * (now - last_ts).max(0) as f64 / 3600.0).max(0.0) / s);
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    json!({
        "available": true,
        "pct": r1(last_pct),
        "voltage_mv": last_mv,
        "measured_at": last_ts,
        "charging": charging,
        "last_charge_end": last_charge_end,
        "discharge_pct_per_h": slope_pct_h.map(|s| (s * 100.0).round() / 100.0),
        "discharge_readings": run.len(),
        "hours_left": hours_left.map(r1),
        "days_left": hours_left.map(|h| r1(h / 24.0)),
        "temp_c": temp.map(|(_, t)| r1(t)),
        "temp_measured_at": temp.map(|(t, _)| t),
        "source": "strap events BATTERY_LEVEL (3: % and pack voltage), EXTENDED_BATTERY_INFORMATION (63: temperature candidate), charging events",
        "method": "least-squares discharge slope over the falling readings since the last end of charge (>= 3 readings, >= 6 h)",
        "status": "DECODED_UNVALIDATED",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_wrist_gap_is_explained_and_other_holes_are_not() {
        // worn 0-999, off 1000-2199 (events), worn 2200-2999, hole 3000-3599 without events
        let recorded: Vec<i64> = (0..1000).chain(2200..3000).collect();
        let events = vec![(1000, WRIST_OFF), (2200, WRIST_ON)];
        let w = wear_summary(&events, &recorded, 0, 3600);
        assert_eq!(w["off_wrist_min"], 20.0);
        assert_eq!(w["unrecorded_min"], 10.0);
        assert_eq!(w["worn_min"], 30.0);
        assert_eq!(w["off_wrist_episodes"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_lost_wrist_on_is_closed_by_the_next_recorded_second() {
        let recorded: Vec<i64> = (0..600).chain(1800..3600).collect();
        let events = vec![(600, WRIST_OFF)];
        let w = wear_summary(&events, &recorded, 0, 3600);
        assert_eq!(w["off_wrist_min"], 20.0);
        assert_eq!(w["unrecorded_min"], 0.0);
    }

    #[test]
    fn an_off_wrist_period_from_the_day_before_counts_from_midnight() {
        let recorded: Vec<i64> = (1800..3600).collect();
        let events = vec![(-600, WRIST_OFF), (1800, WRIST_ON)];
        let w = wear_summary(&events, &recorded, 0, 3600);
        assert_eq!(w["off_wrist_min"], 30.0);
        assert_eq!(w["unrecorded_min"], 0.0);
    }

    #[test]
    fn overlaps_are_counted_once() {
        assert_eq!(overlap_s(&[(0, 100), (50, 150), (300, 400)], 0, 1000), 250);
        assert_eq!(overlap_s(&[(0, 100)], 50, 70), 20);
    }

    #[test]
    fn autonomy_from_the_discharge_since_the_last_charge() {
        // full at t=0 (end of charge), then -0.5 %/h for 20 h, read every 2 h
        let readings: Vec<(i64, f64, Option<f64>)> = (0..=10).map(|i| (i * 7200, 99.0 - i as f64, Some(4100.0))).collect();
        let b = battery_summary(&readings, &[(-3600, 7), (0, 8)], Some((72_000, 31.5)), 72_000);
        assert_eq!(b["discharge_pct_per_h"], 0.5);
        assert_eq!(b["pct"], 89.0);
        assert_eq!(b["hours_left"], 178.0);
        assert_eq!(b["temp_c"], 31.5);
        assert_eq!(b["charging"], false);
    }

    #[test]
    fn no_autonomy_while_charging_or_on_too_short_a_run() {
        let readings: Vec<(i64, f64, Option<f64>)> = (0..=10).map(|i| (i * 7200, 99.0 - i as f64, None)).collect();
        assert!(battery_summary(&readings, &[(72_000, 7)], None, 72_000)["hours_left"].is_null());
        let short: Vec<(i64, f64, Option<f64>)> = (0..3).map(|i| (i * 600, 99.0 - i as f64, None)).collect();
        assert!(battery_summary(&short, &[], None, 1200)["hours_left"].is_null());
        assert_eq!(battery_summary(&[], &[], None, 0)["available"], false);
    }

    #[test]
    fn a_charge_without_its_event_restarts_the_discharge_run() {
        let mut readings: Vec<(i64, f64, Option<f64>)> = (0..5).map(|i| (i * 7200, 50.0 - 5.0 * i as f64, None)).collect();
        readings.extend((5..=10).map(|i| (i * 7200, 99.0 - (i - 5) as f64, None)));
        let b = battery_summary(&readings, &[], None, 72_000);
        assert_eq!(b["discharge_readings"], 6);
        assert_eq!(b["discharge_pct_per_h"], 0.5);
    }
}
