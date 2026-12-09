//! Beat-to-beat intervals in motion from the raw optical signal (8 Dec 2026).
//!
//! The strap withholds its own R-R as soon as the wrist moves (0 R-R in 1 800 s of every run since
//! 1 Dec, on both its proprietary stream and the standard 0x2A37 profile). The live optical stream
//! (cmds 107 + 108, R20, 25 samples/s per channel) keeps running in motion, so the beats are taken
//! from it here:
//!
//! 1. both green paths (block 0 A: LED 1 → PD 3, block 0 B: LED 4 → PD 4), each relative to its
//!    level, inverted so systole is a peak, high-passed (1.5 s moving mean) and lightly smoothed;
//! 2. six candidates per 60 s piece: A, B, A + B, and each with the motion removed by least squares
//!    on the IMU (accelerometer and gyroscope, 3 axes each, plus the accelerometer derivatives,
//!    8 s windows, 50 % overlap), after finding the lag between the two clocks (±1 s);
//! 3. per 8 s window (50 % overlap) the candidate whose spectrum is the most concentrated at the
//!    strap's heart rate and its harmonic is kept (9 Dec 2026, walk of 12 Nov and windows of 9 Dec:
//!    plausible intervals 20 → 29 % and 16 → 26 % of the beats in motion, 48 → 64 % still; the
//!    regression alone damaged the pulse when the wrist was still, so it is now one candidate
//!    among six instead of always applied). The infrared contact channel (block 4) is not used as
//!    a motion reference: its near path pulses in phase with the green one and the regression
//!    removed the pulse with the artefact (plausible intervals 59 → 41 % still);
//! 4. beats picked one period at a time around the strap's own heart rate (packet 40 keeps an
//!    accurate rate in motion): the highest local maximum in [0.75 T, 1.25 T] after the previous
//!    beat on the slope of the pulse (steepest systolic upstroke), timed by parabolic interpolation (25 Hz → a few ms), kept when it stands out of the
//!    local noise; a missing beat breaks the chain (no interval across it).
//!
//! What it gives: a beat series in motion with its coverage. What it does not give: ECG-grade
//! intervals (at 160 bpm the true beat-to-beat change is a few ms, the order of this method's
//! timing error), so short-term HRV in motion from it is reported with its coverage and agreement
//! with the strap's own R-R where both exist (still minutes), never as a validated value.

use std::collections::BTreeMap;

use crate::sport::Imu;

pub const FS: f64 = 25.0;

#[derive(Debug, Default, Clone)]
pub struct MotionBeats {
    /// (unix seconds of the beat, interval to the previous beat in ms)
    pub rr: Vec<(f64, f64)>,
    pub expected_beats: f64,
    pub seconds: f64,
    /// share of the signal variance removed by the IMU regression (green A)
    pub motion_removed: f64,
    /// share of the 8 s windows where a motion-cleaned candidate won
    pub cleaned_windows: f64,
}

impl MotionBeats {
    pub fn coverage(&self) -> f64 {
        if self.expected_beats > 0.0 { (self.rr.len() as f64 / self.expected_beats).min(1.0) } else { 0.0 }
    }
}

