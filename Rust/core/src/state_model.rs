//! One model of the athlete's state (`state-2`, shadow mode).
//!
//! The morning engine (training_plan.rs) reads a dozen signals through separate rules and
//! thresholds. This module estimates, every day, four hidden states with their uncertainty, from
//! all the same signals at once, with a linear Kalman filter:
//!
//! | state | meaning | moves with | seen through |
//! |---|---|---|---|
//! | `P` capacity | running level (VDOT) | slow random walk + training above maintenance | VDOT of each run / race |
//! | `F` cardio load | acute cardiovascular load, in "typical days" | TRIMP of each day, decays with tau_F | HRV, resting HR, legs, energy, VDOT |
//! | `M` mechanical load | acute impact load, in "typical days" | running minutes (+ walking / 6), decays with tau_M | legs |
//! | `S` systemic stress | illness, short sleep, alcohol, shifts | sleep deficit, then decays with tau_S | HRV, resting HR, skin temperature, respiration, energy |
//!
//! F and M are expressed relative to their own chronic level (28-day mean of the daily load), so
//! that "F - C" is the training balance (Banister TSB, Kolossa et al. 2017 for the Kalman form).
//!
//! Physiological channels are first turned into personal residuals by a local-level model (random
//! walk level + night noise, the "smallest worthwhile change" coming from the measured noise, not a
//! generic 0.5 SD). The residuals and the check-in then update the states. The time constants are
//! fitted to the person by maximum likelihood over a small grid (one-step-ahead innovations), and
//! the validation block reports morning prediction errors against a naive baseline
//! (Imbach et al. 2022: judge a load-response model on what it predicts, not on its fit).
//!
//! Shadow mode: the result is published as `state_model` in `whoop_lab.analyze`; no decision of the
//! plan uses it yet.

use serde_json::{json, Value};

pub const MODEL_VERSION: &str = "state-2";
const N: usize = 4;
const IP: usize = 0;
const IF: usize = 1;
const IM: usize = 2;
const IS: usize = 3;

type Mat = [[f64; N]; N];
type Vecn = [f64; N];

/// What one day brings. Physiological values are raw (the model makes them personal); loads are raw
/// daily sums; check-in values are 1 (bad) .. 5 (great).
#[derive(Debug, Clone, Default)]
pub struct DayObs {
    pub date: String,
    pub ln_rmssd: Option<f64>,
    pub rhr: Option<f64>,
    pub skin: Option<f64>,
    pub resp: Option<f64>,
    pub asleep_min: Option<f64>,
    pub need_min: f64,
    pub energy: Option<f64>,
    pub legs: Option<f64>,
    /// cardio load of the day (Edwards TRIMP)
    pub trimp: f64,
    /// mechanical load of the day: running minutes + walking minutes / 6
    pub mech: f64,
    /// VDOT observations of the day with their weight (0..3)
    pub vdot: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub tau_f: f64,
    pub tau_m: f64,
    pub tau_s: f64,
    /// chronic window (days) for the balance F - C
    pub tau_c: f64,
    /// VDOT gained per day per unit of normalised load above maintenance
    pub gain_p: f64,
    pub maintenance: f64,
    /// systemic stress added per hour of sleep below need
    pub sleep_gain: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params { tau_f: 5.0, tau_m: 7.0, tau_s: 2.0, tau_c: 28.0, gain_p: 0.01, maintenance: 0.8, sleep_gain: 0.35 }
    }
}

/// Personal baseline of one channel: random-walk level + white night noise (local-level model).
#[derive(Debug, Clone)]
struct LocalLevel {
    level: Option<f64>,
    var: f64,
    q: f64,
    r: f64,
}

impl LocalLevel {
    /// `r` from the median absolute successive difference of the whole series (robust night-to-night
    /// noise); the level moves with q = r / 50 (half-life of a few weeks).
    fn new(series: &[Option<f64>]) -> Option<Self> {
        let v: Vec<f64> = series.iter().flatten().copied().collect();
        if v.len() < 5 {
            return None;
        }
        let mut d: Vec<f64> = v.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
        let mad = median(&mut d)?;
        let sd = (mad * 1.4826 / std::f64::consts::SQRT_2).max(1e-6);
        let r = sd * sd;
        Some(LocalLevel { level: None, var: 0.0, q: r / 50.0, r })
    }

