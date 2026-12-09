//! DFA-α1 during running: aerobic threshold from the beat-to-beat intervals (docs/OPTICAL.md § DFA).
//!
//! Detrended fluctuation analysis, short-term exponent α1 (boxes of 4 to 16 beats; Peng 1995).
//! At rest and easy effort α1 ≈ 1 (correlated beats); it falls with intensity and crosses 0.75 at
//! the first ventilatory threshold (HRVT1) and 0.5 near the second (Rogers 2021, Gronwald 2020).
//! Windows of 2 min, every 20 s.
//!
//! Beat precision decides everything. Missed or extra beats push α1 down (Rogers 2021: from 3 %
//! artefacts the threshold is underestimated), and so does timing jitter of an optical detector
//! (white noise has α1 = 0.5). So:
//!   - a window is used only if its beats cover >= 95 % of the beats expected from the heart rate
//!     and come in at most 3 runs;
//!   - the strap's own R-R are used where they cover the window, the optical beats elsewhere;
//!   - the optical beats are checked against the strap's own R-R on the windows where both exist
//!     (still moments of the session): mean |Δα1| <= 0.15 on >= 2 windows makes the session
//!     "verified"; without that check the threshold is still computed but not trusted.
//! Threshold: least squares of α1 on heart rate over the valid windows (>= 6 windows, >= 15 bpm of
//! range, negative slope, r² >= 0.3), heart rate where the line crosses 0.75 (and 0.5), only within
//! 5 bpm of the observed range.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::dsp::round;

pub const WINDOW_S: f64 = 120.0;
pub const STEP_S: f64 = 20.0;
const MIN_COVERAGE: f64 = 0.95;
const MAX_RUNS: usize = 3;
const AGREEMENT_MAX: f64 = 0.15;

/// DFA short-term exponent of a sequence of R-R intervals (ms). None under 64 beats.
pub fn alpha1(rr: &[f64]) -> Option<f64> {
    let n = rr.len();
    if n < 64 {
        return None;
    }
    let m = rr.iter().sum::<f64>() / n as f64;
    let mut y = Vec::with_capacity(n);
    let mut acc = 0.0;
    for v in rr {
        acc += v - m;
        y.push(acc);
    }
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for size in 4..=16usize {
        let boxes = n / size;
        if boxes < 2 {
            continue;
        }
        let mut ss = 0.0;
        let xs: Vec<f64> = (0..size).map(|i| i as f64).collect();
        let mx = (size - 1) as f64 / 2.0;
        let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
        for b in 0..boxes {
            let seg = &y[b * size..(b + 1) * size];
            let my = seg.iter().sum::<f64>() / size as f64;
            let sxy: f64 = xs.iter().zip(seg).map(|(x, v)| (x - mx) * (v - my)).sum();
            let k = sxy / sxx;
            ss += xs.iter().zip(seg).map(|(x, v)| (v - my - k * (x - mx)).powi(2)).sum::<f64>();
        }
        let f = (ss / (boxes * size) as f64).sqrt();
        if f > 0.0 {
            pts.push(((size as f64).ln(), f.ln()));
        }
    }
    if pts.len() < 5 {
        return None;
    }
    let np = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / np, pts.iter().map(|p| p.1).sum::<f64>() / np);
    let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    Some(sxy / sxx)
}

/// Beats of one source inside [a, b): their intervals, the number of runs (gaps > 1.5 beats
/// break a run) and the coverage of the beats expected from the heart rate.
fn window_beats(beats: &[(f64, f64)], a: f64, b: f64, expected: f64) -> Option<(Vec<f64>, f64)> {
    let w: Vec<(f64, f64)> = beats.iter().copied().filter(|(t, rr)| *t >= a && *t < b && (250.0..2000.0).contains(rr)).collect();
    if w.len() < 64 || expected < 64.0 {
        return None;
    }
    let mut runs = 1;
    for p in w.windows(2) {
        if p[1].0 - p[0].0 > 1.5 * p[1].1 / 1000.0 + 0.05 {
            runs += 1;
        }
    }
    // intervals that differ from the local median by > 25 % are missed or extra beats
    let rr: Vec<f64> = w.iter().map(|x| x.1).collect();
    let bad = rr.iter().enumerate().filter(|(i, v)| {
        let lo = i.saturating_sub(5);
        let hi = (i + 6).min(rr.len());
        let mut loc: Vec<f64> = rr[lo..hi].to_vec();
        loc.sort_by(f64::total_cmp);
        let med = loc[loc.len() / 2];
        (*v - med).abs() > 0.25 * med
    }).count();
    let coverage = (w.len() - bad) as f64 / expected;
    (runs <= MAX_RUNS && coverage >= MIN_COVERAGE && bad as f64 <= 0.03 * w.len() as f64).then_some((rr, coverage.min(1.0)))
}

