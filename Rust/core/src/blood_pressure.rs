//! Blood-pressure trend from the night pulse wave (docs/OPTICAL.md § Tension).
//!
//! The strap has no cuff and no ECG electrode (plain WHOOP 5.0), so there is no pulse arrival time.
//! What it has is the night pulse-wave template of `ppg::pulse_template` (R26 still bursts, 200 Hz
//! reconstruction). Three of its shape features move with arterial tone and stiffness:
//!   - diastolic delay (systolic peak -> reflected wave): shorter when the reflected wave comes
//!     back faster (stiffer, more constricted arteries, higher pressure) -> sign -1;
//!   - reflection index (height of the reflected wave / systolic): higher with vascular tone -> +1;
//!   - b/a of the second derivative: less negative with stiffness -> +1.
//!
//! bp-2 (9 Dec 2026). On the first 28 nights the raw features mostly re-measured the autonomic
//! state already in the recovery score: reflection index r = 0.78 with ln RMSSD (0.60 after
//! removing heart rate), diastolic delay -2.5 ms per bpm and r = -0.43 with respiration. Clinical
//! pulse-wave indices are corrected the same way (AIx normalised to 75 bpm, Wilkinson 2000). So each
//! feature is first adjusted, per person, on the night's resting HR, respiration rate and ln RMSSD:
//! ridge regression (standardised covariates, lambda = 1 night: on the 28 first nights, 5 left r = 0.36 with ln RMSSD, 1 leaves 0.18) fitted on the baseline nights, and
//! the residual is what is scored. Nights whose template is unreliable are not scored: split-half
//! r < 0.98, fewer than 150 beats, or perfusion under half of the baseline median (weak pulse,
//! cold or loose strap). The index weighs the diastolic delay 0.5 (the only feature independent of
//! HRV), b/a and reflection index 0.25 each.
//! Each night is scored against the previous nights (robust z: median / 1.4826 MAD, up to 30
//! nights, at least 7).
//!
//! Calibration: cuff readings entered by the user (`bp_cuff`). A reading is paired with the night
//! that ended the same local day. From 3 readings with a scored night, the estimate is
//! mean(cuff) + k * (index - mean(index of the paired nights)), with k the least-squares slope
//! shrunk toward 0 (ridge, lambda = 3 SD²): with few or inconsistent readings it stays close to the
//! cuff mean. The range is +/- the residual SD (at least 5 / 4 mmHg).

use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::dsp::{median, round};
use crate::GooseResult;

pub const ALGORITHM_VERSION: &str = "bp-2";
const BASELINE_NIGHTS: usize = 30;
const MIN_BASELINE: usize = 7;
const MIN_READINGS: usize = 3;
const RIDGE: f64 = 3.0;
/// ridge penalty of the covariate adjustment, in nights (standardised covariates)
const ADJUST_RIDGE: f64 = 1.0;
const MIN_SPLIT_HALF_R: f64 = 0.98;
const MIN_BEATS: f64 = 150.0;

/// (feature key, sign, minimal scale, weight in the index) — the scale floor keeps a quiet baseline
/// from inflating z
const FEATURES: [(&str, f64, f64, f64); 3] = [("diastolic_delay_ms", -1.0, 5.0, 0.5), ("reflection_index", 1.0, 0.02, 0.25), ("b_over_a", 1.0, 0.02, 0.25)];
/// covariates removed from each feature: resting HR (bpm), respiration (rpm), ln RMSSD
pub const COVARIATES: [&str; 3] = ["resting_hr", "respiration", "ln_rmssd"];