    /// Standardised residual of `y` against the predicted level, then update. The first few values
    /// only build the level.
    fn step(&mut self, y: Option<f64>) -> Option<f64> {
        let Some(y) = y else {
            self.var += self.q;
            return None;
        };
        match self.level {
            None => {
                self.level = Some(y);
                self.var = self.r;
                None
            }
            Some(l) => {
                let pv = self.var + self.q;
                let z = (y - l) / (pv + self.r).sqrt();
                // robust update: a 4-sigma night moves the level as a 4-sigma night, no more
                let yc = l + z.clamp(-4.0, 4.0) * (pv + self.r).sqrt();
                let k = pv / (pv + self.r);
                self.level = Some(l + k * (yc - l));
                self.var = (1.0 - k) * pv;
                Some(z.clamp(-4.0, 4.0))
            }
        }
    }

    /// smallest change of the level that exceeds the night noise (1 SD of the noise)
    fn swc(&self) -> f64 {
        self.r.sqrt()
    }
}

struct Row {
    h: Vecn,
    d: f64,
    y: f64,
    r: f64,
    name: &'static str,
}

#[derive(Debug, Clone, Default)]
struct Skill {
    n: usize,
    abs_model: f64,
    abs_naive: f64,
    nis: f64,
}

pub struct Run {
    pub params: Params,
    pub loglik: f64,
    pub days: Vec<Value>,
    skill: std::collections::BTreeMap<&'static str, Skill>,
    pub last: Option<(Vecn, Mat, f64, f64)>,
    pub swc: Value,
}

fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

fn round(v: f64, d: i32) -> f64 {
    let p = 10f64.powi(d);
    (v * p).round() / p
}

/// Standard normal CDF (Abramowitz & Stegun 7.1.26, |error| < 1.5e-7).
fn phi(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs() / std::f64::consts::SQRT_2);
    let y = 1.0 - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t + 0.254_829_592) * t * (-(x * x) / 2.0).exp();
    if x >= 0.0 { 0.5 * (1.0 + y) } else { 0.5 * (1.0 - y) }
}

fn scale_of(v: impl Iterator<Item = f64>) -> f64 {
    let mut nz: Vec<f64> = v.filter(|x| *x > 0.0).collect();
    median(&mut nz).unwrap_or(1.0).max(1e-6)
}

/// Run the filter over the days in order.
pub fn run(obs: &[DayObs], p: Params) -> Run {
    run_frozen(obs, p, obs.len())
}