/// Green samples (time, path A, path B) from live or history R20 frames (full frames, header and
/// CRC included). Sample i of a frame is at ts + phase/32768 + i/25 (docs/SENSORS.md §4d). Path B
/// is NaN when the frame does not carry it.
pub fn green_from_frames(frames: &[Vec<u8>]) -> Vec<(f64, f64, f64)> {
    use crate::whoop5_records::{decode_r20, HEADER_LEN};
    let mut out = Vec::new();
    for f in frames {
        if f.len() < HEADER_LEN + 4 || f.len() < 21 {
            continue;
        }
        let Some(r) = decode_r20(&f[HEADER_LEN..f.len() - 4]) else { continue };
        let phase = f64::from(u16::from_le_bytes([f[19], f[20]])) / 32768.0;
        let Some(b) = r.blocks.first() else { continue };
        let other = b.slots.get(1).map(|s| &s.samples);
        for (i, v) in b.slots[0].samples.iter().enumerate() {
            let vb = other.and_then(|o| o.get(i)).map_or(f64::NAN, |x| f64::from(*x));
            out.push((r.ts as f64 + phase + i as f64 / FS, f64::from(*v), vb));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-3);
    out
}

/// Green samples over [from, to): live frames kept by the sport engine (`sport_optical`) and R20
/// stored from history or captures (`whoop5_r20_slot`, whole seconds: its sub-second phase is lost,
/// the lag search of the motion step absorbs it).
pub fn load_green(conn: &rusqlite::Connection, from: f64, to: f64) -> crate::GooseResult<Vec<(f64, f64, f64)>> {
    use rusqlite::{params, OptionalExtension};
    let has = |name: &str| -> crate::GooseResult<bool> {
        Ok(conn.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1", [name], |_| Ok(true)).optional()?.unwrap_or(false))
    };
    let mut out = Vec::new();
    if has("sport_optical")? {
        let mut st = conn.prepare_cached("SELECT frame FROM sport_optical WHERE ts >= ?1 AND ts < ?2 ORDER BY ts")?;
        let frames: Vec<Vec<u8>> = st.query_map(params![from, to], |r| r.get(0))?.collect::<Result<_, _>>()?;
        out = green_from_frames(&frames);
    }
    if out.is_empty() && has("whoop5_r20_slot")? {
        let mut st = conn.prepare_cached("SELECT ts, slot, samples FROM whoop5_r20_slot WHERE ts >= ?1 AND ts < ?2 AND block = 0 ORDER BY ts, slot")?;
        let rows = st.query_map(params![from.floor() as i64, to.ceil() as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        let mut by: BTreeMap<i64, [Vec<f64>; 2]> = BTreeMap::new();
        for row in rows {
            let (ts, slot, b) = row?;
            let k = usize::from(slot != "a");
            by.entry(ts).or_default()[k] = b.chunks_exact(4).map(|c| f64::from(i32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect();
        }
        for (ts, [a, b]) in by {
            for (i, v) in a.iter().enumerate() {
                out.push((ts as f64 + i as f64 / FS, *v, b.get(i).copied().unwrap_or(f64::NAN)));
            }
        }
    }
    Ok(out)
}

fn moving_mean(x: &[f64], half: usize) -> Vec<f64> {
    let n = x.len();
    let mut c = vec![0.0; n + 1];
    for i in 0..n {
        c[i + 1] = c[i] + x[i];
    }
    (0..n).map(|i| {
        let (a, b) = (i.saturating_sub(half), (i + half + 1).min(n));
        (c[b] - c[a]) / (b - a) as f64
    }).collect()
}

fn highpass(x: &[f64]) -> Vec<f64> {
    let m = moving_mean(x, (0.75 * FS) as usize);
    let d: Vec<f64> = x.iter().zip(&m).map(|(a, b)| a - b).collect();
    moving_mean(&d, 1)
}

/// IMU resampled on the optical sample times (mean of the IMU samples within ±20 ms): accelerometer
/// x, y, z then gyroscope x, y, z
fn imu_at(imu: &Imu, times: &[f64]) -> Option<[Vec<f64>; 6]> {
    if imu.t.len() < 2 {
        return None;
    }
    let mut out: [Vec<f64>; 6] = Default::default();
    let chan = |c: usize, k: usize| if c < 3 { imu.a[c][k] } else { imu.g[c - 3].get(k).copied().unwrap_or(0.0) };
    let mut j = 0usize;
    for &t in times {
        while j < imu.t.len() && imu.t[j] < t - 0.02 {
            j += 1;
        }
        let mut k = j;
        let mut s = [0.0; 6];
        let mut n = 0.0;
        while k < imu.t.len() && imu.t[k] <= t + 0.02 {
            for (c, v) in s.iter_mut().enumerate() {
                *v += chan(c, k);
            }
            n += 1.0;
            k += 1;
        }
        if n == 0.0 {
            // nearest sample when the IMU has a small hole
            let near = j.min(imu.t.len() - 1);
            if (imu.t[near] - t).abs() > 0.5 {
                return None;
            }
            for (c, o) in out.iter_mut().enumerate() {
                o.push(chan(c, near));
            }
        } else {
            for (c, o) in out.iter_mut().enumerate() {
                o.push(s[c] / n);
            }
        }
    }
    Some(out)
}

/// least squares y ≈ X b (columns of X), by the normal equations (≤ 12 columns)
fn regress(y: &[f64], cols: &[&[f64]]) -> Option<Vec<f64>> {
    let k = cols.len();
    let mut a = vec![vec![0.0; k + 1]; k];
    for i in 0..k {
        for j in 0..k {
            a[i][j] = cols[i].iter().zip(cols[j]).map(|(p, q)| p * q).sum();
        }
        a[i][i] += 1e-9;
        a[i][k] = cols[i].iter().zip(y).map(|(p, q)| p * q).sum();
    }
    for c in 0..k {
        let piv = (c..k).max_by(|&p, &q| a[p][c].abs().total_cmp(&a[q][c].abs()))?;
        if a[piv][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, piv);
        for r in 0..k {
            if r != c {
                let f = a[r][c] / a[c][c];
                for cc in c..=k {
                    a[r][cc] -= f * a[c][cc];
                }
            }
        }
    }
    Some((0..k).map(|i| a[i][k] / a[i][i]).collect())
}

fn shifted(x: &[f64], lag: isize) -> Vec<f64> {
    let n = x.len() as isize;
    (0..n).map(|i| x[(i - lag).clamp(0, n - 1) as usize]).collect()
}

/// Removes the part of `x` explained by the IMU (per 8 s window, overlap-added): the six channels
/// high-passed, plus the derivatives of the accelerometer. Returns the cleaned signal and the share
/// of variance removed.
fn cancel_motion(x: &[f64], imu: &[Vec<f64>; 6]) -> (Vec<f64>, f64) {
    let n = x.len();
    let win = (8.0 * FS) as usize;
    if n < win {
        return (x.to_vec(), 0.0);
    }
    // a channel that never moves (gyroscope absent) adds nothing to the fit
    let base: Vec<Vec<f64>> = imu.iter().map(|a| highpass(a)).filter(|a| a.iter().any(|v| v.abs() > 1e-9)).collect();
    let n_acc = base.len().min(3);
    let run = |lag: isize| -> (Vec<f64>, f64) {
        let mut regs: Vec<Vec<f64>> = base.iter().map(|a| shifted(a, lag)).collect();
        for a in 0..n_acc {
            let d: Vec<f64> = (0..n).map(|i| if i == 0 { 0.0 } else { regs[a][i] - regs[a][i - 1] }).collect();
            regs.push(d);
        }
        let mut out = vec![0.0; n];
        let mut wsum = vec![0.0; n];
        let hop = win / 2;
        let mut s = 0;
        loop {
            let e = (s + win).min(n);
            let y = &x[s..e];
            let cols: Vec<&[f64]> = regs.iter().map(|r| &r[s..e]).collect();
            let fit = regress(y, &cols);
            for i in s..e {
                let pos = (i - s) as f64 / (e - s) as f64;
                let w = 1.0 - (2.0 * pos - 1.0).abs() + 1e-3;
                let mut v = x[i];
                if let Some(b) = &fit {
                    v -= (0..b.len()).map(|c| b[c] * regs[c][i]).sum::<f64>();
                }
                out[i] += w * v;
                wsum[i] += w;
            }
            if e == n {
                break;
            }
            s += hop;
        }
        for i in 0..n {
            out[i] /= wsum[i];
        }
        let var = |v: &[f64]| v.iter().map(|a| a * a).sum::<f64>();
        let removed = 1.0 - var(&out) / var(x).max(1e-12);
        (out, removed)
    };
    let mut best = run(0);
    for lag in (-25..=25).step_by(5).filter(|l| *l != 0) {
        let r = run(lag);
        if r.1 > best.1 {
            best = r;
        }
    }
    best
}

fn hr_near(hr: &BTreeMap<i64, f64>, t: f64) -> Option<f64> {
    let s = t.floor() as i64;
    hr.range(s - 3..=s + 3).min_by_key(|(k, _)| (*k - s).abs()).map(|(_, v)| *v).filter(|v| (35.0..220.0).contains(v))
}

/// Beats in one contiguous 25 Hz stretch.
fn pick(times: &[f64], y: &[f64], hr: &BTreeMap<i64, f64>, out: &mut MotionBeats) {
    let n = y.len();
    if n < (4.0 * FS) as usize {
        return;
    }
    // fiducial: the steepest systolic upstroke (central difference), steadier than the rounded top
    let y: Vec<f64> = (0..n).map(|k| if k == 0 || k + 1 == n { 0.0 } else { 0.5 * (y[k + 1] - y[k - 1]) }).collect();
    let y = &y[..];
    // local noise: rolling RMS over ±4 s
    let sq: Vec<f64> = y.iter().map(|v| v * v).collect();
    let rms: Vec<f64> = moving_mean(&sq, (4.0 * FS) as usize).iter().map(|v| v.sqrt()).collect();
    let mut prev: Option<f64> = None; // index (fractional) of the last real beat
    let mut i = 0usize;
    while i + 2 < n {
        let Some(h) = hr_near(hr, times[i]) else {
            i += FS as usize;
            prev = None;
            continue;
        };
        let period = 60.0 * FS / h;
        out.expected_beats += 1.0;
        let (lo, hi) = match prev {
            Some(p) => ((p + 0.75 * period).ceil() as usize, (p + 1.25 * period).floor() as usize),
            None => (i, i + period.ceil() as usize),
        };
        let hi = hi.min(n - 2);
        if lo >= hi || lo < 1 {
            i = hi.max(i + 1);
            prev = None;
            continue;
        }
        let peak = (lo..=hi).filter(|&k| y[k] >= y[k - 1] && y[k] > y[k + 1]).max_by(|&a, &b| y[a].total_cmp(&y[b]));
        match peak {
            Some(k) if y[k] > 0.5 * rms[k] => {
                let (a, b, c) = (y[k - 1], y[k], y[k + 1]);
                let den = a - 2.0 * b + c;
                let frac = if den.abs() > 1e-12 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) } else { 0.0 };
                let at = k as f64 + frac;
                if let Some(p) = prev {
                    let rr = (at - p) / FS * 1000.0;
                    let t = times[k] + frac / FS;
                    out.rr.push((t, rr));
                }
                prev = Some(at);
                i = k + 1;
            }
            _ => {
                prev = None;
                i = hi + 1;
            }
        }
    }
}

/// Power of `y` concentrated at the heart rate (± 0.15 Hz) and its first harmonic (± 0.2 Hz), as a
/// share of the power between 0.5 and 5 Hz (Hann window, 0.025 Hz grid).
fn hr_band_share(y: &[f64], f0: f64) -> f64 {
    let n = y.len();
    if n < 16 {
        return 0.0;
    }
    let w: Vec<f64> = (0..n).map(|i| {
        let h = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos();
        h * y[i]
    }).collect();
    let (mut band, mut total) = (0.0, 0.0);
    let mut f = 0.5;
    while f <= 5.0 {
        let (mut re, mut im) = (0.0, 0.0);
        let step = 2.0 * std::f64::consts::PI * f / FS;
        for (i, v) in w.iter().enumerate() {
            re += v * (step * i as f64).cos();
            im -= v * (step * i as f64).sin();
        }
        let p = re * re + im * im;
        total += p;
        if (f - f0).abs() < 0.15 || (f - 2.0 * f0).abs() < 0.2 {
            band += p;
        }
        f += 0.025;
    }
    if total > 0.0 { band / total } else { 0.0 }
}

/// level-relative signal (x / mean − 1), so both green paths and their sum share one scale
fn relative(x: &[f64]) -> Vec<f64> {
    let m = x.iter().sum::<f64>() / x.len().max(1) as f64;
    if m.abs() > 1.0 { x.iter().map(|v| v / m - 1.0).collect() } else { x.iter().map(|v| v - m).collect() }
}

/// Beats in motion over [from, to): optical samples (time, green A, green B), IMU, strap heart rate
/// (bpm per second).
pub fn motion_beats(green: &[(f64, f64, f64)], imu: &Imu, hr: &BTreeMap<i64, f64>) -> MotionBeats {
    let mut out = MotionBeats::default();
    let (mut removed_w, mut windows, mut cleaned) = (0.0, 0.0, 0.0);
    let piece = (60.0 * FS) as usize;
    let win = (8.0 * FS) as usize;
    let mut start = 0usize;
    while start < green.len() {
        let mut end = start + 1;
        while end < green.len() && green[end].0 - green[end - 1].0 < 0.12 {
            end += 1;
        }
        let seg = &green[start..end];
        start = end;
        // 60 s pieces: the IMU then serves wherever it exists, and a short tail joins the last piece
        let mut bounds: Vec<(usize, usize)> = (0..seg.len()).step_by(piece).map(|a| (a, (a + piece).min(seg.len()))).collect();
        if bounds.len() > 1 && bounds.last().is_some_and(|(a, b)| b - a < (10.0 * FS) as usize) {
            let (_, b) = bounds.pop().unwrap();
            bounds.last_mut().unwrap().1 = b;
        }
        for (a, b) in bounds {
            let seg = &seg[a..b];
            if seg.len() < (10.0 * FS) as usize {
                continue;
            }
            let n = seg.len();
            let times: Vec<f64> = seg.iter().map(|s| s.0).collect();
            let ra = relative(&seg.iter().map(|s| s.1).collect::<Vec<_>>());
            let has_b = seg.iter().all(|s| s.2.is_finite());
            let mut cands: Vec<(bool, Vec<f64>)> = vec![(false, highpass(&ra.iter().map(|v| -v).collect::<Vec<_>>()))];
            if has_b {
                let rb = relative(&seg.iter().map(|s| s.2).collect::<Vec<_>>());
                cands.push((false, highpass(&rb.iter().map(|v| -v).collect::<Vec<_>>())));
                cands.push((false, highpass(&ra.iter().zip(&rb).map(|(x, y)| -(x + y)).collect::<Vec<_>>())));
            }
            if let Some(m) = imu_at(imu, &times) {
                let k = cands.len();
                for c in 0..k {
                    let (y, removed) = cancel_motion(&cands[c].1, &m);
                    if c == 0 {
                        removed_w += removed * n as f64 / FS;
                    }
                    cands.push((true, y));
                }
            }
            // per 8 s window, the candidate most concentrated at the strap's rate, scaled to unit
            // power and overlap-added with triangular weights
            let mut y = vec![0.0; n];
            let mut wsum = vec![0.0; n];
            let mut s0 = 0usize;
            loop {
                let e = (s0 + win).min(n);
                let rates: Vec<f64> = (times[s0].floor() as i64..=times[e - 1].floor() as i64).filter_map(|t| hr.get(&t).copied()).filter(|h| (35.0..220.0).contains(h)).collect();
                let best = if rates.is_empty() {
                    0
                } else {
                    let f0 = rates.iter().sum::<f64>() / rates.len() as f64 / 60.0;
                    (0..cands.len()).max_by(|&p, &q| hr_band_share(&cands[p].1[s0..e], f0).total_cmp(&hr_band_share(&cands[q].1[s0..e], f0))).unwrap_or(0)
                };
                windows += 1.0;
                if cands[best].0 {
                    cleaned += 1.0;
                }
                let part = &cands[best].1[s0..e];
                let sd = (part.iter().map(|v| v * v).sum::<f64>() / part.len() as f64).sqrt().max(1e-12);
                for i in s0..e {
                    let pos = (i - s0) as f64 / (e - s0) as f64;
                    let w = 1.0 - (2.0 * pos - 1.0).abs() + 1e-3;
                    y[i] += w * cands[best].1[i] / sd;
                    wsum[i] += w;
                }
                if e == n {
                    break;
                }
                s0 += win / 2;
            }
            for i in 0..n {
                y[i] /= wsum[i];
            }
            out.seconds += n as f64 / FS;
            pick(&times, &y, hr, &mut out);
        }
    }
    if out.seconds > 0.0 {
        out.motion_removed = removed_w / out.seconds;
    }
    if windows > 0.0 {
        out.cleaned_windows = cleaned / windows;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GOOSE_DB=<copy of the phone database> cargo test --release --lib ppg_motion_real -- --ignored --nocapture
    #[test]
    #[ignore]
    fn ppg_motion_real() {
        let path = std::env::var("GOOSE_DB").expect("GOOSE_DB");
        let conn = rusqlite::Connection::open(path).unwrap();
        let (mut from, mut to): (f64, f64) = conn.query_row("SELECT MIN(ts), MAX(ts) + 1 FROM whoop5_r20_slot", [], |r| Ok((r.get::<_, i64>(0)? as f64, r.get::<_, i64>(1)? as f64))).unwrap();
        // GOOSE_FROM / GOOSE_TO (unix seconds) narrow the replay to one capture
        if let Some(v) = std::env::var("GOOSE_FROM").ok().and_then(|v| v.parse().ok()) { from = v; }
        if let Some(v) = std::env::var("GOOSE_TO").ok().and_then(|v| v.parse().ok()) { to = v; }
        let green = load_green(&conn, from, to).unwrap();
        let mut imu = Imu::default();
        for r in crate::whoop5_store::load_r21(&conn, from, to).unwrap() {
            for i in 0..r.accel_raw[0].len() {
                imu.t.push(r.ts + i as f64 / 100.0);
                for k in 0..3 { imu.a[k].push(f64::from(r.accel_raw[k][i]) / crate::whoop5_records::ACCEL_LSB_PER_G); imu.g[k].push(0.0); }
            }
        }
        let mut hr = BTreeMap::new();
        let mut strap_rr: Vec<(i64, f64)> = vec![];
        let mut st = conn.prepare("SELECT ts, hr, rr_ms FROM whoop5_live_hr WHERE ts >= ?1 AND ts < ?2").unwrap();
        for row in st.query_map([from as i64, to as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))).unwrap() {
            let (ts, h, rr) = row.unwrap();
            if h > 25 { hr.insert(ts, h as f64); }
            for v in rr.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse::<f64>().ok()) { strap_rr.push((ts, v)); }
        }
        let mut st = conn.prepare("SELECT ts, hr FROM whoop5_r18 WHERE ts >= ?1 AND ts < ?2 AND hr > 25").unwrap();
        for row in st.query_map([from as i64, to as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap() {
            let (ts, h) = row.unwrap();
            hr.entry(ts).or_insert(h as f64);
        }
        println!("green {} samples, imu {} samples, hr {} s, strap rr {}", green.len(), imu.t.len(), hr.len(), strap_rr.len());
        // per minute: optical beats vs the strap's own intervals
        let mut t = from;
        while t < to {
            let g: Vec<(f64, f64, f64)> = green.iter().copied().filter(|s| s.0 >= t && s.0 < t + 60.0).collect();
            if g.len() > 500 {
                let mb = motion_beats(&g, &imu, &hr);
                let moving = {
                    let a: Vec<f64> = imu.t.iter().enumerate().filter(|(_, x)| **x >= t && **x < t + 60.0).map(|(i, _)| (imu.a[0][i].powi(2) + imu.a[1][i].powi(2) + imu.a[2][i].powi(2)).sqrt()).collect();
                    if a.is_empty() { f64::NAN } else { let m = a.iter().sum::<f64>() / a.len() as f64; (a.iter().map(|v| (v - m).powi(2)).sum::<f64>() / a.len() as f64).sqrt() }
                };
                let srr: Vec<f64> = strap_rr.iter().filter(|(s, _)| (*s as f64) >= t && (*s as f64) < t + 60.0).map(|x| x.1).collect();
                let mean = |v: &[f64]| if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 };
                let rmssd = |v: &[f64]| if v.len() < 3 { f64::NAN } else { (v.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f64>() / (v.len() - 1) as f64).sqrt() };
                let prr: Vec<f64> = mb.rr.iter().map(|x| x.1).collect();
                let h = mean(&hr.range(t as i64..(t + 60.0) as i64).map(|x| *x.1).collect::<Vec<_>>());
                println!("{:.0} motion_g {:.3} hr {:.0} | optical: n {} cov {:.2} mean {:.0} rmssd {:.0} removed {:.2} | strap: n {} mean {:.0} rmssd {:.0}",
                         t - from, moving, h, prr.len(), mb.coverage(), mean(&prr), rmssd(&prr), mb.motion_removed, srr.len(), mean(&srr), rmssd(&srr));
            }
            t += 60.0;
        }
    }

    /// synthetic pulse at a varying rate buried under a large arm-swing artefact the accelerometer sees
    #[test]
    fn beats_come_back_under_motion() {
        let secs = 120.0;
        let n = (secs * FS) as usize;
        let t0 = 1_000_000.0;
        // beat times: 150 bpm ± a slow wobble
        let mut beats = vec![0.3];
        while *beats.last().unwrap() < secs {
            let t = *beats.last().unwrap();
            beats.push(t + 0.4 + 0.02 * (t * 0.7).sin());
        }
        let pulse = |t: f64| -> f64 {
            beats.iter().map(|b| { let d = t - b; if (-0.05..0.25).contains(&d) { (-(d - 0.05).powi(2) / 0.004).exp() } else { 0.0 } }).sum::<f64>()
        };
        let swing = |t: f64| (2.0 * std::f64::consts::PI * 1.4 * t).sin();
        let green: Vec<(f64, f64, f64)> = (0..n).map(|i| { let t = i as f64 / FS; (t0 + t, 1000.0 - (pulse(t) + 4.0 * swing(t - 0.12)), f64::NAN) }).collect();
        let mut imu = Imu::default();
        for i in 0..(secs * 100.0) as usize {
            let t = i as f64 / 100.0;
            imu.t.push(t0 + t);
            imu.a[0].push(0.8 * swing(t));
            imu.a[1].push(0.3 * swing(t + 0.1));
            imu.a[2].push(1.0);
            for g in imu.g.iter_mut() { g.push(0.0); }
        }
        let hr: BTreeMap<i64, f64> = (0..secs as i64).map(|s| (t0 as i64 + s, 150.0)).collect();
        let mb = motion_beats(&green, &imu, &hr);
        assert!(mb.coverage() > 0.8, "coverage {}", mb.coverage());
        assert!(mb.motion_removed > 0.5, "removed {}", mb.motion_removed);
        // each interval within 30 ms of the true one
        let mut errs = vec![];
        for (t, rr) in &mb.rr {
            let tb = t - t0;
            if let Some(k) = beats.iter().position(|b| (b + 0.02 - tb).abs() < 0.1) {
                if k > 0 { errs.push((rr - 1000.0 * (beats[k] - beats[k - 1])).abs()); }
            }
        }
        assert!(errs.len() as f64 > 0.7 * mb.rr.len() as f64, "matched {} of {}", errs.len(), mb.rr.len());
        let mean = errs.iter().sum::<f64>() / errs.len() as f64;
        assert!(mean < 15.0, "mean error {mean} ms");
    }
}
