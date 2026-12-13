//! Night optical windows: short recordings of the full optical frame (R20: the 5 LED time slots on
//! both photodiodes) during sleep, to see the strap's red + infrared pair (block 1 = LED 3, block
//! 2 = LED 2, photodiode 1) while it measures SpO2, and what that costs in battery.
//!
//! The strap's own optical pattern (9-19 Nov, R18 / R26):
//!   - SpO2: exactly 30 s every 1 200 s, the first one 20 min after its sleep onset (onset 23:01
//!     -> 23:21:18; 23:10 -> 23:30:19), only while its band state is "sleep", until waking; the
//!     per-second value (R18 byte 82) is a saturation in 33 of 47 windows, status codes otherwise.
//!   - green bursts (R26): 40 s every 1 161 s at night, 1 240 s by day, on their own schedule (no
//!     lock to the SpO2 windows: offsets -544..+540 s).
//!   - infrared contact sensing (LED 2 at 2 mA) and green heart rate: always.
//! Night 1 (17 Nov) lined its windows up on the green bursts and sent the record flag alone
//! (cmd 153): none overlapped an SpO2 window and the strap wrote no frame (its console logged the
//! flag; on 10 Nov frames came with ENABLE_OPTICAL_DATA 107 sent too).
//!
//! Windows now: around each predicted SpO2 window (20 s before -> 20 s after, 70 s), and a control
//! window halfway between two SpO2 windows every third cycle (is the pair ever sampled outside
//! them?). The app sends 107 + 153 (mode A) and escalates to the live optical mode 108 as well
//! (mode B) when a synced mode-A window brought no frame.

use std::collections::BTreeMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::dsp::{median, round};
use crate::ppg::{bandpass, i32s, ADC_FULL, FS, OFFSET_UA};
use crate::GooseResult;

pub const ALGORITHM_VERSION: &str = "night-optics-4"; // 4: sensor timeline (13 Dec); 3: continuous nights (9 Dec)
/// strap SpO2 schedule
pub const SPO2_PERIOD_S: i64 = 1200;
pub const SPO2_LEN_S: i64 = 30;
const SPO2_FIRST_AFTER_ONSET_S: i64 = 1200;
/// window margins around a predicted SpO2 window, in phone time: the strap clock runs a few seconds
/// behind (19 Nov: frames stamped 9 s before the command that opened them), so more margin after
const PRE_S: i64 = 20;
const POST_S: i64 = 30;
/// first window of the night, predicted from the sleep onset only: wider
const FIRST_PRE_S: i64 = 60;
const FIRST_POST_S: i64 = 60;
const CONTROL_LEN_S: i64 = 60;
/// kept for the window-length checks of the report
pub const WINDOW_S: i64 = SPO2_LEN_S + PRE_S + POST_S;

#[derive(Debug, Deserialize)]
pub struct PlanArgs {
    pub database_path: String,
    pub utc_offset_seconds: i64,
    #[serde(default)]
    pub now_unix: Option<i64>,
}

fn now_or(n: Option<i64>) -> i64 {
    n.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0))
}

fn table_exists(c: &Connection, t: &str) -> GooseResult<bool> {
    Ok(c.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1", [t], |_| Ok(true)).optional()?.unwrap_or(false))
}

/// burst start times from the distinct R26 seconds (a new burst after > 5 s without samples)
pub fn burst_starts(seconds: &[i64]) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    let mut last = i64::MIN;
    for &t in seconds {
        if last == i64::MIN || t - last > 5 {
            out.push(t);
        }
        last = t;
    }
    out
}

/// SpO2 window starts from the seconds whose R18 SpO2 byte is set (value or status code)
pub fn spo2_starts(seconds: &[i64]) -> Vec<i64> {
    burst_starts(seconds)
}

/// Start of the current sustained "sleep" run of the strap's band state (>= 5 min), if any.
pub fn sleep_onset(bands: &[(i64, bool)], now: i64) -> Option<i64> {
    let mut onset: Option<i64> = None;
    let mut last_t = i64::MIN;
    for &(t, asleep) in bands {
        if asleep {
            if onset.is_none() || t - last_t > 300 {
                onset = Some(t);
            }
            last_t = t;
        } else if last_t != i64::MIN && t - last_t > 120 {
            onset = None;
        }
    }
    onset.filter(|o| last_t - o >= 300 && now - last_t < 900)
}

/// Next windows from the observed SpO2 window starts (or the sleep onset before the first one).
pub fn plan_from(spo2: &[i64], onset: Option<i64>, now: i64, off: i64) -> Value {
    let hour = (now + off).rem_euclid(86_400) / 3600;
    let night_hours = !(10..21).contains(&hour);
    let last = spo2.last().copied().filter(|l| now - l < 2 * SPO2_PERIOD_S + 600);
    let mut next: Vec<Value> = Vec::new();
    let reason;
    if !night_hours {
        reason = "hors des heures de nuit";
    } else if let Some(l) = last {
        reason = "nuit (SpO2 du bracelet)";
        for k in 0..=4 {
            let s = l + k * SPO2_PERIOD_S;
            if k > 0 {
                next.push(json!({"kind": "spo2", "spo2_ts": s, "start": s - PRE_S, "end": s + SPO2_LEN_S + POST_S}));
            }
            // control: halfway to the next SpO2 window, every third cycle
            if (s / SPO2_PERIOD_S) % 3 == 0 {
                let c = s + SPO2_PERIOD_S / 2;
                next.push(json!({"kind": "control", "spo2_ts": s, "start": c - CONTROL_LEN_S / 2, "end": c + CONTROL_LEN_S / 2}));
            }
        }
    } else if let Some(o) = onset {
        reason = "endormi, première mesure SpO2 prévue";
        let s = o + SPO2_FIRST_AFTER_ONSET_S;
        next.push(json!({"kind": "spo2_first", "spo2_ts": s, "start": s - FIRST_PRE_S, "end": s + SPO2_LEN_S + FIRST_POST_S}));
    } else {
        reason = "bracelet pas en sommeil";
    }
    next.retain(|w| w["end"].as_i64().unwrap_or(0) > now);
    next.sort_by_key(|w| w["start"].as_i64());
    json!({"algorithm_version": ALGORITHM_VERSION, "night_mode": !next.is_empty(), "reason": reason, "last_spo2": last, "sleep_onset": onset, "period_s": SPO2_PERIOD_S, "next": next})
}