/// Freeze scales, noise and the initial capacity on the calibration prefix. Score the
/// suffix from the morning prior, before assimilating any channel of the same morning.
fn run_frozen(obs: &[DayObs], p: Params, split: usize) -> Run {
    let calibration = &obs[..split];
    let trimp_scale = scale_of(calibration.iter().map(|o| o.trimp));
    let mech_scale = scale_of(calibration.iter().map(|o| o.mech));
    let ch = |f: fn(&DayObs) -> Option<f64>| calibration.iter().map(f).collect::<Vec<_>>();
    let mut hrv = LocalLevel::new(&ch(|o| o.ln_rmssd));
    let mut rhr = LocalLevel::new(&ch(|o| o.rhr));
    let mut skin = LocalLevel::new(&ch(|o| o.skin));
    let mut resp = LocalLevel::new(&ch(|o| o.resp));
    let swc = json!({
        "ln_rmssd": hrv.as_ref().map(|l| round(l.swc(), 3)),
        "rhr_bpm": rhr.as_ref().map(|l| round(l.swc(), 2)),
        "skin_c": skin.as_ref().map(|l| round(l.swc(), 2)),
        "resp_rpm": resp.as_ref().map(|l| round(l.swc(), 2)),
    });

    let (af, am, as_, ac) = ((-1.0 / p.tau_f).exp(), (-1.0 / p.tau_m).exp(), (-1.0 / p.tau_s).exp(), (-1.0 / p.tau_c).exp());
    let a: Vecn = [1.0, af, am, as_];
    let q: Vecn = [0.03f64.powi(2), 0.15f64.powi(2), 0.15f64.powi(2), 0.35f64.powi(2)];

    // state: P starts at the first VDOT observation (or unknown, large variance); loads at 1 typical day
    let first_vdot = calibration.iter().flat_map(|o| o.vdot.iter()).map(|v| v.0).next();
    let mut x: Vecn = [first_vdot.unwrap_or(45.0), 1.0, 1.0, 0.0];
    let mut pm: Mat = [[0.0; N]; N];
    pm[IP][IP] = if first_vdot.is_some() { 4.0 } else { 400.0 };
    pm[IF][IF] = 0.5;
    pm[IM][IM] = 0.5;
    pm[IS][IS] = 0.5;
    let (mut c, mut cm) = (1.0f64, 1.0f64);
    let mut prev_load = (0.0f64, 0.0f64);
    let mut loglik = 0.0;
    let mut days = Vec::with_capacity(obs.len());
    let mut skill: std::collections::BTreeMap<&'static str, Skill> = Default::default();

    for (t, o) in obs.iter().enumerate() {
        // ---- predict: yesterday's loads, last night's sleep
        if t > 0 {
            let (lc, lm) = prev_load;
            let deficit_h = o.asleep_min.map(|a| ((o.need_min - a) / 60.0).max(0.0)).unwrap_or(0.0);
            let u: Vecn = [p.gain_p * (lc - p.maintenance), (1.0 - af) * lc, (1.0 - am) * lm, p.sleep_gain * deficit_h];
            for i in 0..N {
                x[i] = a[i] * x[i] + u[i];
            }
            for i in 0..N {
                for j in 0..N {
                    pm[i][j] *= a[i] * a[j];
                }
                pm[i][i] += q[i];
            }
            c = ac * c + (1.0 - ac) * lc;
            cm = ac * cm + (1.0 - ac) * lm;
        }
        let prior_x = x;
        let prior_pm = pm;

        // ---- observations of the morning (and the day's runs)
        let mut rows: Vec<Row> = Vec::new();
        let mut push = |name: &'static str, h: Vecn, d: f64, y: Option<f64>, r: f64| {
            if let Some(y) = y {
                rows.push(Row { h, d, y, r, name });
            }
        };
        // HRV down with acute cardio load above the chronic level and with systemic stress
        push("ln_rmssd", [0.0, -0.6, 0.0, -0.7], 0.6 * c, hrv.as_mut().and_then(|l| l.step(o.ln_rmssd)), 0.6);
        push("rhr", [0.0, 0.5, 0.0, 0.7], -0.5 * c, rhr.as_mut().and_then(|l| l.step(o.rhr)), 0.6);
        push("skin", [0.0, 0.0, 0.0, 0.8], 0.0, skin.as_mut().and_then(|l| l.step(o.skin)), 0.8);
        push("resp", [0.0, 0.0, 0.0, 0.6], 0.0, resp.as_mut().and_then(|l| l.step(o.resp)), 0.8);
        // check-in, centred on 3 and turned into "badness"
        push("legs", [0.0, 0.3, 0.8, 0.0], -0.3 * c - 0.8 * cm, o.legs.map(|v| 3.0 - v), 0.6);
        push("energy", [0.0, 0.3, 0.0, 0.5], -0.3 * c, o.energy.map(|v| 3.0 - v), 0.7);
        for &(v, w) in &o.vdot {
            // a fatigued runner runs below capacity
            push("vdot", [1.0, -0.5, 0.0, -0.3], 0.5 * c, Some(v), (1.5 / w.clamp(0.2, 3.0)).powi(2));
        }

        // ---- sequential scalar updates (observations are independent given the state)
        for row in &rows {
            let pred = dot(&row.h, &x) + row.d;
            let ph = matvec(&pm, &row.h);
            let s = dot(&row.h, &ph) + row.r;
            let innov = row.y - pred;
            loglik += -0.5 * ((2.0 * std::f64::consts::PI * s).ln() + innov * innov / s);
            if t >= split && row.name != "vdot" {
                let err = row.y - dot(&row.h, &prior_x) - row.d;
                let variance = dot(&row.h, &matvec(&prior_pm, &row.h)) + row.r;
                let sk = skill.entry(row.name).or_default();
                sk.n += 1;
                sk.abs_model += err.abs();
                sk.abs_naive += row.y.abs();
                sk.nis += err * err / variance;
            }
            let k: Vecn = std::array::from_fn(|i| ph[i] / s);
            for i in 0..N {
                x[i] += k[i] * innov;
            }
            for i in 0..N {
                for j in 0..N {
                    pm[i][j] -= k[i] * ph[j];
                }
            }
        }
        x[IF] = x[IF].max(0.0);
        x[IM] = x[IM].max(0.0);

        let lc = o.trimp / trimp_scale;
        let lm = o.mech / mech_scale;
        prev_load = (lc, lm);
        days.push(day_json(o, &x, &pm, &prior_x, c, cm, rows.len(), lc, lm));
    }
    Run { params: p, loglik, days, skill, last: Some((x, pm, c, cm)), swc }
}

