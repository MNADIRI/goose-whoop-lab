//! Night signal features and composite health indices built only from WHOOP 5.0 data we receive
//! (R18 1 Hz: HR, R-R, gravity, dynamic accel, band state, skin temperature, motion flags; on-strap
//! SpO2 windows; daily load). References per function. Everything returns explicit JSON with the
//! components used; missing inputs give `null`, never 0.

use serde_json::{json, Value};

use crate::dsp::{detrend_linear, mean, median, percentile, periodogram, round, std_sample};
use crate::hrv_qc::{self, Beat};

/// One second of input, decoupled from the analysis' private types.
#[derive(Debug, Clone, Default)]
pub struct S1 {
    pub ts: i64,
    pub hr: f64,
    pub rr: Vec<f64>,
    pub grav: Option<[f64; 3]>,
    pub dyn_g: Option<f64>,
    pub skin: Option<f64>,
    pub sleep: bool,
    pub still_band: bool,
    pub steps: i64,
    /// strap motion flags (cardiac_flags bits 0/4/6)
    pub motion_flag: bool,
}

// ------------------------------------------------------------------ 1 Hz tachogram

/// Mean valid R-R per second (NaN when absent) from t0.
pub fn tachogram(s: &[S1]) -> (i64, Vec<f64>) {
    let Some(first) = s.first() else { return (0, vec![]) };
    let t0 = first.ts;
    let n = (s.last().unwrap().ts - t0 + 1).max(0) as usize;
    let mut x = vec![f64::NAN; n];
    for p in s {
        let v: Vec<f64> = p.rr.iter().copied().filter(|r| (300.0..=2000.0).contains(r)).collect();
        if let (Some(m), true) = (mean(&v), !p.motion_flag) {
            x[(p.ts - t0) as usize] = m;
        }
    }
    (t0, x)
}

const MAX_GAP_S: usize = 15;
const MAX_EDGE_S: usize = 10;

/// Linear gap filling of a window when >= `min_cov` is present and no >25 % jump remains.
fn filled(w: &[f64], min_cov: f64) -> Option<Vec<f64>> {
    filled_max_gap(w, min_cov, MAX_GAP_S)
}

fn filled_max_gap(w: &[f64], min_cov: f64, max_gap: usize) -> Option<Vec<f64>> {
    let known: Vec<(usize, f64)> = w.iter().copied().enumerate().filter(|(_, v)| v.is_finite()).collect();
    if (known.len() as f64) < min_cov * w.len() as f64 || known.len() < 2 {
        return None;
    }
    // Bounded fabrication: no gap longer than MAX_GAP_S is bridged and at most MAX_EDGE_S is held
    // at either edge, even when total coverage is high (a long straight line has no HF power).
    if known[0].0 > MAX_EDGE_S || w.len() - 1 - known.last()?.0 > MAX_EDGE_S
        || known.windows(2).any(|p| p[1].0 - p[0].0 > max_gap) { return None; }
    let mut out = vec![0.0; w.len()];
    let mut j = 0;
    for (i, o) in out.iter_mut().enumerate() {
        while j + 1 < known.len() && known[j + 1].0 <= i {
            j += 1;
        }
        *o = if i <= known[0].0 {
            known[0].1
        } else if j + 1 >= known.len() {
            known[known.len() - 1].1
        } else {
            let (x0, y0) = known[j];
            let (x1, y1) = known[j + 1];
            y0 + (y1 - y0) * (i - x0) as f64 / (x1 - x0) as f64
        };
    }
    if out.windows(2).any(|p| (p[1] - p[0]).abs() > 0.25 * p[0]) {
        return None;
    }
    Some(out)
}

fn band(power: &[f64], n: usize, lo: f64, hi: f64) -> f64 {
    power.iter().enumerate().filter(|(k, _)| { let f = *k as f64 / n as f64; f >= lo && f < hi }).map(|(_, p)| p).sum()
}

// ------------------------------------------------------------------ spectral HRV (Task Force 1996)

#[derive(Debug, Clone, Copy)]
pub struct SpecWin {
    pub t: i64,
    pub lf: f64,
    pub hf: f64,
    pub vlf: f64,
}

impl SpecWin {
    pub fn lf_hf(&self) -> f64 { self.lf / self.hf.max(1e-9) }
    pub fn hf_nu(&self) -> f64 { 100.0 * self.hf / (self.lf + self.hf).max(1e-9) }
}

/// 5-min windows (step 150 s) on the 1 Hz tachogram, >= 80 % coverage: VLF 0.0033-0.04,
/// LF 0.04-0.15, HF 0.15-0.4 Hz (ms^2, Hann periodogram). 1 Hz resolves HF up to the 0.5 Hz Nyquist.
pub fn spectral(s: &[S1], window: usize, step: usize) -> Vec<SpecWin> {
    let (t0, x) = tachogram(s);
    let mut out = Vec::new();
    let mut i = 0;
    while i + window <= x.len() {
        if let Some(mut w) = filled(&x[i..i + window], 0.8) {
            detrend_linear(&mut w);
            let p = periodogram(&w);
            // one-sided PSD of a Hann window (U = 0.375) integrated over bins of df = 1/N Hz
            let norm = 2.0 / ((window * window) as f64 * 0.375);
            out.push(SpecWin {
                t: t0 + i as i64,
                vlf: band(&p, window, 0.0033, 0.04) * norm,
                lf: band(&p, window, 0.04, 0.15) * norm,
                hf: band(&p, window, 0.15, 0.40) * norm,
            });
        }
        i += step;
    }
    out
}

pub fn spectral_summary(w: &[SpecWin]) -> Value {
    if w.is_empty() {
        return Value::Null;
    }
    let lf: Vec<f64> = w.iter().map(|x| x.lf).collect();
    let hf: Vec<f64> = w.iter().map(|x| x.hf).collect();
    let r: Vec<f64> = w.iter().map(SpecWin::lf_hf).collect();
    let nu: Vec<f64> = w.iter().map(SpecWin::hf_nu).collect();
    json!({
        "windows": w.len(),
        "lf_ms2": round(median(&lf).unwrap(), 0), "hf_ms2": round(median(&hf).unwrap(), 0),
        "ln_hf": round(median(&hf).unwrap().max(1.0).ln(), 2),
        "lf_hf": round(median(&r).unwrap(), 2), "hf_nu": round(median(&nu).unwrap(), 1),
        "series": w.iter().map(|x| json!([x.t, round(x.lf, 0), round(x.hf, 0)])).collect::<Vec<_>>(),
        "method": "Task Force 1996 bands on a 1 Hz R-R tachogram, 5-min windows",
    })
}

// ------------------------------------------------------------------ cardiopulmonary coupling

/// RR-only proxy of Thomas et al. 2005 CPC: without an independent respiration signal, coupling is
/// read from the tachogram spectrum of 512-s windows (step 256 s):
///   stable   (high-frequency coupling, NREM N2/N3): HF / (LF + VLF) >= 0.6 and >= 20 % of HF (calibrated on real 1 Hz nights: p90 ~0.6-0.7)
///            power in the dominant peak +- 1 bin (narrow respiratory peak);
///   unstable (low-frequency coupling, cyclic arousals / light N1-N2): LF / HF >= 2;
///   vlf      (REM / wake-like): VLF >= 50 % of total;
///   mixed    otherwise.
pub fn cpc(s: &[S1]) -> Vec<(i64, &'static str)> {
    let (t0, x) = tachogram(s);
    let n = 512;
    let mut out = Vec::new();
    let mut i = 0;
    while i + n <= x.len() {
        // 512-s coupling windows target 0.01-0.4 Hz over the whole window: a 30-s bridge is tolerable
        if let Some(mut w) = filled_max_gap(&x[i..i + n], 0.7, 30) {
            detrend_linear(&mut w);
            let p = periodogram(&w);
            let (vlf, lf, hf) = (band(&p, n, 0.0039, 0.01) + band(&p, n, 0.01, 0.04), band(&p, n, 0.04, 0.1), band(&p, n, 0.1, 0.4));
            let lf_wide = band(&p, n, 0.01, 0.1);
            let hf_bins: Vec<(usize, f64)> = p.iter().copied().enumerate().filter(|(k, _)| { let f = *k as f64 / n as f64; (0.1..0.4).contains(&f) }).collect();
            let peak = hf_bins.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| *k).unwrap_or(0);
            let conc = hf_bins.iter().filter(|(k, _)| k.abs_diff(peak) <= 1).map(|(_, v)| v).sum::<f64>() / hf.max(1e-12);
            let total = vlf + lf + hf;
            let class = if hf / (lf_wide + band(&p, n, 0.0039, 0.01)).max(1e-12) >= 0.6 && conc >= 0.2 {
                "stable"
            } else if vlf / total.max(1e-12) >= 0.5 {
                "vlf"
            } else if lf / hf.max(1e-12) >= 2.0 {
                "unstable"
            } else {
                "mixed"
            };
            out.push((t0 + i as i64 + n as i64 / 2, class));
        }
        i += 256;
    }
    out
}

pub fn cpc_summary(c: &[(i64, &str)]) -> Value {
    if c.is_empty() {
        return Value::Null;
    }
    let share = |k: &str| round(100.0 * c.iter().filter(|x| x.1 == k).count() as f64 / c.len() as f64, 1);
    json!({
        "windows": c.len(),
        "stable_pct": share("stable"), "unstable_pct": share("unstable"), "vlf_pct": share("vlf"), "mixed_pct": share("mixed"),
        "series": c.iter().map(|(t, k)| json!([t, k])).collect::<Vec<_>>(),
        "method": "RR-only proxy of cardiopulmonary coupling (Thomas 2005): spectral concentration of the 1 Hz tachogram, 512-s windows; not validated against PSG",
        "status": "EXPERIMENTAL",
    })
}