pub fn ensure_tables(conn: &Connection) -> GooseResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bp_cuff (
            id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, local_date TEXT NOT NULL,
            sys REAL NOT NULL, dia REAL NOT NULL, pulse REAL, created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS bp_cuff_ts ON bp_cuff (ts);",
    )?;
    // readings averaged into the entry (ESH protocol: mean of the last two of three)
    let has_n: bool = conn.prepare("SELECT n_readings FROM bp_cuff LIMIT 0").is_ok();
    if !has_n {
        conn.execute_batch("ALTER TABLE bp_cuff ADD COLUMN n_readings INTEGER NOT NULL DEFAULT 1;")?;
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct NightShape {
    pub date: String,
    pub values: [Option<f64>; 3],
    /// resting HR, respiration, ln RMSSD of the same night
    pub cov: [Option<f64>; 3],
    /// PPG perfusion index of the night (median %)
    pub perfusion: Option<f64>,
    /// template reliability: split-half correlation and beats
    pub split_half_r: Option<f64>,
    pub beats: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Cuff {
    pub id: i64,
    pub ts: i64,
    pub date: String,
    pub sys: f64,
    pub dia: f64,
    pub pulse: Option<f64>,
    pub n_readings: i64,
}

/// The three features of a night's `pulse_wave` JSON (None when the template is missing).
pub fn shape_of(pulse_wave: &Value) -> Option<[Option<f64>; 3]> {
    if pulse_wave["available"] != true {
        return None;
    }
    let f = &pulse_wave["features"];
    let v = [f["diastolic"]["delay_ms"].as_f64(), f["diastolic"]["reflection_index"].as_f64(), f["b_over_a"].as_f64()];
    v.iter().any(Option::is_some).then_some(v)
}

/// A night of the analysis (`whoop_lab_days.result_json["night"]`) as a scored shape.
pub fn night_of(date: &str, night: &Value) -> Option<NightShape> {
    let pw = &night["pulse_wave"];
    Some(NightShape {
        date: date.to_string(),
        values: shape_of(pw)?,
        cov: [night["resting_hr_bpm"].as_f64(), night["respiration"]["rpm"].as_f64(), night["hrv_night"]["ln_rmssd"].as_f64()],
        perfusion: night["perfusion"]["ppg"]["median_pct"].as_f64(),
        split_half_r: pw["split_half_r"].as_f64(),
        beats: pw["beats"].as_f64(),
    })
}

fn robust(prev: &[f64], floor: f64) -> Option<(f64, f64)> {
    if prev.len() < MIN_BASELINE {
        return None;
    }
    let m = median(prev)?;
    let dev: Vec<f64> = prev.iter().map(|x| (x - m).abs()).collect();
    Some((m, (1.4826 * median(&dev)?).max(floor)))
}

/// Solve a small symmetric system (Gaussian elimination with partial pivoting).
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for r in c + 1..n {
            let f = a[r][c] / a[c][c];
            for k in c..n {
                a[r][k] -= f * a[c][k];
            }
            b[r] -= f * b[c];
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        x[r] = (b[r] - (r + 1..n).map(|k| a[r][k] * x[k]).sum::<f64>()) / a[r][r];
    }
    Some(x)
}

/// Ridge fit of y on standardised covariates over the baseline rows; returns a function giving the
/// residual of any (y, covariates). Coefficients are reported per raw covariate unit.
pub struct Adjust {
    my: f64,
    mx: Vec<f64>,
    sx: Vec<f64>,
    beta: Vec<f64>,
}

impl Adjust {
    pub fn fit(rows: &[(f64, [f64; 3])]) -> Option<Adjust> {
        let n = rows.len();
        if n < MIN_BASELINE {
            return None;
        }
        let nf = n as f64;
        let my = rows.iter().map(|r| r.0).sum::<f64>() / nf;
        let mx: Vec<f64> = (0..3).map(|k| rows.iter().map(|r| r.1[k]).sum::<f64>() / nf).collect();
        let sx: Vec<f64> = (0..3).map(|k| (rows.iter().map(|r| (r.1[k] - mx[k]).powi(2)).sum::<f64>() / (nf - 1.0)).sqrt().max(1e-6)).collect();
        let z = |r: &(f64, [f64; 3]), k: usize| (r.1[k] - mx[k]) / sx[k];
        let mut a = vec![vec![0.0; 3]; 3];
        let mut b = vec![0.0; 3];
        for r in rows {
            for i in 0..3 {
                b[i] += z(r, i) * (r.0 - my);
                for j in 0..3 {
                    a[i][j] += z(r, i) * z(r, j);
                }
            }
        }
        for (i, row) in a.iter_mut().enumerate() {
            row[i] += ADJUST_RIDGE;
        }
        Some(Adjust { my, beta: solve(a, b)?, mx, sx })
    }

    pub fn residual(&self, y: f64, cov: [f64; 3]) -> f64 {
        y - self.my - (0..3).map(|k| self.beta[k] * (cov[k] - self.mx[k]) / self.sx[k]).sum::<f64>()
    }

    /// slope per raw unit of each covariate
    pub fn slopes(&self) -> [f64; 3] {
        [self.beta[0] / self.sx[0], self.beta[1] / self.sx[1], self.beta[2] / self.sx[2]]
    }
}

/// Why a night is not used (None: usable).
pub fn quality_issue(n: &NightShape, baseline_perfusion: Option<f64>) -> Option<&'static str> {
    if n.split_half_r.is_some_and(|r| r < MIN_SPLIT_HALF_R) {
        return Some("template_unstable");
    }
    if n.beats.is_some_and(|b| b < MIN_BEATS) {
        return Some("few_beats");
    }
    if let (Some(p), Some(m)) = (n.perfusion, baseline_perfusion) {
        if p < 0.5 * m {
            return Some("low_perfusion");
        }
    }
    None
}