fn dot(a: &Vecn, b: &Vecn) -> f64 {
    (0..N).map(|i| a[i] * b[i]).sum()
}

fn matvec(m: &Mat, v: &Vecn) -> Vecn {
    std::array::from_fn(|i| (0..N).map(|j| m[i][j] * v[j]).sum())
}

/// Probability that a + b·x exceeds `thr`, x ~ N(mean, var).
fn p_above(mean: f64, var: f64, thr: f64) -> f64 {
    phi((mean - thr) / var.max(1e-9).sqrt())
}

#[allow(clippy::too_many_arguments)]
fn day_json(o: &DayObs, x: &Vecn, pm: &Mat, prior: &Vecn, c: f64, cm: f64, n_obs: usize, lc: f64, lm: f64) -> Value {
    let sd = |i: usize| pm[i][i].max(0.0).sqrt();
    let bal = x[IF] - c;
    let mbal = x[IM] - cm;
    // performance available today: capacity minus what the acute load and stress take
    let perf = x[IP] - 0.5 * bal - 0.3 * x[IS];
    let perf_var = pm[IP][IP] + 0.25 * pm[IF][IF] + 0.09 * pm[IS][IS] - pm[IP][IF] - 0.6 * pm[IP][IS] + 0.3 * pm[IF][IS];
    // readings of the state, as probabilities (thresholds in the state's own units)
    let p_sys_red = p_above(x[IS], pm[IS][IS], 1.5);
    let p_sys_amber = p_above(x[IS], pm[IS][IS], 0.75);
    let p_load_red = p_above(bal, pm[IF][IF], 1.0);
    let p_load_amber = p_above(bal, pm[IF][IF], 0.5);
    let p_mech_red = p_above(mbal, pm[IM][IM], 1.0);
    let p_mech_amber = p_above(mbal, pm[IM][IM], 0.5);
    let level = |red: f64, amber: f64| if red >= 0.5 { "red" } else if amber >= 0.5 { "amber" } else { "green" };
    // ready for a key session: no amber anywhere (marginals, treated as independent)
    let ready = (1.0 - p_sys_amber) * (1.0 - p_load_amber) * (1.0 - p_mech_amber);
    json!({
        "date": o.date,
        "observations": n_obs,
        "inputs": {"cardio_load": round(lc, 2), "mech_load": round(lm, 2)},
        "capacity_vdot": {"mean": round(x[IP], 2), "sd": round(sd(IP), 2)},
        "cardio_load": {"mean": round(x[IF], 2), "sd": round(sd(IF), 2), "chronic": round(c, 2), "balance": round(bal, 2)},
        "mech_load": {"mean": round(x[IM], 2), "sd": round(sd(IM), 2), "chronic": round(cm, 2), "balance": round(mbal, 2)},
        "systemic": {"mean": round(x[IS], 2), "sd": round(sd(IS), 2), "prior": round(prior[IS], 2)},
        "performance_vdot": {"mean": round(perf, 2), "sd": round(perf_var.max(0.0).sqrt(), 2)},
        "dimensions": {
            "systemic": {"level": level(p_sys_red, p_sys_amber), "p_red": round(p_sys_red, 3), "p_amber": round(p_sys_amber, 3)},
            "cardio": {"level": level(p_load_red, p_load_amber), "p_red": round(p_load_red, 3), "p_amber": round(p_load_amber, 3)},
            "mechanical": {"level": level(p_mech_red, p_mech_amber), "p_red": round(p_mech_red, 3), "p_amber": round(p_mech_amber, 3)},
        },
        "p_ready_key_session": round(ready, 3),
    })
}

/// Grid of time constants, kept when it gives the highest one-step-ahead likelihood.
pub fn fit(obs: &[DayObs]) -> Run {
    let mut best: Option<Run> = None;
    for tf in [3.0, 5.0, 7.0, 10.0] {
        for tm in [5.0, 7.0, 10.0, 14.0] {
            for ts in [1.0, 2.0, 3.0] {
                let r = run(obs, Params { tau_f: tf, tau_m: tm, tau_s: ts, ..Params::default() });
                if best.as_ref().is_none_or(|b| r.loglik > b.loglik) {
                    best = Some(r);
                }
            }
        }
    }
    best.unwrap_or_else(|| run(obs, Params::default()))
}