// ------------------------------------------------------------------ breathing regularity

/// Respiratory rate per 2-min window (RSA peak 0.13-0.45 Hz >= 3x band median) and its stability:
/// regularity = peak share of band power; variability = CV and successive differences of the rates.
pub fn breathing(s: &[S1]) -> (Vec<(i64, f64, f64)>, Value) {
    let (t0, x) = tachogram(s);
    let n = 120;
    let mut out = Vec::new();
    let mut i = 0;
    while i + n <= x.len() {
        if let Some(mut w) = filled(&x[i..i + n], 0.8) {
            detrend_linear(&mut w);
            let p = periodogram(&w);
            let bins: Vec<(usize, f64)> = p.iter().copied().enumerate().filter(|(k, _)| { let f = *k as f64 / n as f64; (0.13..=0.45).contains(&f) }).collect();
            let vals: Vec<f64> = bins.iter().map(|b| b.1).collect();
            if let (Some(med), Some(&(k, pk))) = (median(&vals), bins.iter().max_by(|a, b| a.1.total_cmp(&b.1))) {
                if pk >= 3.0 * med {
                    out.push((t0 + i as i64 + 60, k as f64 / n as f64 * 60.0, pk / vals.iter().sum::<f64>().max(1e-12)));
                }
            }
        }
        i += 60;
    }
    if out.len() < 5 {
        return (out, Value::Null);
    }
    let r: Vec<f64> = out.iter().map(|x| x.1).collect();
    let sd = std_sample(&r).unwrap_or(0.0);
    let m = mean(&r).unwrap();
    let succ: Vec<f64> = r.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let summary = json!({
        "windows": out.len(),
        "rate_cv_pct": round(100.0 * sd / m, 1),
        "rate_sd_rpm": round(sd, 2),
        "mean_abs_change_rpm": round(mean(&succ).unwrap_or(0.0), 2),
        "peak_share_median": round(median(&out.iter().map(|x| x.2).collect::<Vec<_>>()).unwrap(), 3),
        "irregular_windows_pct": round(100.0 * r.iter().filter(|v| (**v - median(&r).unwrap()).abs() > 3.0).count() as f64 / r.len() as f64, 1),
    });
    (out, summary)
}

// ------------------------------------------------------------------ nocturnal disturbances

/// Autonomic activations: HR rises >= 8 bpm above the median of the previous 30 s within 10 s,
/// 60 s refractory (cardiac arousal index, cf. Azarbarzin 2014 heart-rate response to arousals).
pub fn hr_surges(s: &[S1]) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    let hr: Vec<f64> = s.iter().map(|x| x.hr).collect();
    for i in 30..s.len() {
        if out.last().is_some_and(|t| s[i].ts - t < 60) || hr[i] <= 0.0 {
            continue;
        }
        let base = median(&hr[i - 30..i - 10].iter().copied().filter(|v| *v > 0.0).collect::<Vec<_>>());
        let peak = hr[i - 10..=i].iter().copied().fold(0.0, f64::max);
        if let Some(b) = base {
            if peak - b >= 8.0 && s[i].sleep {
                out.push(s[i].ts);
            }
        }
    }
    out
}

/// Descriptive observations from sparse, unvalidated firmware SpO2 spot windows and HR changes.
/// Never an ODI, AHI, event count or respiratory screening score.
pub fn respiratory_disturbance(spo2_series: &[(i64, f64)], surges: usize, sleep_hours: f64, breathing: &Value) -> Value {
    let meds: Vec<f64> = spo2_series.iter().map(|x| x.1).collect();
    let base = percentile(&meds, 90.0);
    let desat: Vec<f64> = base.map(|b| meds.iter().copied().filter(|v| *v <= b - 3.0).collect()).unwrap_or_default();
    let surge_h = surges as f64 / sleep_hours.max(0.5);
    let desat_pct = (!meds.is_empty()).then(|| 100.0 * desat.len() as f64 / meds.len() as f64);
    let irregular = breathing["irregular_windows_pct"].as_f64();
    json!({
        "index_0_100": null,
        "status": "DESCRIPTIVE_ONLY",
        "odi_available": false,
        "reason": "Sparse unvalidated spot windows cannot establish ODI, AHI or screening risk",
        "desat_windows": desat.len(), "spo2_windows": meds.len(), "desat_windows_pct": desat_pct.map(|v| round(v, 1)),
        "spo2_baseline_p90": base, "spo2_nadir_window": meds.iter().copied().reduce(f64::min),
        "hr_surges": surges, "hr_surges_per_h": round(surge_h, 1),
        "breathing_irregular_pct": irregular,
        "method": "Observed spot windows >=3 percentage points below observed p90; not desaturation events or ODI",
    })
}

// ------------------------------------------------------------------ movement

/// A second is "moving" when dynamic accel > 0.05 g, the strap motion flags are set, or gravity
/// moved > 30 mg. Episodes merge gaps <= 5 s. Posture change = >= 30 deg between consecutive 1-min
/// mean gravity vectors.
pub fn movement(s: &[S1]) -> Value {
    if s.len() < 600 {
        return Value::Null;
    }
    let mut moving = vec![false; s.len()];
    for i in 1..s.len() {
        let dg = match (s[i - 1].grav, s[i].grav) {
            (Some(a), Some(b)) => ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt(),
            _ => 0.0,
        };
        moving[i] = s[i].dyn_g.is_some_and(|d| d > 0.05) || s[i].motion_flag || dg > 0.03;
    }
    let mut episodes = 0;
    let mut last_move: Option<i64> = None;
    let mut long = 0;
    let mut cur_start: Option<i64> = None;
    for (i, m) in moving.iter().enumerate() {
        if *m {
            if last_move.is_none_or(|t| s[i].ts - t > 5) {
                episodes += 1;
                if let (Some(st), Some(lm)) = (cur_start, last_move) {
                    if lm - st >= 30 { long += 1; }
                }
                cur_start = Some(s[i].ts);
            }
            last_move = Some(s[i].ts);
        }
    }
    // posture changes
    let mut minutes: Vec<[f64; 3]> = Vec::new();
    for c in s.chunks(60) {
        let g: Vec<[f64; 3]> = c.iter().filter_map(|x| x.grav).collect();
        if g.len() >= 30 {
            minutes.push([0, 1, 2].map(|a| g.iter().map(|v| v[a]).sum::<f64>() / g.len() as f64));
        }
    }
    let angle = |a: &[f64; 3], b: &[f64; 3]| {
        let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let na = (a.iter().map(|v| v * v).sum::<f64>()).sqrt();
        let nb = (b.iter().map(|v| v * v).sum::<f64>()).sqrt();
        (d / (na * nb).max(1e-9)).clamp(-1.0, 1.0).acos().to_degrees()
    };
    let posture = minutes.windows(2).filter(|w| angle(&w[0], &w[1]) >= 30.0).count();
    let hours = (s.last().unwrap().ts - s[0].ts) as f64 / 3600.0;
    json!({
        "moving_pct": round(100.0 * moving.iter().filter(|m| **m).count() as f64 / s.len() as f64, 1),
        "episodes": episodes, "episodes_per_h": round(episodes as f64 / hours.max(0.1), 1),
        "long_episodes": long,
        "posture_changes": posture, "posture_changes_per_h": round(posture as f64 / hours.max(0.1), 1),
        "method": "dynamic accel > 0.05 g, strap motion flags or gravity change > 30 mg; posture = 30 deg between 1-min gravity means",
    })
}

/// Sedentary behaviour while awake: bouts of >= 30 min without steps and without movement
/// (interruptions <= 60 s tolerated), breaks per sedentary hour.
pub fn sedentary(s: &[S1]) -> Value {
    // 1-min resolution: a minute is active with >= 10 steps or mean dynamic accel > 0.15 g;
    // a sedentary bout = >= 30 consecutive inactive awake minutes (one active minute tolerated)
    let mut minutes: std::collections::BTreeMap<i64, (i64, i64, f64, usize, bool)> = Default::default();
    for x in s {
        let e = minutes.entry(x.ts / 60).or_insert((x.steps, x.steps, 0.0, 0, true));
        e.0 = e.0.min(x.steps);
        e.1 = e.1.max(x.steps);
        e.2 += x.dyn_g.unwrap_or(0.0);
        e.3 += 1;
        e.4 &= !x.sleep;
    }
    let awake: Vec<(i64, bool)> = minutes.iter().filter(|(_, v)| v.4 && v.3 >= 30).map(|(m, v)| (*m, (v.1 - v.0) >= 10 || v.2 / v.3 as f64 > 0.15)).collect();
    if awake.len() < 60 {
        return Value::Null;
    }
    let mut bouts: Vec<i64> = Vec::new();
    let (mut run, mut tolerated, mut prev): (i64, bool, Option<i64>) = (0, false, None);
    let close = |run: &mut i64, tolerated: &mut bool, bouts: &mut Vec<i64>| { if *run >= 30 { bouts.push(*run); } *run = 0; *tolerated = false; };
    for (m, active) in &awake {
        if prev.is_some_and(|p| m - p > 2) { close(&mut run, &mut tolerated, &mut bouts); }
        prev = Some(*m);
        if !active { run += 1; }
        else if !tolerated && run > 0 { tolerated = true; run += 1; }
        else { close(&mut run, &mut tolerated, &mut bouts); }
    }
    close(&mut run, &mut tolerated, &mut bouts);
    json!({
        "sedentary_bouts_30min": bouts.len(),
        "sedentary_in_bouts_min": bouts.iter().sum::<i64>(),
        "longest_bout_min": bouts.iter().max(),
        "active_minutes": awake.iter().filter(|a| a.1).count(),
        "awake_hours": round(awake.len() as f64 / 60.0, 1),
    })
}

