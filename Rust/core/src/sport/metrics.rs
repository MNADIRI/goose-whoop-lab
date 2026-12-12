//! Session metrics from the phone and the strap, computed once per session (analyze_session) and kept
//! in its summary (`summary.metrics`).
//!
//! Phone (GPS, `sport_gps`, 1 point/s at best): distance, elapsed and moving time, pace, grade-adjusted
//! pace (Minetti 2002 energy cost of running on slopes), max speed (30 s), elevation gain / loss
//! (median-smoothed altitude, 2 m hysteresis), 1 km splits, best efforts, route.
//! Strap (R18 1 Hz, live packet 40 HR + R-R): heart rate, time in zones from the threshold heart rate
//! (Friel), TRIMP (Edwards, heart-rate reserve), cadence and steps, stride length, efficiency factor
//! (speed / HR), aerobic decoupling (Friel Pa:HR, first vs second half), VDOT-equivalent (VO2 of the
//! grade-adjusted pace / %HRR, Swain 1997), heart-rate recovery at 1 and 2 min, RMSSD of the recovery
//! (60-180 s after the end), respiration from R-R sinus arrhythmia on quiet windows, skin temperature.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::dsp::{mean, median, round};
use crate::GooseResult;

#[derive(Debug, Clone, Copy)]
pub struct Gps {
    pub ts: f64,
    pub lat: f64,
    pub lon: f64,
    pub alt: Option<f64>,
    pub hacc: f64,
}

pub struct Ctx {
    pub rest: f64,
    pub hrmax: f64,
    pub lthr: f64,
    pub running: bool,
}

fn hav(a: &Gps, b: &Gps) -> f64 {
    let r = 6_371_000.0;
    let (p1, p2) = (a.lat.to_radians(), b.lat.to_radians());
    let (dp, dl) = (p2 - p1, (b.lon - a.lon).to_radians());
    let x = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * x.sqrt().asin()
}

/// Minetti 2002: metabolic cost of running (J/kg/m) at grade i (-0.45..0.45).
fn minetti(i: f64) -> f64 {
    let i = i.clamp(-0.45, 0.45);
    155.4 * i.powi(5) - 30.4 * i.powi(4) - 43.3 * i.powi(3) + 46.3 * i.powi(2) + 19.5 * i + 3.6
}

pub fn load_gps(conn: &Connection, from: f64, to: f64) -> GooseResult<Vec<Gps>> {
    let mut st = conn.prepare_cached("SELECT ts, lat, lon, alt, hacc, vacc FROM sport_gps WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?;
    let rows = st.query_map(params![from, to], |r| {
        let vacc: Option<f64> = r.get(5)?;
        Ok(Gps { ts: r.get(0)?, lat: r.get(1)?, lon: r.get(2)?, alt: r.get::<_, Option<f64>>(3)?.filter(|_| vacc.is_some_and(|v| (0.0..=20.0).contains(&v))), hacc: r.get::<_, Option<f64>>(4)?.unwrap_or(99.0) })
    })?;
    Ok(rows.filter_map(Result::ok).filter(|p| (0.0..=25.0).contains(&p.hacc)).collect())
}

struct Strap {
    hr: std::collections::BTreeMap<i64, f64>,
    rr: Vec<(i64, f64)>,
    cad: std::collections::BTreeMap<i64, f64>,
    steps: Vec<(i64, i64)>,
    skin: Vec<(i64, f64)>,
}

fn load_strap(conn: &Connection, from: i64, to: i64) -> GooseResult<Strap> {
    let mut s = Strap { hr: Default::default(), rr: vec![], cad: Default::default(), steps: vec![], skin: vec![] };
    let mut r18_rr: Vec<(i64, f64)> = Vec::new();
    let has_r18: bool = conn.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name='whoop5_r18'", [], |_| Ok(true)).optional()?.unwrap_or(false);
    if has_r18 {
        let mut st = conn.prepare_cached("SELECT ts, hr, steps, cadence_raw, skin_temp_c, rr_ms FROM whoop5_r18 WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?;
        let rows = st.query_map(params![from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, Option<f64>>(4)?, r.get::<_, Option<String>>(5)?)))?;
        for row in rows.flatten() {
            let (ts, hr, steps, cad, skin, rr) = row;
            for v in rr.unwrap_or_default().split(',').filter_map(|x| x.trim().parse::<f64>().ok()) {
                r18_rr.push((ts, v));
            }
            if hr > 25 { s.hr.insert(ts, hr as f64); }
            if let Some(c) = cad.filter(|c| *c > 20) { s.cad.insert(ts, 60.0 * 200.0 / c as f64); }
            if let Some(st) = steps { s.steps.push((ts, st)); }
            if let Some(t) = skin.filter(|t| (20.0..45.0).contains(t)) { s.skin.push((ts, t)); }
        }
    }
    // live heart rate (packet 40) wins: lower latency, same sensor
    let mut st = conn.prepare_cached("SELECT ts, hr, rr FROM sport_live WHERE ts >= ?1 AND ts <= ?2 ORDER BY ts")?;
    let rows = st.query_map(params![from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<f64>>(1)?, r.get::<_, Option<String>>(2)?)))?;
    for row in rows.flatten() {
        let (ts, hr, rr) = row;
        if let Some(h) = hr.filter(|h| *h > 25.0) { s.hr.insert(ts, h); }
        for v in rr.unwrap_or_default().split(',').filter_map(|x| x.trim().parse::<f64>().ok()) {
            s.rr.push((ts, v));
        }
    }
    // The strap's own history (R18) carries the same beats whenever the wrist is still. The live
    // stream stops at « Terminer », so the recovery minutes only exist there: 3-5 Dec runs, 0 live
    // R-R after the stop but 29-45 % of the beats in R18 from 30 to 180 s. R18 beats fill the
    // seconds with no live R-R within 3 s (same detector: no beat counted twice).
    let live: std::collections::BTreeSet<i64> = s.rr.iter().map(|(t, _)| *t).collect();
    s.rr.extend(r18_rr.into_iter().filter(|(t, _)| live.range(t - 3..=t + 3).next().is_none()));
    s.rr.sort_by_key(|(t, _)| *t);
    Ok(s)
}