/// What-if: the state after `plan` days of (cardio load, mechanical load, sleep deficit h), loads in
/// typical days (1 = a median training day). Returns one point per day.
pub fn forecast(r: &Run, plan: &[(f64, f64, f64)]) -> Vec<Value> {
    let Some((mut x, mut pm, mut c, mut cm)) = r.last else { return Vec::new() };
    let p = r.params;
    let (af, am, as_, ac) = ((-1.0 / p.tau_f).exp(), (-1.0 / p.tau_m).exp(), (-1.0 / p.tau_s).exp(), (-1.0 / p.tau_c).exp());
    let a: Vecn = [1.0, af, am, as_];
    let q: Vecn = [0.03f64.powi(2), 0.15f64.powi(2), 0.15f64.powi(2), 0.35f64.powi(2)];
    plan.iter().enumerate().map(|(k, &(lc, lm, def))| {
        let u: Vecn = [p.gain_p * (lc - p.maintenance), (1.0 - af) * lc, (1.0 - am) * lm, p.sleep_gain * def.max(0.0)];
        for i in 0..N {
            x[i] = a[i] * x[i] + u[i];
            for j in 0..N {
                pm[i][j] *= a[i] * a[j];
            }
        }
        for i in 0..N {
            pm[i][i] += q[i];
        }
        c = ac * c + (1.0 - ac) * lc;
        cm = ac * cm + (1.0 - ac) * lm;
        let bal = x[IF] - c;
        json!({"day": k + 1, "capacity_vdot": round(x[IP], 2), "balance": round(bal, 2), "mech_balance": round(x[IM] - cm, 2),
               "systemic": round(x[IS], 2), "performance_vdot": round(x[IP] - 0.5 * bal - 0.3 * x[IS], 2),
               "p_ready_key_session": round((1.0 - p_above(x[IS], pm[IS][IS], 0.75)) * (1.0 - p_above(bal, pm[IF][IF], 0.5)) * (1.0 - p_above(x[IM] - cm, pm[IM][IM], 0.5)), 3)})
    }).collect()
}

/// Build the day observations from the analysis days and the plan's level trace.
pub fn observations(days: &[Value], checkins: &std::collections::HashMap<String, (Option<f64>, Option<f64>)>, training: &Value) -> Vec<DayObs> {
    let mut vdot: std::collections::HashMap<String, Vec<(f64, f64)>> = Default::default();
    for t in training["fitness"]["trace"].as_array().into_iter().flatten() {
        let (Some(d), Some(v)) = (t["date"].as_str(), t["obs"].as_f64()) else { continue };
        let w = t["weight"].as_f64().unwrap_or(match t["kind"].as_str() {
            Some("race") => 3.0,
            Some("relation") => 0.75,
            _ => 1.0,
        });
        vdot.entry(d.to_string()).or_default().push((v, w));
    }
    days.iter().map(|d| {
        let n = &d["night"];
        let date = d["date"].as_str().unwrap_or("").to_string();
        let ci = checkins.get(&date);
        let day = &d["day"];
        DayObs {
            ln_rmssd: n["hrv_night"]["ln_rmssd"].as_f64(),
            rhr: n["resting_hr_bpm"].as_f64(),
            skin: n["skin_temp_c"].as_f64(),
            resp: n["respiration"]["rpm"].as_f64(),
            asleep_min: if n["sleep_duration_status"] == "INCOMPLETE_LOWER_BOUND" { None } else { n["asleep_min"].as_f64() },
            need_min: 480.0,
            energy: ci.and_then(|c| c.0),
            legs: ci.and_then(|c| c.1),
            trimp: day["edwards_trimp"].as_f64().unwrap_or(0.0),
            mech: day["run_min"].as_f64().unwrap_or(0.0) + day["walk_min"].as_f64().unwrap_or(0.0) / 6.0,
            vdot: vdot.remove(&date).unwrap_or_default(),
            date,
        }
    }).collect()
}