fn full(cov: &[Option<f64>; 3]) -> Option<[f64; 3]> {
    Some([cov[0]?, cov[1]?, cov[2]?])
}

/// One scored night.
#[derive(Debug, Clone)]
pub struct Scored {
    pub date: String,
    pub index: Option<f64>,
    pub z: [Option<f64>; 3],
    /// HR / respiration / HRV removed from the features
    pub adjusted: bool,
    pub quality: Option<&'static str>,
}

/// Per night: z of each covariate-adjusted feature vs the previous usable nights and the relative
/// index (weighted mean of the signed z, at least two features).
pub fn score(nights: &[NightShape]) -> Vec<Scored> {
    let mut out: Vec<Scored> = Vec::new();
    let mut usable: Vec<usize> = Vec::new();
    for (i, n) in nights.iter().enumerate() {
        let prev_idx: Vec<usize> = usable.iter().rev().take(BASELINE_NIGHTS).copied().collect();
        let base_perf = median(&prev_idx.iter().filter_map(|&j| nights[j].perfusion).collect::<Vec<_>>());
        let quality = quality_issue(n, base_perf);
        let mut zs = [None; 3];
        let mut adjusted = false;
        if quality.is_none() {
            for (k, (_, sign, floor, _)) in FEATURES.iter().enumerate() {
                let Some(x) = n.values[k] else { continue };
                let rows: Vec<(f64, [f64; 3])> = prev_idx.iter().filter_map(|&j| Some((nights[j].values[k]?, full(&nights[j].cov)?))).collect();
                let adj = full(&n.cov).and_then(|c| Adjust::fit(&rows).map(|a| (a, c)));
                let (cur, prev): (f64, Vec<f64>) = match adj {
                    Some((a, c)) => {
                        adjusted = true;
                        (a.residual(x, c), rows.iter().map(|r| a.residual(r.0, r.1)).collect())
                    }
                    None => (x, prev_idx.iter().filter_map(|&j| nights[j].values[k]).collect()),
                };
                if let Some((m, s)) = robust(&prev, *floor) {
                    zs[k] = Some((sign * (cur - m) / s).clamp(-4.0, 4.0));
                }
            }
            usable.push(i);
        }
        let got: Vec<(f64, f64)> = zs.iter().zip(FEATURES.iter()).filter_map(|(z, f)| z.map(|v| (v, f.3))).collect();
        let w: f64 = got.iter().map(|g| g.1).sum();
        let index = (got.len() >= 2).then(|| got.iter().map(|g| g.0 * g.1).sum::<f64>() / w);
        out.push(Scored { date: n.date.clone(), index, z: zs, adjusted, quality });
    }
    out
}