fn friel_zone(hr: f64, lthr: f64) -> usize {
    let x = hr / lthr;
    if x < 0.85 { 0 } else if x < 0.90 { 1 } else if x < 0.95 { 2 } else if x < 1.00 { 3 } else { 4 }
}

fn mean_hr(s: &Strap, a: i64, b: i64) -> Option<f64> {
    mean(&s.hr.range(a..=b).map(|(_, v)| *v).collect::<Vec<_>>())
}

/// Recovery HRV: RMSSD over 2 minutes, from the 2nd minute after the stop. The strap only sends
/// R-R once the wrist is still, which after a run is often later (3-5 Dec: 0-45 % of the beats
/// between 30 and 180 s): the first 2-minute window with enough clean beats, starting from 60 s
/// up to 8 min after the stop (30 s steps), is used, and its start is reported (`from_s`).
/// last second after the stop that the recovery HRV window can reach (start <= 8 min, 2 min long)
pub const RECOVERY_SEARCH_END_S: i64 = 600;

fn recovery_hrv(rr: &[(i64, f64)], end: i64) -> Value {
    use crate::hrv_qc::{self, Beat};
    let window = |a: i64| -> Value {
        let mut runs: Vec<Vec<Beat>> = Vec::new();
        for &(ts, rr_ms) in rr.iter().filter(|(ts, _)| (a..=a + 120).contains(ts)) {
            let contiguous = runs.last().and_then(|r| r.last())
                .is_some_and(|last| ts == last.ts || ts == last.ts + 1);
            if !contiguous { runs.push(Vec::new()); }
            runs.last_mut().unwrap().push(Beat { ts, rr_ms });
        }
        let (segments, qc) = hrv_qc::clean(&runs);
        let mut v = hrv_qc::time_domain(&segments, &qc);
        v["from_s"] = json!(a - end);
        v
    };
    let first = window(end + 60);
    if first["rmssd_ms"].is_number() {
        return first;
    }
    (1..=14).map(|k| window(end + 60 + 30 * k)).find(|v| v["rmssd_ms"].is_number()).unwrap_or(first)
}