/// The `state_model` block of `whoop_lab.analyze`.
pub fn analyze(obs: &[DayObs]) -> Value {
    if obs.len() < 7 {
        return json!({"version": MODEL_VERSION, "available": false, "reason": "fewer than 7 days"});
    }
    // Fit today's descriptive state on all available history. Evaluate a separate,
    // frozen replay so validation cannot delay the live estimate by two weeks.
    let r = fit(obs);
    let validate = obs.len() >= 42;
    let split = if validate { obs.len() - 14 } else { obs.len() };
    let mut validation_params = Value::Null;
    let held_out = if validate {
        // Historical pace-derived observations may have been recalculated using today's
        // thresholds. Omit them from the physiological validation replay.
        let mut replay = obs.to_vec();
        for day in &mut replay { day.vdot.clear(); }
        let params = fit(&replay[..split]).params;
        validation_params = json!({"tau_cardio_d": params.tau_f, "tau_mech_d": params.tau_m, "tau_systemic_d": params.tau_s});
        run_frozen(&replay, params, split).skill
    } else { Default::default() };
    let skill: serde_json::Map<String, Value> = held_out.iter().filter(|(_, s)| s.n >= 5).map(|(k, s)| {
        (k.to_string(), json!({
            "n": s.n,
            "mae_model": round(s.abs_model / s.n as f64, 3),
            "mae_baseline": round(s.abs_naive / s.n as f64, 3),
            "skill": (s.abs_naive > 1e-9).then(|| round(1.0 - s.abs_model / s.abs_naive, 3)),
            "normalised_innovation": round(s.nis / s.n as f64, 2),
        }))
    }).collect();
    let rest = forecast(&r, &[(0.3, 0.2, 0.0); 3]);
    let key = forecast(&r, &[(1.8, 1.5, 0.0), (0.5, 0.4, 0.0), (0.5, 0.4, 0.0)]);
    let today = r.days.last().cloned().unwrap_or(Value::Null);
    json!({
        "version": MODEL_VERSION,
        "available": true,
        "mode": "shadow",
        "params": {"tau_cardio_d": r.params.tau_f, "tau_mech_d": r.params.tau_m, "tau_systemic_d": r.params.tau_s, "tau_chronic_d": r.params.tau_c},
        "loglik": round(r.loglik, 1),
        "smallest_worthwhile_change": r.swc,
        "validation": {"available": validate, "fit_days": split, "evaluation_days": obs.len() - split,
            "first_evaluation_date": obs.get(split).map(|o| &o.date), "params": validation_params, "vdot_excluded": true,
            "conditioned_on": "previous loads and last sleep; all current channels held out together"},
        "skill": skill,
        "today": today,
        "what_if": {"rest_3_days": rest, "key_session_tomorrow": key},
        "days": r.days.iter().rev().take(60).rev().cloned().collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(i: usize, trimp: f64, hrv: f64, rhr: f64) -> DayObs {
        DayObs { date: format!("d{i:03}"), ln_rmssd: Some(hrv), rhr: Some(rhr), skin: Some(33.0), resp: Some(15.5),
                 asleep_min: Some(470.0), need_min: 480.0, trimp, mech: trimp / 4.0, ..Default::default() }
    }

    /// deterministic pseudo-noise
    fn noise(i: usize, k: f64) -> f64 {
        (((i as f64) * 12.9898 + k).sin() * 43758.5453).fract() - 0.5
    }

    fn steady(n: usize) -> Vec<DayObs> {
        (0..n).map(|i| day(i, if i % 7 == 6 { 0.0 } else { 80.0 }, 4.0 + 0.08 * noise(i, 1.0), 50.0 + 1.5 * noise(i, 2.0))).collect()
    }

    #[test]
    fn held_out_error_is_independent_of_other_channels_this_morning() {
        let mut d = steady(42);
        let before = analyze(&d);
        d[41].ln_rmssd = Some(2.0);
        d[41].vdot = vec![(80.0, 3.0)];
        let after = analyze(&d);
        assert_eq!(before["validation"]["fit_days"], 28);
        assert_eq!(before["skill"]["rhr"]["n"], 14);
        assert_eq!(before["skill"]["rhr"], after["skill"]["rhr"]);
        assert_eq!(before["validation"], after["validation"]);
        assert!(analyze(&d[..41])["skill"].as_object().unwrap().is_empty());
    }

    #[test]
    fn steady_training_stays_green() {
        let v = analyze(&steady(60));
        assert_eq!(v["available"], true);
        let t = &v["today"];
        assert_eq!(t["dimensions"]["systemic"]["level"], "green", "{t}");
        assert!(t["p_ready_key_session"].as_f64().unwrap() > 0.4, "{t}");
    }

    #[test]
    fn illness_pattern_raises_systemic_state() {
        let mut d = steady(50);
        // three nights: resting HR +6 bpm, HRV down, skin +0.8 °C, breathing +2/min, no training
        for i in 47..50 {
            d[i].rhr = Some(56.0);
            d[i].ln_rmssd = Some(3.6);
            d[i].skin = Some(33.8);
            d[i].resp = Some(17.5);
            d[i].trimp = 0.0;
        }
        let v = analyze(&d);
        let t = &v["today"];
        assert_ne!(t["dimensions"]["systemic"]["level"], "green", "{t}");
        assert!(t["systemic"]["mean"].as_f64().unwrap() > 0.75, "{t}");
        // and it comes from the systemic state, not from the cardio load (no training those days)
        assert!(t["cardio_load"]["balance"].as_f64().unwrap() < 0.5, "{t}");
    }

    #[test]
    fn heavy_block_shows_as_cardio_balance() {
        let mut d = steady(50);
        // six hard days, absorbed badly: HRV down a little, resting HR up a little, heavy legs
        for i in 44..50 {
            d[i].trimp = 260.0;
            d[i].mech = 60.0;
            if i > 44 {
                d[i].ln_rmssd = Some(3.88);
                d[i].rhr = Some(52.0);
                d[i].legs = Some(2.0);
            }
        }
        let v = analyze(&d);
        let t = &v["today"];
        assert!(t["cardio_load"]["balance"].as_f64().unwrap() > 0.5, "{t}");
        assert!(t["mech_load"]["balance"].as_f64().unwrap() > 0.5, "{t}");
        // rest brings readiness back up
        let rest = v["what_if"]["rest_3_days"].as_array().unwrap();
        let key = v["what_if"]["key_session_tomorrow"].as_array().unwrap();
        assert!(rest[2]["p_ready_key_session"].as_f64() >= key[2]["p_ready_key_session"].as_f64());
        assert!(rest[2]["balance"].as_f64().unwrap() < t["cardio_load"]["balance"].as_f64().unwrap());
    }

    #[test]
    fn vdot_observations_move_capacity_and_shrink_its_uncertainty() {
        let mut d = steady(40);
        for i in (5..40).step_by(4) {
            d[i].vdot.push((48.0 + 0.3 * noise(i, 3.0), 1.0));
        }
        let r = run(&d, Params::default());
        let t = r.days.last().unwrap();
        let m = t["capacity_vdot"]["mean"].as_f64().unwrap();
        assert!((m - 48.0).abs() < 1.0, "{t}");
        assert!(t["capacity_vdot"]["sd"].as_f64().unwrap() < 1.0, "{t}");
    }

    #[test]
    fn local_level_noise_is_the_swc() {
        let s: Vec<Option<f64>> = (0..60).map(|i| Some(50.0 + 2.0 * noise(i, 5.0))).collect();
        let l = LocalLevel::new(&s).unwrap();
        // uniform(-1, 1) noise has SD 0.577 -> about 0.58 bpm, estimated from successive differences
        assert!(l.swc() > 0.3 && l.swc() < 1.0, "{}", l.swc());
    }

    #[test]
    fn fit_prefers_the_true_cardio_time_constant() {
        // simulate HRV that follows a 3-day fatigue response to load
        let p = Params { tau_f: 3.0, ..Params::default() };
        let af = (-1.0 / p.tau_f).exp();
        let mut f = 1.0;
        let mut d = Vec::new();
        for i in 0..120 {
            let trimp = if (i / 5) % 3 == 2 { 220.0 } else if i % 2 == 0 { 30.0 } else { 90.0 };
            let lc = trimp / 90.0;
            let hrv = 4.0 - 0.15 * (f - 1.0) + 0.02 * noise(i, 7.0);
            d.push(day(i, trimp, hrv, 50.0 + 2.0 * (f - 1.0) + 0.3 * noise(i, 8.0)));
            f = af * f + (1.0 - af) * lc;
        }
        let r = fit(&d);
        assert!(r.params.tau_f <= 5.0, "fitted tau_f {}", r.params.tau_f);
    }

    #[test]
    fn too_few_days_is_unavailable() {
        assert_eq!(analyze(&steady(3))["available"], false);
    }
}