/// Vascular component for the recovery and early-warning indices: the covariate-adjusted diastolic
/// delay z (positive = longer delay = more compliant arteries), per night date.
pub fn vascular_by_date(nights: &[NightShape]) -> std::collections::HashMap<String, f64> {
    score(nights).into_iter().filter_map(|s| s.z[0].map(|z| (s.date, -z))).collect()
}

/// Cuff fit: (mean cuff, mean index, slope, residual SD) for one of sys / dia.
fn fit(pairs: &[(f64, f64)], floor: f64) -> (f64, f64, f64, f64) {
    let n = pairs.len() as f64;
    let mx = pairs.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pairs.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = pairs.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let sxy: f64 = pairs.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let k = sxy / (sxx + RIDGE);
    let ss: f64 = pairs.iter().map(|p| (p.1 - my - k * (p.0 - mx)).powi(2)).sum();
    let sd = if pairs.len() > 1 { (ss / (n - 1.0)).sqrt() } else { 0.0 };
    (my, mx, k, sd.max(floor))
}

/// Mean of the values whose date falls in [from, to) (dates as YYYY-MM-DD strings).
fn window_mean<'a>(items: impl Iterator<Item = (&'a str, f64)>, from: &str, to: &str) -> (Option<f64>, usize) {
    let v: Vec<f64> = items.filter(|(d, _)| *d >= from && *d < to).map(|x| x.1).collect();
    let n = v.len();
    ((n > 0).then(|| v.iter().sum::<f64>() / n as f64), n)
}

fn shift_date(date: &str, days: i64) -> String {
    crate::training_plan::dn_of_key(date).map(|d| crate::training_plan::key_of(d + days)).unwrap_or_else(|| date.to_string())
}

/// Long-term view (weeks, not nights): the last 28 days vs the 28 before, for the index, the
/// night resting HR and the cuff. Endurance training lowers resting BP by ~3-4 mmHg
/// (Cornelissen & Smart 2013); day-to-day BP changes are within the measurement noise, so the
/// cuff belongs here and not in the daily recovery.
fn long_term(nights: &[NightShape], scored: &[Scored], cuff: &[Cuff]) -> Value {
    let Some(last) = nights.iter().map(|n| n.date.as_str()).chain(cuff.iter().map(|c| c.date.as_str())).max() else { return Value::Null };
    let end = shift_date(last, 1);
    let mid = shift_date(last, -27);
    let start = shift_date(last, -55);
    let block = |from: &str, to: &str| {
        let (ix, n_ix) = window_mean(scored.iter().filter_map(|s| s.index.map(|v| (s.date.as_str(), v))), from, to);
        let (rhr, _) = window_mean(nights.iter().filter_map(|n| n.cov[0].map(|v| (n.date.as_str(), v))), from, to);
        let (sys, n_c) = window_mean(cuff.iter().map(|c| (c.date.as_str(), c.sys)), from, to);
        let (dia, _) = window_mean(cuff.iter().map(|c| (c.date.as_str(), c.dia)), from, to);
        json!({"from": from, "to": shift_date(to, -1), "index_sd": ix.map(|v| round(v, 2)), "index_nights": n_ix,
               "resting_hr": rhr.map(|v| round(v, 1)), "cuff_sys": sys.map(|v| round(v, 1)), "cuff_dia": dia.map(|v| round(v, 1)), "cuff_readings": n_c})
    };
    let recent = block(&mid, &end);
    let before = block(&start, &mid);
    let delta = |k: &str, d: i32| match (recent[k].as_f64(), before[k].as_f64()) {
        (Some(a), Some(b)) => json!(round(a - b, d)),
        _ => Value::Null,
    };
    json!({"recent_28d": recent, "previous_28d": before,
           "change": {"index_sd": delta("index_sd", 2), "resting_hr": delta("resting_hr", 1), "cuff_sys": delta("cuff_sys", 1), "cuff_dia": delta("cuff_dia", 1)}})
}