pub fn plan(args: &PlanArgs) -> GooseResult<Value> {
    let now = now_or(args.now_unix);
    let conn = crate::db_pool::open(&args.database_path)?;
    // latest recorded optical frame: lets the app notice a recording left on
    let r20_last: Option<i64> = if table_exists(&conn, "whoop5_r20_slot")? { conn.query_row("SELECT MAX(ts) FROM whoop5_r20_slot", [], |r| r.get(0))? } else { None };
    let (spo2, bands): (Vec<i64>, Vec<(i64, bool)>) = if table_exists(&conn, "whoop5_r18")? {
        let mut st = conn.prepare("SELECT ts, sleep_adjacent_raw, band_state FROM whoop5_r18 WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?;
        let rows: Vec<(i64, Option<i64>, Option<String>)> = st.query_map(params![now - 3 * 3600, now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        (
            spo2_starts(&rows.iter().filter(|r| r.1.unwrap_or(0) > 0).map(|r| r.0).collect::<Vec<_>>()),
            rows.iter().map(|r| (r.0, r.2.as_deref() == Some("sleep"))).collect(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let mut v = plan_from(&spo2, sleep_onset(&bands, now), now, args.utc_offset_seconds);
    v["r20_last_ts"] = json!(r20_last);
    Ok(v)
}

// MARK: report

#[derive(Debug, Deserialize, Clone)]
pub struct WindowLog {
    pub night: String,
    pub kind: String,
    pub start: i64,
    pub end: i64,
    #[serde(default)]
    pub on_at: Option<i64>,
    #[serde(default)]
    pub off_at: Option<i64>,
    /// strap answer to the ON command (1 = success)
    #[serde(default)]
    pub on_result: Option<i64>,
    /// "A": ENABLE_OPTICAL_DATA + persistent R20; "B": + live optical mode; absent: flag only (night 1)
    #[serde(default)]
    pub mode: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct BatterySample {
    pub ts: i64,
    pub pct: f64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct TestNight {
    pub night: String,
    pub on: bool,
}

#[derive(Debug, Deserialize)]
pub struct ReportArgs {
    pub database_path: String,
    pub utc_offset_seconds: i64,
    #[serde(default)]
    pub windows: Vec<WindowLog>,
    #[serde(default)]
    pub battery: Vec<BatterySample>,
    #[serde(default)]
    pub nights: Vec<TestNight>,
    #[serde(default)]
    pub now_unix: Option<i64>,
}

/// (photocurrent uA per sample) of one channel over consecutive seconds; the offset of a frame
/// applies from the next one
fn photocurrent(frames: &[(i64, Vec<f64>, f64, f64)]) -> Vec<f64> {
    let mut x = Vec::new();
    for (k, f) in frames.iter().enumerate() {
        let off = if k == 0 { f.3 } else { frames[k - 1].3 };
        x.extend(f.1.iter().map(|v| v * f.2 / ADC_FULL + off * OFFSET_UA));
    }
    x
}

/// level (uA), pulse amplitude (uA), pulsatility (%)
pub fn level_pulse(x: &[f64]) -> Option<(f64, f64, f64)> {
    if x.len() < 25 * 20 {
        return None;
    }
    let dc = median(x)?;
    let m = x.iter().sum::<f64>() / x.len() as f64;
    let y = bandpass(&x.iter().map(|v| v - m).collect::<Vec<_>>(), FS, 0.5, 4.0);
    let y = &y[25..y.len() - 25];
    let pp: Vec<f64> = y
        .chunks(38)
        .filter(|w| w.len() == 38)
        .map(|w| w.iter().copied().fold(f64::NEG_INFINITY, f64::max) - w.iter().copied().fold(f64::INFINITY, f64::min))
        .collect();
    let ac = median(&pp)?;
    (dc > 0.05).then(|| (dc, ac, 100.0 * ac / dc))
}

/// local night key: the date of the evening (ts shifted by 12 h)
pub fn night_key(ts: i64, off: i64) -> String {
    let d = (ts + off - 12 * 3600).div_euclid(86_400);
    crate::weekly::date_key(d)
}

type Frames = BTreeMap<(i64, String), Vec<(i64, Vec<f64>, f64, f64)>>;

fn window_frames(conn: &Connection, from: i64, to: i64) -> GooseResult<(Frames, BTreeMap<(i64, String), (i64, i64, i64)>)> {
    let mut st = conn.prepare("SELECT ts, block, slot, source_raw, drive_raw, detector_raw, range_raw, offset_raw, count, samples FROM whoop5_r20_slot WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?;
    let mut frames: Frames = BTreeMap::new();
    let mut cfg: BTreeMap<(i64, String), (i64, i64, i64)> = BTreeMap::new();
    let rows = st.query_map(params![from, to], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?, r.get::<_, i64>(7)?, r.get::<_, i64>(8)?, r.get::<_, Vec<u8>>(9)?))
    })?;
    for row in rows {
        let (ts, block, slot, src, drive, det, range, offset, count, samples) = row?;
        cfg.insert((block, slot.clone()), (src, drive, det));
        if count > 0 {
            frames.entry((block, slot)).or_default().push((ts, i32s(&samples), range as f64, offset as f64));
        }
    }
    Ok((frames, cfg))
}

// ------------------------------------------------------------------ continuous nights (9 Dec)
//
// From 9 Dec the optical stream runs the whole night (21 h -> 10 h, one "continuous" window). What it
// brings, measured on the 1 745 s of R20 recorded before: green (block 0) and the two dark /
// contact slots (3, 4) are sampled every second; red (block 1) and infrared (block 2) were never
// sampled outside the strap's own SpO2 measurement (30 s every 20 min). So a continuous night gives:
// - the green pulse all night: perfusion index per minute (vasoconstriction / dilation trend, the
//   R26 bursts give 40 s every 20 min only);
// - the raw red / infrared pair of every SpO2 measurement of the strap (about 30 a night instead of
//   the few a window caught): one calibration point each against the strap's own value;
// - if the pair turns out to be sampled outside those measurements too (`pair_outside_seconds`), a
//   continuous saturation curve: desaturation index (drops >= 3 points), time under 90 %, nadir.

/// photocurrent (uA) per second of one slot "a" channel; a frame's offset applies from the next one
fn channel_seconds(conn: &Connection, block: i64, from: i64, to: i64) -> GooseResult<BTreeMap<i64, Vec<f64>>> {
    let mut st = conn.prepare_cached("SELECT ts, range_raw, offset_raw, count, samples FROM whoop5_r20_slot WHERE block = ?1 AND slot = 'a' AND ts >= ?2 AND ts <= ?3 ORDER BY ts")?;
    let rows = st.query_map(params![block, from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Vec<u8>>(4)?)))?;
    let mut out = BTreeMap::new();
    let mut prev_off: Option<f64> = None;
    for row in rows {
        let (ts, range, offset, count, samples) = row?;
        let off = prev_off.unwrap_or(offset as f64);
        prev_off = Some(offset as f64);
        if count > 0 {
            out.insert(ts, i32s(&samples).iter().map(|v| v * range as f64 / ADC_FULL + off * OFFSET_UA).collect());
        }
    }
    Ok(out)
}

/// level / pulse / pulsatility over [t, t + len): at least 90 % of the seconds present
fn epoch(ch: &BTreeMap<i64, Vec<f64>>, t: i64, len: i64) -> Option<(f64, f64, f64)> {
    let secs: Vec<&Vec<f64>> = ch.range(t..t + len).map(|(_, v)| v).collect();
    if (secs.len() as i64) * 10 < len * 9 {
        return None;
    }
    level_pulse(&secs.into_iter().flatten().copied().collect::<Vec<_>>())
}

/// the strap's SpO2 measurements: runs of valid R18 values (70-100 %), (start, end, median %)
fn strap_measurements(conn: &Connection, from: i64, to: i64) -> GooseResult<Vec<(i64, i64, f64)>> {
    if !table_exists(conn, "whoop5_r18")? {
        return Ok(Vec::new());
    }
    let v: Vec<(i64, i64)> = conn.prepare_cached("SELECT ts, sleep_adjacent_raw FROM whoop5_r18 WHERE ts >= ?1 AND ts <= ?2 AND sleep_adjacent_raw BETWEEN 70 AND 100 ORDER BY ts")?
        .query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut runs: Vec<(i64, i64, Vec<f64>)> = Vec::new();
    for (ts, x) in v {
        match runs.last_mut() {
            Some(r) if ts - r.1 <= 5 => { r.1 = ts; r.2.push(x as f64); }
            _ => runs.push((ts, ts, vec![x as f64])),
        }
    }
    Ok(runs.into_iter().filter(|r| r.2.len() >= 5).filter_map(|r| Some((r.0, r.1, median(&r.2)?))).collect())
}

pub struct Continuous {
    /// (ratio of ratios, strap SpO2 %) per strap measurement
    pub points: Vec<(f64, f64)>,
    /// (ts, ratio) every 10 s over 30 s of pair, outside the strap's measurements
    pub ratios: Vec<(i64, f64)>,
    pub json: Value,
}

/// `continuous_night` once per closed, synced night: the report is refreshed every 20 min and the
/// app keeps 14 nights (10 Dec: CPU budget)
fn continuous_cached(conn: &Connection, from: i64, to: i64, closed: bool) -> GooseResult<Continuous> {
    conn.execute("CREATE TABLE IF NOT EXISTS night_optics_continuous_cache (on_ts INTEGER NOT NULL, to_ts INTEGER NOT NULL, version TEXT NOT NULL, result TEXT NOT NULL, PRIMARY KEY (on_ts, to_ts))", [])?;
    let hit: Option<String> = conn
        .query_row("SELECT result FROM night_optics_continuous_cache WHERE on_ts = ?1 AND to_ts = ?2 AND version = ?3", params![from, to, ALGORITHM_VERSION], |r| r.get(0))
        .optional()?;
    if let Some(v) = hit.and_then(|j| serde_json::from_str::<Value>(&j).ok()) {
        let pairs = |k: &str| -> Vec<(f64, f64)> { v[k].as_array().map(|a| a.iter().filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?))).collect()).unwrap_or_default() };
        let ratios = pairs("ratios").into_iter().map(|(t, q)| (t as i64, q)).collect();
        return Ok(Continuous { points: pairs("points"), ratios, json: v["json"].clone() });
    }
    let c = continuous_night(conn, from, to)?;
    if closed {
        let v = json!({"points": c.points.iter().map(|p| [p.0, p.1]).collect::<Vec<_>>(), "ratios": c.ratios.iter().map(|p| [p.0 as f64, p.1]).collect::<Vec<_>>(), "json": c.json});
        conn.execute("INSERT OR REPLACE INTO night_optics_continuous_cache (on_ts, to_ts, version, result) VALUES (?1, ?2, ?3, ?4)", params![from, to, ALGORITHM_VERSION, v.to_string()])?;
    }
    Ok(c)
}

pub fn continuous_night(conn: &Connection, from: i64, to: i64) -> GooseResult<Continuous> {
    let green = channel_seconds(conn, 0, from, to)?;
    let red = channel_seconds(conn, 1, from, to)?;
    let ir = channel_seconds(conn, 2, from, to)?;
    // perfusion index of the green pulse, per minute
    let mut pi: Vec<(i64, f64)> = Vec::new();
    if let (Some(&a), Some(&z)) = (green.keys().next(), green.keys().next_back()) {
        let mut t = a;
        while t + 60 <= z + 1 {
            if let Some((_, _, p)) = epoch(&green, t, 60) {
                if (0.01..=20.0).contains(&p) {
                    pi.push((t, p));
                }
            }
            t += 60;
        }
    }
    let pis: Vec<f64> = pi.iter().map(|p| p.1).collect();
    let mut hourly: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    for (t, p) in &pi {
        hourly.entry(t.div_euclid(3600) * 3600).or_default().push(*p);
    }
    let hourly: Vec<Value> = hourly.iter().filter_map(|(h, v)| Some(json!({"hour": h, "pi_pct": round(median(v)?, 3), "minutes": v.len()}))).collect();
    // the pair inside each strap measurement
    let meas = strap_measurements(conn, from, to)?;
    let ratio = |t: i64, len: i64| -> Option<f64> {
        let (_, _, r) = epoch(&red, t, len)?;
        let (_, _, i) = epoch(&ir, t, len)?;
        (i > 0.0).then(|| r / i).filter(|q| (0.2..=3.0).contains(q))
    };
    let mut points = Vec::new();
    for (a, z, spo2) in &meas {
        if let Some(q) = ratio(*a, (z - a + 1).max(20)) {
            points.push((q, *spo2));
        }
    }
    let inside = |t: i64| meas.iter().any(|(a, z, _)| t >= a - 10 && t <= z + 10);
    let pair: Vec<i64> = red.keys().filter(|t| ir.contains_key(t)).copied().collect();
    let outside = pair.iter().filter(|t| !inside(**t)).count();
    let mut ratios = Vec::new();
    if outside >= 600 {
        for &t in pair.iter().filter(|t| *t % 10 == 0 && !inside(**t)) {
            if let Some(q) = ratio(t, 30) {
                ratios.push((t, q));
            }
        }
    }
    let json = json!({
        "green_seconds": green.len(), "pair_seconds": pair.len(), "pair_outside_seconds": outside,
        "strap_measurements": meas.len(), "spo2_points": points.len(),
        "green_pi_median": median(&pis).map(|v| round(v, 3)), "green_pi_minutes": pis.len(), "green_pi_hourly": hourly,
        // descriptive: an older table without the status columns leaves it empty, never the report
        "timeline": sensor_timeline(conn, from, to).unwrap_or(Value::Null),
    });
    Ok(Continuous { points, ratios, json })
}

/// runs of consecutive seconds (gaps <= 3 s): (start, length s)
fn runs_of(ts: &[i64]) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = Vec::new();
    for &t in ts {
        match out.last_mut() {
            Some(r) if t - (r.0 + r.1 - 1) <= 3 => r.1 = t - r.0 + 1,
            _ => out.push((t, 1)),
        }
    }
    out
}

fn runs_json(r: &[(i64, i64)]) -> Value {
    let gaps: Vec<f64> = r.windows(2).map(|w| (w[1].0 - w[0].0) as f64).collect();
    json!({"count": r.len(), "median_s": median(&r.iter().map(|x| x.1 as f64).collect::<Vec<_>>()).map(|v| round(v, 0)),
           "period_s": median(&gaps).map(|v| round(v, 0)), "starts": r.iter().map(|x| [x.0, x.1]).collect::<Vec<_>>()})
}

/// What the strap's sensors did over the night, second by second (13 Dec, docs/OPTICAL.md):
/// - SpO2 measurements: R18 status words 1/2 leave 3073/3074 (2817 / 1890 or 1378) for the 30 s of
///   each measurement, every night, without any R20;
/// - green bursts (R26, 40 s);
/// - red LED sampled (R20 block 1, when recorded) and the green LED drive / range / offset changes;
/// - overlaps, and the share of still-sleep seconds that carry R-R inside and outside each.
pub fn sensor_timeline(conn: &Connection, from: i64, to: i64) -> GooseResult<Value> {
    if !table_exists(conn, "whoop5_r18")? {
        return Ok(Value::Null);
    }
    let r18: Vec<(i64, Option<i64>, bool, bool)> = conn
        .prepare_cached("SELECT ts, status1_raw, rr_ms IS NOT NULL AND rr_ms != '', band_state = 'sleep' AND COALESCE(dyn_accel_g, 1) < 0.05 FROM whoop5_r18 WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?
        .query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?)))?
        .collect::<Result<_, _>>()?;
    let spo2_ts: Vec<i64> = r18.iter().filter(|x| x.1 == Some(2817)).map(|x| x.0).collect();
    let burst_ts: Vec<i64> = if table_exists(conn, "whoop5_r26")? {
        conn.prepare_cached("SELECT DISTINCT ts FROM whoop5_r26 WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?
            .query_map(params![from, to], |r| r.get(0))?.collect::<Result<_, _>>()?
    } else { Vec::new() };
    let (red_ts, green_cfg): (Vec<i64>, Vec<Value>) = if table_exists(conn, "whoop5_r20_slot")? {
        let red = conn.prepare_cached("SELECT ts FROM whoop5_r20_slot WHERE block = 1 AND slot = 'a' AND count > 0 AND ts >= ?1 AND ts <= ?2 ORDER BY ts")?
            .query_map(params![from, to], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
        let mut cfg = Vec::new();
        let mut prev: Option<(i64, i64, i64)> = None;
        let mut st = conn.prepare_cached("SELECT ts, drive_raw, range_raw, offset_raw FROM whoop5_r20_slot WHERE block = 0 AND slot = 'a' AND ts >= ?1 AND ts <= ?2 ORDER BY ts")?;
        let rows = st.query_map(params![from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?;
        for row in rows {
            let (ts, d, rg, off) = row?;
            if prev.is_some_and(|p| p != (d, rg, off)) || prev.is_none() {
                cfg.push(json!({"ts": ts, "drive_ma": round(d as f64 / 100.0, 1), "range_ua": rg, "offset_ua": round(off as f64 * OFFSET_UA, 1)}));
            }
            prev = Some((d, rg, off));
        }
        (red, cfg)
    } else { (Vec::new(), Vec::new()) };
    let spo2 = runs_of(&spo2_ts);
    let bursts = runs_of(&burst_ts);
    let inside = |r: &[(i64, i64)], t: i64| r.iter().any(|x| t >= x.0 && t < x.0 + x.1);
    let overlap = spo2_ts.iter().filter(|t| inside(&bursts, **t)).count();
    let still: Vec<&(i64, Option<i64>, bool, bool)> = r18.iter().filter(|x| x.3).collect();
    let pct = |f: &dyn Fn(i64) -> bool| -> Option<f64> {
        let sel: Vec<_> = still.iter().filter(|x| f(x.0)).collect();
        (sel.len() >= 30).then(|| round(100.0 * sel.iter().filter(|x| x.2).count() as f64 / sel.len() as f64, 0))
    };
    Ok(json!({
        "from": from, "to": to,
        "spo2": runs_json(&spo2), "bursts": runs_json(&bursts), "red_on": runs_json(&runs_of(&red_ts)),
        "overlap_spo2_burst_s": overlap,
        "green_config": green_cfg, "green_config_changes": green_cfg.len().saturating_sub(1),
        "rr_still_sleep_pct": {
            "outside": pct(&|t| !inside(&spo2, t) && !inside(&bursts, t)),
            "spo2": pct(&|t| inside(&spo2, t)),
            "burst": pct(&|t| inside(&bursts, t)),
        },
    }))
}

/// desaturations on a saturation series (10-s steps): a drop of >= 3 points under the median of the
/// previous 3 min, over when back within 1 point. Returns events, valid hours, % under 90, mean, nadir.
pub fn desaturations(series: &[(i64, f64)]) -> Option<(usize, f64, f64, f64, f64)> {
    if series.len() < 60 {
        return None;
    }
    // 3-point median against single-epoch artefacts
    let v: Vec<(i64, f64)> = (0..series.len())
        .map(|i| {
            let w: Vec<f64> = series[i.saturating_sub(1)..(i + 2).min(series.len())].iter().map(|p| p.1).collect();
            (series[i].0, median(&w).unwrap_or(series[i].1))
        })
        .collect();
    let mut events = 0;
    let mut in_event = false;
    for i in 0..v.len() {
        let (t, x) = v[i];
        let prev: Vec<f64> = v[..i].iter().rev().take_while(|p| t - p.0 <= 180).map(|p| p.1).collect();
        if prev.len() < 6 {
            continue;
        }
        let base = median(&prev)?;
        if !in_event && x <= base - 3.0 {
            events += 1;
            in_event = true;
        } else if in_event && x >= base - 1.0 {
            in_event = false;
        }
    }
    let hours = v.len() as f64 * 10.0 / 3600.0;
    let xs: Vec<f64> = v.iter().map(|p| p.1).collect();
    let under = xs.iter().filter(|x| **x < 90.0).count() as f64 / xs.len() as f64 * 100.0;
    let mean = xs.iter().sum::<f64>() / xs.len() as f64;
    let nadir = xs.iter().copied().fold(f64::INFINITY, f64::min);
    Some((events, hours, under, mean, nadir))
}

pub fn report(args: &ReportArgs) -> GooseResult<Value> {
    let off = args.utc_offset_seconds;
    let now = now_or(args.now_unix);
    let conn = Connection::open(&args.database_path)?;
    let has_r20 = table_exists(&conn, "whoop5_r20_slot")?;
    let has_r26 = table_exists(&conn, "whoop5_r26")?;
    let synced_until: Option<i64> = if table_exists(&conn, "whoop5_r18")? { conn.query_row("SELECT MAX(ts) FROM whoop5_r18", [], |r| r.get(0))? } else { None };
    let mut windows = Vec::new();
    let mut continuous: Vec<(usize, Continuous)> = Vec::new();
    for w in &args.windows {
        let Some(on) = w.on_at else { continue };
        let to = w.off_at.unwrap_or(w.end).max(on) + 5;
        let synced = synced_until.is_some_and(|s| s >= to);
        let is_continuous = w.kind == "continuous";
        // a whole night is 470 000 slot rows: the channel summary reads its first 10 min only
        let (frames, cfg) = if has_r20 { window_frames(&conn, on, if is_continuous { to.min(on + 600) } else { to })? } else { Default::default() };
        let secs = |b: i64, s: &str| frames.get(&(b, s.to_string())).map(|v| v.len()).unwrap_or(0);
        let r20_seconds = secs(0, "a");
        // a saturation needs red and infrared in the same seconds: one channel alone, or both at
        // disjoint times, is not a pair (review CAPTEURS_ET_FENETRES_WHOOP5.md, 2 Dec)
        let ts_of = |b: i64| -> std::collections::BTreeSet<i64> { frames.get(&(b, "a".to_string())).map(|v| v.iter().map(|f| f.0).collect()).unwrap_or_default() };
        let paired: std::collections::BTreeSet<i64> = ts_of(1).intersection(&ts_of(2)).copied().collect();
        let spo2_seconds = paired.len();
        let burst_seconds: i64 = if has_r26 { conn.query_row("SELECT COUNT(DISTINCT ts) FROM whoop5_r26 WHERE ts >= ?1 AND ts <= ?2", params![on, to], |r| r.get(0))? } else { 0 };
        let chan = |b: i64, s: &str| -> Value {
            let lp = frames.get(&(b, s.to_string())).and_then(|f| level_pulse(&photocurrent(f)));
            let c = cfg.get(&(b, s.to_string()));
            json!({
                "block": b, "slot": s, "seconds": secs(b, s),
                "led": c.map(|c| c.0), "led_ma": c.map(|c| round(c.1 as f64 * 0.01, 1)), "photodiode": c.map(|c| c.2),
                "photocurrent_ua": lp.map(|v| round(v.0, 3)), "pulse_ua": lp.map(|v| round(v.1, 4)), "pi_pct": lp.map(|v| round(v.2, 3)),
            })
        };
        let red = chan(1, "a");
        let ir = chan(2, "a");
        let paired_pi = |b: i64| -> Option<f64> {
            let f: Vec<_> = frames.get(&(b, "a".to_string()))?.iter().filter(|f| paired.contains(&f.0)).cloned().collect();
            level_pulse(&photocurrent(&f)).map(|v| v.2)
        };
        let ratio = match (paired_pi(1), paired_pi(2)) {
            (Some(r), Some(i)) if i > 0.0 => Some(round(r / i, 3)),
            _ => None,
        };
        // the strap's own SpO2 seconds inside the window (R18 byte 82: 70-100 = %, else status)
        let (strap_secs, strap_vals): (i64, Vec<f64>) = if table_exists(&conn, "whoop5_r18")? {
            let v: Vec<i64> = conn.prepare_cached("SELECT sleep_adjacent_raw FROM whoop5_r18 WHERE ts >= ?1 AND ts <= ?2 AND sleep_adjacent_raw > 0")?
                .query_map(params![on, to], |r| r.get(0))?.collect::<Result<_, _>>()?;
            (v.len() as i64, v.iter().filter(|x| (70..=100).contains(*x)).map(|x| *x as f64).collect())
        } else {
            (0, Vec::new())
        };
        let cont = if is_continuous && has_r20 && synced { Some(continuous_cached(&conn, on, to, w.off_at.is_some())?) } else { None };
        let (r20_seconds, spo2_seconds) = match &cont {
            Some(c) => (c.json["green_seconds"].as_u64().unwrap_or(0) as usize, c.json["pair_seconds"].as_u64().unwrap_or(0) as usize),
            None => (r20_seconds, spo2_seconds),
        };
        if let Some(c) = cont {
            continuous.push((windows.len(), c));
        }
        windows.push(json!({
            "night": w.night, "kind": w.kind, "mode": w.mode, "start": w.start, "end": w.end, "on_at": on, "off_at": w.off_at, "on_result": w.on_result,
            "synced": synced, "r20_seconds": r20_seconds, "spo2_seconds": spo2_seconds, "burst_seconds": burst_seconds,
            "strap_spo2_seconds": strap_secs, "strap_spo2_pct": median(&strap_vals).map(|v| round(v, 1)), "strap_spo2_valid": strap_vals.len(),
            "green": chan(0, "a"), "red": red, "ir": ir, "contact_ir": chan(4, "a"), "ratio_of_ratios": ratio,
        }));
    }

    // battery per night: 21 h -> 10 h local, discharge only (a rise = charging, the night stops there)
    let mut by_night: BTreeMap<String, Vec<&BatterySample>> = BTreeMap::new();
    for b in &args.battery {
        let h = (b.ts + off).rem_euclid(86_400) / 3600;
        if !(10..21).contains(&h) {
            by_night.entry(night_key(b.ts, off)).or_default().push(b);
        }
    }
    let mut nights = Vec::new();
    for n in &args.nights {
        let mut s: Vec<&BatterySample> = by_night.get(&n.night).cloned().unwrap_or_default();
        s.sort_by_key(|b| b.ts);
        let mut seg: Vec<&BatterySample> = Vec::new();
        for b in s {
            if seg.last().is_some_and(|l| b.pct > l.pct) {
                break;
            }
            seg.push(b);
        }
        let rate = match (seg.first(), seg.last()) {
            (Some(a), Some(z)) if z.ts - a.ts >= 4 * 3600 => Some(round((a.pct - z.pct) / ((z.ts - a.ts) as f64 / 3600.0), 3)),
            _ => None,
        };
        let ws: Vec<&Value> = windows.iter().filter(|w| w["night"] == n.night.as_str() && w["kind"] != "test").collect();
        let recorded: i64 = ws.iter().map(|w| w["r20_seconds"].as_i64().unwrap_or(0)).sum();
        let spo2: i64 = ws.iter().map(|w| w["spo2_seconds"].as_i64().unwrap_or(0)).sum();
        let ratios: Vec<f64> = ws.iter().filter_map(|w| w["ratio_of_ratios"].as_f64()).collect();
        nights.push(json!({
            "night": n.night, "on": n.on, "windows": ws.len(), "r20_seconds": recorded, "spo2_seconds": spo2,
            "ratio_of_ratios": median(&ratios).map(|v| round(v, 3)),
            "battery_pct_per_h": rate, "battery_hours": seg.first().zip(seg.last()).map(|(a, z)| round((z.ts - a.ts) as f64 / 3600.0, 1)),
            "battery_from": seg.first().map(|b| b.pct), "battery_to": seg.last().map(|b| b.pct),
        }));
    }
    let mean = |on: bool| -> Option<f64> {
        let v: Vec<f64> = nights.iter().filter(|n| n["on"] == on).filter_map(|n| n["battery_pct_per_h"].as_f64()).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    };
    let (on_rate, off_rate) = (mean(true), mean(false));
    let mut conclusions: Vec<String> = Vec::new();
    let done: Vec<&Value> = windows.iter().filter(|w| w["synced"] == true && w["on_result"] == 1 && w["kind"] != "test").collect();
    let n_of = |pred: &dyn Fn(&&Value) -> bool| done.iter().filter(|w| pred(w)).count();
    let recorded = n_of(&|w| w["r20_seconds"].as_i64().unwrap_or(0) > 0);
    let pair_in_spo2 = n_of(&|w| w["kind"].as_str().unwrap_or("").starts_with("spo2") && w["spo2_seconds"].as_i64().unwrap_or(0) > 0);
    let pair_in_control = n_of(&|w| w["kind"] == "control" && w["spo2_seconds"].as_i64().unwrap_or(0) > 0);
    let spo2_recorded = n_of(&|w| w["kind"].as_str().unwrap_or("").starts_with("spo2") && w["r20_seconds"].as_i64().unwrap_or(0) > 0);
    let control_recorded = n_of(&|w| w["kind"] == "control" && w["r20_seconds"].as_i64().unwrap_or(0) > 0);
    // escalation: a synced, acknowledged mode-A window that brought no frame -> try mode B
    let a_empty = n_of(&|w| w["mode"] == "A" && w["r20_seconds"].as_i64().unwrap_or(0) == 0);
    let a_ok = n_of(&|w| w["mode"] == "A" && w["r20_seconds"].as_i64().unwrap_or(0) > 0);
    let escalate = a_empty >= 2 && a_ok == 0;
    if !done.is_empty() {
        conclusions.push(format!("{} fenêtres synchronisées, {} avec des trames optiques complètes.", done.len(), recorded));
        if spo2_recorded > 0 {
            conclusions.push(format!("Paire rouge + infrarouge présente dans {pair_in_spo2} des {spo2_recorded} fenêtres enregistrées pendant une mesure SpO₂ du bracelet."));
        }
        if control_recorded > 0 {
            conclusions.push(format!("Hors mesure SpO₂ : paire présente dans {pair_in_control} des {control_recorded} fenêtres témoins."));
        }
        if escalate {
            conclusions.push("Activer le flux optique avec l'enregistrement n'a pas suffi : les fenêtres suivantes ajoutent le mode optique en direct.".into());
        }
    }
    // red / infrared ratio against the strap's own SpO2 of the same seconds: a personal calibration
    // line once there are enough points
    let mut pts: Vec<(f64, f64)> = done.iter().filter(|w| w["kind"] != "continuous").filter_map(|w| Some((w["ratio_of_ratios"].as_f64()?, w["strap_spo2_pct"].as_f64()?))).collect();
    // continuous nights: one point per strap measurement
    pts.extend(continuous.iter().flat_map(|c| c.1.points.iter().copied()));
    let calibration = (pts.len() >= 3).then(|| {
        let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64, pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64);
        let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        let b = if sxx > 0.0 { sxy / sxx } else { 0.0 };
        let a = my - b * mx;
        let rmse = (pts.iter().map(|p| (p.1 - (a + b * p.0)).powi(2)).sum::<f64>() / pts.len() as f64).sqrt();
        json!({"points": pts.len(), "intercept": round(a, 2), "slope": round(b, 2), "rmse_pct": round(rmse, 2)})
    });
    if let Some(c) = &calibration {
        conclusions.push(format!("Rapport rouge / infrarouge contre la SpO₂ du bracelet : {} points, écart résiduel {} %.", c["points"], c["rmse_pct"]));
    }
    // continuous nights: the saturation of the strap's own measurements read again from the raw pair,
    // and a desaturation curve when the pair is also sampled between them. The personal line is used
    // once it holds 10 points, a falling slope and <= 3 % residual; else the textbook line
    // SpO2 = 110 - 25 R (the drops then stay comparable night to night, the level less so).
    let personal = calibration.as_ref().filter(|c| {
        c["points"].as_u64().unwrap_or(0) >= 10 && c["slope"].as_f64().is_some_and(|b| (-60.0..=-5.0).contains(&b)) && c["rmse_pct"].as_f64().is_some_and(|e| e <= 3.0)
    });
    let (ca, cb) = personal.map_or((110.0, -25.0), |c| (c["intercept"].as_f64().unwrap_or(110.0), c["slope"].as_f64().unwrap_or(-25.0)));
    let mut latest: Option<(String, Value)> = None;
    for (i, c) in &continuous {
        let mut x = c.json.clone();
        let measured: Vec<f64> = c.points.iter().map(|p| (ca + cb * p.0).clamp(50.0, 100.0)).collect();
        x["spo2_raw_median"] = json!(median(&measured).map(|v| round(v, 1)));
        x["spo2_raw_min"] = json!(measured.iter().copied().reduce(f64::min).map(|v| round(v, 1)));
        x["spo2_strap_median"] = json!(median(&c.points.iter().map(|p| p.1).collect::<Vec<_>>()).map(|v| round(v, 1)));
        let series: Vec<(i64, f64)> = c.ratios.iter().map(|(t, q)| (*t, (ca + cb * q).clamp(50.0, 100.0))).collect();
        if let Some((events, hours, under, mean, nadir)) = desaturations(&series) {
            x["desaturation"] = json!({"events": events, "hours": round(hours, 2), "odi3_per_h": round(events as f64 / hours, 1),
                                       "under_90_pct": round(under, 1), "mean_pct": round(mean, 1), "nadir_pct": round(nadir, 1)});
        }
        x["calibration"] = json!(if personal.is_some() { "personal" } else { "textbook" });
        windows[*i]["continuous"] = x.clone();
        let night = windows[*i]["night"].as_str().unwrap_or("").to_string();
        if let Some(n) = nights.iter_mut().find(|n| n["night"] == night.as_str()) {
            n["continuous"] = x.clone();
        }
        if latest.as_ref().map_or(true, |l| night > l.0) {
            latest = Some((night, x));
        }
    }
    if let Some((night, x)) = &latest {
        let mut parts = vec![format!("Nuit du {night} en continu : pouls vert sur {} min", x["green_pi_minutes"])];
        if let Some(p) = x["green_pi_median"].as_f64() {
            parts.push(format!("indice de perfusion médian {:.2} %", p));
        }
        if x["spo2_points"].as_u64().unwrap_or(0) > 0 {
            parts.push(format!("{} mesures SpO₂ relues sur le signal brut", x["spo2_points"]));
        }
        if let Some(d) = x.get("desaturation") {
            parts.push(format!("{} désaturations/h, {} % du temps sous 90 %, minimum {} %", d["odi3_per_h"], d["under_90_pct"], d["nadir_pct"]));
        } else if x["pair_seconds"].as_u64().unwrap_or(0) > 0 {
            parts.push("rouge + infrarouge seulement pendant les mesures du bracelet".into());
        }
        conclusions.push(parts.join(", ") + ".");
    }
    if let (Some(a), Some(b)) = (on_rate, off_rate) {
        conclusions.push(format!("Batterie : {:.2} %/h les nuits avec fenêtres, {:.2} %/h sans ({:+.2} %/h).", a, b, a - b));
    }
    let test_over = args.nights.last().is_some_and(|n| night_key(now, off) > n.night);
    Ok(json!({"algorithm_version": ALGORITHM_VERSION, "windows": windows, "nights": nights, "battery_on_pct_per_h": on_rate.map(|v| round(v, 3)), "battery_off_pct_per_h": off_rate.map(|v| round(v, 3)), "test_over": test_over, "escalate": escalate, "calibration": calibration, "conclusions": conclusions}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_lock_onto_the_strap_spo2_schedule() {
        let off = 3600;
        // 17 Nov: SpO2 windows at 23:21:18 + k * 1200; now 00:05 local (18 Nov)
        let first = 1_794_957_678; // 23:21:18 local
        let starts = vec![first, first + 1200, first + 2400];
        let now = first + 2400 + 240;
        let p = plan_from(&starts, None, now, off);
        assert_eq!(p["night_mode"], true, "{p}");
        let next = p["next"].as_array().unwrap();
        let spo2: Vec<&Value> = next.iter().filter(|w| w["kind"] == "spo2").collect();
        // next SpO2 window 00:21:18: window 00:20:58 -> 00:22:08
        assert_eq!(spo2[0]["start"], first + 3600 - 20);
        assert_eq!(spo2[0]["end"], first + 3600 + 60);
        // one control window every third cycle, halfway between two SpO2 windows
        let controls = next.iter().filter(|w| w["kind"] == "control").count();
        assert!((1..=2).contains(&controls), "{p}");
        // before the first SpO2 window: predicted from the sleep onset (+20 min)
        let onset = first - 1200;
        let p = plan_from(&[], Some(onset), onset + 600, off);
        let w = &p["next"][0];
        assert_eq!(w["kind"], "spo2_first");
        assert!(w["start"].as_i64().unwrap() <= first - 30 && w["end"].as_i64().unwrap() >= first + 60, "{p}");
        // daytime or awake: nothing
        assert_eq!(plan_from(&starts, None, now + 12 * 3600, off)["night_mode"], false);
        assert_eq!(plan_from(&[], None, now, off)["night_mode"], false);
    }

    #[test]
    fn a_saturation_pair_needs_red_and_infrared_in_the_same_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("p.sqlite");
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE whoop5_r20_slot (ts INTEGER, block INTEGER, slot TEXT, source_raw INTEGER, drive_raw INTEGER, detector_raw INTEGER, range_raw INTEGER, offset_raw INTEGER, count INTEGER, samples BLOB)").unwrap();
        let samples: Vec<u8> = (0..25).flat_map(|i: i32| (1000 + (i % 5) * 10).to_le_bytes()).collect();
        let put = |b: i64, from: i64, to: i64| for ts in from..to {
            c.execute("INSERT INTO whoop5_r20_slot VALUES (?1, ?2, 'a', 1, 100, 1, 1000, 0, 25, ?3)", params![ts, b, samples]).unwrap();
        };
        // red 1000-1060, infrared 1100-1160: two channels, never together
        put(1, 1000, 1060);
        put(2, 1100, 1160);
        let w = WindowLog { night: "2026-11-17".into(), kind: "spo2".into(), start: 1000, end: 1200, on_at: Some(1000), off_at: Some(1200), on_result: Some(1), mode: Some("A".into()) };
        let args = |w: &WindowLog| ReportArgs { database_path: db.to_string_lossy().into(), utc_offset_seconds: 0, windows: vec![w.clone()], battery: vec![], nights: vec![], now_unix: Some(2000) };
        let r = report(&args(&w)).unwrap();
        assert_eq!(r["windows"][0]["spo2_seconds"], 0, "{}", r["windows"][0]);
        assert!(r["windows"][0]["ratio_of_ratios"].is_null());
        // infrared also during 1030-1060: 30 seconds of pair
        put(2, 1030, 1060);
        let r = report(&args(&w)).unwrap();
        assert_eq!(r["windows"][0]["spo2_seconds"], 30, "{}", r["windows"][0]);
    }

    #[test]
    fn timeline_reads_the_strap_sequence() {
        let c = Connection::open_in_memory().unwrap();
        crate::whoop5_store::ensure_tables(&c).unwrap();
        // 2 h asleep and still; SpO2 30 s every 20 min (status 2817), bursts 40 s every 1 161 s
        for t in 0..7200i64 {
            let spo2 = t % 1200 < 30;
            let rr = if t % 4 == 0 { "" } else { "1000" };
            c.execute("INSERT INTO whoop5_r18 (ts, record_index, frame_id, hr, rr_ms, steps, dyn_accel_g, activity, band_state, status1_raw, decoder_version) VALUES (?1, ?1, 'f', 60, ?2, 0, 0.01, 'still', 'sleep', ?3, 'v')",
                params![t, rr, if spo2 { 2817 } else { 3073 }]).unwrap();
        }
        for b in 0..6i64 {
            for k in 0..40 {
                c.execute("INSERT INTO whoop5_r26 (ts, record_index, frame_id, time_word, burst, base, deltas, samples, motion, status_raw, on_wrist_raw, acceptance_raw, decoder_version) VALUES (?1, ?2, 'f', 0, ?3, 0, '', '', 0, 0, 1, 1, 'v')",
                    params![b * 1161 + k, b * 100 + k, b]).unwrap();
            }
        }
        let v = sensor_timeline(&c, 0, 7200).unwrap();
        assert_eq!(v["spo2"]["count"], 6);
        assert_eq!(v["spo2"]["period_s"], 1200.0);
        assert_eq!(v["spo2"]["median_s"], 30.0);
        assert_eq!(v["bursts"]["count"], 6);
        // 0-29 inside the first burst, 1200 inside the one starting at 1161
        assert_eq!(v["overlap_spo2_burst_s"], 31, "{v}");
        assert_eq!(v["rr_still_sleep_pct"]["outside"], 75.0);
    }

    #[test]
    fn desaturations_count_drops_from_the_previous_three_minutes() {
        // 96 % for 10 min, then a dip to 91 % every 5 min (60 s long), over 2 h
        let series: Vec<(i64, f64)> = (0..720).map(|k| {
            let t = k * 10;
            let dip = t >= 600 && (t - 600) % 300 < 60;
            (t, if dip { 91.0 } else { 96.0 })
        }).collect();
        let (events, hours, under, mean, nadir) = desaturations(&series).unwrap();
        assert_eq!(events, 22, "one event per dip");
        assert!((hours - 2.0).abs() < 0.01);
        assert_eq!(under, 0.0);
        assert!(mean < 96.0 && nadir == 91.0);
        // a single bad epoch is not an event
        let mut flat: Vec<(i64, f64)> = (0..120).map(|k| (k * 10, 97.0)).collect();
        flat[60].1 = 85.0;
        assert_eq!(desaturations(&flat).unwrap().0, 0);
    }

    #[test]
    fn continuous_night_reads_green_perfusion_and_each_strap_measurement() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("c.sqlite");
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE whoop5_r20_slot (ts INTEGER, block INTEGER, slot TEXT, source_raw INTEGER, drive_raw INTEGER, detector_raw INTEGER, range_raw INTEGER, offset_raw INTEGER, count INTEGER, samples BLOB);
                         CREATE TABLE whoop5_r18 (ts INTEGER, sleep_adjacent_raw INTEGER)").unwrap();
        // 1 Hz pulse at 25 Hz, amplitude a around 100 000 codes
        let wave = |a: f64| -> Vec<u8> { (0..25).flat_map(|i| ((100_000.0 + a * (2.0 * std::f64::consts::PI * i as f64 / 25.0).sin()) as i32).to_le_bytes()).collect() };
        let (from, to) = (10_000i64, 10_000 + 3 * 3600);
        for ts in from..to {
            c.execute("INSERT INTO whoop5_r20_slot VALUES (?1, 0, 'a', 1, 100, 1, 32, 0, 25, ?2)", params![ts, wave(2000.0)]).unwrap();
        }
        // strap measurement 30 s every 20 min, the pair recorded only then, red / IR pulsatility 0.5 -> R = 0.5
        let mut t = from + 600;
        while t + 30 < to {
            for ts in t..t + 30 {
                c.execute("INSERT INTO whoop5_r20_slot VALUES (?1, 1, 'a', 3, 12750, 1, 32, 0, 25, ?2)", params![ts, wave(500.0)]).unwrap();
                c.execute("INSERT INTO whoop5_r20_slot VALUES (?1, 2, 'a', 2, 5300, 1, 32, 0, 25, ?2)", params![ts, wave(1000.0)]).unwrap();
                c.execute("INSERT INTO whoop5_r18 VALUES (?1, 97)", params![ts]).unwrap();
            }
            t += 1200;
        }
        c.execute("INSERT INTO whoop5_r18 VALUES (?1, 0)", params![to + 100]).unwrap();
        let w = WindowLog { night: night_key(from, 0), kind: "continuous".into(), start: from, end: to, on_at: Some(from), off_at: Some(to), on_result: Some(1), mode: Some("A".into()) };
        let r = report(&ReportArgs { database_path: db.to_string_lossy().into(), utc_offset_seconds: 0, windows: vec![w], battery: vec![], nights: vec![], now_unix: Some(to + 200) }).unwrap();
        let x = &r["windows"][0]["continuous"];
        assert_eq!(x["green_pi_minutes"], 180, "{x}");
        assert!((x["green_pi_median"].as_f64().unwrap() - 4.0).abs() < 0.6, "{x}");
        assert_eq!(x["strap_measurements"], 9, "{x}");
        assert_eq!(x["spo2_points"], 9, "{x}");
        assert_eq!(x["pair_outside_seconds"], 0, "{x}");
        assert!(x.get("desaturation").is_none());
        // textbook line: 110 - 25 * 0.5
        assert!((x["spo2_raw_median"].as_f64().unwrap() - 97.5).abs() < 1.0, "{x}");
    }

    #[test]
    fn sleep_onset_from_band_state() {
        let mut b: Vec<(i64, bool)> = (0..600).map(|t| (t, false)).collect();
        b.extend((600..1500).map(|t| (t, true)));
        assert_eq!(sleep_onset(&b, 1500), Some(600));
        assert_eq!(sleep_onset(&b[..700], 700), None); // under 5 min
    }

    #[test]
    fn bursts_from_seconds() {
        let mut s: Vec<i64> = (0..40).collect();
        s.extend(1161..1201);
        assert_eq!(burst_starts(&s), vec![0, 1161]);
    }

    #[test]
    fn night_key_is_the_evening() {
        // 02:00 local 18 Nov -> night of 17 Nov
        assert_eq!(night_key(1_794_963_600, 3600), "2026-11-17");
    }

    #[test]
    #[ignore]
    fn real_plan_and_report() {
        let Ok(db) = std::env::var("GOOSE_PPG_DB") else { return };
        // 17 Nov 02:00 local
        let p = plan(&PlanArgs { database_path: db.clone(), utc_offset_seconds: 3600, now_unix: Some(1_794_966_000) }).unwrap();
        println!("{p}");
        let first: i64 = Connection::open(&db).unwrap().query_row("SELECT MIN(ts) FROM whoop5_r20_slot", [], |r| r.get(0)).unwrap();
        let w = WindowLog { night: night_key(first, 3600), kind: "aligned".into(), start: first, end: first + 150, on_at: Some(first), off_at: Some(first + 150), on_result: Some(1), mode: Some("A".into()) };
        let r = report(&ReportArgs { database_path: db, utc_offset_seconds: 3600, windows: vec![w.clone()], battery: vec![], nights: vec![TestNight { night: w.night.clone(), on: true }], now_unix: None }).unwrap();
        println!("{}", serde_json::to_string_pretty(&r).unwrap());
    }

    #[test]
    #[ignore]
    fn real_spo2_coverage() {
        // GOOSE_NIGHT_DB: whoop5_r18 of 17-19 Nov. The app plans every 2 min with the history synced
        // up to 5 min behind; a window is taken when its start falls within the next 60 s.
        let Ok(db) = std::env::var("GOOSE_NIGHT_DB") else { return };
        let c = Connection::open(&db).unwrap();
        let rows: Vec<(i64, i64, String)> = c.prepare("SELECT ts, COALESCE(sleep_adjacent_raw, 0), COALESCE(band_state, '') FROM whoop5_r18 ORDER BY ts").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect();
        let actual = spo2_starts(&rows.iter().filter(|r| r.1 > 0).map(|r| r.0).collect::<Vec<_>>());
        let (t0, t1) = (rows.first().unwrap().0, rows.last().unwrap().0);
        let mut taken: Vec<(i64, i64, String)> = Vec::new();
        let mut now = t0 + 3 * 3600;
        while now < t1 {
            let seen = now - 300;
            let lo = rows.partition_point(|r| r.0 < now - 3 * 3600);
            let hi = rows.partition_point(|r| r.0 <= seen);
            let w = &rows[lo..hi];
            let sp = spo2_starts(&w.iter().filter(|r| r.1 > 0).map(|r| r.0).collect::<Vec<_>>());
            let bands: Vec<(i64, bool)> = w.iter().map(|r| (r.0, r.2 == "sleep")).collect();
            let p = plan_from(&sp, sleep_onset(&bands, seen), now, 3600);
            for x in p["next"].as_array().unwrap() {
                let (a, b) = (x["start"].as_i64().unwrap(), x["end"].as_i64().unwrap());
                if a >= now - 20 && a < now + 120 && !taken.iter().any(|t| t.0 == a) {
                    taken.push((a, b, x["kind"].as_str().unwrap().to_string()));
                }
            }
            now += 120;
        }
        let covered = actual.iter().filter(|s| taken.iter().any(|t| t.0 <= **s && t.1 >= **s + 30)).count();
        let kinds = taken.iter().fold(std::collections::BTreeMap::new(), |mut m, t| { *m.entry(t.2.clone()).or_insert(0) += 1; m });
        println!("actual SpO2 windows {}, fully covered {}, windows taken {:?}, minutes recorded {}", actual.len(), covered, kinds, taken.iter().map(|t| t.1 - t.0).sum::<i64>() / 60);
    }
}