// ------------------------------------------------------------------ morning HRV, skin temperature

/// HRV in the last 10 min of sleep before the final wake (still, motion flags removed): a
/// standardised "on waking" measurement, more comparable day to day than the whole-night mean.
/// 10 Dec: the strap sent fewer R-R that night (31 successive differences in the last 10 min, 60
/// needed) and the tile stayed empty. The window now widens to 20, then 30 min of final sleep until
/// it holds 60 differences; `window_min` says which one was used.
pub fn morning_hrv(s: &[S1], wake_ts: i64) -> Value {
    let mut last = json!({"available": false, "successive_diffs": 0});
    for minutes in [10i64, 20, 30] {
        let win: Vec<&S1> = s.iter().filter(|x| x.ts > wake_ts - minutes * 60 && x.ts <= wake_ts && !x.motion_flag).collect();
        let mut runs: Vec<Vec<Beat>> = Vec::new();
        let mut prev: Option<i64> = None;
        for x in win {
            if x.rr.is_empty() { continue; }
            if prev.is_none_or(|p| x.ts != p + 1 && x.ts != p) { runs.push(Vec::new()); }
            prev = Some(x.ts);
            runs.last_mut().unwrap().extend(x.rr.iter().map(|v| Beat { ts: x.ts, rr_ms: *v }));
        }
        let (segs, qc) = hrv_qc::clean(&runs);
        let d: Vec<f64> = segs.iter().flat_map(|s| s.windows(2).map(|p| p[1].rr_ms - p[0].rr_ms)).collect();
        if d.len() < 60 {
            last = json!({"available": false, "successive_diffs": d.len(), "window_min": minutes});
            continue;
        }
        let rmssd = (d.iter().map(|x| x * x).sum::<f64>() / d.len() as f64).sqrt();
        let nn: Vec<f64> = segs.iter().flatten().map(|b| b.rr_ms).collect();
        return json!({"available": true, "rmssd_ms": round(rmssd, 1), "ln_rmssd": round(rmssd.ln(), 3),
               "hr_bpm": round(60_000.0 / mean(&nn).unwrap(), 1), "successive_diffs": d.len(), "artifact_pct": qc.artifact_pct,
               "window_min": minutes, "window": format!("last {minutes} min of sleep before the final wake")});
    }
    last
}

/// Distal (wrist) skin warming at sleep onset: mean 20-40 min after onset minus mean of the
/// 15 min before going to bed (distal vasodilation precedes and accompanies sleep, Krauchi 1999).
pub fn skin_onset_warming(s: &[S1], bed: i64, onset: i64) -> Option<f64> {
    let before: Vec<f64> = s.iter().filter(|x| x.ts >= bed - 900 && x.ts < bed).filter_map(|x| x.skin).collect();
    let after: Vec<f64> = s.iter().filter(|x| x.ts >= onset + 1200 && x.ts < onset + 2400).filter_map(|x| x.skin).collect();
    Some(round(mean(&after)? - mean(&before)?, 2))
}

// ------------------------------------------------------------------ circadian rhythm