pub fn trend(nights: &[NightShape], cuff: &[Cuff]) -> Value {
    let scored = score(nights);
    // cuff readings paired with the night of the same local day (the mean when several)
    let mut paired: Vec<(f64, f64, f64)> = Vec::new();
    let mut dates: Vec<&str> = cuff.iter().map(|c| c.date.as_str()).collect();
    dates.sort_unstable();
    dates.dedup();
    for d in dates {
        let rs: Vec<&Cuff> = cuff.iter().filter(|c| c.date == d).collect();
        if let Some(Some(ix)) = scored.iter().find(|s| s.date == d).map(|s| s.index) {
            let n = rs.len() as f64;
            paired.push((ix, rs.iter().map(|c| c.sys).sum::<f64>() / n, rs.iter().map(|c| c.dia).sum::<f64>() / n));
        }
    }
    let calibrated = paired.len() >= MIN_READINGS;
    let fs = calibrated.then(|| fit(&paired.iter().map(|p| (p.0, p.1)).collect::<Vec<_>>(), 5.0));
    let fd = calibrated.then(|| fit(&paired.iter().map(|p| (p.0, p.2)).collect::<Vec<_>>(), 4.0));
    let est = |f: &Option<(f64, f64, f64, f64)>, ix: f64| f.map(|(my, mx, k, sd)| json!({"value": round(my + k * (ix - mx), 0), "low": round(my + k * (ix - mx) - sd, 0), "high": round(my + k * (ix - mx) + sd, 0)}));
    let rows: Vec<Value> = scored.iter().map(|s| {
        let zs = &s.z;
        let mut r = json!({
            "date": s.date,
            "index_sd": s.index.map(|v| round(v, 2)),
            "z": {"diastolic_delay": zs[0].map(|v| round(v, 2)), "reflection_index": zs[1].map(|v| round(v, 2)), "b_over_a": zs[2].map(|v| round(v, 2))},
            "adjusted": s.adjusted,
            "quality": s.quality,
        });
        if let Some(ix) = s.index {
            r["level"] = json!(if ix >= 1.0 { "higher" } else if ix <= -1.0 { "lower" } else { "usual" });
            if calibrated {
                r["sys_mmhg"] = est(&fs, ix).unwrap_or(Value::Null);
                r["dia_mmhg"] = est(&fd, ix).unwrap_or(Value::Null);
            }
        }
        r
    }).collect();
    // what the adjustment removes, on all usable nights (per raw unit of each covariate)
    let usable: Vec<&NightShape> = nights.iter().zip(scored.iter()).filter(|(_, s)| s.quality.is_none()).map(|(n, _)| n).collect();
    let adjustment: Vec<Value> = FEATURES.iter().enumerate().map(|(k, f)| {
        let rows: Vec<(f64, [f64; 3])> = usable.iter().filter_map(|n| Some((n.values[k]?, full(&n.cov)?))).collect();
        let a = Adjust::fit(&rows);
        json!({"feature": f.0, "weight": f.3, "nights": rows.len(),
               "per_bpm": a.as_ref().map(|a| round(a.slopes()[0], 4)), "per_rpm": a.as_ref().map(|a| round(a.slopes()[1], 4)), "per_ln_rmssd": a.as_ref().map(|a| round(a.slopes()[2], 4))})
    }).collect();
    json!({
        "algorithm_version": ALGORITHM_VERSION,
        "nights": rows,
        "scored_nights": scored.iter().filter(|s| s.index.is_some()).count(),
        "excluded_nights": scored.iter().filter(|s| s.quality.is_some()).count(),
        "baseline_min_nights": MIN_BASELINE,
        "adjustment": adjustment,
        "long_term": long_term(nights, &scored, cuff),
        "calibration": {
            "calibrated": calibrated,
            "readings": cuff.len(),
            "paired_nights": paired.len(),
            "needed": MIN_READINGS,
            "sys": fs.map(|(my, mx, k, sd)| json!({"mean": round(my, 1), "index_mean": round(mx, 2), "mmhg_per_sd": round(k, 2), "residual_sd": round(sd, 1)})),
            "dia": fd.map(|(my, mx, k, sd)| json!({"mean": round(my, 1), "index_mean": round(mx, 2), "mmhg_per_sd": round(k, 2), "residual_sd": round(sd, 1)})),
        },
        "protocol": "matin, avant café et effort, assis 5 min, bras à hauteur du cœur ; 3 mesures à 1 min d'intervalle, moyenne des 2 dernières (ESH 2023)",
        "cuff": cuff.iter().rev().map(|c| json!({"id": c.id, "ts": c.ts, "date": c.date, "sys": c.sys, "dia": c.dia, "pulse": c.pulse, "n_readings": c.n_readings})).collect::<Vec<_>>(),
        "method": "night pulse-wave shape (diastolic delay 0.5, reflection index 0.25, b/a 0.25), each adjusted on the night's resting HR, respiration and ln RMSSD (per-person ridge), robust z vs the previous usable nights; mmHg only from the user's cuff readings",
    })
}