/// Respiratory rate from R-R sinus arrhythmia on 64 s windows (4 Hz resampling, peak 6-45 /min,
/// kept only when the peak holds >= 25 % of the band power and the heart is below 140 bpm).
fn respiration(rr: &[(i64, f64)]) -> (Option<f64>, usize) {
    if rr.len() < 60 { return (None, 0); }
    // beat times from the R-R sequence anchored on each second's timestamp
    let mut beats: Vec<(f64, f64)> = Vec::new();
    let mut t = rr[0].0 as f64;
    for (ts, v) in rr {
        t = t.max(*ts as f64) + v / 1000.0;
        beats.push((t, *v));
    }
    let (t0, t1) = (beats[0].0, beats.last().unwrap().0);
    let mut out = Vec::new();
    let mut w = t0;
    while w + 64.0 <= t1 {
        let win: Vec<(f64, f64)> = beats.iter().copied().filter(|b| b.0 >= w && b.0 < w + 64.0).collect();
        let hr = 60_000.0 / median(&win.iter().map(|b| b.1).collect::<Vec<_>>()).unwrap_or(1000.0);
        if win.len() >= 40 && hr < 140.0 {
            let n = 256;
            let mut x = vec![0.0; n];
            let mut j = 0;
            for (k, xv) in x.iter_mut().enumerate() {
                let tk = w + k as f64 * 0.25;
                while j + 1 < win.len() && win[j + 1].0 < tk { j += 1; }
                *xv = if j + 1 < win.len() {
                    let (a, b) = (win[j], win[j + 1]);
                    a.1 + (b.1 - a.1) * ((tk - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0)
                } else { win[j].1 };
            }
            let m = x.iter().sum::<f64>() / n as f64;
            x.iter_mut().for_each(|v| *v -= m);
            let power = |f: f64| {
                let (mut re, mut im) = (0.0, 0.0);
                for (k, v) in x.iter().enumerate() {
                    let a = 2.0 * std::f64::consts::PI * f * k as f64 * 0.25;
                    re += v * a.cos();
                    im -= v * a.sin();
                }
                re * re + im * im
            };
            let freqs: Vec<f64> = (0..=140).map(|i| 0.05 + i as f64 * 0.005).collect();
            let p: Vec<f64> = freqs.iter().map(|f| power(*f)).collect();
            let total: f64 = p.iter().sum::<f64>().max(1e-9);
            let (bi, _) = p.iter().enumerate().filter(|(i, _)| freqs[*i] >= 0.1 && freqs[*i] <= 0.75).max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
            let near: f64 = p.iter().enumerate().filter(|(i, _)| (freqs[*i] - freqs[bi]).abs() <= 0.03).map(|(_, v)| v).sum();
            if near / total >= 0.25 { out.push(freqs[bi] * 60.0); }
        }
        w += 32.0;
    }
    (median(&out), out.len())
}

pub fn session_metrics(conn: &Connection, start: i64, end: i64, ctx: &Ctx) -> GooseResult<Value> {
    let mut strap = load_strap(conn, start - 120, end + RECOVERY_SEARCH_END_S)?;
    let gps = load_gps(conn, start as f64, end as f64).unwrap_or_default();
    let dur = (end - start).max(1) as f64;
    let vmax = if ctx.running { 8.0 } else { 30.0 };

    // ---- GPS track
    let mut t: Vec<f64> = Vec::new();
    let mut d: Vec<f64> = Vec::new();
    let mut alt: Vec<Option<f64>> = Vec::new();
    let mut covered_s = 0.0;
    let mut moving_s = 0.0;
    let mut moving_d = 0.0;
    for (i, p) in gps.iter().enumerate() {
        if i == 0 { t.push(p.ts); d.push(0.0); alt.push(p.alt); continue; }
        let prev = &gps[i - 1];
        let dt = p.ts - prev.ts;
        if dt <= 0.0 { continue; }
        let mut step = hav(prev, p);
        if dt >= 30.0 || step / dt > vmax { step = 0.0; } else { covered_s += dt; }
        if dt < 30.0 && step / dt >= if ctx.running { 0.8 } else { 0.5 } { moving_s += dt; moving_d += step; }
        t.push(p.ts);
        d.push(d.last().unwrap() + step);
        alt.push(p.alt);
    }
    let has_gps = d.len() >= 30 && *d.last().unwrap_or(&0.0) >= 200.0;
    // smoothed altitude (median of 7) and gain / loss with 2 m hysteresis
    let alt_s: Vec<Option<f64>> = (0..alt.len()).map(|i| {
        let w: Vec<f64> = alt[i.saturating_sub(3)..(i + 4).min(alt.len())].iter().flatten().copied().collect();
        median(&w)
    }).collect();
    let (mut gain, mut loss) = (0.0, 0.0);
    let mut anchor: Option<f64> = None;
    for a in alt_s.iter().flatten() {
        match anchor {
            None => anchor = Some(*a),
            Some(r) if *a - r >= 2.0 => { gain += a - r; anchor = Some(*a) }
            Some(r) if r - *a >= 2.0 => { loss += r - a; anchor = Some(*a) }
            _ => {}
        }
    }
    // grade-adjusted (flat-equivalent) distance on 50 m chunks
    let mut eq_cum = vec![0.0; d.len()];
    {
        let mut last_i = 0;
        for i in 1..d.len() {
            eq_cum[i] = eq_cum[i - 1] + (d[i] - d[i - 1]);
            if d[i] - d[last_i] >= 50.0 || i == d.len() - 1 {
                if let (Some(a0), Some(a1)) = (alt_s[last_i], alt_s[i]) {
                    let dd = d[i] - d[last_i];
                    let factor = minetti((a1 - a0) / dd.max(1.0)) / 3.6;
                    let base = eq_cum[last_i];
                    for k in last_i + 1..=i {
                        eq_cum[k] = base + (d[k] - d[last_i]) * factor;
                    }
                }
                last_i = i;
            }
        }
    }
    let at_dist = |target: f64, from: usize| -> Option<(usize, f64)> {
        (from.max(1)..d.len()).find(|&j| d[j] >= target).map(|j| {
            let f = (target - d[j - 1]) / (d[j] - d[j - 1]).max(1e-6);
            (j, t[j - 1] + f * (t[j] - t[j - 1]))
        })
    };
    let mut splits: Vec<Value> = Vec::new();
    if has_gps {
        let total = *d.last().unwrap();
        let mut prev_t = t[0];
        let mut prev_i = 0;
        let mut km = 1.0;
        while km * 1000.0 <= total + 1e-6 || (km - 1.0) * 1000.0 + 200.0 <= total {
            let target = (km * 1000.0).min(total);
            let Some((j, tt)) = at_dist(target, prev_i) else { break };
            let seg_d = target - (km - 1.0) * 1000.0;
            let secs = tt - prev_t;
            let eq = eq_cum[j] - eq_cum[prev_i];
            let dz = match (alt_s[prev_i], alt_s[j]) { (Some(a), Some(b)) => Some(round(b - a, 0)), _ => None };
            let cad = mean(&strap.cad.range(prev_t as i64..=tt as i64).map(|(_, v)| *v).filter(|v| *v > 100.0).collect::<Vec<_>>());
            splits.push(json!({"km": round(km - 1.0 + seg_d / 1000.0, 2), "s": round(secs, 0), "pace": round(secs / (seg_d / 1000.0), 0),
                "gap": (eq > 10.0).then(|| round(secs / (eq / 1000.0) * (seg_d / 1000.0) / (seg_d / 1000.0), 0)),
                "hr": mean_hr(&strap, prev_t as i64, tt as i64).map(|v| round(v, 0)), "cad": cad.map(|v| round(v, 0)), "dz": dz}));
            prev_t = tt;
            prev_i = j;
            if target >= total { break; }
            km += 1.0;
        }
    }
    let mut best = serde_json::Map::new();
    if has_gps {
        for (name, dist) in [("400 m", 400.0), ("1 km", 1000.0), ("1 mile", 1609.0), ("5 km", 5000.0), ("10 km", 10_000.0), ("Semi", 21_097.5)] {
            if *d.last().unwrap() < dist { continue; }
            let mut j = 0;
            let mut bt: Option<f64> = None;
            for i in 0..d.len() {
                while j < d.len() && d[j] - d[i] < dist { j += 1; }
                if j >= d.len() { break; }
                let f = (dist - (d[j - 1] - d[i])) / (d[j] - d[j - 1]).max(1e-6);
                let tt = t[j - 1] - t[i] + f * (t[j] - t[j - 1]);
                if bt.is_none_or(|b| tt < b) { bt = Some(tt); }
            }
            if let Some(b) = bt { best.insert(name.into(), json!(round(b, 0))); }
        }
    }
    // max speed over 30 s
    let mut vmax30: f64 = 0.0;
    {
        let mut j = 0;
        for i in 0..t.len() {
            while j < t.len() && t[j] - t[i] < 30.0 { j += 1; }
            if j >= t.len() { break; }
            vmax30 = vmax30.max((d[j] - d[i]) / (t[j] - t[i]));
        }
    }

    // ---- strap
    let in_session: Vec<(i64, f64)> = strap.hr.range(start..=end).map(|(k, v)| (*k, *v)).collect();
    let hrs: Vec<f64> = in_session.iter().map(|x| x.1).collect();
    let mut zones = [0.0f64; 5];
    let reserve = (ctx.hrmax - ctx.rest).max(1.0);
    let mut trimp = 0.0;
    let mut last_ts: Option<i64> = None;
    for (ts, h) in &in_session {
        let dt = last_ts.map_or(1.0, |l| ((ts - l) as f64).clamp(0.0, 5.0));
        last_ts = Some(*ts);
        zones[friel_zone(*h, ctx.lthr)] += dt / 60.0;
        let x = ((h - ctx.rest) / reserve).clamp(0.0, 1.0);
        trimp += [0.5, 0.6, 0.7, 0.8, 0.9].iter().filter(|th| x >= **th).count() as f64 * dt / 60.0;
    }
    let steps_total: i64 = strap.steps.windows(2).filter(|w| w[0].0 >= start && w[1].0 <= end).filter_map(|w| crate::whoop5_records::step_increment(w[0].1, w[1].1)).sum();
    let cad_vals: Vec<f64> = strap.cad.range(start..=end).map(|(_, v)| *v).filter(|v| if ctx.running { *v > 120.0 } else { *v > 40.0 }).collect();
    let cad_mean = mean(&cad_vals);
    let moving_speed = (moving_s > 60.0).then(|| moving_d / moving_s * 60.0); // m/min
    let gap_speed = (has_gps && moving_s > 60.0).then(|| {
        let total_eq = *eq_cum.last().unwrap_or(&0.0);
        let total_d = *d.last().unwrap_or(&1.0);
        moving_speed.unwrap_or(0.0) * total_eq / total_d.max(1.0)
    });
    // the GPS often starts after the session (auto detection backdates it): the uncovered part is
    // estimated from the strap's steps x the stride measured while the GPS was on
    let coverage = if has_gps { (covered_s / dur).min(1.0) } else { 0.0 };
    let stride = match (moving_speed, cad_mean) { (Some(v), Some(c)) if c > 100.0 => Some(v / c), _ => None };
    let distance_est = if has_gps && coverage < 0.95 {
        let covered_steps: i64 = strap.steps.windows(2).filter(|w| (w[0].0 as f64) >= t[0] && (w[1].0 as f64) <= *t.last().unwrap()).filter_map(|w| crate::whoop5_records::step_increment(w[0].1, w[1].1)).sum();
        stride.map(|s| d.last().unwrap() + (steps_total - covered_steps).max(0) as f64 * s)
    } else { None };
    let mov_hr: Vec<f64> = if has_gps {
        let mut v = Vec::new();
        for i in 1..t.len() {
            let dt = t[i] - t[i - 1];
            if dt > 0.0 && dt < 30.0 && (d[i] - d[i - 1]) / dt >= 0.8 {
                if let Some(h) = strap.hr.get(&(t[i] as i64)) { v.push(*h) }
            }
        }
        v
    } else { hrs.clone() };
    let hr_mov = mean(&mov_hr);
    let ef = match (moving_speed, hr_mov) { (Some(v), Some(h)) if h > 0.0 => Some(v / h), _ => None };
    // decoupling: efficiency of the first vs the second half of the moving time
    let decoupling = if has_gps && coverage >= 0.9 && moving_s / dur >= 0.9 && moving_s >= 1200.0 {
        let mid = t[0] + (t.last().unwrap() - t[0]) / 2.0;
        let half = |a: f64, b: f64| -> Option<f64> {
            let ia = t.iter().position(|x| *x >= a)?;
            let ib = t.iter().rposition(|x| *x <= b)?;
            let v = (d[ib] - d[ia]) / (t[ib] - t[ia]).max(1.0) * 60.0;
            if strap.hr.range(a as i64..=b as i64).count() as f64 / (b - a).max(1.0) < 0.8 { return None; }
            let h = mean_hr(&strap, a as i64, b as i64)?;
            Some(v / h)
        };
        match (half(t[0], mid), half(mid, *t.last().unwrap())) { (Some(e1), Some(e2)) => Some(round(100.0 * (e1 - e2) / e1, 1)), _ => None }
    } else { None };
    let vdot_est = match (gap_speed.or(moving_speed), hr_mov) {
        (Some(v), Some(h)) if coverage >= 0.9 && mov_hr.len() * 5 >= gps.len() * 4 && moving_s >= 900.0 => {
            let frac = (h - ctx.rest) / reserve;
            (0.45..=0.95).contains(&frac).then(|| round(3.5 + (crate::training_plan::vo2_of_speed(v) - 3.5) / frac, 1))
        }
        _ => None,
    };
    // Eleven one-second slots per window. A single returning HR packet is not HRR.
    let window = |ts: i64| {
        let v: Vec<_> = strap.hr.range(ts - 5..=ts + 5).map(|(_, h)| *h).collect();
        (v.len(), mean(&v).filter(|_| v.len() >= 8))
    };
    let (end_n, hr_end) = window(end - 5);
    let (n60, h60) = window(end + 60);
    let (n120, h120) = window(end + 120);
    let recovery = recovery_hrv(&strap.rr, end);
    // Share of the beats that came with their R-R interval: the strap withholds R-R in motion, so this
    // says how far the HRV and respiration of the effort can be trusted (or computed at all).
    let rr_coverage = |a: i64, b: i64| -> Option<f64> {
        let expected: f64 = strap.hr.range(a..=b).map(|(_, h)| h / 60.0).sum();
        let got = strap.rr.iter().filter(|(ts, rr)| (a..=b).contains(ts) && (280.0..2000.0).contains(rr)).count() as f64;
        (expected >= 30.0).then(|| round((100.0 * got / expected).min(100.0), 0))
    };
    let (rr_cov, rr_cov_post) = (rr_coverage(start, end), rr_coverage(end + 30, end + 180));
    // respiration of the recovery: the athlete standing still after the stop, R-R delivered again
    let post_rr: Vec<(i64, f64)> = strap.rr.iter().copied().filter(|(ts, rr)| (end + 30..=end + 180).contains(ts) && (280.0..2000.0).contains(rr)).collect();
    let (resp_post, resp_post_n) = respiration(&post_rr);
    strap.rr.retain(|(ts, rr)| (start..=end).contains(ts) && (280.0..2000.0).contains(rr));
    let (resp, resp_n) = respiration(&strap.rr);
    let skin_in: Vec<(i64, f64)> = strap.skin.iter().copied().filter(|(ts, _)| *ts >= start && *ts <= end).collect();
    // R-R in motion from the live optical stream (sport::ppg_motion), when the session recorded it
    let mut optical_beats: Vec<(f64, f64)> = Vec::new();
    let optical = {
        let green = super::ppg_motion::load_green(conn, start as f64, end as f64 + 1.0).unwrap_or_default();
        if green.len() < 25 * 60 {
            None
        } else {
            let imu = super::load_imu(conn, start as f64 - 2.0, end as f64 + 2.0).unwrap_or_default();
            let mb = super::ppg_motion::motion_beats(&green, &imu, &strap.hr);
            optical_beats = mb.rr.clone();
            use crate::hrv_qc::{self, Beat};
            let mut runs: Vec<Vec<Beat>> = Vec::new();
            let mut last_t = f64::NEG_INFINITY;
            for &(t, rr) in &mb.rr {
                // a beat whose interval starts at the previous kept beat continues the run
                if (t - rr / 1000.0 - last_t).abs() > 0.05 { runs.push(Vec::new()); }
                runs.last_mut().unwrap().push(Beat { ts: t.floor() as i64, rr_ms: rr });
                last_t = t;
            }
            let (segments, qc) = hrv_qc::clean(&runs);
            let td = hrv_qc::time_domain(&segments, &qc);
            Some(json!({"coverage_pct": round(100.0 * mb.coverage(), 0), "beats": mb.rr.len(), "seconds": round(mb.seconds, 0),
                        "motion_removed_pct": round(100.0 * mb.motion_removed, 0), "cleaned_windows_pct": round(100.0 * mb.cleaned_windows, 0), "rmssd_ms": td["rmssd_ms"], "qc": td["qc"]}))
        }
    };
    // DFA-α1 (aerobic threshold) from the strap's R-R where they exist, the optical beats elsewhere
    let dfa = super::dfa::session(&strap.rr, &optical_beats, &strap.hr, start, end);

    // ---- series every 15 s (charts)
    let mut series = json!({"t": [], "pace": [], "hr": [], "cad": [], "alt": []});
    let mut b = start;
    while b < end {
        let e = b + 15;
        let pace = if has_gps {
            let ia = t.iter().position(|x| *x >= b as f64 - 15.0);
            let ib = t.iter().rposition(|x| *x <= e as f64 + 15.0);
            match (ia, ib) { (Some(a), Some(z)) if z > a && d[z] - d[a] > 5.0 => Some(round((t[z] - t[a]) / ((d[z] - d[a]) / 1000.0), 0)).filter(|p| *p < 1200.0), _ => None }
        } else { None };
        let a = if has_gps { t.iter().position(|x| *x >= b as f64).and_then(|i| alt_s[i]).map(|v| round(v, 0)) } else { None };
        for (k, v) in [("t", json!(b)), ("pace", json!(pace)), ("hr", json!(mean_hr(&strap, b, e - 1).filter(|_| strap.hr.range(b..e).count() >= 10).map(|v| round(v, 0)))),
                       ("cad", json!(mean(&strap.cad.range(b..e).map(|(_, v)| *v).collect::<Vec<_>>()).map(|v| round(v, 0)))), ("alt", json!(a))] {
            series[k].as_array_mut().unwrap().push(v);
        }
        b = e;
    }
    // route, at most 400 points, with the local pace
    let route: Vec<Value> = if has_gps {
        let step = (gps.len() / 400).max(1);
        (0..gps.len()).step_by(step).map(|i| {
            let ia = i.saturating_sub(10);
            let ib = (i + 10).min(t.len() - 1);
            let pace = (d[ib] - d[ia] > 5.0).then(|| round((t[ib] - t[ia]) / ((d[ib] - d[ia]) / 1000.0), 0));
            json!([round(gps[i].lat, 6), round(gps[i].lon, 6), pace])
        }).collect()
    } else { vec![] };
    let alts: Vec<f64> = alt_s.iter().flatten().copied().collect();
    let zone_bounds: Vec<f64> = [0.85, 0.90, 0.95, 1.00].iter().map(|f| (ctx.lthr * f).round()).collect();
    Ok(json!({
        "gps": {
            "available": has_gps, "points": gps.len(), "coverage_pct": round(100.0 * coverage, 0),
            "distance_m": has_gps.then(|| round(*d.last().unwrap(), 0)), "distance_est_m": distance_est.map(|v| round(v, 0)),
            "elapsed_s": dur, "moving_s": round(moving_s, 0),
            "pace_s_km": (has_gps && moving_d > 0.0).then(|| round(moving_s / (moving_d / 1000.0), 0)),
            "gap_s_km": gap_speed.filter(|v| *v > 0.0).map(|v| round(60_000.0 / v, 0)),
            "max_speed_kmh": (vmax30 > 0.0).then(|| round(vmax30 * 3.6, 1)),
            "elev_gain_m": has_gps.then(|| round(gain, 0)), "elev_loss_m": has_gps.then(|| round(loss, 0)),
            "alt_min": alts.iter().copied().reduce(f64::min).map(|v| round(v, 0)), "alt_max": alts.iter().copied().reduce(f64::max).map(|v| round(v, 0)),
        },
        "splits": splits,
        "best": best,
        "route": route,
        "series": series,
        "hr": {
            "mean": mean(&hrs).map(|v| round(v, 0)), "max": hrs.iter().copied().reduce(f64::max), "moving_mean": hr_mov.map(|v| round(v, 0)),
            "zones_min": zones.iter().map(|z| round(*z, 1)).collect::<Vec<_>>(), "lthr": ctx.lthr.round(),
            "zone_bounds": zone_bounds,
            "trimp": round(trimp, 1), "effort_pct": round(100.0 * (1.0 - (-trimp / 250.0).exp()), 0),
        },
        "cadence": {"mean_spm": cad_mean.map(|v| round(v, 0)), "max_spm": cad_vals.iter().copied().reduce(f64::max).map(|v| round(v, 0)),
                    "stride_m": stride.map(|v| round(v, 2)), "steps": steps_total},
        "physio": {
            "ef": ef.map(|v| round(v, 3)), "decoupling_pct": decoupling, "vdot_est": vdot_est,
            "hrr_samples": {"end": end_n, "at_60": n60, "at_120": n120, "required": 8},
            "hr_end": hr_end.map(|v| round(v, 0)), "hrr60": hr_end.zip(h60).map(|(a, b)| round(a - b, 0)), "hrr120": hr_end.zip(h120).map(|(a, b)| round(a - b, 0)),
            "rmssd_recovery": recovery["rmssd_ms"], "rmssd_recovery_qc": recovery["qc"], "rmssd_recovery_from_s": recovery["rmssd_ms"].is_number().then(|| recovery["from_s"].clone()), "resp_rpm": resp.map(|v| round(v, 0)), "resp_windows": resp_n,
            "rr_coverage_pct": rr_cov, "rr_coverage_recovery_pct": rr_cov_post, "rr_optical": optical, "dfa": dfa,
            "resp_recovery_rpm": resp_post.map(|v| round(v, 0)), "resp_recovery_windows": resp_post_n,
            "skin_start": skin_in.first().map(|x| round(x.1, 1)), "skin_max": skin_in.iter().map(|x| x.1).reduce(f64::max).map(|v| round(v, 1)),
            "skin_delta": match (skin_in.first(), skin_in.last()) { (Some(a), Some(b)) => Some(round(b.1 - a.1, 1)), _ => None },
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        crate::sport::ensure_tables(&c).unwrap();
        c
    }

    #[test]
    fn steady_run_on_a_straight_line_gives_distance_pace_splits_and_zones() {
        let c = db();
        // 2.4 km eastwards at 3.33 m/s (5'00"/km), 1 point/s, 10 m climb in the middle km
        let (lat0, lon0): (f64, f64) = (50.85, 4.35);
        let m_per_deg_lon = 111_320.0 * lat0.to_radians().cos();
        for s in 0..=720 {
            let x = s as f64 * 3.333;
            let alt = 50.0 + if (1000.0..2000.0).contains(&x) { (x - 1000.0) / 100.0 } else if x >= 2000.0 { 10.0 } else { 0.0 };
            c.execute("INSERT INTO sport_gps (ts, lat, lon, alt, hacc, vacc, speed) VALUES (?1, ?2, ?3, ?4, 5, 3, 3.33)", params![1000.0 + s as f64, lat0, lon0 + x / m_per_deg_lon, alt]).unwrap();
            c.execute("INSERT INTO sport_live (ts, hr, rr, arrival) VALUES (?1, ?2, '', 0)", params![1000 + s, 150.0]).unwrap();
        }
        let m = session_metrics(&c, 1000, 1720, &Ctx { rest: 50.0, hrmax: 190.0, lthr: 170.0, running: true }).unwrap();
        let dist = m["gps"]["distance_m"].as_f64().unwrap();
        assert!((dist - 2400.0).abs() < 30.0, "{dist}");
        let pace = m["gps"]["pace_s_km"].as_f64().unwrap();
        assert!((pace - 300.0).abs() < 5.0, "{pace}");
        assert_eq!(m["splits"].as_array().unwrap().len(), 3);
        // the climbing km is slower once adjusted: its GAP is faster than its pace
        let s2 = &m["splits"][1];
        assert!(s2["gap"].as_f64().unwrap() < s2["pace"].as_f64().unwrap(), "{s2}");
        assert!((m["gps"]["elev_gain_m"].as_f64().unwrap() - 10.0).abs() <= 3.0);
        // 150 bpm vs LTHR 170 = 88 % -> zone 2
        assert!(m["hr"]["zones_min"][1].as_f64().unwrap() > 11.0);
        assert!(m["physio"]["ef"].as_f64().unwrap() > 1.2);
        assert!(m["best"]["1 km"].as_f64().unwrap() > 290.0);
        c.execute("DELETE FROM sport_gps WHERE ts > 1180 AND ts < 1540", []).unwrap();
        let gap = session_metrics(&c, 1000, 1720, &Ctx { rest: 50.0, hrmax: 190.0, lthr: 170.0, running: true }).unwrap();
        assert_eq!(gap["gps"]["coverage_pct"], 50.0);
        assert!(gap["gps"]["distance_m"].as_f64().unwrap() < 1250.0);
        assert!(gap["physio"]["vdot_est"].is_null());
    }

    #[test]
    fn heart_rate_recovery_needs_both_windows() {
        let c = db();
        let sample = |ts: i64, hr: i64| {
            c.execute("INSERT INTO sport_live (ts, hr, rr, arrival) VALUES (?1, ?2, '', 0)", params![ts, hr]).unwrap();
        };
        let measure = || session_metrics(&c, 1000, 1600, &Ctx { rest: 50.0, hrmax: 190.0, lthr: 170.0, running: true }).unwrap();
        for ts in 1000..=1600 { sample(ts, 150); }
        sample(1660, 125);
        assert!(measure()["physio"]["hrr60"].is_null());
        for ts in 1661..=1665 { sample(ts, 125); }
        for ts in 1658..=1659 { sample(ts, 125); }
        let m = measure();
        assert_eq!(m["physio"]["hrr60"], 25.0);
        assert_eq!(m["physio"]["hrr_samples"]["at_60"], 8);
        assert!(m["physio"]["hrr120"].is_null());
        c.execute("DELETE FROM sport_live WHERE ts BETWEEN 1590 AND 1595", []).unwrap();
        assert!(measure()["physio"]["hrr60"].is_null());
    }

    #[test]
    fn recovery_rr_come_from_the_strap_history_once_the_live_stream_stops() {
        let c = db();
        c.execute_batch("CREATE TABLE whoop5_r18 (ts INTEGER, hr INTEGER, steps INTEGER, cadence_raw INTEGER, skin_temp_c REAL, rr_ms TEXT)").unwrap();
        // 10 min of effort at 150 bpm, no R-R anywhere; the live stream stops at the end (1600)
        for ts in 1000..1600 {
            c.execute("INSERT INTO sport_live (ts, hr, rr, arrival) VALUES (?1, 150, '', 0)", params![ts]).unwrap();
            c.execute("INSERT INTO whoop5_r18 VALUES (?1, 150, 0, 0, 33.0, '')", params![ts]).unwrap();
        }
        // the athlete walks home for 3 min (no R-R), then stands still: the strap history carries
        // R-R at ~85 bpm with some beat-to-beat variation
        for (i, ts) in (1600..2200).enumerate() {
            let rr = if ts < 1780 { String::new() } else { format!("{},{}", 700 + (i % 5) * 8, 712 - (i % 3) * 9) };
            c.execute("INSERT INTO whoop5_r18 VALUES (?1, 85, 0, 0, 33.0, ?2)", params![ts, rr]).unwrap();
        }
        let m = session_metrics(&c, 1000, 1600, &Ctx { rest: 50.0, hrmax: 190.0, lthr: 170.0, running: true }).unwrap();
        assert!(m["physio"]["rmssd_recovery"].as_f64().is_some(), "{}", m["physio"]);
        let from = m["physio"]["rmssd_recovery_from_s"].as_i64().unwrap();
        assert!((120..=180).contains(&from), "{from}"); // the first window that reaches the still minutes
        // a second with live R-R is never doubled by the same beats from the history
        c.execute("INSERT OR REPLACE INTO sport_live (ts, hr, rr, arrival) VALUES (1500, 150, '400', 0)", []).unwrap();
        c.execute("UPDATE whoop5_r18 SET rr_ms = '400' WHERE ts = 1501", []).unwrap();
        let s = load_strap(&c, 1000, 2200).unwrap();
        assert_eq!(s.rr.iter().filter(|(t, _)| (1495..=1505).contains(t)).count(), 1);
    }

    #[test]
    fn sparse_post_effort_rr_cannot_create_successive_beats() {
        let rr: Vec<_> = (60..=180).step_by(2).flat_map(|t| [(t, 700.0), (t, 750.0)]).collect();
        let m = recovery_hrv(&rr, 0);
        assert!(m["rmssd_ms"].is_null());
        assert_eq!(m["qc"]["n_successive_diffs"], 0);
    }

    #[test]
    fn respiration_is_found_in_sinus_arrhythmia() {
        let c = db();
        // 4 min at ~60 bpm with R-R modulated at 15 breaths/min
        let mut tsec = 0.0f64;
        let mut per_sec: std::collections::BTreeMap<i64, Vec<f64>> = Default::default();
        while tsec < 240.0 {
            let rr = 1000.0 + 60.0 * (2.0 * std::f64::consts::PI * 0.25 * tsec).sin();
            per_sec.entry(2000 + tsec as i64).or_default().push(rr);
            tsec += rr / 1000.0;
        }
        for (ts, rr) in per_sec {
            c.execute("INSERT INTO sport_live (ts, hr, rr, arrival) VALUES (?1, 60, ?2, 0)", params![ts, rr.iter().map(|v| format!("{v:.0}")).collect::<Vec<_>>().join(",")]).unwrap();
        }
        let m = session_metrics(&c, 2000, 2240, &Ctx { rest: 50.0, hrmax: 190.0, lthr: 170.0, running: false }).unwrap();
        let r = m["physio"]["resp_rpm"].as_f64().unwrap();
        assert!((r - 15.0).abs() <= 1.5, "{r}");
    }

    #[test]
    fn rr_withheld_in_motion_is_measured_and_the_still_recovery_gives_respiration() {
        let c = db();
        // 10 min of effort at 150 bpm without any R-R (the strap withholds them in motion)
        for ts in 1000..1600 {
            c.execute("INSERT INTO sport_live (ts, hr, rr, arrival) VALUES (?1, 150, '', 0)", params![ts]).unwrap();
        }
        // then standing still: R-R at ~90 bpm modulated at 18 breaths/min
        let mut tsec = 0.0f64;
        let mut per_sec: std::collections::BTreeMap<i64, Vec<f64>> = Default::default();
        while tsec < 200.0 {
            let rr = 667.0 + 40.0 * (2.0 * std::f64::consts::PI * 0.3 * tsec).sin();
            per_sec.entry(1600 + tsec as i64).or_default().push(rr);
            tsec += rr / 1000.0;
        }
        for (ts, rr) in per_sec {
            c.execute("INSERT OR REPLACE INTO sport_live (ts, hr, rr, arrival) VALUES (?1, 90, ?2, 0)", params![ts, rr.iter().map(|v| format!("{v:.0}")).collect::<Vec<_>>().join(",")]).unwrap();
        }
        let m = session_metrics(&c, 1000, 1600, &Ctx { rest: 50.0, hrmax: 190.0, lthr: 170.0, running: true }).unwrap();
        assert_eq!(m["physio"]["rr_coverage_pct"], 0.0);
        assert!(m["physio"]["rr_coverage_recovery_pct"].as_f64().unwrap() >= 90.0, "{}", m["physio"]);
        let r = m["physio"]["resp_recovery_rpm"].as_f64().unwrap();
        assert!((r - 18.0).abs() <= 1.5, "{r}");
        assert!(m["physio"]["rmssd_recovery"].as_f64().is_some(), "{}", m["physio"]);
    }
}