/// Single-component cosinor (24 h) by least squares on hourly means: y = M + A cos(2 pi (t - phi)/24).
pub fn cosinor(points: &[(f64, f64)]) -> Option<(f64, f64, f64)> {
    if points.len() < 12 {
        return None;
    }
    let w = 2.0 * std::f64::consts::PI / 24.0;
    let n = points.len() as f64;
    // normal equations for [M, b (cos), c (sin)]
    let (mut s1, mut sc, mut ss, mut scc, mut sss, mut scs, mut sy, mut syc, mut sys) = (n, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    s1 = s1.max(1.0);
    for &(h, y) in points {
        let (c, s) = ((w * h).cos(), (w * h).sin());
        sc += c; ss += s; scc += c * c; sss += s * s; scs += c * s; sy += y; syc += y * c; sys += y * s;
    }
    let m = [[s1, sc, ss], [sc, scc, scs], [ss, scs, sss]];
    let v = [sy, syc, sys];
    let det = |a: [[f64; 3]; 3]| a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let d = det(m);
    if d.abs() < 1e-9 {
        return None;
    }
    let solve = |col: usize| { let mut a = m; for r in 0..3 { a[r][col] = v[r]; } det(a) / d };
    let (mesor, b, c) = (solve(0), solve(1), solve(2));
    let amp = (b * b + c * c).sqrt();
    let acro = (c.atan2(b) / w).rem_euclid(24.0);
    Some((mesor, amp, acro))
}

/// Sleep Regularity Index (Phillips 2017): 200 x P(same sleep/wake state 24 h apart) - 100, on
/// 1-min epochs over consecutive days. 100 = perfectly regular.
pub fn sleep_regularity_index(minute_sleep: &std::collections::BTreeMap<i64, bool>) -> Option<f64> {
    let (mut same, mut total) = (0u64, 0u64);
    for (m, s) in minute_sleep {
        if let Some(s2) = minute_sleep.get(&(m + 1440)) {
            total += 1;
            if s == s2 { same += 1; }
        }
    }
    (total >= 720).then(|| round(200.0 * same as f64 / total as f64 - 100.0, 1))
}

// ------------------------------------------------------------------ fitness and load

/// VO2max (Uth et al. 2004): 15.3 x HRmax / HRrest (ml/kg/min), +-~10 % in the original study.
pub fn vo2max_uth(hrmax: f64, hrrest: f64) -> Option<f64> {
    (hrrest > 25.0 && hrmax > hrrest).then(|| round(15.3 * hrmax / hrrest, 1))
}

/// Banister fitness-fatigue: CTL (42 d) and ATL (7 d) exponentially weighted daily loads,
/// TSB = CTL - ATL ("form"). Series oldest first.
/// Days of history before the Banister fitness/fatigue balance is trusted (~4 chronic time constants
/// would be ideal; 28 days is the usual practical minimum).
pub const BANISTER_CALIBRATION_DAYS: usize = 28;

/// Banister impulse-response (EWMA 7 d fatigue / 42 d fitness). Both averages are seeded with the
/// mean load of the first week instead of zero, so a short history does not read as a sudden
/// overload (from zero, ATL rises ~6x faster than CTL and TSB is always strongly negative).
pub fn banister(daily: &[f64]) -> Vec<(f64, f64, f64)> {
    let (ka, kc) = (1.0 - (-1.0f64 / 7.0).exp(), 1.0 - (-1.0f64 / 42.0).exp());
    let seed = mean(&daily[..daily.len().min(7)]).unwrap_or(0.0);
    let (mut atl, mut ctl) = (seed, seed);
    daily.iter().map(|l| { atl += ka * (l - atl); ctl += kc * (l - ctl); (ctl, atl, ctl - atl) }).collect()
}

// ------------------------------------------------------------------ composite indices

fn z(value: Option<f64>, history: &[f64], sd_floor: f64) -> Option<f64> {
    let v = value?;
    if history.len() < 3 {
        return None;
    }
    let m = mean(history)?;
    let sd = std_sample(history).unwrap_or(0.0).max(sd_floor);
    Some((v - m) / sd)
}

/// Robust z once the history is long enough (median / 1.4826 MAD from 7 values: one bad night
/// does not move the reference), the classic z before that.
fn zr(value: Option<f64>, history: &[f64], sd_floor: f64) -> Option<f64> {
    if history.len() < 7 {
        return z(value, history, sd_floor);
    }
    let v = value?;
    let m = median(history)?;
    let dev: Vec<f64> = history.iter().map(|x| (x - m).abs()).collect();
    Some((v - m) / (1.4826 * median(&dev)?).max(sd_floor))
}

fn logistic(zc: f64, k: f64) -> f64 {
    100.0 / (1.0 + (-k * zc).exp())
}

fn composite(parts: &[(&str, f64, Option<f64>)], k: f64, offset: f64) -> Value {
    let avail: Vec<&(&str, f64, Option<f64>)> = parts.iter().filter(|p| p.2.is_some()).collect();
    let wsum: f64 = avail.iter().map(|p| p.1).sum();
    if avail.is_empty() || wsum < 0.3 {
        return json!({"score": null, "components": {}, "reason": "historique insuffisant"});
    }
    let zc: f64 = avail.iter().map(|p| p.1 * p.2.unwrap().clamp(-3.0, 3.0)).sum::<f64>() / wsum;
    let comp: serde_json::Map<String, Value> = parts.iter().map(|(n, w, v)| (n.to_string(), json!({"weight": w, "z": v.map(|x| round(x, 2))}))).collect();
    json!({"score": logistic(zc + offset, k).round(), "composite_z": round(zc, 2), "components": comp})
}

/// Per-day series assembled by the analysis, oldest first (one entry per day).
#[derive(Debug, Clone, Default)]
pub struct DaySeries {
    pub ln_rmssd: Option<f64>,
    pub rhr: Option<f64>,
    pub resp: Option<f64>,
    pub skin: Option<f64>,
    pub spo2: Option<f64>,
    pub asleep_min: Option<f64>,
    pub need_min: f64,
    pub trimp: f64,
    /// Missing or insufficient wear. Zero load on an observed day is a valid measurement.
    pub load_missing: bool,
    pub hrr60: Option<f64>,
    pub morning_ln_rmssd: Option<f64>,
    /// sleep quality of the night without its duration part (continuity, regularity, architecture; 0-100)
    pub sleep_score: Option<f64>,
    /// morning check-in, 1 (bad) .. 5 (great): general energy and how fresh the legs feel
    pub energy: Option<f64>,
    pub legs: Option<f64>,
    /// covariate-adjusted night diastolic delay (blood_pressure::vascular_by_date), z vs the
    /// previous nights; positive = longer delay = more compliant arteries
    pub vascular: Option<f64>,
}

/// Fatigue index 0-100 (high = fatigued), today = last element.
///   HRV: 7-day rolling mean of ln RMSSD vs the previous 30 days, in units of the smallest
///        worthwhile change (0.5 SD; Plews & Buchheit) -> below = fatigue;  weight 0.35
///   RHR: 7-day mean vs baseline (elevated = fatigue);                      weight 0.20
///   Load: ATL / CTL (Banister acute vs chronic), (ratio - 1) / 0.3;          weight 0.25
///   Sleep debt: 7-day deficit vs need, hours / 3;                           weight 0.20
pub fn fatigue(days: &[DaySeries]) -> Value {
    let n = days.len();
    if n == 0 {
        return Value::Null;
    }
    let last7 = &days[n.saturating_sub(7)..];
    let base = &days[n.saturating_sub(37)..n.saturating_sub(7)];
    let recent: Vec<_> = last7.iter().filter_map(|d| d.ln_rmssd).collect();
    let hrv7 = mean(&recent).filter(|_| recent.len() >= 3);
    let hrv_base: Vec<f64> = base.iter().filter_map(|d| d.ln_rmssd).collect();
    let hrv_z = match (hrv7, mean(&hrv_base), std_sample(&hrv_base)) {
        (Some(h), Some(m), Some(sd)) if hrv_base.len() >= 5 => Some(-(h - m) / (0.5 * sd.max(0.05))),
        _ => None,
    };
    let rhr7 = mean(&last7.iter().filter_map(|d| d.rhr).collect::<Vec<_>>());
    let rhr_z = z(rhr7, &base.iter().filter_map(|d| d.rhr).collect::<Vec<_>>(), 1.5);
    let b = banister(&days.iter().map(|d| d.trimp).collect::<Vec<_>>());
    let (ctl, atl, tsb) = *b.last().unwrap();
    let load_z = (n >= 14 && ctl > 1.0).then(|| (atl / ctl - 1.0) / 0.3);
    let debt_h: f64 = last7.iter().filter_map(|d| d.asleep_min.map(|a| (d.need_min - a).max(0.0))).sum::<f64>() / 60.0;
    let debt_z = last7.iter().any(|d| d.asleep_min.is_some()).then(|| debt_h / 3.0 - 0.5);
    // CV of RMSSD in ms (Plews 2012), not of its logarithm (which would shrink it ~4x)
    let cv = {
        let v: Vec<f64> = last7.iter().filter_map(|d| d.ln_rmssd.map(f64::exp)).collect();
        (v.len() >= 5).then(|| round(100.0 * std_sample(&v).unwrap() / mean(&v).unwrap(), 1))
    };
    let mut out = composite(&[("hrv_7d_vs_swc", 0.35, hrv_z), ("rhr_7d", 0.20, rhr_z), ("acute_chronic_load", 0.25, load_z), ("sleep_debt", 0.20, debt_z)], 1.2, 0.0);
    if hrv_z.is_none() {
        // the 7-night window is compared with >= 5 HRV nights before it: ~12 nights in all
        out["score"] = Value::Null;
        out["baseline_nights"] = json!(hrv_base.len());
        out["baseline_needed"] = json!(5);
        out["reason"] = json!(format!("Référence VFC en cours : {}/5 nuits avant les 7 dernières", hrv_base.len().min(5)));
    }
    out["ln_rmssd_7d"] = json!(hrv7.map(|v| round(v, 3)));
    out["rmssd_cv_7d_pct"] = json!(cv);
    out["sleep_debt_7d_h"] = json!(round(debt_h, 1));
    out["banister"] = json!({"ctl": round(ctl, 1), "atl": round(atl, 1), "tsb": round(tsb, 1), "days": n,
        "calibration_days": BANISTER_CALIBRATION_DAYS, "calibrating": n < BANISTER_CALIBRATION_DAYS});
    out["method"] = json!("HRV 7-d mean vs SWC (Plews/Buchheit), RHR 7-d, Banister ATL/CTL, 7-d sleep debt; logistic");
    out
}

/// Recovery 0-100 for the last night (high = recovered).
///   ln RMSSD night vs previous 30 nights (0.30) + morning ln RMSSD (0.10), RHR (-, 0.20),
///   respiration (-, 0.05), sleep performance = asleep / need (0.15), heart-rate recovery after the
///   last workout vs personal (0.10), Banister form TSB / CTL (0.10).
pub fn recovery_v2(days: &[DaySeries]) -> Value {
    let n = days.len();
    if n == 0 {
        return Value::Null;
    }
    let today = &days[n - 1];
    let hist = &days[n.saturating_sub(31)..n - 1];
    let col = |f: fn(&DaySeries) -> Option<f64>| hist.iter().filter_map(f).collect::<Vec<_>>();
    let hrv = z(today.ln_rmssd, &col(|d| d.ln_rmssd), 0.05);
    let morning = z(today.morning_ln_rmssd, &col(|d| d.morning_ln_rmssd), 0.08);
    let rhr = z(today.rhr, &col(|d| d.rhr), 1.5).map(|v| -v);
    let resp = z(today.resp, &col(|d| d.resp), 0.4).map(|v| -v);
    let perf = today.asleep_min.map(|a| ((a / today.need_min).min(1.1) - 0.85) / 0.12);
    // latest heart-rate recovery of the last 7 days vs the sessions strictly before it
    let last = days.iter().enumerate().rev().take(7).find_map(|(i, d)| d.hrr60.map(|v| (i, v)));
    let hrr = last.and_then(|(i, v)| z(Some(v), &days[..i].iter().filter_map(|d| d.hrr60).collect::<Vec<_>>(), 3.0));
    let b = banister(&days.iter().map(|d| d.trimp).collect::<Vec<_>>());
    let (ctl, _, tsb) = *b.last().unwrap();
    let form = (n >= BANISTER_CALIBRATION_DAYS && ctl > 1.0).then(|| (tsb / ctl / 0.3).clamp(-3.0, 3.0));
    let mut out = composite(&[("hrv_night", 0.30, hrv), ("hrv_morning", 0.10, morning), ("resting_hr", 0.20, rhr), ("respiration", 0.05, resp),
        ("sleep_performance", 0.15, perf), ("hr_recovery_after_effort", 0.10, hrr), ("training_form", 0.10, form)], 1.6, 0.2);
    if hrv.is_none() {
        out["score"] = Value::Null;
        out["reason"] = json!(format!("Référence VFC en cours ({}/3 nuits)", col(|d| d.ln_rmssd).len()));
    }
    out["method"] = json!("z-scores vs personal baselines (HRV night + morning, RHR, respiration), sleep performance, HRR, Banister form; logistic, Z=0 -> 58");
    out
}

/// Integrated recovery ("readiness") 0-100 for today, the score that drives the training plan.
///
/// Each signal is a z-score against the person's own history (never population norms):
///   autonomic   ln RMSSD tonight vs previous <= 30 nights (0.22) and its 7-night rolling mean vs
///               the same baseline (0.13): day-to-day HRV is noisy, the rolling mean is what HRV-
///               guided training acts on (Plews 2012/2013, Kiviniemi 2007, Javaloyes 2019);
///               resting HR, inverted (0.13; Buchheit 2014)
///   sleep       duration vs need (0.12) and sleep quality score (0.08) (Fullagar 2015, Mah 2011),
///               7-night sleep debt (0.05; Van Dongen 2003, Belenky 2003)
///   load        residual load of the last 48 h vs the personal daily mean, blended with the
///               Banister balance once calibrated (0.12; Banister 1991, Busso 2003)
///   other       respiration (0.04) and skin temperature (0.03) above baseline, heart-rate
///               recovery after the latest effort (0.03; Lamberts 2011, Daanen 2012)
///   subjective  morning energy + legs (0.15 when given; Saw 2016: self-report is at least as
///               sensitive as objective markers; Hooper & Mackinnon 1995)
/// Weighted mean of the available z (renormalised), logistic k = 1.6 with z = 0 -> 62.
/// Caps (safety first): illness signals "alert" -> 33, "watch" -> 60; < 5 h of sleep -> 50;
/// HRV <= -2 SD together with resting HR >= +1 SD -> 40.
pub fn recovery_v3(days: &[DaySeries], early_warning_level: Option<&str>) -> Value {
    recovery_v3_with(days, early_warning_level, &RecoveryWeights::default())
}

/// Literature weights of recovery-v3, in order. "vascular" starts at 0 (shadow: computed and shown,
/// not counted) until the person's own data show it adds to HRV (see `recovery_validation`).
pub const RECOVERY_WEIGHTS: [(&str, f64); 12] = [
    ("hrv_night", 0.22), ("hrv_7d", 0.13), ("resting_hr", 0.13), ("sleep_duration", 0.12), ("sleep_quality", 0.08),
    ("sleep_debt", 0.05), ("residual_load", 0.12), ("respiration", 0.04), ("skin_temp", 0.03), ("hr_recovery", 0.03),
    ("subjective", 0.15), ("vascular", 0.0),
];
/// weight of the vascular component once promoted
pub const VASCULAR_PROMOTED_WEIGHT: f64 = 0.04;

/// Weights actually used: literature weights times the personal multipliers (bounded 0.5-1.5).
#[derive(Debug, Clone)]
pub struct RecoveryWeights {
    pub multiplier: std::collections::HashMap<&'static str, f64>,
    pub vascular: f64,
}

impl Default for RecoveryWeights {
    fn default() -> Self {
        RecoveryWeights { multiplier: Default::default(), vascular: 0.0 }
    }
}

impl RecoveryWeights {
    fn weight(&self, name: &str, base: f64) -> f64 {
        if name == "vascular" {
            return self.vascular;
        }
        base * self.multiplier.get(name).copied().unwrap_or(1.0)
    }
}

/// The z of each recovery-v3 component for the last day, before weighting.
pub struct RecoveryParts {
    pub z: Vec<(&'static str, Option<f64>)>,
    hrv: Option<f64>,
    rhr: Option<f64>,
    base_hrv_len: usize,
    debt_h: f64,
    load48: Option<f64>,
}

pub fn recovery_parts(days: &[DaySeries]) -> Option<RecoveryParts> {
    let n = days.len();
    if n == 0 {
        return None;
    }
    let today = &days[n - 1];
    let hist = &days[n.saturating_sub(31)..n - 1];
    let col = |f: fn(&DaySeries) -> Option<f64>| hist.iter().filter_map(f).collect::<Vec<_>>();
    let base_hrv = col(|d| d.ln_rmssd);
    let hrv = zr(today.ln_rmssd, &base_hrv, 0.05);
    // 7-night rolling mean (including tonight) vs the nights before that window
    let roll: Vec<f64> = days[n.saturating_sub(7)..].iter().filter_map(|d| d.ln_rmssd).collect();
    let before: Vec<f64> = days[n.saturating_sub(37)..n.saturating_sub(7)].iter().filter_map(|d| d.ln_rmssd).collect();
    // A cold start cannot use the test window as its own baseline.
    let hrv7 = if roll.len() >= 3 && before.len() >= 5 { zr(mean(&roll), &before, 0.05) } else { None };
    let rhr = zr(today.rhr, &col(|d| d.rhr), 1.5).map(|v| -v);
    let resp = zr(today.resp, &col(|d| d.resp), 0.4).map(|v| -v.max(0.0));
    let skin = zr(today.skin, &col(|d| d.skin), 0.2).map(|v| -(v - 0.5).max(0.0));
    let perf = today.asleep_min.map(|a| ((a / today.need_min).min(1.1) - 0.90) / 0.10);
    // sleep quality without its duration part (continuity, regularity, architecture), against the
    // athlete's own nights: duration already has its component
    let quality = zr(today.sleep_score, &col(|d| d.sleep_score), 5.0).or(today.sleep_score.map(|s| (s - 75.0) / 12.0));
    let last7 = &days[n.saturating_sub(7)..];
    let debt_h: f64 = last7.iter().filter_map(|d| d.asleep_min.map(|a| (d.need_min - a).max(0.0))).sum::<f64>() / 60.0;
    let nights = last7.iter().filter(|d| d.asleep_min.is_some()).count();
    // An incomplete week establishes a lower bound, never a freshness bonus.
    let debt = (nights >= 3).then(|| (0.5 - debt_h / 3.0).min(if nights == 7 { 0.5 } else { 0.0 }));
    // load of yesterday + half of the day before (today's own load comes after the morning score)
    let history = &days[..n - 1];
    let load48 = match history {
        [.., a, b] if !a.load_missing && !b.load_missing => Some(b.trimp + 0.5 * a.trimp),
        _ => None,
    };
    let trimps: Vec<_> = history.iter().rev().take_while(|d| !d.load_missing).map(|d| d.trimp).collect();
    let daily_mean = mean(&trimps[..trimps.len().min(28)]).unwrap_or(0.0);
    let residual = load48.filter(|_| trimps.len() >= 7 && daily_mean > 5.0)
        .map(|l| (-(l / (1.5 * daily_mean) - 1.0) / 0.5).clamp(-3.0, 3.0));
    let form = if trimps.len() >= BANISTER_CALIBRATION_DAYS {
        banister(&trimps.into_iter().rev().collect::<Vec<_>>()).last()
            .filter(|(ctl, _, _)| *ctl > 1.0).map(|(ctl, _, tsb)| (tsb / ctl / 0.3).clamp(-3.0, 3.0))
    } else { None };
    let load = match (residual, form) {
        (Some(r), Some(f)) => Some(0.6 * r + 0.4 * f),
        (r, f) => r.or(f),
    };
    // A run after today's wake-up cannot change the morning score or its training label.
    let last = history.iter().enumerate().rev().take(7).find_map(|(i, d)| d.hrr60.map(|v| (i, v)));
    let hrr = last.and_then(|(i, v)| zr(Some(v), &days[i.saturating_sub(42)..i].iter().filter_map(|d| d.hrr60).collect::<Vec<_>>(), 3.0));
    let subjective = match (today.energy, today.legs) {
        (Some(e), Some(l)) => Some(((e - 3.0) + (l - 3.0)) / 2.0 * 1.2),
        (Some(x), None) | (None, Some(x)) => Some((x - 3.0) * 1.2),
        _ => None,
    };
    let z = vec![
        ("hrv_night", hrv), ("hrv_7d", hrv7), ("resting_hr", rhr), ("sleep_duration", perf), ("sleep_quality", quality),
        ("sleep_debt", debt), ("residual_load", load), ("respiration", resp), ("skin_temp", skin), ("hr_recovery", hrr),
        ("subjective", subjective), ("vascular", today.vascular.map(|v| v.clamp(-3.0, 3.0))),
    ];
    Some(RecoveryParts { z, hrv, rhr, base_hrv_len: base_hrv.len(), debt_h, load48 })
}

/// Integrated recovery with explicit weights (see `recovery_v3`).
pub fn recovery_v3_with(days: &[DaySeries], early_warning_level: Option<&str>, weights: &RecoveryWeights) -> Value {
    let Some(rp) = recovery_parts(days) else { return Value::Null };
    let today = &days[days.len() - 1];
    let parts: Vec<(&str, f64, Option<f64>)> = rp.z.iter().zip(RECOVERY_WEIGHTS.iter()).map(|((name, v), (_, w))| (*name, weights.weight(name, *w), *v)).collect();
    let (hrv, rhr, debt_h, load48) = (rp.hrv, rp.rhr, rp.debt_h, rp.load48);
    let subjective = rp.z.iter().find(|p| p.0 == "subjective").and_then(|p| p.1);
    let wsum: f64 = parts.iter().filter(|p| p.2.is_some()).map(|p| p.1).sum();
    let total: f64 = parts.iter().map(|p| p.1).sum();
    if today.ln_rmssd.is_none() {
        return json!({"score": null, "reason": "VFC de la nuit indisponible", "method": "recovery-v3"});
    }
    if wsum < 0.3 && hrv.is_some() {
        return json!({"score": null, "reason": "Signaux insuffisants pour le score", "method": "recovery-v3"});
    }
    if hrv.is_none() {
        return json!({"score": null, "reason": format!("Référence VFC en cours ({}/3 nuits)", rp.base_hrv_len.min(3)), "method": "recovery-v3"});
    }
    let zc: f64 = parts.iter().filter_map(|p| p.2.map(|v| p.1 * v.clamp(-3.0, 3.0))).sum::<f64>() / wsum;
    let mut score = logistic(zc + 0.3, 1.6);
    let mut caps: Vec<Value> = Vec::new();
    let mut cap = |limit: f64, why: &str, score: &mut f64| {
        if *score > limit {
            *score = limit;
            caps.push(json!({"cap": limit, "reason": why}));
        }
    };
    match early_warning_level {
        Some("alert") => cap(33.0, "signaux de maladie (température, pouls, VFC)", &mut score),
        Some("watch") => cap(60.0, "deux signaux de santé décalés", &mut score),
        _ => {}
    }
    if today.asleep_min.is_some_and(|a| a < 300.0) {
        cap(50.0, "moins de 5 h de sommeil", &mut score);
    }
    if hrv.is_some_and(|v| v <= -2.0) && rhr.is_some_and(|v| v <= -1.0) {
        cap(40.0, "VFC effondrée et pouls élevé", &mut score);
    }
    let score = score.round();
    let comp: serde_json::Map<String, Value> = parts.iter().map(|(name, w, v)| {
        (name.to_string(), json!({"weight": round(*w, 3), "effective_weight": if v.is_some() {round(w / wsum, 4)} else {0.0}, "z": v.map(|x| round(x, 2)), "contribution": v.map(|x| round(w / wsum * x.clamp(-3.0, 3.0), 3)), "shadow": *w == 0.0}))
    }).collect();
    // the three signals that move the score most, as plain words
    let label = |k: &str| match k {
        "hrv_night" => "VFC de la nuit", "hrv_7d" => "VFC sur 7 nuits", "resting_hr" => "pouls au repos",
        "sleep_duration" => "durée de sommeil", "sleep_quality" => "qualité du sommeil", "sleep_debt" => "dette de sommeil",
        "residual_load" => "charge des 48 dernières heures", "respiration" => "respiration", "skin_temp" => "température",
        "hr_recovery" => "récupération cardiaque", "vascular" => "souplesse des artères", _ => "ressenti du matin",
    };
    let mut ranked: Vec<(&str, f64)> = parts.iter().filter(|p| p.1 > 0.0).filter_map(|p| p.2.map(|v| (p.0, p.1 / wsum * v.clamp(-3.0, 3.0)))).collect();
    ranked.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
    let drivers: Vec<Value> = ranked.iter().filter(|r| r.1.abs() >= 0.03).take(3).map(|(k, c)| json!({"id": k, "label": label(k), "effect": if *c > 0.0 { "up" } else { "down" }, "contribution": round(*c, 3)})).collect();
    json!({
        "score": score,
        "composite_z": round(zc, 2),
        "band": if score >= 67.0 { "green" } else if score >= 34.0 { "yellow" } else { "red" },
        "components": comp,
        "drivers": drivers,
        "caps": caps,
        "confidence": round(wsum / total, 2),
        "subjective_given": subjective.is_some(),
        "sleep_debt_7d_h": round(debt_h, 1),
        "load_48h": load48.map(|v| round(v, 1)),
        "checkin": {"energy": today.energy, "legs": today.legs},
        "baseline_hrv_nights": rp.base_hrv_len,
        "hrv_nights_7d": days.iter().rev().take(7).filter(|d| d.ln_rmssd.is_some()).count(),
        "sleep_nights_7d": days.iter().rev().take(7).filter(|d| d.asleep_min.is_some()).count(),
        "personal_weights": !weights.multiplier.is_empty(),
        "method": "recovery-v3: robust z vs personal baselines (HRV night + 7-night mean, RHR, sleep, debt, residual load, resp, skin, HRR, check-in; vascular in shadow until validated); logistic k=1.6, z=0 -> 62; safety caps",
    })
}

fn pearson(pairs: &[(f64, f64)]) -> Option<f64> {
    let n = pairs.len();
    if n < 5 {
        return None;
    }
    let nf = n as f64;
    let (mx, my) = (pairs.iter().map(|p| p.0).sum::<f64>() / nf, pairs.iter().map(|p| p.1).sum::<f64>() / nf);
    let sxy: f64 = pairs.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = pairs.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let syy: f64 = pairs.iter().map(|p| (p.1 - my).powi(2)).sum();
    (sxx > 1e-12 && syy > 1e-12).then(|| sxy / (sxx * syy).sqrt())
}

/// Days of paired data before any personal weight moves.
pub const VALIDATION_MIN_DAYS: usize = 30;

/// Compare frozen objective composites against later check-ins. Exclude the subjective
/// component from BOTH predictors; the criterion would otherwise predict itself.
fn objective_z(row: &[(&str, Option<f64>)], weights: &RecoveryWeights) -> Option<f64> {
    let (mut sum, mut mass) = (0.0, 0.0);
    for &(key, base) in &RECOVERY_WEIGHTS {
        if key == "subjective" { continue }
        if let Some(z) = row.iter().find(|p| p.0 == key).and_then(|p| p.1) {
            let w = weights.weight(key, base);
            sum += w * z.clamp(-3.0, 3.0);
            mass += w;
        }
    }
    (mass > 0.0).then(|| sum / mass)
}

const HOLDOUT: usize = 10;
const MIN_GAIN: f64 = 0.02;

/// Each invocation sees only days strictly before the prediction. Reserve the latest ten
/// eligible check-ins for model selection. This is a gate, not an unbiased test of efficacy.
pub fn recovery_validation(parts: &[Vec<(&'static str, Option<f64>)>], days: &[DaySeries]) -> (RecoveryWeights, Value) {
    let crit: Vec<Option<f64>> = days.iter().zip(parts).map(|(d, row)| {
        if d.asleep_min.is_none() || !row.iter().any(|p| p.0 == "hrv_night" && p.1.is_some()) { return None }
        match (d.energy, d.legs) {
            (Some(e), Some(l)) => Some((e + l) / 2.0),
            (Some(x), None) | (None, Some(x)) => Some(x),
            _ => None,
        }
    }).collect();
    let eligible: Vec<_> = (0..crit.len()).filter(|&i| crit[i].is_some()).collect();
    let split = eligible.len().checked_sub(HOLDOUT).map_or(0, |k| eligible[k]);
    let train = &parts[..split];
    let mut weights = RecoveryWeights::default();
    let mut rows = serde_json::Map::new();
    let get = |i: usize, name: &str| parts[i].iter().find(|p| p.0 == name).and_then(|p| p.1);
    for (name, _) in RECOVERY_WEIGHTS.iter().filter(|w| w.0 != "subjective") {
        let pairs: Vec<(f64, f64)> = (0..train.len()).filter_map(|i| Some((get(i, name)?, crit[i]?))).collect();
        let r = pearson(&pairs);
        let n = pairs.len();
        let mult = match r {
            Some(r) if n >= VALIDATION_MIN_DAYS && *name != "vascular" => (1.0 + 2.0 * r * n as f64 / (n as f64 + 60.0)).clamp(0.5, 1.5),
            _ => 1.0,
        };
        if mult != 1.0 {
            weights.multiplier.insert(name, mult);
        }
        rows.insert(name.to_string(), json!({"days": n, "r": r.map(|v| round(v, 2)), "candidate_multiplier": round(mult, 2)}));
    }
    // vascular: does it add to the night HRV?
    let trip: Vec<(f64, f64, f64)> = (0..train.len()).filter_map(|i| Some((get(i, "vascular")?, crit[i]?, get(i, "hrv_night")?))).collect();
    let partial = {
        let rxy = pearson(&trip.iter().map(|t| (t.0, t.1)).collect::<Vec<_>>());
        let rxz = pearson(&trip.iter().map(|t| (t.0, t.2)).collect::<Vec<_>>());
        let ryz = pearson(&trip.iter().map(|t| (t.1, t.2)).collect::<Vec<_>>());
        match (rxy, rxz, ryz) {
            (Some(a), Some(b), Some(c)) if (1.0 - b * b) * (1.0 - c * c) > 1e-9 => Some((a - b * c) / ((1.0 - b * b) * (1.0 - c * c)).sqrt()),
            _ => None,
        }
    };
    let defaults = RecoveryWeights::default();
    let evaluate = |w: &RecoveryWeights| {
        let pairs: Vec<_> = (split..crit.len()).filter_map(|i| Some((objective_z(&parts[i], w)?, crit[i]?))).collect();
        if pairs.len() == HOLDOUT { pearson(&pairs) } else { None }
    };
    let improves = |r: Option<f64>, baseline: Option<f64>| {
        r.zip(baseline).is_some_and(|(r, b)| r > 0.0 && r >= b + MIN_GAIN)
    };
    let baseline = evaluate(&defaults);
    let candidate = evaluate(&weights);
    if !improves(candidate, baseline) { weights = defaults; }
    // Require incremental benefit over the selected model, with observed pulse shape
    // on every validation morning. Partial correlation in the fit sample is insufficient.
    let mut plus = weights.clone();
    plus.vascular = VASCULAR_PROMOTED_WEIGHT;
    let vascular_r = evaluate(&plus);
    let promoted = trip.len() >= VALIDATION_MIN_DAYS && partial.is_some_and(|p| p >= 0.30)
        && (split..crit.len()).filter(|&i| crit[i].is_some() && get(i, "vascular").is_some()).count() == HOLDOUT
        && improves(vascular_r, evaluate(&weights));
    if promoted { weights = plus; }
    for (name, row) in &mut rows {
        row["multiplier"] = json!(round(weights.multiplier.get(name.as_str()).copied().unwrap_or(1.0), 2));
    }
    let report = json!({
        "criterion": "check-in du matin (énergie + jambes)",
        "min_days": VALIDATION_MIN_DAYS,
        "components": rows,
        "validation": {"eligible": eligible.len(), "train": eligible.len().saturating_sub(HOLDOUT),
            "holdout": eligible.len().min(HOLDOUT), "required": HOLDOUT, "min_gain": MIN_GAIN,
            "default_r": baseline, "candidate_r": candidate, "selected_r": evaluate(&weights),
            "subjective_excluded": true},
        "vascular": {"days": trip.len(), "partial_r_given_hrv": partial.map(|v| round(v, 2)), "promoted": promoted, "weight": weights.vascular, "threshold": 0.30},
    });
    (weights, report)
}

/// Early warning of illness or overreaching from the last night vs the previous <= 30 nights
/// (cf. Mishra 2020 RHR, Smarr 2020 temperature, Radin 2020): skin temp up, RHR up, HRV down,
/// respiration up, SpO2 down. Level: none / watch (>= 2 signals) / alert (>= 3, or temp + RHR).
pub fn early_warning(days: &[DaySeries], fatigue_score: Option<f64>) -> Value {
    let n = days.len();
    if n < 5 {
        return json!({"level": "calibrating", "nights_needed": 5usize.saturating_sub(n)});
    }
    let t = &days[n - 1];
    let hist = &days[n.saturating_sub(31)..n - 1];
    let col = |f: fn(&DaySeries) -> Option<f64>| hist.iter().filter_map(f).collect::<Vec<_>>();
    let dev = |v: Option<f64>, h: Vec<f64>, floor: f64| -> Option<(f64, f64)> {
        let (m, v) = (mean(&h)?, v?);
        (h.len() >= 4).then(|| (v - m, (v - m) / std_sample(&h).unwrap_or(0.0).max(floor)))
    };
    let mut signals = Vec::new();
    if let Some((d, zz)) = dev(t.skin, col(|d| d.skin), 0.2) { if d >= 0.5 && zz >= 1.5 { signals.push(json!({"signal": "skin_temp_up", "delta_c": round(d, 2)})); } }
    if let Some((d, zz)) = dev(t.rhr, col(|d| d.rhr), 1.5) { if d >= 3.0 && zz >= 1.5 { signals.push(json!({"signal": "resting_hr_up", "delta_bpm": round(d, 1)})); } }
    if let Some((d, zz)) = dev(t.ln_rmssd, col(|d| d.ln_rmssd), 0.08) { if zz <= -1.5 { signals.push(json!({"signal": "hrv_down", "delta_ln": round(d, 3)})); } }
    if let Some((d, zz)) = dev(t.resp, col(|d| d.resp), 0.4) { if d >= 1.0 && zz >= 1.5 { signals.push(json!({"signal": "respiration_up", "delta_rpm": round(d, 1)})); } }
    // Experimental pulse shape cannot turn a single deviation into a health veto.
    let vascular_support = !signals.is_empty() && t.vascular.is_some_and(|v| v <= -1.5);
    // The R18 byte is decoded but unvalidated. Retain the observation for review.
    let optical_delta = dev(t.spo2, col(|d| d.spo2), 0.5).map(|(d, _)| round(d, 1));
    let names: Vec<&str> = signals.iter().filter_map(|s| s["signal"].as_str()).collect();
    let temp_rhr = names.contains(&"skin_temp_up") && names.contains(&"resting_hr_up");
    let level = if signals.len() >= 3 || temp_rhr { "alert" } else if signals.len() >= 2 { "watch" } else { "none" };
    // overreaching: fatigued + HRV suppressed 3 nights in a row
    let suppressed = days[n.saturating_sub(3)..].iter().all(|d| match (d.ln_rmssd, mean(&col(|x| x.ln_rmssd)), std_sample(&col(|x| x.ln_rmssd))) {
        (Some(v), Some(m), Some(sd)) => v < m - 0.5 * sd.max(0.05),
        _ => false,
    });
    json!({
        "level": level,
        "signals": signals,
        "experimental_spo2_delta_pct": optical_delta, "experimental_vascular_support": vascular_support,
        "overreaching_suspected": suppressed && fatigue_score.is_some_and(|f| f >= 65.0),
        "method": "last night vs previous nights: temp >= +0.5 C, RHR >= +3 bpm, ln RMSSD <= -1.5 SD, resp >= +1 rpm; vascular and oxygen signals descriptive only",
    })
}

/// Workout type from its own data (no pretrained HAR model can use 1 Hz summaries):
/// steps/min and cadence separate walking / running; elevated HR with few steps and moderate
/// sustained motion suggests cycling / rowing; intermittent high motion with few steps, strength.
pub fn workout_type(steps_per_min: f64, cadence_spm: Option<f64>, dyn_mean: f64, dyn_cv: f64, hr_pct_reserve: f64) -> &'static str {
    let cad = cadence_spm.unwrap_or(0.0);
    if steps_per_min >= 120.0 || cad >= 145.0 && steps_per_min >= 80.0 {
        "course"
    } else if steps_per_min >= 60.0 {
        if cad >= 115.0 || hr_pct_reserve >= 0.5 { "marche rapide" } else { "marche" }
    } else if steps_per_min < 15.0 && dyn_mean >= 0.05 && dyn_cv < 1.0 && hr_pct_reserve >= 0.4 {
        "vélo / rameur"
    } else if steps_per_min < 25.0 && dyn_cv >= 1.0 && hr_pct_reserve >= 0.3 {
        "renforcement"
    } else {
        "autre effort"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wake_hrv_widens_its_window_when_beats_are_sparse() {
        // 30 min before waking at t = 1800: a 12-s run of R-R every 2 min (5 runs, 55 differences
        // in the last 10 min)
        let s: Vec<S1> = (0..=1800)
            .map(|t| S1 { ts: t, hr: 60.0, rr: if t % 120 < 12 { vec![if t % 2 == 0 { 1000.0 } else { 1040.0 }] } else { vec![] }, sleep: true, ..Default::default() })
            .collect();
        let v = morning_hrv(&s, 1800);
        assert_eq!(v["available"], true, "{v}");
        assert!(v["window_min"].as_i64().unwrap() > 10, "{v}");
        // dense beats: the standard 10 min
        let dense: Vec<S1> = (0..=1800).map(|t| S1 { ts: t, hr: 60.0, rr: vec![if t % 2 == 0 { 1000.0 } else { 1040.0 }], sleep: true, ..Default::default() }).collect();
        assert_eq!(morning_hrv(&dense, 1800)["window_min"], 10);
    }

    use super::*;
    use std::f64::consts::PI;

    fn night(f_resp: f64, amp: f64, n: usize) -> Vec<S1> {
        (0..n).map(|t| {
            let rr = 1000.0 + amp * (2.0 * PI * f_resp * t as f64).sin();
            S1 { ts: 1_000_000 + t as i64, hr: 60_000.0 / rr, rr: vec![rr], sleep: true, grav: Some([0.0, 0.6, -0.8]), dyn_g: Some(0.005), ..Default::default() }
        }).collect()
    }

    #[test]
    fn spectral_gap_policy_rejects_long_gaps_and_edge_extrapolation() {
        let mut w = vec![1000.0; 300];
        for v in &mut w[100..130] { *v = f64::NAN; }
        assert!(filled(&w, 0.8).is_none());
        let mut w = vec![1000.0; 300];
        for v in &mut w[..20] { *v = f64::NAN; }
        assert!(filled(&w, 0.8).is_none());
        let mut w = vec![1000.0; 300];
        for v in &mut w[..5] { *v = f64::NAN; }
        for v in &mut w[50..60] { *v = f64::NAN; }
        assert!(filled(&w, 0.8).is_some());
    }

    #[test]
    fn spot_oximetry_never_produces_screening_score() {
        let result = respiratory_disturbance(&[(0, 99.0), (1200, 90.0)], 20, 1.0, &Value::Null);
        assert!(result["index_0_100"].is_null());
        assert_eq!(result["odi_available"], false);
        assert_eq!(result["desat_windows"], 1);
    }

    #[test]
    fn spectral_places_rsa_in_hf_and_cpc_reads_stable() {
        let s = night(0.25, 40.0, 1800);
        let w = spectral(&s, 300, 150);
        assert!(!w.is_empty());
        assert!(w[0].hf > 10.0 * w[0].lf, "{:?}", w[0]);
        let c = cpc(&s);
        assert!(c.iter().all(|x| x.1 == "stable"), "{c:?}");
        let (_, b) = breathing(&s);
        assert!((b["rate_sd_rpm"].as_f64().unwrap()) < 0.5);
    }

    #[test]
    fn slow_oscillation_is_unstable_coupling() {
        let s = night(0.05, 40.0, 1800);
        assert!(cpc(&s).iter().all(|x| x.1 == "unstable"));
    }

    #[test]
    fn cosinor_recovers_phase() {
        let pts: Vec<(f64, f64)> = (0..48).map(|h| (h as f64, 33.0 + 0.8 * (2.0 * PI * (h as f64 - 4.0) / 24.0).cos())).collect();
        let (m, a, phi) = cosinor(&pts).unwrap();
        assert!((m - 33.0).abs() < 1e-6 && (a - 0.8).abs() < 1e-6 && (phi - 4.0).abs() < 1e-6);
    }

    #[test]
    fn indices_need_history_and_react() {
        let mut days: Vec<DaySeries> = (0..20).map(|i| DaySeries { ln_rmssd: Some(4.0 + 0.02 * ((i % 3) as f64)), rhr: Some(50.0 + (i % 2) as f64), resp: Some(15.0), skin: Some(33.0 + 0.05 * (i % 2) as f64), spo2: Some(98.0), asleep_min: Some(470.0), need_min: 480.0, trimp: 40.0, ..Default::default() }).collect();
        let base = recovery_v2(&days);
        assert!(base["score"].as_f64().unwrap() > 40.0);
        days.push(DaySeries { ln_rmssd: Some(3.6), rhr: Some(57.0), resp: Some(17.0), skin: Some(34.0), spo2: Some(95.0), asleep_min: Some(300.0), need_min: 480.0, trimp: 40.0, ..Default::default() });
        let bad = recovery_v2(&days);
        assert!(bad["score"].as_f64().unwrap() < base["score"].as_f64().unwrap() - 20.0, "{bad}");
        let w = early_warning(&days, None);
        assert_eq!(w["level"], "alert", "{w}");
        assert!(fatigue(&days)["score"].as_f64().is_some());
        assert_eq!(vo2max_uth(190.0, 50.0), Some(58.1));
    }

    #[test]
    fn workout_types() {
        assert_eq!(workout_type(160.0, Some(165.0), 0.6, 0.4, 0.7), "course");
        assert_eq!(workout_type(5.0, None, 0.12, 0.5, 0.6), "vélo / rameur");
        assert_eq!(workout_type(100.0, Some(105.0), 0.2, 0.5, 0.3), "marche");
    }

    #[test]
    fn banister_seeded_short_history_is_not_overloaded() {
        // Steady training from day one: balance stays near zero instead of a deep negative TSB.
        let b = banister(&[40.0, 0.0, 80.0, 30.0, 0.0]);
        let (ctl, atl, tsb) = *b.last().unwrap();
        assert!(ctl > 25.0 && atl > 20.0, "seeded: ctl {ctl} atl {atl}");
        assert!(tsb.abs() < 10.0, "tsb {tsb}");
        // Constant load: perfectly balanced.
        assert!(banister(&[50.0; 10]).iter().all(|&(_, _, t)| t.abs() < 1e-9));
    }

    #[test]
    fn recovery_v3_is_personal_capped_and_uses_the_check_in() {
        let base = |i: usize| DaySeries { ln_rmssd: Some(3.9 + 0.03 * ((i % 4) as f64)), rhr: Some(45.0 + (i % 3) as f64 * 0.5), resp: Some(15.5), skin: Some(33.5),
            asleep_min: Some(460.0), need_min: 480.0, trimp: 80.0, sleep_score: Some(80.0), ..Default::default() };
        let mut days: Vec<DaySeries> = (0..25).map(base).collect();
        let normal = recovery_v3(&days, Some("none"));
        let s0 = normal["score"].as_f64().unwrap();
        assert!((50.0..=75.0).contains(&s0), "{normal}");
        // good check-in lifts it, heavy legs lower it
        days.last_mut().unwrap().energy = Some(5.0);
        days.last_mut().unwrap().legs = Some(5.0);
        assert!(recovery_v3(&days, None)["score"].as_f64().unwrap() > s0 + 5.0);
        days.last_mut().unwrap().legs = Some(1.0);
        days.last_mut().unwrap().energy = Some(1.0);
        assert!(recovery_v3(&days, None)["score"].as_f64().unwrap() < s0 - 5.0);
        // illness signals cap the score whatever the HRV says
        days.last_mut().unwrap().energy = None;
        days.last_mut().unwrap().legs = None;
        days.last_mut().unwrap().ln_rmssd = Some(4.3);
        let r = recovery_v3(&days, Some("alert"));
        assert_eq!(r["score"], 33.0, "{r}");
        assert_eq!(r["caps"][0]["cap"], 33.0);
        // under 5 h of sleep: at most 50
        days.last_mut().unwrap().asleep_min = Some(280.0);
        assert!(recovery_v3(&days, None)["score"].as_f64().unwrap() <= 50.0);
        // no history: no score
        assert!(recovery_v3(&days[..2], None)["score"].is_null());
    }


    #[test]
    fn recovery_obeys_the_morning_cutoff_and_distinguishes_nonwear() {
        let mut days: Vec<_> = (0..37).map(|i| DaySeries {
            ln_rmssd: Some(4.0), rhr: Some(50.0), asleep_min: Some(460.0), need_min: 480.0,
            trimp: 60.0, hrr60: Some(30.0 + (i % 3) as f64), ..Default::default()
        }).collect();
        let am = recovery_v3(&days, None);
        assert!(am["components"]["hr_recovery"]["z"].is_number());
        days[36].hrr60 = Some(5.0);
        days[36].trimp = 400.0;
        assert_eq!(am, recovery_v3(&days, None));
        days[35].load_missing = true;
        let sparse = recovery_v3(&days, None);
        assert!(sparse["load_48h"].is_null());
        assert_eq!(sparse["components"]["residual_load"]["effective_weight"], 0.0);
        assert!(recovery_v3(&days[..11], None)["components"]["hrv_7d"]["z"].is_null());
        assert!(recovery_v3(&days[..12], None)["components"]["hrv_7d"]["z"].is_number());
    }

    #[test]
    fn selection_uses_later_mornings_and_never_uses_the_label_as_input() {
        let mut days = Vec::new();
        let mut rows = Vec::new();
        for i in 0..50 {
            let z = (i % 5) as f64 - 2.0;
            days.push(DaySeries { energy: Some(3.0 + z), asleep_min: Some(450.0), ..Default::default() });
            rows.push(vec![("hrv_night", Some(z)), ("resting_hr", Some((i % 3) as f64 - 1.0)), ("subjective", Some(-z))]);
        }
        let (w, report) = recovery_validation(&rows, &days);
        assert!(!w.multiplier.is_empty(), "{report}");
        for row in &mut rows { row[2].1 = None; }
        assert_eq!(recovery_validation(&rows, &days).1, report);
        for d in &mut days[40..] { d.energy = d.energy.map(|e| 6.0 - e); }
        assert!(recovery_validation(&rows, &days).0.multiplier.is_empty());
    }

    #[test]
    fn vascular_is_shadow_until_validated_then_counts() {
        let base = |i: usize| DaySeries { ln_rmssd: Some(3.9 + 0.03 * ((i % 4) as f64)), rhr: Some(45.0 + (i % 3) as f64 * 0.5), resp: Some(15.5), skin: Some(33.5),
            asleep_min: Some(460.0), need_min: 480.0, trimp: 80.0, sleep_score: Some(80.0), ..Default::default() };
        let mut days: Vec<DaySeries> = (0..40).map(base).collect();
        let s0 = recovery_v3(&days, None)["score"].as_f64().unwrap();
        days.last_mut().unwrap().vascular = Some(-2.5);
        let shadow = recovery_v3(&days, None);
        assert_eq!(shadow["score"].as_f64().unwrap(), s0, "shadow must not move the score");
        assert_eq!(shadow["components"]["vascular"]["shadow"], true);
        // 60 days where the check-in follows the vascular z but not the HRV: promoted
        let mut hist: Vec<DaySeries> = (0..60).map(|i| {
            let mut d = base(i);
            let v = ((i * 7) % 5) as f64 - 2.0;
            d.vascular = Some(v);
            d.energy = Some(3.0 + v * 0.8);
            d.legs = Some(3.0 + v * 0.6);
            d
        }).collect();
        let parts: Vec<_> = (0..hist.len()).map(|i| recovery_parts(&hist[..=i]).unwrap().z).collect();
        let (w, report) = recovery_validation(&parts, &hist);
        assert_eq!(report["vascular"]["promoted"], true, "{report}");
        assert_eq!(w.vascular, VASCULAR_PROMOTED_WEIGHT);
        let mut reversed = hist.clone();
        for day in &mut reversed[50..] {
            day.energy = day.energy.map(|e| 6.0 - e);
            day.legs = day.legs.map(|l| 6.0 - l);
        }
        let (rejected, _) = recovery_validation(&parts, &reversed);
        assert_eq!(rejected.vascular, 0.0);
        hist.last_mut().unwrap().vascular = Some(-2.5);
        hist.last_mut().unwrap().energy = None;
        hist.last_mut().unwrap().legs = None;
        let off = recovery_v3(&hist, None)["score"].as_f64().unwrap();
        let on = recovery_v3_with(&hist, None, &w)["score"].as_f64().unwrap();
        assert!(on < off, "{on} {off}");
        // too few days: nothing moves
        let (w10, _) = recovery_validation(&parts[..10], &hist[..10]);
        assert!(w10.multiplier.is_empty() && w10.vascular == 0.0);
    }

    #[test]
    fn robust_baseline_ignores_one_bad_night() {
        let base = |i: usize| DaySeries { ln_rmssd: Some(4.0 + 0.04 * ((i % 3) as f64 - 1.0)), rhr: Some(48.0), resp: Some(15.0), asleep_min: Some(470.0), need_min: 480.0, trimp: 50.0, ..Default::default() };
        let mut clean: Vec<DaySeries> = (0..20).map(base).collect();
        let mut spoiled = clean.clone();
        spoiled[10].ln_rmssd = Some(2.5); // one aberrant night in the reference
        clean.push(DaySeries { ln_rmssd: Some(3.92), ..base(0) });
        spoiled.push(DaySeries { ln_rmssd: Some(3.92), ..base(0) });
        let a = recovery_v3(&clean, None)["components"]["hrv_night"]["z"].as_f64().unwrap();
        let b = recovery_v3(&spoiled, None)["components"]["hrv_night"]["z"].as_f64().unwrap();
        assert!((a - b).abs() < 0.3, "{a} {b}");
    }

    #[test]
    fn vascular_is_descriptive_even_with_another_signal() {
        let base = |i: usize| DaySeries { ln_rmssd: Some(4.0 + 0.02 * ((i % 3) as f64)), rhr: Some(50.0 + (i % 2) as f64), resp: Some(15.0), skin: Some(33.0 + 0.05 * (i % 2) as f64), asleep_min: Some(470.0), need_min: 480.0, trimp: 40.0, ..Default::default() };
        let mut days: Vec<DaySeries> = (0..20).map(base).collect();
        days.push(DaySeries { vascular: Some(-2.0), ..base(0) });
        assert_eq!(early_warning(&days, None)["level"], "none");
        days.pop();
        days.push(DaySeries { vascular: Some(-2.0), skin: Some(34.0), ..base(0) });
        let w = early_warning(&days, None);
        assert_eq!(w["level"], "none", "{w}");
        assert_eq!(w["experimental_vascular_support"], true);
    }

}