// ------------------------------------------------------------------ database / bridge

fn load(conn: &Connection) -> GooseResult<(Vec<NightShape>, Vec<Cuff>)> {
    ensure_tables(conn)?;
    let has_days: bool = conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='whoop_lab_days'", [], |r| r.get::<_, i64>(0))? > 0;
    let mut nights = Vec::new();
    if has_days {
        let mut st = conn.prepare("SELECT date_key, result_json FROM whoop_lab_days ORDER BY date_key")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (date, js) = row?;
            let Ok(v) = serde_json::from_str::<Value>(&js) else { continue };
            if let Some(n) = night_of(&date, &v["night"]) {
                nights.push(n);
            }
        }
    }
    let mut st = conn.prepare("SELECT id, ts, local_date, sys, dia, pulse, n_readings FROM bp_cuff ORDER BY ts")?;
    let cuff = st.query_map([], |r| Ok(Cuff { id: r.get(0)?, ts: r.get(1)?, date: r.get(2)?, sys: r.get(3)?, dia: r.get(4)?, pulse: r.get(5)?, n_readings: r.get(6)? }))?.collect::<Result<Vec<_>, _>>()?;
    Ok((nights, cuff))
}

#[derive(Debug, Deserialize)]
pub struct TrendArgs {
    pub database_path: String,
}

pub fn trend_db(args: &TrendArgs) -> GooseResult<Value> {
    let conn = Connection::open(&args.database_path)?;
    let (nights, cuff) = load(&conn)?;
    Ok(trend(&nights, &cuff))
}