/// Linear α1(HR) and the heart rate where it crosses `level`.
fn crossing(pts: &[(f64, f64)], level: f64) -> Option<(f64, f64, f64)> {
    let n = pts.len();
    if n < 6 {
        return None;
    }
    let nf = n as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / nf, pts.iter().map(|p| p.1).sum::<f64>() / nf);
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let syy: f64 = pts.iter().map(|p| (p.1 - my).powi(2)).sum();
    let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
    if hi - lo < 15.0 || sxx <= 0.0 || syy <= 0.0 {
        return None;
    }
    let k = sxy / sxx;
    let r2 = sxy * sxy / (sxx * syy);
    if k >= 0.0 || r2 < 0.3 {
        return None;
    }
    let hr = mx + (level - my) / k;
    (hr >= lo - 5.0 && hr <= hi + 5.0).then_some((hr, k, r2))
}

/// DFA-α1 of a session. `strap_rr`: the strap's own R-R (second timestamps); `optical`: beats from
/// `ppg_motion` (beat time in s, interval in ms); `hr`: heart rate per second.
pub fn session(strap_rr: &[(i64, f64)], optical: &[(f64, f64)], hr: &BTreeMap<i64, f64>, start: i64, end: i64) -> Value {
    // strap R-R carry a 1-s timestamp: rebuild beat times by accumulating the intervals inside each second
    let mut strap: Vec<(f64, f64)> = Vec::with_capacity(strap_rr.len());
    let mut i = 0;
    while i < strap_rr.len() {
        let ts = strap_rr[i].0;
        let mut j = i;
        while j < strap_rr.len() && strap_rr[j].0 == ts {
            j += 1;
        }
        let mut t = ts as f64;
        for &(_, rr) in &strap_rr[i..j] {
            t += rr / 1000.0 / (j - i) as f64;
            strap.push((t, rr));
        }
        i = j;
    }
    let mut windows: Vec<Value> = Vec::new();
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut agree: Vec<f64> = Vec::new();
    let (mut n_strap, mut n_opt, mut n_total) = (0, 0, 0);
    let mut a = start as f64;
    while a + WINDOW_S <= end as f64 {
        let b = a + WINDOW_S;
        n_total += 1;
        let hrs: Vec<f64> = hr.range(a as i64..b as i64).map(|(_, v)| *v).collect();
        if hrs.len() as f64 >= 0.8 * WINDOW_S {
            let hr_mean = hrs.iter().sum::<f64>() / hrs.len() as f64;
            let expected = hr_mean / 60.0 * WINDOW_S;
            let s = window_beats(&strap, a, b, expected).and_then(|(rr, c)| alpha1(&rr).map(|x| (x, c)));
            let o = window_beats(optical, a, b, expected).and_then(|(rr, c)| alpha1(&rr).map(|x| (x, c)));
            if let (Some(s), Some(o)) = (s, o) {
                agree.push((s.0 - o.0).abs());
            }
            let pick = s.map(|x| (x, "strap")).or(o.map(|x| (x, "optical")));
            if let Some(((al, cov), src)) = pick {
                if src == "strap" { n_strap += 1 } else { n_opt += 1 }
                pts.push((hr_mean, al));
                windows.push(json!([a as i64 + WINDOW_S as i64 / 2, round(hr_mean, 0), round(al, 3), src, round(cov, 2)]));
            }
        }
        a += STEP_S;
    }
    let agreement = (!agree.is_empty()).then(|| agree.iter().sum::<f64>() / agree.len() as f64);
    let verified = n_opt == 0 || (agree.len() >= 2 && agreement.is_some_and(|d| d <= AGREEMENT_MAX));
    let vt1 = crossing(&pts, 0.75);
    let vt2 = crossing(&pts, 0.5);
    let mean_alpha = (!pts.is_empty()).then(|| pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64);
    json!({
        "windows_total": n_total,
        "windows_valid": pts.len(),
        "windows_strap": n_strap,
        "windows_optical": n_opt,
        "alpha1_mean": mean_alpha.map(|v| round(v, 3)),
        "optical_vs_strap": {"windows": agree.len(), "mean_abs_diff": agreement.map(|v| round(v, 3)), "max": AGREEMENT_MAX},
        "verified": verified,
        "vt1_hr": vt1.map(|v| round(v.0, 0)),
        "vt2_hr": vt2.map(|v| round(v.0, 0)),
        "slope_per_bpm": vt1.or(vt2).map(|v| round(v.1, 4)),
        "r2": vt1.or(vt2).map(|v| round(v.2, 2)),
        "reliable": verified && vt1.is_some(),
        "series": windows,
        "method": "DFA-α1 (boxes 4-16 beats) on 2-min windows every 20 s, >= 95 % beat coverage and <= 3 % artefacts; HRVT1 at α1 = 0.75, HRVT2 at 0.5 (Rogers 2021); optical beats trusted when they match the strap's R-R (|Δα1| <= 0.15)",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1/f-like (α ≈ 1) series: sum of random walks at several scales; white noise has α ≈ 0.5
    fn lcg(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5
    }

    #[test]
    fn alpha1_separates_white_noise_from_correlated_beats() {
        let mut s = 7u64;
        let white: Vec<f64> = (0..300).map(|_| 800.0 + 40.0 * lcg(&mut s)).collect();
        let a_white = alpha1(&white).unwrap();
        assert!((a_white - 0.5).abs() < 0.15, "{a_white}");
        // a random walk (Brownian) has α = 1.5; a mix of walk and noise sits near 1
        let mut w = 0.0;
        let brown: Vec<f64> = (0..300).map(|_| { w += 5.0 * lcg(&mut s); 800.0 + w }).collect();
        assert!(alpha1(&brown).unwrap() > 1.2);
        assert!(alpha1(&white[..40]).is_none());
    }

    #[test]
    fn threshold_from_a_ramp() {
        // ramp 120 -> 175 bpm over 20 min; α1 falls linearly from 1.2 to 0.4 with HR, built by mixing
        // a random walk (α 1.5) and white noise (α 0.5) in proportion
        let mut s = 11u64;
        let mut beats: Vec<(f64, f64)> = Vec::new();
        let mut hr = BTreeMap::new();
        let mut t = 0.0;
        let mut walk = 0.0;
        while t < 1200.0 {
            let h = 120.0 + 55.0 * t / 1200.0;
            hr.insert(t as i64, h);
            let target = 1.2 - 0.8 * (h - 120.0) / 55.0;
            let mix: f64 = ((target - 0.5) / 1.0f64).clamp(0.0, 1.0);
            walk = 0.97 * walk + 3.0 * lcg(&mut s);
            let rr = 60_000.0 / h + mix * walk + (1.0 - mix) * 12.0 * lcg(&mut s);
            t += rr / 1000.0;
            beats.push((t, rr));
        }
        for s in 0..1200 { hr.entry(s).or_insert(150.0); }
        let v = session(&[], &beats, &hr, 0, 1200);
        assert!(v["windows_valid"].as_u64().unwrap() >= 40, "{v}");
        let a: Vec<f64> = v["series"].as_array().unwrap().iter().map(|w| w[2].as_f64().unwrap()).collect();
        assert!(a.first().unwrap() > a.last().unwrap(), "α1 must fall with intensity");
        assert!(v["vt1_hr"].as_f64().is_some(), "{}", v["vt1_hr"]);
        // optical only, no strap comparison: computed but not trusted
        assert_eq!(v["verified"], false);
        assert_eq!(v["reliable"], false);
    }

    #[test]
    fn gaps_and_artefacts_reject_a_window() {
        let mut beats: Vec<(f64, f64)> = Vec::new();
        let mut t = 0.0;
        let mut k = 0;
        while t < 130.0 {
            let rr = if k % 20 == 0 { 1600.0 } else { 800.0 }; // 5 % missed beats
            t += rr / 1000.0;
            beats.push((t, rr));
            k += 1;
        }
        let hr: BTreeMap<i64, f64> = (0..130).map(|s| (s, 75.0)).collect();
        assert_eq!(session(&[], &beats, &hr, 0, 125)["windows_valid"], 0);
    }
}