#[derive(Debug, Deserialize)]
pub struct CuffReading {
    pub sys: f64,
    pub dia: f64,
    #[serde(default)]
    pub pulse: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct AddCuffArgs {
    pub database_path: String,
    pub ts: i64,
    /// local calendar day of the reading (YYYY-MM-DD), the night it is paired with
    pub local_date: String,
    /// one entry, or the successive readings of a session (`readings`)
    #[serde(default)]
    pub sys: Option<f64>,
    #[serde(default)]
    pub dia: Option<f64>,
    #[serde(default)]
    pub pulse: Option<f64>,
    #[serde(default)]
    pub readings: Vec<CuffReading>,
}

/// ESH 2023: of three readings 1 min apart, the first is dropped (alerting reaction) and the last
/// two are averaged; with two, both are averaged.
pub fn session_mean(readings: &[CuffReading]) -> Option<(f64, f64, Option<f64>, usize)> {
    let used: &[CuffReading] = if readings.len() >= 3 { &readings[readings.len() - 2..] } else { readings };
    if used.is_empty() {
        return None;
    }
    let n = used.len() as f64;
    let pulses: Vec<f64> = used.iter().filter_map(|r| r.pulse).collect();
    Some((
        used.iter().map(|r| r.sys).sum::<f64>() / n,
        used.iter().map(|r| r.dia).sum::<f64>() / n,
        (!pulses.is_empty()).then(|| pulses.iter().sum::<f64>() / pulses.len() as f64),
        used.len(),
    ))
}

pub fn add_cuff(args: &AddCuffArgs) -> GooseResult<Value> {
    let mut readings: Vec<CuffReading> = args.readings.iter().map(|r| CuffReading { sys: r.sys, dia: r.dia, pulse: r.pulse }).collect();
    if let (Some(sys), Some(dia)) = (args.sys, args.dia) {
        readings.push(CuffReading { sys, dia, pulse: args.pulse });
    }
    if readings.is_empty() || readings.iter().any(|r| !(60.0..=260.0).contains(&r.sys) || !(30.0..=160.0).contains(&r.dia) || r.dia >= r.sys) {
        return Err(crate::GooseError::message("tension hors plage (systolique 60-260, diastolique 30-160, diastolique < systolique)"));
    }
    let (sys, dia, pulse, n) = session_mean(&readings).expect("non-empty");
    let conn = Connection::open(&args.database_path)?;
    ensure_tables(&conn)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    conn.execute(
        "INSERT INTO bp_cuff (ts, local_date, sys, dia, pulse, created_at, n_readings) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![args.ts, args.local_date, round(sys, 1), round(dia, 1), pulse.map(|p| round(p, 0)), now, n as i64],
    )?;
    Ok(json!({"id": conn.last_insert_rowid(), "sys": round(sys, 1), "dia": round(dia, 1), "n_readings": n}))
}

#[derive(Debug, Deserialize)]
pub struct DeleteCuffArgs {
    pub database_path: String,
    pub id: i64,
}

pub fn delete_cuff(args: &DeleteCuffArgs) -> GooseResult<Value> {
    let conn = Connection::open(&args.database_path)?;
    ensure_tables(&conn)?;
    Ok(json!({"deleted": conn.execute("DELETE FROM bp_cuff WHERE id = ?1", [args.id])?}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn night(i: usize, delay: f64, ri: f64, ba: f64) -> NightShape {
        NightShape { date: format!("2026-11-{:02}", i + 1), values: [Some(delay), Some(ri), Some(ba)], ..Default::default() }
    }

    fn base() -> Vec<NightShape> {
        (0..10).map(|i| night(i, 250.0 + (i % 3) as f64 * 10.0, 1.0 + (i % 2) as f64 * 0.04, -0.40 + (i % 3) as f64 * 0.02)).collect()
    }

    #[test]
    fn index_needs_a_baseline_and_follows_the_signs() {
        let mut n = base();
        n.push(night(10, 215.0, 1.12, -0.30)); // shorter delay, higher reflection, higher b/a
        n.push(night(11, 290.0, 0.90, -0.50));
        let s = score(&n);
        assert!(s[..MIN_BASELINE].iter().all(|x| x.index.is_none()));
        assert!(s[10].index.unwrap() > 1.0, "{:?}", s[10]);
        assert!(s[11].index.unwrap() < -1.0, "{:?}", s[11]);
    }

    #[test]
    fn calibration_needs_three_paired_readings_and_tracks_the_index() {
        let mut n = base();
        n.push(night(10, 215.0, 1.12, -0.30));
        n.push(night(11, 290.0, 0.90, -0.50));
        n.push(night(12, 255.0, 1.02, -0.38));
        let c = |id: i64, d: usize, sys: f64, dia: f64| Cuff { id, ts: id, date: format!("2026-11-{:02}", d + 1), sys, dia, pulse: None, n_readings: 1 };
        let two = trend(&n, &[c(1, 10, 135.0, 85.0), c(2, 11, 115.0, 72.0)]);
        assert_eq!(two["calibration"]["calibrated"], false);
        assert!(two["nights"][10]["sys_mmhg"].is_null());
        let three = trend(&n, &[c(1, 10, 135.0, 85.0), c(2, 11, 115.0, 72.0), c(3, 12, 124.0, 78.0)]);
        assert_eq!(three["calibration"]["calibrated"], true);
        let hi = three["nights"][10]["sys_mmhg"]["value"].as_f64().unwrap();
        let lo = three["nights"][11]["sys_mmhg"]["value"].as_f64().unwrap();
        assert!(hi > lo, "{hi} {lo}");
        // shrunk toward the cuff mean, never past the readings
        assert!(hi <= 135.0 && lo >= 115.0);
        // a reading on a night without a template does not count as paired
        let unpaired = trend(&n, &[c(1, 2, 120.0, 80.0), c(2, 3, 121.0, 80.0), c(3, 4, 119.0, 79.0)]);
        assert_eq!(unpaired["calibration"]["paired_nights"], 0);
    }

    #[test]
    fn heart_rate_driven_shape_changes_are_removed() {
        // 20 nights where the delay only follows resting HR (-2.5 ms/bpm), then a night with a high
        // HR and the matching short delay: not a vascular change once adjusted
        let mut n: Vec<NightShape> = (0..20).map(|i| {
            let hr = 50.0 + (i % 5) as f64 * 2.0;
            let ln = 4.0 - (i % 4) as f64 * 0.05;
            let resp = 14.0 + (i % 3) as f64 * 0.5;
            NightShape { date: format!("2026-11-{:02}", i + 1), values: [Some(380.0 - 2.5 * hr + (i % 2) as f64), Some(0.5 + 0.12 * ln), Some(-0.40 + (i % 3) as f64 * 0.01)],
                         cov: [Some(hr), Some(resp), Some(ln)], perfusion: Some(2.0), split_half_r: Some(0.999), beats: Some(600.0) }
        }).collect();
        let mut hot = n[0].clone();
        hot.date = "2026-11-21".into();
        hot.cov = [Some(62.0), Some(14.5), Some(3.85)];
        hot.values = [Some(380.0 - 2.5 * 62.0), Some(0.5 + 0.12 * 3.85), Some(-0.39)];
        n.push(hot);
        let s = score(&n);
        let last = s.last().unwrap();
        assert!(last.adjusted);
        assert!(last.index.unwrap().abs() < 1.0, "{:?}", last);
        // the same night without covariates would have read as a large rise
        let raw: Vec<NightShape> = n.iter().map(|x| NightShape { cov: [None; 3], ..x.clone() }).collect();
        assert!(score(&raw).last().unwrap().z[0].unwrap() > 2.0);
    }

    #[test]
    fn unreliable_templates_are_not_scored() {
        let mut n = base();
        for x in n.iter_mut() {
            x.perfusion = Some(2.0);
            x.split_half_r = Some(0.999);
        }
        let mut weak = n[0].clone();
        weak.date = "2026-11-11".into();
        weak.perfusion = Some(0.7);
        n.push(weak.clone());
        let mut noisy = weak;
        noisy.date = "2026-11-12".into();
        noisy.perfusion = Some(2.0);
        noisy.split_half_r = Some(0.9);
        n.push(noisy);
        let s = score(&n);
        assert_eq!(s[10].quality, Some("low_perfusion"));
        assert_eq!(s[11].quality, Some("template_unstable"));
        assert!(s[10].index.is_none() && s[11].index.is_none());
    }

    #[test]
    fn cuff_session_drops_the_first_of_three() {
        let r = |sys: f64, dia: f64| CuffReading { sys, dia, pulse: Some(60.0) };
        let (sys, dia, _, n) = session_mean(&[r(140.0, 90.0), r(126.0, 80.0), r(124.0, 78.0)]).unwrap();
        assert_eq!((sys, dia, n), (125.0, 79.0, 2));
        assert_eq!(session_mean(&[r(130.0, 80.0)]).unwrap().3, 1);
    }

    #[test]
    fn real_nights_trend() {
        // GOOSE_BP_DB=<copy of the phone database> cargo test --release --lib real_nights_trend -- --nocapture
        let Ok(path) = std::env::var("GOOSE_BP_DB") else { return };
        let v = trend_db(&TrendArgs { database_path: path }).unwrap();
        for n in v["nights"].as_array().unwrap() {
            println!("{} {} {} {} {}", n["date"], n["index_sd"], n["z"], n["adjusted"], n["quality"]);
        }
        println!("adjustment {}", v["adjustment"]);
        println!("long_term {}", v["long_term"]);
    }
}
