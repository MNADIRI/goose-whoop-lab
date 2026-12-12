//! Running plan towards a goal race, adapted every day to the integrated recovery score.
//!
//! - Running level = Daniels / Gilbert VDOT: oxygen cost of running speed
//!   VO2(v) = -4.60 + 0.182258 v + 0.000104 v^2 (v in m/min) and the fraction of VO2max that can be
//!   sustained for t minutes, 0.8 + 0.1894393 e^(-0.012778 t) + 0.2989558 e^(-0.1932605 t).
//!   Sources, newest wins: a race / field test entered by the user, runs recorded with GPS
//!   (VO2 of the pace / heart-rate reserve fraction; %HRR ~ %VO2R, Swain & Leutholtz 1997),
//!   the initial reference (threshold pace from another app).
//! - Training paces = fractions of VDOT (Daniels): easy 62-74 %, threshold 86-90 %, interval
//!   95-100 %, repetition 104-108 %; heart-rate ranges from the threshold heart rate (Friel).
//! - Periodisation back from race day: base (>= 16 weeks), build (8-15), specific (2-7), taper
//!   (1; Bosquet 2007: -40-60 % volume, intensity kept), race week. Every 4th week is lighter.
//!   ~80 % of running time easy (Seiler 2010, Stoggl & Sperlich 2014); volume +7 %/week at most,
//!   adjusted to what was actually done (Nielsen 2014: large jumps raise injury risk); two strength
//!   sessions a week, heavy + plyometric once the base is built (Ronnestad & Mujika 2014,
//!   Blagrove 2018).
//! - Daily adaptation (HRV-guided training: Kiviniemi 2007, Vesterinen 2016, Javaloyes 2019;
//!   meta-analysis Granero-Gallegos 2020): the key session is kept when the recovery score is
//!   green, trimmed when yellow, turned into easy running when low or when the 7-night HRV trend
//!   is below its band, replaced by rest when red or when illness signals are raised; a key
//!   session missed earlier in the week is moved to a fresh day.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::dsp::{mean, median, round};
use crate::GooseResult;

pub const PLAN_VERSION: &str = "plan-7";
const DAY: i64 = 86_400;

// ------------------------------------------------------------------ settings

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RaceResult {
    pub distance_km: f64,
    pub time_s: f64,
    pub date: String,
    #[serde(default)]
    pub avg_hr: Option<f64>,
    /// "race" (full effort over the distance) or "test30" (30-minute solo test)
    #[serde(default = "default_result_kind")]
    pub kind: String,
}

fn yes() -> bool {
    true
}

fn default_result_kind() -> String {
    "race".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlanSettings {
    pub race_name: String,
    pub race_date: String,
    pub distance_km: f64,
    pub target_s: f64,
    pub runs_per_week: u32,
    pub strength_per_week: u32,
    /// 1 = Monday .. 7 = Sunday
    pub long_run_weekday: u32,
    pub start_date: Option<String>,
    /// initial reference: threshold pace (s/km) and heart rate
    pub threshold_pace_s_km: Option<f64>,
    pub threshold_hr: Option<f64>,
    pub reference_label: String,
    pub hr_max: Option<f64>,
    /// latest race or field test entered by the user (supersedes the initial reference)
    pub result: Option<RaceResult>,
    /// running history imported from the user's own Strava archive (lab/strava): provisional level until
    /// a test or GPS runs exist, previous best as the realistic ceiling, recent volume as the start
    pub history: Option<Value>,
    /// goal-driven plan: trajectory from the starting level to the goal level, more volume and quality,
    /// goal-pace work, a test every 4 weeks; paces pushed toward the trajectory (never > measured + 2 VDOT)
    #[serde(default = "yes")]
    pub ambitious: bool,
    /// level when the plan was first calibrated (start of the trajectory)
    pub start_vdot: Option<f64>,
    /// threshold heart rate deduced from the sessions (best sustained 20 min), kept for the session zones
    pub auto_lthr: Option<f64>,
    /// on-call duties (hospital rota): days without training, nights, recovery days
    pub duties: Vec<Duty>,
    /// weekly running minutes the growth curve starts from, fixed at the plan's start: recomputing it
    /// from the last weeks (which already contain the growth) would apply the growth twice
    pub start_min: Option<f64>,
    /// bumped on every change: a stored week built with older settings is rebuilt
    pub rev: u32,
}

/// One day of the on-call rota. Kinds: "weekend_day" (weekend day shift 8-20 h), "astreinte" (on call
/// 8-21 h), "night" (night shift 17 h - 8 h the next day), "recovery" (day after a night), "half_recovery"
/// (morning off, back at 14 h), "weekend_recovery" (day off before or after weekend shifts).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Duty {
    pub date: String,
    pub kind: String,
}

impl Default for PlanSettings {
    fn default() -> Self {
        PlanSettings {
            race_name: "20 km de Bruxelles".into(),
            race_date: "2027-05-30".into(),
            distance_km: 20.0,
            target_s: 4500.0,
            runs_per_week: 4,
            strength_per_week: 2,
            long_run_weekday: 7,
            start_date: None,
            threshold_pace_s_km: None,
            threshold_hr: None,
            reference_label: String::new(),
            hr_max: None,
            result: None,
            history: None,
            ambitious: true,
            start_vdot: None,
            auto_lthr: None,
            duties: Vec::new(),
            start_min: None,
            rev: 0,
        }
    }
}

pub fn ensure_tables(conn: &Connection) -> GooseResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS training_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS training_weeks (week_start TEXT PRIMARY KEY, plan_json TEXT NOT NULL, created_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS training_checkins (date_key TEXT PRIMARY KEY, energy INTEGER, legs INTEGER, ts INTEGER NOT NULL);
        "#,
    )?;
    Ok(())
}

pub fn load_settings(conn: &Connection) -> GooseResult<PlanSettings> {
    ensure_tables(conn)?;
    let v: Option<String> = conn.query_row("SELECT value FROM training_state WHERE key = 'settings'", [], |r| r.get(0)).optional()?;
    let mut s: PlanSettings = v.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // plan-1 seeded the reference from screenshots of someone else's app: drop it, calibrate on own runs
    if s.reference_label.contains("app tierce") {
        s.threshold_pace_s_km = None;
        s.threshold_hr = None;
        s.reference_label = String::new();
        s.rev += 1;
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&s).unwrap_or_default()])?;
    }
    Ok(s)
}

/// Morning check-ins by date key: (energy, legs), 1..5.
pub fn load_checkins(conn: &Connection) -> GooseResult<std::collections::HashMap<String, (Option<f64>, Option<f64>)>> {
    ensure_tables(conn)?;
    let mut st = conn.prepare("SELECT date_key, energy, legs FROM training_checkins")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?, r.get::<_, Option<f64>>(2)?)))?;
    let mut out = std::collections::HashMap::new();
    for r in rows {
        let (k, e, l) = r?;
        out.insert(k, (e, l));
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
pub struct SettingsArgs {
    pub database_path: String,
    /// fields to change (merged into the stored settings); absent = read only
    #[serde(default)]
    pub changes: Option<Value>,
}

pub fn settings(args: &SettingsArgs) -> GooseResult<Value> {
    let conn = Connection::open(&args.database_path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let mut s = load_settings(&conn)?;
    if let Some(Value::Object(ch)) = &args.changes {
        let mut cur = serde_json::to_value(&s).unwrap_or(json!({}));
        for (k, v) in ch {
            cur[k] = v.clone();
        }
        let mut next: PlanSettings = serde_json::from_value(cur).map_err(|e| crate::GooseError::message(format!("invalid settings: {e}")))?;
        next.runs_per_week = next.runs_per_week.clamp(3, 6);
        next.strength_per_week = next.strength_per_week.min(3);
        next.long_run_weekday = next.long_run_weekday.clamp(1, 7);
        next.rev = s.rev + 1;
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&next).unwrap_or_default()])?;
        s = next;
    }
    Ok(serde_json::to_value(&s).unwrap_or(Value::Null))
}

#[derive(Debug, Deserialize)]
pub struct CheckinArgs {
    pub database_path: String,
    pub date_key: String,
    #[serde(default)]
    pub energy: Option<i64>,
    #[serde(default)]
    pub legs: Option<i64>,
}

pub fn checkin(args: &CheckinArgs) -> GooseResult<Value> {
    let conn = Connection::open(&args.database_path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    ensure_tables(&conn)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    conn.execute(
        "INSERT OR REPLACE INTO training_checkins (date_key, energy, legs, ts) VALUES (?1, ?2, ?3, ?4)",
        params![args.date_key, args.energy.map(|v| v.clamp(1, 5)), args.legs.map(|v| v.clamp(1, 5)), now],
    )?;
    Ok(json!({"date_key": args.date_key, "energy": args.energy, "legs": args.legs}))
}

/// Threshold heart rate used everywhere (plan zones, session zones): the 30-min test, else the value
/// entered, else ~85 % of the heart-rate reserve.
pub fn threshold_hr(conn: &Connection, rest: f64, hrmax: f64) -> f64 {
    let s = load_settings(conn).unwrap_or_default();
    s.result.as_ref().filter(|r| r.kind == "test30").and_then(|r| r.avg_hr).or(s.threshold_hr).or(s.auto_lthr).unwrap_or((rest + 0.85 * (hrmax - rest)).round())
}

// ------------------------------------------------------------------ running physiology (Daniels)

pub fn vo2_of_speed(v: f64) -> f64 {
    -4.60 + 0.182258 * v + 0.000104 * v * v
}

pub fn sustainable_fraction(t_min: f64) -> f64 {
    0.8 + 0.1894393 * (-0.012778 * t_min).exp() + 0.2989558 * (-0.1932605 * t_min).exp()
}

/// VDOT of a race: `d_m` metres in `t_s` seconds.
pub fn vdot_from_race(d_m: f64, t_s: f64) -> f64 {
    let t = t_s / 60.0;
    vo2_of_speed(d_m / t) / sustainable_fraction(t)
}

/// Predicted race time (s) over `d_m` metres for a VDOT (bisection, monotone in t).
pub fn race_time(vdot: f64, d_m: f64) -> f64 {
    let (mut lo, mut hi) = (d_m / 600.0 * 60.0, d_m / 60.0 * 60.0);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if vdot_from_race(d_m, mid) > vdot { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

fn speed_for_vo2(vo2: f64) -> f64 {
    let (a, b, c) = (0.000104, 0.182258, -(4.60 + vo2));
    (-b + (b * b - 4.0 * a * c).sqrt()) / (2.0 * a)
}

/// Pace (s/km) at a fraction of VDOT.
pub fn pace_at(vdot: f64, frac: f64) -> f64 {
    60_000.0 / speed_for_vo2(vdot * frac)
}

fn fmt_pace(s: f64) -> String {
    let t = s.round() as i64;
    format!("{}'{:02}\"", t / 60, t % 60)
}

fn fmt_time(s: f64) -> String {
    let t = s.round() as i64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

// ------------------------------------------------------------------ calendar

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil(dn: i64) -> (i64, i64, i64) {
    let z = dn + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn key_of(dn: i64) -> String {
    let (y, m, d) = civil(dn);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn dn_of_key(k: &str) -> Option<i64> {
    let p: Vec<i64> = k.split('-').filter_map(|x| x.parse().ok()).collect();
    (p.len() == 3).then(|| days_from_civil(p[0], p[1], p[2]))
}

fn weekday(dn: i64) -> u32 {
    ((dn + 3).rem_euclid(7) + 1) as u32
}

fn monday(dn: i64) -> i64 {
    dn - (weekday(dn) as i64 - 1)
}

const WD: [&str; 7] = ["Lun.", "Mar.", "Mer.", "Jeu.", "Ven.", "Sam.", "Dim."];
const WD_LONG: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];

// ------------------------------------------------------------------ sessions

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub work_min: Option<f64>,
    pub label: String,
    pub minutes: f64,
    pub reps: u32,
    pub pace_lo: Option<f64>,
    pub pace_hi: Option<f64>,
    pub hr_lo: Option<f64>,
    pub hr_hi: Option<f64>,
    /// repeated blocks: what the effort and the recovery are called in the live guidance
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rest_label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    /// easy / long / recovery / strides / hills / fartlek / threshold / intervals / race_pace / test / race / strength / rest
    pub kind: &'static str,
    pub title: String,
    pub summary: String,
    pub purpose: String,
    pub minutes: f64,
    pub km_est: Option<f64>,
    /// repos / facile / modérée / soutenue / intense
    pub intensity: &'static str,
    pub key: bool,
    pub run: bool,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy)]
struct Band {
    /// (fast, slow) s/km; None until the running level is calibrated
    pace: Option<(f64, f64)>,
    hr: (f64, f64),
}

#[derive(Debug, Clone)]
struct Paces {
    recovery: Band,
    easy: Band,
    race: Band,
    threshold: Band,
    interval: Band,
    rep: Band,
    /// the goal's race pace (3'45"/km for 1:15), for short repetitions only
    goal: Band,
}

fn paces(vdot: Option<f64>, lthr: f64, hrmax: f64, race_pace: Option<f64>, goal_pace: f64) -> Paces {
    let p = |a: f64, b: f64| vdot.map(|v| (pace_at(v, b), pace_at(v, a))); // (fast, slow)
    let h = |a: f64, b: f64| ((lthr * a).round(), (lthr * b).min(hrmax).round());
    Paces {
        recovery: Band { pace: p(0.55, 0.62), hr: h(0.70, 0.80) },
        easy: Band { pace: p(0.62, 0.74), hr: h(0.80, 0.89) },
        race: Band { pace: race_pace.map(|r| (r - 5.0, r + 5.0)), hr: h(0.95, 1.00) },
        threshold: Band { pace: p(0.86, 0.90), hr: h(0.95, 1.02) },
        interval: Band { pace: p(0.95, 1.00), hr: h(1.02, 1.08) },
        rep: Band { pace: p(1.04, 1.08), hr: (0.0, 0.0) },
        goal: Band { pace: Some((goal_pace - 2.0, goal_pace + 2.0)), hr: (0.0, 0.0) },
    }
}

fn step(label: &str, minutes: f64, reps: u32, b: Option<Band>) -> Step {
    Step {
        label: label.into(), minutes, reps, work_min: None, work_label: None, rest_label: None,
        pace_lo: b.and_then(|x| x.pace).map(|p| p.0.round()), pace_hi: b.and_then(|x| x.pace).map(|p| p.1.round()),
        hr_lo: b.and_then(|x| (x.hr.0 > 0.0).then_some(x.hr.0)), hr_hi: b.and_then(|x| (x.hr.1 > 0.0).then_some(x.hr.1)),
    }
}

fn work_step(label: &str, work_min: f64, cycle_min: f64, reps: u32, band: Option<Band>) -> Step {
    Step { work_min: Some(work_min), ..step(label, cycle_min, reps, band) }
}

fn named(mut s: Step, work: &str, rest: &str) -> Step {
    s.work_label = Some(work.into());
    s.rest_label = Some(rest.into());
    s
}

/// Pace range when calibrated, heart-rate range otherwise.
fn band_text(b: Band) -> String {
    match b.pace {
        Some(p) => format!("{}–{}/km", fmt_pace(p.0), fmt_pace(p.1)),
        None if b.hr.0 > 0.0 => format!("FC {}–{}", b.hr.0, b.hr.1),
        None => "vite et relâché".into(),
    }
}

fn run_session(kind: &'static str, title: &str, purpose: &str, intensity: &'static str, key: bool, steps: Vec<Step>, summary: String) -> Session {
    let minutes: f64 = steps.iter().map(|s| s.minutes * s.reps.max(1) as f64).sum();
    let dist: f64 = steps.iter().map(|s| match (s.pace_lo, s.pace_hi) {
        (Some(a), Some(b)) => {
            let pace = 0.5 * (a + b);
            let reps = s.reps.max(1) as f64;
            match s.work_min {
                // the effort at its pace, the recovery at a trot (about 35 % slower)
                Some(w) => reps * (w.min(s.minutes) * 60.0 / pace + (s.minutes - w).max(0.0) * 60.0 / (pace * 1.35)),
                None => s.minutes * reps * 60.0 / pace,
            }
        }
        _ => 0.0,
    }).sum();
    Session { kind, title: title.into(), summary, purpose: purpose.into(), minutes: minutes.round(), km_est: (dist > 0.0).then(|| round(dist, 1)), intensity, key, run: true, steps }
}

fn easy(p: &Paces, minutes: f64, title: &str) -> Session {
    let m = minutes.round().max(20.0);
    run_session("easy", title, "Endurance fondamentale : capillaires, mitochondries, économie de course, sans fatigue durable.", "facile",
        false, vec![step("Footing", m, 1, Some(p.easy))], format!("{} en aisance respiratoire · {}", dur_text(m), band_text(p.easy)))
}

fn recovery_run(p: &Paces, minutes: f64) -> Session {
    let m = minutes.round().max(20.0);
    run_session("recovery", "Footing de récupération", "Faire circuler sans charger : très lent, tu peux parler sans effort.", "facile",
        false, vec![step("Footing très lent", m, 1, Some(p.recovery))], format!("{} très lent · {}", dur_text(m), band_text(p.recovery)))
}

fn strides(p: &Paces, minutes: f64, n: u32) -> Session {
    let base = (minutes - n as f64 * 1.5).max(20.0).round();
    run_session("strides", "Footing + lignes droites", "Endurance + foulée : les accélérations de 20 s améliorent l'économie sans fatigue.", "facile", false,
        vec![step("Footing", base, 1, Some(p.easy)), named(work_step("Accélération 20 s, retour en marchant", 1.0/3.0, 1.5, n, Some(p.rep)), "Accélération", "Retour en marchant")],
        format!("{} + {} × 20 s vite et relâché", dur_text(base), n))
}

fn hills(p: &Paces, minutes: f64, n: u32) -> Session {
    let base = (minutes - n as f64 * 1.5).max(20.0).round();
    run_session("hills", "Footing + côtes courtes", "Force spécifique et recrutement musculaire : 12 s en côte à fond, récupération complète.", "modérée", true,
        vec![step("Footing", base, 1, Some(p.easy)), named(work_step("Côte 12 s à fond, redescente en marchant", 0.2, 1.5, n, None), "Côte", "Redescente en marchant")],
        format!("{} + {} × 12 s en côte", dur_text(base), n))
}

fn fartlek(p: &Paces, minutes: f64, n: u32) -> Session {
    let wu = 12.0;
    let cd = (minutes - wu - n as f64 * 3.0).max(8.0).round();
    run_session("fartlek", "Fartlek", "Premier contact avec l'allure seuil, en douceur.", "modérée", true,
        vec![step("Échauffement", wu, 1, Some(p.easy)), named(work_step("1 min allure seuil / 2 min footing", 1.0, 3.0, n, Some(p.threshold)), "Allure seuil", "Footing"), step("Retour au calme", cd, 1, Some(p.easy))],
        format!("{n} × (1 min à {} / 2 min footing)", band_text(p.threshold)))
}

fn threshold(p: &Paces, reps: u32, len: f64) -> Session {
    let rec = if reps > 1 { 2.0 } else { 0.0 };
    run_session("threshold", "Seuil", "Repousser le seuil lactique : l'allure que tu tiens ~1 h. Effort « confortablement dur ».", "soutenue", true,
        vec![step("Échauffement", 15.0, 1, Some(p.easy)), named(work_step(&format!("{} min allure seuil, {} min trot", len, rec), len, len + rec, reps, Some(p.threshold)), "Seuil", "Trot"), step("Retour au calme", 10.0, 1, Some(p.easy))],
        if reps > 1 { format!("{reps} × {len} min à {}", band_text(p.threshold)) } else { format!("{len} min continu à {}", band_text(p.threshold)) })
}

fn intervals(p: &Paces, reps: u32, len: f64) -> Session {
    let rec = (len * 0.8).round().max(2.0);
    run_session("intervals", "Fractionné VO₂max", "Développer la VO₂max : répétitions proches de ton allure 3 000 m, récupération en trottinant.", "intense", true,
        vec![step("Échauffement + 3 lignes droites", 18.0, 1, Some(p.easy)), named(work_step(&format!("{} min vite, {} min trot", len, rec), len, len + rec, reps, Some(p.interval)), "Effort", "Trot"), step("Retour au calme", 10.0, 1, Some(p.easy))],
        format!("{reps} × {len} min à {}", band_text(p.interval)))
}

fn race_pace(p: &Paces, reps: u32, len: f64) -> Session {
    run_session("race_pace", "Allure course", "Mémoriser l'allure du jour J et l'économie à cette vitesse.", "soutenue", true,
        vec![step("Échauffement", 15.0, 1, Some(p.easy)), named(work_step(&format!("{} min allure 20 km, 2 min trot", len), len, len + 2.0, reps, Some(p.race)), "Allure 20 km", "Trot"), step("Retour au calme", 10.0, 1, Some(p.easy))],
        format!("{reps} × {len} min à {}", band_text(p.race)))
}

fn goal_reps(p: &Paces, n: u32) -> Session {
    run_session("goal_pace", "Allure objectif", "Habituer jambes et foulée à l'allure du 1:15, en blocs courts et récupération complète.", "intense", true,
        vec![step("Échauffement + 4 lignes droites", 18.0, 1, Some(p.easy)), named(work_step("90 s allure objectif (≈ 400 m), 2 min trot", 1.5, 3.5, n, Some(p.goal)), "Allure objectif", "Trot"), step("Retour au calme", 10.0, 1, Some(p.easy))],
        format!("{n} × 90 s à {} (allure du 1:15)", band_text(p.goal)))
}

fn long_run(p: &Paces, minutes: f64, finish_race_pace: f64) -> Session {
    let m = minutes.round().max(40.0);
    if finish_race_pace > 0.0 {
        let base = (m - finish_race_pace).round();
        return run_session("long", "Sortie longue", "Endurance + fin à allure course pour apprendre à la tenir fatigué.", "modérée", true,
            vec![step("Footing", base, 1, Some(p.easy)), step("Fin à allure 20 km", finish_race_pace, 1, Some(p.race))],
            format!("{} dont les {} dernières min à {}", dur_text(m), finish_race_pace, band_text(p.race)));
    }
    run_session("long", "Sortie longue", "Le pilier de la préparation : endurance, utilisation des graisses, solidité des tendons.", "facile", true,
        vec![step("Footing long", m, 1, Some(p.easy))], format!("{} en endurance · {}", dur_text(m), band_text(p.easy)))
}

fn test_session(p: &Paces) -> Session {
    run_session("test", "Test de niveau 30 min", "Calibre tout le plan : allure et FC seuil réelles. Seul, sur terrain plat, effort maximal régulier.", "intense", true,
        vec![step("Échauffement + 3 lignes droites", 15.0, 1, Some(p.easy)), step("30 min le plus vite possible, régulier", 30.0, 1, None), step("Retour au calme", 10.0, 1, Some(p.recovery))],
        "30 min à fond : note la distance et la FC moyenne des 20 dernières minutes".into())
}

fn race_day(s: &PlanSettings, p: &Paces) -> Session {
    run_session("race", &s.race_name, "Jour J : départ prudent, régularité, accélère sur les 5 derniers km si tu le sens.", "intense", true,
        vec![step("Échauffement léger", 10.0, 1, Some(p.easy)), step(&format!("{} km", s.distance_km), (s.target_s / 60.0).round(), 1, Some(p.race))],
        format!("{} km · objectif {}", s.distance_km, fmt_time(s.target_s)))
}

fn strength(phase: &str) -> Session {
    let (title, summary, minutes, purpose, steps): (&str, &str, f64, &str, Vec<(&str, f64, u32)>) = match phase {
        "base" => ("Renforcement général", "Squat gobelet 3×10 · fentes 3×8/jambe · SDT jambes tendues 3×10 · mollets 3×15 · gainage 3×40 s", 45.0,
                   "Préparer tendons et muscles au volume de course (prévention des blessures).",
                   vec![("Squat gobelet 3 × 10", 8.0, 1), ("Fentes 3 × 8 par jambe", 8.0, 1), ("Soulevé de terre jambes tendues 3 × 10", 8.0, 1), ("Mollets 3 × 15", 6.0, 1), ("Gainage 3 × 40 s", 6.0, 1), ("Mobilité hanches/chevilles", 9.0, 1)]),
        "build" => ("Force + pliométrie", "Squat lourd 4×5 · SDT 3×5 · step-up 3×6 · sauts sur caisse 3×5 · bonds 3×6 · mollets lourds 3×8", 45.0,
                    "Force maximale et réactivité : +2 à 8 % d'économie de course (Rønnestad & Mujika 2014).",
                    vec![("Squat lourd 4 × 5", 10.0, 1), ("Soulevé de terre 3 × 5", 8.0, 1), ("Step-up 3 × 6 par jambe", 7.0, 1), ("Sauts sur caisse 3 × 5", 6.0, 1), ("Bonds 3 × 6", 6.0, 1), ("Mollets lourds 3 × 8", 8.0, 1)]),
        "specific" => ("Entretien de force", "Squat lourd 3×4 · sauts 3×5 · mollets 3×8 · gainage", 35.0, "Garder la force acquise sans fatiguer les jambes.",
                       vec![("Squat lourd 3 × 4", 9.0, 1), ("Sauts 3 × 5", 6.0, 1), ("Mollets 3 × 8", 6.0, 1), ("Gainage", 6.0, 1), ("Mobilité", 8.0, 1)]),
        _ => ("Mobilité + gainage", "Gainage, mobilité, pas de charge lourde", 20.0, "Rester mobile sans fatigue avant la course.",
              vec![("Gainage", 8.0, 1), ("Mobilité", 12.0, 1)]),
    };
    Session {
        kind: "strength", title: title.into(), summary: summary.into(), purpose: purpose.into(), minutes, km_est: None,
        intensity: if phase == "build" { "soutenue" } else { "modérée" }, key: false, run: false,
        steps: steps.into_iter().map(|(l, m, r)| step(l, m, r, None)).collect(),
    }
}

fn rest(note: &str) -> Session {
    Session { kind: "rest", title: "Repos".into(), summary: note.into(), purpose: "L'adaptation se fait pendant la récupération.".into(), minutes: 0.0, km_est: None, intensity: "repos", key: false, run: false, steps: vec![] }
}

fn dur_text(m: f64) -> String {
    let t = m.round() as i64;
    if t >= 60 { format!("{} h {:02}", t / 60, t % 60) } else { format!("{t} min") }
}

// ------------------------------------------------------------------ week builder

#[derive(Debug, Clone)]
struct WeekCtx {
    phase: &'static str,
    weeks_out: i64,
    k: i64,
    recovery_week: bool,
    target_min: f64,
    test_needed: bool,
    first_week: bool,
    ambitious: bool,
    /// recovery week of an ambitious plan: Thursday is a 30-min test (checkpoint of the trajectory)
    test_week: bool,
}

fn phase_of(weeks_out: i64) -> &'static str {
    match weeks_out {
        i64::MIN..=0 => "race",
        1 => "taper",
        2..=7 => "specific",
        8..=15 => "build",
        _ => "base",
    }
}

fn phase_name(p: &str) -> &'static str {
    match p {
        "base" => "Fondation",
        "build" => "Développement",
        "specific" => "Spécifique",
        "taper" => "Affûtage",
        _ => "Semaine de course",
    }
}

fn phase_cap(p: &str) -> f64 {
    match p {
        "base" => 260.0,
        "build" => 320.0,
        _ => 340.0,
    }
}

fn run_days(s: &PlanSettings) -> Vec<u32> {
    let l = s.long_run_weekday;
    let mut order: Vec<u32> = vec![2, 4, l, 6, 3, 5, 1];
    order.dedup();
    let mut out: Vec<u32> = Vec::new();
    for d in order {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out.truncate(s.runs_per_week as usize);
    out.sort();
    out
}

fn strength_days(s: &PlanSettings) -> Vec<u32> {
    match s.strength_per_week {
        0 => vec![],
        1 => vec![2],
        2 => vec![2, 5],
        _ => vec![1, 3, 5],
    }
}

/// Sessions of one week (index 0 = Monday). Deterministic from the context.
// ------------------------------------------------------------------ intensity dose

/// Minutes of a session at or above threshold-like work: the efforts of repeated blocks (not their
/// recoveries), and continuous blocks faster than the easy band (a long run's fast finish included).
fn hard_minutes(x: &Value, easy: &Band) -> f64 {
    x["steps"].as_array().map(|a| a.iter().map(|st| {
        let reps = st["reps"].as_f64().unwrap_or(1.0).max(1.0);
        let m = st["minutes"].as_f64().unwrap_or(0.0);
        if let Some(w) = st["work_min"].as_f64() { return reps * w.min(m) }
        let label = st["label"].as_str().unwrap_or("");
        let faster = (x["kind"] == "test" && label.starts_with("30 min"))
            || (x["kind"] == "race" && label.ends_with(" km"))
            || (x["kind"] == "long" && label.starts_with("Fin à"));
        let faster = faster || match (st["pace_hi"].as_f64(), easy.pace) {
            (Some(hi), Some((fast, _))) => hi < fast - 10.0,
            _ => st["hr_lo"].as_f64().is_some_and(|lo| easy.hr.1 > 0.0 && lo > easy.hr.1),
        };
        if faster { reps * m } else { 0.0 }
    }).sum()).unwrap_or(0.0)
}

mod dose;
use dose::{intensity_envelope, refresh_dose, within_budget};

// ------------------------------------------------------------------ on-call duties

#[derive(Debug, Clone, Copy, PartialEq)]
enum Slot {
    /// at work all day: no session
    Blocked,
    /// night shift in the evening: a short easy run in the morning at most
    EasyOnly,
    /// day after a night: decided in the morning from the sleep obtained during the shift
    Recovery,
    /// morning only: no long run
    NoLong,
    Full,
}

fn duty_info(kind: &str) -> (&'static str, &'static str, Slot) {
    match kind {
        "weekend_day" => ("Garde de jour de week-end", "8 h–20 h", Slot::Blocked),
        "astreinte" => ("Astreinte", "8 h–21 h", Slot::Blocked),
        "night" => ("Garde de nuit", "17 h – 8 h", Slot::EasyOnly),
        "recovery" => ("Récupération après la nuit", "selon le sommeil de garde", Slot::Recovery),
        "half_recovery" => ("Demi-récupération", "reprise à 14 h", Slot::NoLong),
        "weekend_recovery" => ("Récupération de week-end", "jour libre", Slot::Full),
        _ => ("Garde", "", Slot::Blocked),
    }
}

fn duty_map(s: &PlanSettings) -> std::collections::BTreeMap<i64, String> {
    s.duties.iter().filter_map(|d| Some((dn_of_key(&d.date)?, d.kind.clone()))).collect()
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Class { Long, Key, Easy, Strength }

fn class_of(x: &Value) -> Option<Class> {
    if x["kind"] == "rest" { return None }
    if x["kind"] == "long" { return Some(Class::Long) }
    if x["run"] == true { return Some(if x["key"] == true { Class::Key } else { Class::Easy }) }
    Some(Class::Strength)
}

/// Moves the week's sessions off the duty days so the week stays doable: a blocked day gives its
/// sessions away, a night-shift day keeps a short easy run, the day after a night keeps a recovery run
/// (decided in the morning), a morning-only day keeps all but the long run. Long run first, then key
/// sessions, easy runs and strength go to the free days still to come, keeping 48 h between key
/// sessions when possible and preferring free days of the rota; what finds no slot is dropped and
/// said. Days before `first_free` are never touched. Returns the notes.
fn place_around_duties(days: &mut [Value], mon: i64, duties: &std::collections::BTreeMap<i64, String>, first_free: i64, p: &Paces) -> Vec<String> {
    let slot = |d: usize| duties.get(&(mon + d as i64)).map_or(Slot::Full, |k| duty_info(k).2);
    let free = |d: usize| mon + d as i64 >= first_free;
    let mut notes = Vec::new();
    let mut displaced: Vec<(Value, usize)> = Vec::new();
    for d in 0..7 {
        let Some(kind) = duties.get(&(mon + d as i64)) else { continue };
        let (label, hours, sl) = duty_info(kind);
        days[d]["duty"] = json!({"kind": kind, "label": label, "hours": hours});
        if !free(d) { continue }
        let sessions = days[d]["sessions"].as_array().cloned().unwrap_or_default();
        let mut keep: Vec<Value> = Vec::new();
        for x in sessions {
            let c = class_of(&x);
            let stays = match (sl, c) {
                _ if x["kind"] == "race" => true,
                (_, None) => false,
                (Slot::Full, _) => true,
                (Slot::NoLong, Some(c)) => c != Class::Long,
                (Slot::EasyOnly, Some(c)) => matches!(c, Class::Easy | Class::Strength),
                (Slot::Recovery, Some(_)) | (Slot::Blocked, Some(_)) => false,
            };
            if stays {
                if sl == Slot::EasyOnly && c == Some(Class::Easy) && x["minutes"].as_f64().unwrap_or(0.0) > 45.0 {
                    keep.push(serde_json::to_value(easy(p, 45.0, "Footing du matin")).unwrap_or(x));
                } else {
                    keep.push(x);
                }
            } else if c.is_some() {
                displaced.push((x, d));
            }
        }
        match sl {
            Slot::Recovery => {
                let mut x = serde_json::to_value(recovery_run(p, 25.0)).unwrap_or(Value::Null);
                x["title"] = json!("Récupération (selon le sommeil de garde)");
                keep.insert(0, x);
            }
            Slot::Blocked => {
                keep.push(serde_json::to_value(Session { title: label.into(), summary: format!("{label} ({hours}) : pas de séance aujourd'hui."), ..rest("") }).unwrap_or(Value::Null));
            }
            _ if keep.is_empty() => keep.push(serde_json::to_value(rest("Repos ou marche")).unwrap_or(Value::Null)),
            _ => {}
        }
        days[d]["sessions"] = json!(keep);
    }
    let allowed = |d: usize, c: Class| match (slot(d), c) {
        (Slot::Full, _) => true,
        (Slot::NoLong, c) => c != Class::Long,
        (Slot::EasyOnly, c) => matches!(c, Class::Easy | Class::Strength),
        _ => false,
    };
    let hard = |c: Class| matches!(c, Class::Long | Class::Key);
    let has = |days: &[Value], d: usize, f: &dyn Fn(Class) -> bool| days[d]["sessions"].as_array().is_some_and(|a| a.iter().any(|x| class_of(x).is_some_and(f)));
    let any_moved = !displaced.is_empty();
    // 1. Hard sessions (long run, key sessions): the displaced ones and those still to come are placed
    //    together, by trying every combination of days: fewest hard days in a row, then the smallest
    //    moves, the long run preferably on a weekend or a free day of the rota.
    let mut items: Vec<(Value, usize)> = displaced.iter().filter(|(x, _)| class_of(x).is_some_and(hard)).cloned().collect();
    let mut queue: std::collections::VecDeque<(Value, usize)> = displaced.into_iter().filter(|(x, _)| !class_of(x).is_some_and(hard)).collect();
    if any_moved {
        for d in (0..7).filter(|&d| free(d)) {
            let list = days[d]["sessions"].as_array().cloned().unwrap_or_default();
            // the race itself never moves
            let movable = |x: &Value| class_of(x).is_some_and(hard) && x["kind"] != "race";
            items.extend(list.iter().filter(|x| movable(x)).map(|x| (x.clone(), d)));
            days[d]["sessions"] = json!(list.into_iter().filter(|x| !movable(x)).collect::<Vec<_>>());
        }
    }
    items.sort_by(|a, b| class_of(&a.0).partial_cmp(&class_of(&b.0)).unwrap_or(std::cmp::Ordering::Equal));
    let fixed_hard: Vec<usize> = (0..7).filter(|&d| (!free(d) || any_moved) && has(days, d, &hard)).collect();
    let domains: Vec<Vec<Option<usize>>> = items.iter().map(|(x, _)| {
        let c = class_of(x).unwrap_or(Class::Key);
        let mut v: Vec<Option<usize>> = (0..7).filter(|&d| free(d) && allowed(d, c)).map(Some).collect();
        v.push(None);
        v
    }).collect();
    let cost = |assign: &[Option<usize>]| -> i64 {
        let mut used: Vec<usize> = fixed_hard.clone();
        let mut c = 0;
        for (k, a) in assign.iter().enumerate() {
            let (x, orig) = &items[k];
            let cls = class_of(x).unwrap_or(Class::Key);
            match a {
                None => c += if cls == Class::Long { 1500 } else { 1000 },
                Some(d) => {
                    if used.contains(d) { return i64::MAX }
                    c += (*d as i64 - *orig as i64).abs();
                    if cls == Class::Long && (*d >= 5 || duties.get(&(mon + *d as i64)).is_some_and(|k| k == "weekend_recovery")) { c -= 3 }
                    used.push(*d);
                }
            }
        }
        used.sort();
        c + 100 * used.windows(2).filter(|w| w[1] - w[0] == 1).count() as i64
    };
    let mut best: Option<(i64, Vec<Option<usize>>)> = None;
    let mut cur: Vec<Option<usize>> = Vec::new();
    fn search(k: usize, domains: &[Vec<Option<usize>>], cur: &mut Vec<Option<usize>>, cost: &dyn Fn(&[Option<usize>]) -> i64, best: &mut Option<(i64, Vec<Option<usize>>)>) {
        if k == domains.len() {
            let c = cost(cur);
            if best.as_ref().is_none_or(|b| c < b.0) { *best = Some((c, cur.clone())) }
            return;
        }
        for d in &domains[k] {
            if d.is_some() && cur.contains(d) { continue }
            cur.push(*d);
            search(k + 1, domains, cur, cost, best);
            cur.pop();
        }
    }
    search(0, &domains, &mut cur, &cost, &mut best);
    let assign = best.map(|b| b.1).unwrap_or_default();
    for (k, (x, orig)) in items.into_iter().enumerate() {
        let title = x["title"].as_str().unwrap_or("Séance").to_string();
        let why = duties.get(&(mon + orig as i64)).map(|k| duty_info(k).0.to_lowercase());
        match assign.get(k).copied().flatten() {
            Some(t) => {
                let mut moved = x.clone();
                if t != orig {
                    moved["title"] = json!(format!("{title} (déplacée de {})", WD_LONG[orig]));
                    days[t]["moved_from"] = json!(WD_LONG[orig]);
                    notes.push(match &why {
                        Some(w) => format!("{title} : {} → {} ({w}).", WD_LONG[orig], WD_LONG[t]),
                        None => format!("{title} : {} → {} (48 h entre les séances dures).", WD_LONG[orig], WD_LONG[t]),
                    });
                }
                let mut list: Vec<Value> = days[t]["sessions"].as_array().cloned().unwrap_or_default();
                // a hard session takes the place of the day's easy run; its strength goes elsewhere
                for y in list.iter().filter(|y| matches!(class_of(y), Some(Class::Easy) | Some(Class::Strength))) { queue.push_back((y.clone(), t)) }
                list.retain(|y| class_of(y).is_some_and(hard));
                list.insert(0, moved);
                days[t]["sessions"] = json!(list);
            }
            None => notes.push(format!("{title} de {} : pas de créneau libre cette semaine avec les gardes, séance retirée.", WD_LONG[orig])),
        }
    }
    // 2. Easy runs and strength: on the free days left, nearest first; dropped when the week is full.
    let mut guard = 0;
    while let Some((x, from)) = queue.pop_front() {
        guard += 1;
        if guard > 40 { break }
        let c = class_of(&x).unwrap_or(Class::Easy);
        let fits = |d: usize| match c {
            Class::Easy => !has(days, d, &|c| c != Class::Strength),
            _ => !has(days, d, &|c| c == Class::Strength || c == Class::Long),
        };
        let best = (0..7).filter(|&d| d != from && free(d) && allowed(d, c) && fits(d)).min_by_key(|&d| (d as i64 - from as i64).abs());
        let title = x["title"].as_str().unwrap_or("Séance").to_string();
        match best {
            Some(t) => {
                let mut list: Vec<Value> = days[t]["sessions"].as_array().cloned().unwrap_or_default();
                list.retain(|y| y["kind"] != "rest");
                if c == Class::Easy { list.insert(0, x.clone()) } else { list.push(x.clone()) }
                days[t]["sessions"] = json!(list);
            }
            None => notes.push(format!("{title} de {} : semaine trop chargée avec les gardes, séance retirée.", WD_LONG[from])),
        }
    }
    for d in (0..7).filter(|&d| free(d)) {
        if days[d]["sessions"].as_array().is_some_and(|a| a.is_empty()) {
            days[d]["sessions"] = json!([serde_json::to_value(rest("Repos ou marche")).unwrap_or(Value::Null)]);
        }
    }
    notes
}

fn build_week(s: &PlanSettings, c: &WeekCtx, p: &Paces) -> Vec<Vec<Session>> {
    let mut days: Vec<Vec<Session>> = vec![Vec::new(); 7];
    let runs = run_days(s);
    let long_day = s.long_run_weekday;
    // two key days at least 48 h apart and, when possible, not next to the long run (hard / easy)
    let others: Vec<u32> = runs.iter().copied().filter(|d| *d != long_day).collect();
    let near_long = |d: u32| (d as i64 - long_day as i64).abs() == 1 || (d == 1 && long_day == 7) || (d == 7 && long_day == 1);
    let pairs: Vec<(u32, u32)> = others.iter().flat_map(|a| others.iter().filter(move |b| *b > a).map(move |b| (*a, *b))).filter(|(a, b)| b - a >= 2).collect();
    let quality: Vec<u32> = pairs.iter().find(|(a, b)| !near_long(*a) && !near_long(*b)).or(pairs.first())
        .map(|(a, b)| vec![*a, *b]).unwrap_or_else(|| others.iter().copied().take(2).collect());
    let easy_days: Vec<u32> = runs.iter().copied().filter(|d| *d != long_day && !quality.contains(d)).collect();
    let t = c.target_min;
    let cap_long = match (c.phase, c.ambitious) { ("base", false) => 80.0, ("base", true) => 90.0, ("build", false) => 100.0, ("build", true) => 115.0, ("specific", false) => 110.0, ("specific", true) => 120.0, _ => 60.0 };
    let long_min = (t * 0.32).clamp(30.0, cap_long);
    let q_min = (t * 0.22).clamp(25.0, 70.0);
    let used = long_min + q_min * quality.len() as f64;
    let easy_min = if easy_days.is_empty() { 0.0 } else { ((t - used) / easy_days.len() as f64).clamp(20.0, 60.0) };
    let k = c.k;
    for d in 1..=7u32 {
        let i = (d - 1) as usize;
        if c.phase == "race" {
            // anchored on the weekday of the race (not always a Sunday): days before it count down,
            // days after it are recovery
            let race_wd = dn_of_key(&s.race_date).map_or(7, |r| (r - monday(r)) as i64 + 1);
            days[i].push(match race_wd - d as i64 {
                0 => race_day(s, p),
                1 => run_session("easy", "Déblocage", "Activer sans fatiguer, la veille de la course.", "facile", false,
                    vec![step("Footing", 15.0, 1, Some(p.easy)), named(work_step("Accélération 20 s", 1.0 / 3.0, 1.0, 3, Some(p.rep)), "Accélération", "Trot")], "15 min + 3 accélérations".into()),
                2 => rest("Repos complet avant la course"),
                3 => strides(p, 25.0, 4),
                5 => race_pace(p, 3, 5.0),
                o if o < 0 => rest("Récupération après la course : marche, mobilité, sommeil. Reprise en footing dans quelques jours."),
                _ => rest("Repos ou marche"),
            });
            continue;
        }
        if d == long_day {
            let finish = match c.phase {
                "specific" if !c.recovery_week => if c.ambitious { (15.0 + 5.0 * k as f64).min(40.0) } else { (10.0 + 5.0 * (k % 4) as f64).min(30.0) },
                "build" if c.ambitious && !c.recovery_week && k % 2 == 1 => 15.0,
                _ => 0.0,
            };
            let m = if c.recovery_week { long_min * 0.75 } else { long_min };
            days[i].push(long_run(p, m, finish));
        } else if let Some(qi) = quality.iter().position(|q| *q == d) {
            let sess = if c.test_week && qi == 1 {
                test_session(p)
            } else if c.recovery_week {
                if qi == 0 { strides(p, q_min * 0.9, 6) } else { fartlek(p, q_min * 0.9, 6) }
            } else if c.ambitious {
                ambitious_quality(c, qi, q_min, p)
            } else {
                match (c.phase, qi) {
                    ("base", 0) => if c.first_week || k % 2 == 1 { strides(p, q_min, 6) } else { hills(p, q_min, (6 + k / 2).min(10) as u32) },
                    ("base", _) => {
                        if c.test_needed { test_session(p) }
                        else if k >= 6 { threshold(p, 2, 8.0) }
                        else if c.first_week { strides(p, q_min, 6) }
                        else { fartlek(p, q_min, (5 + k / 2).min(10) as u32) }
                    }
                    ("build", 0) => { let sch = [(5, 3.0), (6, 3.0), (5, 4.0), (6, 4.0), (4, 5.0), (5, 5.0), (6, 4.0), (5, 5.0)]; let (r, l) = sch[(k as usize).min(7)]; intervals(p, r, l) }
                    ("build", _) => { let sch = [(3, 8.0), (2, 12.0), (3, 10.0), (2, 15.0), (1, 25.0), (3, 12.0), (2, 20.0), (1, 30.0)]; let (r, l) = sch[(k as usize).min(7)]; threshold(p, r, l) }
                    ("specific", 0) => { let sch = [(4, 8.0), (3, 12.0), (4, 10.0), (3, 15.0), (2, 20.0), (3, 12.0)]; let (r, l) = sch[(k as usize).min(5)]; race_pace(p, r, l) }
                    ("specific", _) => { let sch = [(3, 10.0), (2, 15.0), (4, 8.0), (3, 10.0), (2, 12.0), (3, 8.0)]; let (r, l) = sch[(k as usize).min(5)]; threshold(p, r, l) }
                    ("taper", 0) => race_pace(p, 4, 5.0),
                    _ => strides(p, 30.0, 4),
                }
            };
            days[i].push(sess);
        } else if easy_days.contains(&d) {
            let m = if c.recovery_week { easy_min * 0.75 } else { easy_min };
            days[i].push(if c.phase == "taper" { easy(p, m * 0.7, "Footing facile") } else { easy(p, m, "Footing facile") });
        }
        if strength_days(s).contains(&d) && c.phase != "race" && !(c.phase == "taper" && d >= 4) {
            days[i].push(strength(if c.recovery_week && c.phase != "base" { "taper" } else { c.phase }));
        }
        if days[i].is_empty() {
            let before_key = quality.contains(&(d % 7 + 1)) || d % 7 + 1 == long_day;
            days[i].push(rest(if before_key { "Repos : séance clé demain (pas de tennis intense aujourd'hui)" } else { "Repos, marche ou tennis tranquille" }));
        }
    }
    days
}

/// Key sessions of the goal-driven plan: threshold from the 3rd week, long VO2max intervals in the build,
/// goal-pace repetitions and 20 km-pace blocks in the specific phase (Daniels; Midgley 2007 for intervals).
fn ambitious_quality(c: &WeekCtx, qi: usize, q_min: f64, p: &Paces) -> Session {
    let k = c.k;
    let pick = |sch: &[(u32, f64)]| sch[(k as usize).min(sch.len() - 1)];
    match (c.phase, qi) {
        ("base", 0) => if c.first_week || k < 2 { strides(p, q_min, 6) } else if k % 2 == 0 { hills(p, q_min, (6 + k / 2).min(10) as u32) } else { threshold(p, 4, 5.0) },
        ("base", _) => {
            if c.test_needed { test_session(p) }
            else if k < 2 { fartlek(p, q_min, (5 + k) as u32) }
            else { let (r, l) = [(3, 6.0), (3, 8.0), (2, 12.0), (3, 10.0), (2, 15.0), (1, 25.0)][((k - 2) as usize).min(5)]; threshold(p, r, l) }
        }
        ("build", 0) => { let (r, l) = pick(&[(5, 3.0), (6, 3.0), (5, 4.0), (6, 4.0), (5, 5.0), (6, 5.0), (5, 6.0), (6, 5.0)]); intervals(p, r, l) }
        ("build", _) => { let (r, l) = pick(&[(3, 10.0), (2, 15.0), (3, 12.0), (2, 20.0), (1, 30.0), (3, 15.0), (2, 25.0), (1, 40.0)]); threshold(p, r, l) }
        ("specific", 0) => if k % 2 == 0 { goal_reps(p, (10 + k) as u32) } else { let (r, l) = pick(&[(3, 15.0), (3, 15.0), (2, 20.0), (2, 20.0), (3, 20.0), (3, 20.0)]); race_pace(p, r, l) },
        ("specific", _) => { let (r, l) = pick(&[(3, 12.0), (2, 20.0), (1, 35.0), (3, 15.0), (2, 20.0), (3, 10.0)]); threshold(p, r, l) }
        ("taper", 0) => race_pace(p, 4, 5.0),
        ("taper", _) => goal_reps(p, 6),
        _ => strides(p, 30.0, 4),
    }
}

// ------------------------------------------------------------------ actual sessions

#[derive(Debug, Clone, Default)]
struct Actual {
    run_min: f64,
    run_km: f64,
    strength: bool,
    tennis: bool,
    tennis_minutes: f64,
    other_min: f64,
    trimp: f64,
    runs: Vec<Value>,
    /// session RPE (CR-10) per rated session: rating, minutes, share of the run below LTHR zones 3+
    rpe: Vec<(f64, f64, Option<f64>)>,
    low_min: f64,
    mid_min: f64,
    high_min: f64,
}

struct Physio {
    rest: f64,
    hrmax: f64,
    lthr: f64,
}

fn session_trimp(hr: &[f64], ph: &Physio) -> f64 {
    let reserve = (ph.hrmax - ph.rest).max(1.0);
    hr.iter().map(|h| {
        let x = ((h - ph.rest) / reserve).clamp(0.0, 1.0);
        [0.5, 0.6, 0.7, 0.8, 0.9].iter().filter(|t| x >= **t).count() as f64
    }).sum()
}

fn load_actuals(conn: &Connection, from_dn: i64, off: i64, ph: &Physio) -> GooseResult<std::collections::BTreeMap<i64, Actual>> {
    crate::sport::ensure_tables(conn)?;
    let from_ts = from_dn * DAY - off;
    let mut st = conn.prepare(
        "SELECT id, start_ts, end_ts, COALESCE(label_type, predicted_type), summary_json, label_type FROM sport_sessions \
         WHERE start_ts >= ?1 AND status = 'ended' AND label_status != 'rejected' AND COALESCE(label_type, '') != 'aucune' ORDER BY start_ts",
    )?;
    let rows: Vec<(String, i64, Option<i64>, Option<String>, Option<String>, Option<String>)> =
        st.query_map([from_ts], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<Result<_, _>>()?;
    let mut out: std::collections::BTreeMap<i64, Actual> = std::collections::BTreeMap::new();
    for (id, start, end, kind, summary, label) in rows {
        let dn = (start + off).div_euclid(DAY);
        let sm: Value = summary.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let minutes = sm["duration_min"].as_f64().unwrap_or_else(|| end.map_or(0.0, |e| (e - start) as f64 / 60.0));
        let hr: Vec<f64> = sm["hr_series"].as_array().map(|a| a.iter().filter_map(|p| p[1].as_f64()).collect()).unwrap_or_default();
        let a = out.entry(dn).or_default();
        a.trimp += session_trimp(&hr, ph);
        let rating: Option<f64> = conn.query_row(
            "SELECT new_value FROM sport_annotations WHERE target='session' AND target_id=?1 AND field='rpe' ORDER BY id DESC LIMIT 1",
            [&id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten().and_then(|v| v.parse().ok());
        let low_share = (kind.as_deref() == Some("course")).then(|| sm["metrics"]["hr"]["zones_min"].as_array().filter(|z| z.len() == 5).map(|z| {
            let zv: Vec<f64> = z.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
            (zv[0] + zv[1]) / zv.iter().sum::<f64>().max(1.0)
        })).flatten();
        if let Some(r) = rating { a.rpe.push((r, minutes, low_share)); }
        match kind.as_deref() {
            Some("course") => {
                // session metrics (phone GPS + strap) when the engine computed them, else the summary
                let m = &sm["metrics"];
                let dist = m["gps"]["distance_est_m"].as_f64().or(m["gps"]["distance_m"].as_f64()).or(sm["gps"]["distance_m"].as_f64());
                let moving = m["gps"]["moving_s"].as_f64().filter(|v| *v > 60.0).map(|v| v / 60.0).unwrap_or(minutes);
                a.run_min += minutes;
                a.run_km += dist.unwrap_or(0.0) / 1000.0;
                match m["hr"]["zones_min"].as_array().filter(|z| z.len() == 5) {
                    Some(z) => {
                        let zv: Vec<f64> = z.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
                        a.low_min += zv[0] + zv[1];
                        a.mid_min += zv[2];
                        a.high_min += zv[3] + zv[4];
                    }
                    None => for h in &hr {
                        if *h < 0.90 * ph.lthr { a.low_min += 1.0 } else if *h < 0.95 * ph.lthr { a.mid_min += 1.0 } else { a.high_min += 1.0 }
                    },
                }
                let prescription: Option<(i64, String)> = conn.query_row(
                    "SELECT started_at, session_json FROM sport_prescriptions WHERE session_id=?1", [&id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                let started = prescription.as_ref().map(|p| p.0);
                let prescribed = prescription.and_then(|p| serde_json::from_str::<Value>(&p.1).ok());
                // A detected session counts in the load whatever it is, but moves the running level
                // only when it is surely a run: labelled as such, or a GPS track at running pace.
                let gps_pace = m["gps"]["pace_s_km"].as_f64().filter(|_| m["gps"]["available"] == true);
                let level_ok = label.as_deref() == Some("course") || (gps_pace.is_some_and(|p| p <= 480.0) && moving >= 10.0);
                a.runs.push(json!({"level_ok": level_ok, "prescription": prescribed, "planned_start": started,"id": id, "start": start, "minutes": round(minutes, 0), "moving_min": round(moving, 1), "distance_m": dist,
                                   "hr_mean": m["hr"]["moving_mean"].as_f64().or(sm["hr_mean"].as_f64()),
                                   "gps_coverage_pct": m["gps"]["coverage_pct"], "gps_available": m["gps"]["available"],
                                   "pace_s_km": m["gps"]["pace_s_km"].as_f64().or(sm["gps"]["pace_s_per_km"].as_f64()), "gap_s_km": m["gps"]["gap_s_km"],
                                   "ef": m["physio"]["ef"], "decoupling_pct": m["physio"]["decoupling_pct"], "vdot_est": m["physio"]["vdot_est"],
                                   "hrr60": m["physio"]["hrr60"], "hr_end": m["physio"]["hr_end"], "rmssd_recovery": m["physio"]["rmssd_recovery"],
                                   "cadence": m["cadence"]["mean_spm"], "elev_gain_m": m["gps"]["elev_gain_m"],
                                   "best": m["best"],
                                   "dfa": {"vt1_hr": m["physio"]["dfa"]["vt1_hr"], "vt2_hr": m["physio"]["dfa"]["vt2_hr"], "reliable": m["physio"]["dfa"]["reliable"],
                                           "verified": m["physio"]["dfa"]["verified"], "windows_valid": m["physio"]["dfa"]["windows_valid"]},
                                   "series": {"t": m["series"]["t"], "pace": m["series"]["pace"], "hr": m["series"]["hr"], "alt": m["series"]["alt"]}}));
            }
            Some("musculation") => a.strength = true,
            Some("tennis") => { a.tennis = true; a.tennis_minutes += minutes; a.other_min += minutes }
            Some("sauna") => {}
            _ => a.other_min += minutes,
        }
    }
    Ok(out)
}

/// VDOT-equivalent of a run from its pace and heart-rate reserve fraction (Swain: %HRR ~ %VO2R).
fn run_vdot(r: &Value, ph: &Physio) -> Option<f64> {
    if r["gps_available"] == true { return r["vdot_est"].as_f64(); }
    // grade-adjusted, moving-time estimate from the session metrics first
    if let (Some(v), Some(m)) = (r["vdot_est"].as_f64(), r["moving_min"].as_f64()) {
        if m >= 15.0 { return Some(v) }
    }
    let (d, m, h) = (r["distance_m"].as_f64()?, r["minutes"].as_f64()?, r["hr_mean"].as_f64()?);
    if d < 2000.0 || m < 12.0 {
        return None;
    }
    let frac = (h - ph.rest) / (ph.hrmax - ph.rest).max(1.0);
    if !(0.45..=0.95).contains(&frac) {
        return None;
    }
    Some(3.5 + (vo2_of_speed(d / m) - 3.5) / frac)
}

/// How a recorded run followed the planned session: share of the main block inside its target (pace
/// band +- 5 s, or heart-rate band +- 3 bpm before calibration), too fast / too slow, work done vs planned.
fn execution(run: &Value, planned: &Value) -> Option<Value> {
    let steps = planned["steps"].as_array()?;
    let main = steps.iter().filter(|st| {
        let l = st["label"].as_str().unwrap_or("");
        !l.starts_with("Échauffement") && !l.starts_with("Retour")
    }).max_by(|a, b| {
        let w = |x: &Value| x["minutes"].as_f64().unwrap_or(0.0) * x["reps"].as_f64().unwrap_or(1.0).max(1.0);
        w(a).total_cmp(&w(b))
    })?;
    let reps = main["reps"].as_f64().unwrap_or(1.0).max(1.0);
    let cycle = main["minutes"].as_f64()?;
    // Legacy repeated blocks have no machine-readable work/recovery split.
    let work_minutes = main["work_min"].as_f64().or((reps == 1.0).then_some(cycle))?.min(cycle);
    let offset: f64 = steps.iter().take_while(|s| !std::ptr::eq(*s, main))
        .map(|s| s["minutes"].as_f64().unwrap_or_default() * s["reps"].as_f64().unwrap_or(1.0)).sum();
    let planned_work = work_minutes * reps;
    let linked = run["planned_start"].as_f64().is_some();
    let start = run["planned_start"].as_f64().or(run["start"].as_f64())?;
    let times = run["series"]["t"].as_array()?;
    // Each chart bin starts at t. Heart rate averages [t, t+15 s]; pace spans [t-15 s, t+30 s].
    // A bin counts only when that whole span sits inside a work interval.
    let samples = |name: &str, shift: f64| -> Vec<f64> {
        let Some(values) = run["series"][name].as_array() else { return vec![] };
        let (lead, tail): (f64, f64) = if name == "pace" { (0.25, 0.5) } else { (0.0, 0.25) };
        times.iter().zip(values).filter_map(|(t, v)| {
            let elapsed = (t.as_f64()? - start - shift) / 60.0 - offset;
            let phase = elapsed.rem_euclid(cycle);
            (elapsed >= 0.0 && elapsed < cycle * reps && phase >= lead.min(work_minutes / 4.0) && phase + tail <= work_minutes)
                .then(|| v.as_f64()).flatten()
        }).collect()
    };
    // Repeated blocks: the athlete rarely starts the first repetition exactly on time. Align the
    // plan on the recorded pace by the shift (-2 to +5 min) that best separates work from recovery.
    let shift = if reps >= 2.0 && work_minutes < cycle {
        // mean pace of recovery minus mean pace of work, each bin classified by its centre
        let contrast = |shift: f64| -> Option<f64> {
            let values = run["series"]["pace"].as_array()?;
            let (mut w, mut r) = (Vec::new(), Vec::new());
            for (t, v) in times.iter().zip(values) {
                let (Some(t), Some(v)) = (t.as_f64(), v.as_f64()) else { continue };
                let elapsed = (t + 7.5 - start - shift) / 60.0 - offset;
                if !(0.0..cycle * reps).contains(&elapsed) { continue }
                if elapsed.rem_euclid(cycle) < work_minutes { w.push(v) } else { r.push(v) }
            }
            (w.len() >= 4 && r.len() >= 2).then(|| mean(&r).unwrap_or(0.0) - mean(&w).unwrap_or(0.0))
        };
        let gaps: Vec<(f64, f64)> = (-8..=20).map(|k| k as f64 * 15.0).filter_map(|sh| contrast(sh).map(|g| (sh, g))).collect();
        // the smallest shift within 2 s/km of the best contrast, and only with a clear contrast
        let best = gaps.iter().map(|g| g.1).fold(f64::MIN, f64::max);
        gaps.iter().filter(|g| best >= 10.0 && g.1 >= best - 2.0).min_by(|x, y| x.0.abs().total_cmp(&y.0.abs())).map_or(0.0, |g| g.0)
    } else { 0.0 };
    // work time actually covered by the recording (bins inside a work interval, no margin)
    let covered = |name: &str| -> f64 {
        let Some(values) = run["series"][name].as_array() else { return 0.0 };
        times.iter().zip(values).filter(|(t, v)| v.is_number() && t.as_f64().is_some_and(|t| {
            let elapsed = (t - start - shift) / 60.0 - offset;
            elapsed >= 0.0 && elapsed < cycle * reps && elapsed.rem_euclid(cycle) < work_minutes
        })).count() as f64 * 0.25
    };
    let sufficient = |v: &[f64], name: &str| v.len() >= 4 && covered(name) >= 0.7 * planned_work;
    let pace = samples("pace", shift);
    let (by_pace, lo, hi, work) = match (main["pace_lo"].as_f64(), main["pace_hi"].as_f64()) {
        (Some(a), Some(b)) if sufficient(&pace, "pace") => (true, a - 5.0, b + 5.0, pace),
        _ => {
            let hr = samples("hr", shift);
            if !sufficient(&hr, "hr") || work_minutes < 3.0 { return None; }
            (false, main["hr_lo"].as_f64()? - 3.0, main["hr_hi"].as_f64()? + 3.0, hr)
        }
    };
    let n = work.len() as f64;
    let inside = work.iter().filter(|v| **v >= lo && **v <= hi).count() as f64 / n;
    // pace: lower is faster; heart rate: higher is harder
    let (fast, slow) = if by_pace {
        (work.iter().filter(|v| **v < lo).count() as f64 / n, work.iter().filter(|v| **v > hi).count() as f64 / n)
    } else {
        (work.iter().filter(|v| **v > hi).count() as f64 / n, work.iter().filter(|v| **v < lo).count() as f64 / n)
    };
    let work_min = covered(if by_pace { "pace" } else { "hr" }).min(planned_work);
    let verdict = if inside >= 0.7 { "held" } else if fast >= 0.3 { "too_fast" } else if slow >= 0.3 { "too_slow" } else { "partial" };
    // Cardiovascular cost of the work: heart rate of the efforts only (from a third of each effort,
    // at most 1 min, the heart lagging the pace) against the heart-rate band expected at that pace.
    // Held (or faster) with the heart below its band: the session was easy for the heart; above it:
    // it cost more than the plan assumed.
    let hr_lead = (work_minutes / 3.0).min(1.0);
    let hr_work: Vec<f64> = run["series"]["hr"].as_array().map(|values| times.iter().zip(values).filter_map(|(t, v)| {
        let elapsed = (t.as_f64()? - start - shift) / 60.0 - offset;
        let phase = elapsed.rem_euclid(cycle);
        (elapsed >= 0.0 && elapsed < cycle * reps && phase >= hr_lead && phase + 0.25 <= work_minutes).then(|| v.as_f64()).flatten()
    }).collect()).unwrap_or_default();
    let work_pace = if by_pace { median(&work) } else { None };
    let work_hr = (work_minutes >= 3.0 && hr_work.len() >= 4 && hr_work.len() as f64 * 0.25 >= 0.7 * (work_minutes - hr_lead) * reps).then(|| median(&hr_work)).flatten();
    let cardio = match (by_pace, work_hr, main["hr_lo"].as_f64(), main["hr_hi"].as_f64()) {
        (true, Some(h), Some(a), Some(b)) if verdict == "held" || verdict == "too_fast" =>
            Some(if h < a - 2.0 { "easy" } else if h > b + 2.0 { "hard" } else { "expected" }),
        (true, Some(h), _, Some(b)) if h > b + 2.0 => Some("hard"),
        _ => None,
    };
    let fmt = |v: f64| if by_pace { fmt_pace(v) } else { format!("{v:.0}") };
    Some(json!({
        "session": planned["title"], "kind": planned["kind"], "key": planned["key"], "by": if by_pace { "pace" } else { "hr" },
        "target": if by_pace { format!("{}–{}/km", fmt(lo + 5.0), fmt(hi - 5.0)) } else { format!("{}–{} bpm", fmt(lo + 3.0), fmt(hi - 3.0)) },
        "in_pct": (100.0 * inside).round(), "fast_pct": (100.0 * fast).round(), "slow_pct": (100.0 * slow).round(),
        "work_min": round(work_min, 1), "planned_work_min": round(planned_work, 1), "verdict": verdict,
        "linked": linked, "shift_s": shift,
        "work_pace_s_km": work_pace.map(|v| v.round()), "work_hr": work_hr.map(|v| v.round()), "cardio": cardio,
        "hr_band": [main["hr_lo"], main["hr_hi"]],
    }))
}

/// Executions of the recorded runs of a week, by session id (also attached to each run).
fn attach_executions(week: &mut Value, out: &mut serde_json::Map<String, Value>) {
    let (mut met, mut unknown) = (0, 0);
    let Some(days) = week["days"].as_array_mut() else { return };
    for day in days.iter_mut() {
        // A key session counts as done when its specific work was recorded (execution of the main
        // block), not when enough minutes were run: two short easy runs do not make a threshold
        // session. Without pace or heart-rate series the work cannot be checked: "unknown".
        let key_planned = day["planned_sessions"].as_array().or(day["sessions"].as_array())
            .is_some_and(|a| a.iter().any(|x| x["key"] == true && x["run"] == true));
        let ran = matches!(day["status"].as_str(), Some("done") | Some("partial"));
        // A run recorded without the Start button (automatic detection) is compared with the day's
        // planned run, aligned on its own start: only the longest run, and only when none of the
        // day's runs carries a prescription.
        let day_plan = day["planned_sessions"].as_array().or(day["sessions"].as_array())
            .and_then(|a| a.iter().filter(|x| x["run"] == true).max_by(|a, b| a["minutes"].as_f64().unwrap_or(0.0).total_cmp(&b["minutes"].as_f64().unwrap_or(0.0))))
            .cloned();
        if let Some(runs) = day["actual"]["runs"].as_array_mut() {
            for r in runs.iter_mut() {
                let has = |k: &str| r["series"][k].as_array().is_some_and(|a| a.iter().filter(|v| v.is_number()).count() >= 8);
                let measured = has("pace") || has("hr");
                r["measured"] = json!(measured);
            }
            let any_linked = runs.iter().any(|r| r["prescription"].is_object());
            let longest = runs.iter().enumerate().max_by(|a, b| a.1["minutes"].as_f64().unwrap_or(0.0).total_cmp(&b.1["minutes"].as_f64().unwrap_or(0.0))).map(|x| x.0);
            for (k, r) in runs.iter_mut().enumerate() {
                let planned = if r["prescription"].is_object() { Some(r["prescription"].clone()) }
                    else if !any_linked && Some(k) == longest { day_plan.clone() } else { None };
                if let Some(e) = planned.and_then(|p| execution(r, &p)) {
                    if let Some(id) = r["id"].as_str() { out.insert(id.to_string(), e.clone()); }
                    r["execution"] = e;
                }
                // the charts' series stay in the session, not in the plan
                if let Some(o) = r.as_object_mut() { o.remove("series"); }
            }
        }
        if key_planned && ran {
            let runs = day["actual"]["runs"].as_array().cloned().unwrap_or_default();
            let quality = if runs.iter().any(|r| r["execution"].is_object()) { "met" }
                else if runs.iter().any(|r| r["measured"] == true) { "not_met" } else { "unknown" };
            match quality { "met" => met += 1, "unknown" => unknown += 1, _ => {} }
            day["key_quality"] = json!(quality);
        }
    }
    if week["summary"].is_object() {
        week["summary"]["key_done"] = json!(met);
        week["summary"]["key_unverified"] = json!(unknown);
    }
}

// ------------------------------------------------------------------ dynamic running level

/// One piece of evidence about the running level (VDOT units).
#[derive(Debug, Clone)]
pub struct LevelObs {
    pub dn: i64,
    pub value: f64,
    /// 0..3: how much this observation should move the level
    pub weight: f64,
    pub kind: &'static str,
    pub note: String,
}

/// Detraining between two observations: -1.2 % per week beyond 2 weeks without running, at most -8 %
/// (Mujika & Padilla 2000).
fn detrain(v: f64, days: i64) -> f64 {
    let weeks = days as f64 / 7.0;
    if weeks <= 2.0 { v } else { v * (1.0 - (0.012 * (weeks - 2.0)).min(0.08)) }
}

/// The level is a state updated by every observation, like a one-dimensional Kalman filter: the gain
/// grows with the observation's weight (0.35 per unit, 0.05..0.7) and the state decays while no run
/// comes in. Returns the level today and its trace.
pub fn level_model(prior: Option<(i64, f64)>, obs: &[LevelObs], today: i64) -> (Option<f64>, Vec<Value>) {
    let mut obs: Vec<&LevelObs> = obs.iter().collect();
    obs.sort_by_key(|o| o.dn);
    let mut state: Option<(i64, f64)> = prior;
    let mut trace = Vec::new();
    if let Some((dn, v)) = prior {
        trace.push(json!({"date": key_of(dn), "vdot": round(v, 1), "kind": "history", "note": "point de départ"}));
    }
    for o in obs {
        let (dn, v) = match state {
            None => (o.dn, o.value),
            Some((d0, v0)) => {
                let v1 = detrain(v0, o.dn - d0);
                let k = (0.35 * o.weight).clamp(0.05, 0.7);
                (o.dn, v1 + k * (o.value - v1))
            }
        };
        let before = state.map(|s| s.1);
        state = Some((dn, v));
        trace.push(json!({"date": key_of(dn), "vdot": round(v, 1), "obs": round(o.value, 1), "kind": o.kind, "note": o.note, "weight": round(o.weight, 2),
                          "delta": before.map(|b| round(v - b, 1))}));
    }
    (state.map(|(d, v)| detrain(v, today - d)), trace)
}

/// Speed at the threshold heart rate from the heart rate / speed relation of the recent runs: 15 s
/// samples after the first 5 min, 4-bpm bins (median speed, >= 6 samples), weighted line through
/// the bins (>= 3 bins over >= 12 bpm, positive slope). VDOT = VO2(v_T) / 0.88 (Daniels threshold).
pub fn hr_speed_level(runs: &[&Value], lthr: f64, rest: f64) -> Option<(f64, f64, usize)> {
    let mut bins: std::collections::BTreeMap<i64, Vec<f64>> = Default::default();
    let mut used = 0;
    for r in runs {
        let samples = hr_speed_samples(r, rest);
        if samples.len() < 20 { continue }
        for (v, h) in samples {
            bins.entry((h / 4.0).floor() as i64).or_default().push(v);
        }
        used += 1;
    }
    let pts: Vec<(f64, f64, f64)> = bins.iter().filter(|(_, v)| v.len() >= 6).map(|(k, v)| (*k as f64 * 4.0 + 2.0, median(v).unwrap_or(0.0), v.len() as f64)).collect();
    if pts.len() < 3 || pts.last()?.0 - pts[0].0 < 12.0 { return None }
    let w: f64 = pts.iter().map(|p| p.2).sum();
    let mx = pts.iter().map(|p| p.0 * p.2).sum::<f64>() / w;
    let my = pts.iter().map(|p| p.1 * p.2).sum::<f64>() / w;
    let sxy: f64 = pts.iter().map(|p| p.2 * (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = pts.iter().map(|p| p.2 * (p.0 - mx).powi(2)).sum();
    if sxx <= 0.0 || sxy <= 0.0 { return None }
    let b = sxy / sxx;
    let v_t = my + b * (lthr - mx);
    // extrapolating far above the observed heart rates is less certain
    let reach = (lthr - pts.last()?.0).max(0.0);
    if reach > 25.0 { return None }
    let confidence = if reach > 15.0 { 0.5 } else { 1.0 };
    (v_t > 100.0).then(|| (vo2_of_speed(v_t) / 0.88, confidence, used))
}

/// 15-s samples of a run for comparing heart rate at equal speed: minutes 5 to 45 (heart-rate lag
/// at the start, cardiac drift later), pace 2'30"-10'00"/km, heart rate >= rest + 20, flat ground
/// (|grade| <= 3 % between the neighbouring bins when the altitude is known). (speed m/min, bpm)
fn hr_speed_samples(r: &Value, rest: f64) -> Vec<(f64, f64)> {
    let (Some(t), Some(p), Some(h)) = (r["series"]["t"].as_array(), r["series"]["pace"].as_array(), r["series"]["hr"].as_array()) else { return vec![] };
    if r["level_ok"] == false || r["gps_coverage_pct"].as_f64().is_some_and(|pct| pct < 90.0) { return vec![] }
    let alt = r["series"]["alt"].as_array();
    let t0 = t.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
    let n = t.len().min(p.len()).min(h.len());
    (0..n).filter_map(|i| {
        let (tt, pp, hh) = (t[i].as_f64()?, p[i].as_f64()?, h[i].as_f64()?);
        if !(300.0..2700.0).contains(&(tt - t0)) || !(150.0..600.0).contains(&pp) || hh < rest + 20.0 { return None }
        // Reject abrupt transitions, missing time bins and the first minute after a change
        // in pace. Heart rate lags external work, especially in short repetitions.
        for j in i.checked_sub(4)?..i {
            if (t[j].as_f64()? - tt + 15.0 * (i - j) as f64).abs() > 1.0
                || (p[j].as_f64()? / pp - 1.0).abs() > 0.06 { return None }
        }
        let v = 60_000.0 / pp;
        if let Some(a) = alt {
            if let (Some(a0), Some(a1)) = (i.checked_sub(1).and_then(|k| a.get(k)).and_then(|x| x.as_f64()), a.get(i + 1).and_then(|x| x.as_f64())) {
                if ((a1 - a0) / (v * 0.5)).abs() > 0.03 { return None }
            }
        }
        Some((v, hh))
    }).collect()
}

/// Heart rate of a run compared with the athlete's own heart rate at the same speed in the runs of
/// the 6 previous weeks (Buchheit 2014: exercise heart rate at a fixed submaximal speed). Speeds
/// are matched in 5 m/min bins (about 2 s/km at 4'30"), each needing >= 8 reference samples; the
/// result is the median difference over >= 5 matched minutes. Positive = heart higher than usual:
/// fatigue, heat, dehydration or illness; negative = more economical (fitness, or freshness).
fn hr_response(run: &Value, reference: &[&Value], rest: f64) -> Option<Value> {
    // Each run contributes one median per speed bin. A second run at an unrelated
    // speed cannot turn a single reference into a supported comparison.
    let mut bins: std::collections::BTreeMap<i64, Vec<(usize, f64)>> = Default::default();
    for (id, r) in reference.iter().enumerate() {
        let smp = hr_speed_samples(r, rest);
        if smp.len() < 20 { continue }
        let mut per_run: std::collections::BTreeMap<i64, Vec<f64>> = Default::default();
        for (v, h) in smp { per_run.entry((v / 5.0).floor() as i64).or_default().push(h) }
        for (k, values) in per_run {
            if values.len() >= 4 { bins.entry(k).or_default().push((id, median(&values)?)); }
        }
    }
    let expected: std::collections::BTreeMap<i64, f64> = bins.iter().filter(|(_, v)| v.len() >= 2)
        .filter_map(|(k, v)| Some((*k, median(&v.iter().map(|x| x.1).collect::<Vec<_>>())?))).collect();
    let mut matched = std::collections::BTreeSet::new();
    let deltas: Vec<f64> = hr_speed_samples(run, rest).iter().filter_map(|(v, h)| {
        let k = (v / 5.0).floor() as i64;
        let e = expected.get(&k)?;
        matched.extend(bins.get(&k)?.iter().map(|x| x.0));
        Some(h - e)
    }).collect();
    if deltas.len() < 20 { return None }
    Some(json!({"delta_bpm": round(median(&deltas)?, 1), "matched_min": round(deltas.len() as f64 * 0.25, 1), "ref_runs": matched.len()}))
}

/// Critical speed and D' (Jones & Vanhatalo 2017; distance = CS x time + D') from the best efforts
/// of the last 12 weeks lasting 2 to 25 min (>= 3 efforts, longest >= 3 x shortest). Training
/// efforts are rarely maximal: below 92 % of the threshold speed of the current level the fit is
/// reported as submaximal, not as a measure. Informational only: the same runs already feed the level.
fn critical_speed(efforts: &[(&str, f64, f64, i64)], threshold_speed: Option<f64>, goal_speed: f64) -> Value {
    // efforts: (name, distance m, best time s, day)
    let pts: Vec<&(&str, f64, f64, i64)> = efforts.iter().filter(|e| (120.0..=1500.0).contains(&e.2)).collect();
    let list: Vec<Value> = pts.iter().map(|e| json!({"name": e.0, "time_s": e.2, "date": key_of(e.3)})).collect();
    let (tmin, tmax) = pts.iter().fold((f64::MAX, 0.0_f64), |(a, b), e| (a.min(e.2), b.max(e.2)));
    if pts.len() < 3 || tmax < 3.0 * tmin {
        return json!({"status": "pending", "efforts": list});
    }
    let n = pts.len() as f64;
    let (mt, md) = (pts.iter().map(|e| e.2).sum::<f64>() / n, pts.iter().map(|e| e.1).sum::<f64>() / n);
    let sxx: f64 = pts.iter().map(|e| (e.2 - mt).powi(2)).sum();
    let sxy: f64 = pts.iter().map(|e| (e.2 - mt) * (e.1 - md)).sum();
    let cs = sxy / sxx;
    let dp = md - cs * mt;
    let ss_tot: f64 = pts.iter().map(|e| (e.1 - md).powi(2)).sum();
    let ss_res: f64 = pts.iter().map(|e| (e.1 - (cs * e.2 + dp)).powi(2)).sum();
    let r2 = 1.0 - ss_res / ss_tot.max(1e-9);
    let status = if !(0.0..=500.0).contains(&dp) || r2 < 0.98 { "inconsistent" }
        else if threshold_speed.is_some_and(|v| cs < 0.92 * v) { "submaximal" } else { "ok" };
    json!({"status": status, "cs_pace_s_km": round(1000.0 / cs, 0), "d_prime_m": round(dp, 0), "r2": round(r2, 3),
           "goal_pct": round(100.0 * goal_speed / cs, 0), "efforts": list})
}

/// Highest mean heart rate over 20 continuous minutes in the recent runs (15 s samples).
fn best_20min_hr(runs: &[&Value]) -> Option<f64> {
    runs.iter().filter(|r| r["level_ok"] != false).filter_map(|r| {
        let h: Vec<f64> = r["series"]["hr"].as_array()?.iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect();
        if h.len() < 80 { return None }
        (0..=h.len() - 80).filter_map(|i| {
            let w: Vec<f64> = h[i..i + 80].iter().copied().filter(|v| v.is_finite()).collect();
            (w.len() >= 70).then(|| w.iter().sum::<f64>() / w.len() as f64)
        }).reduce(f64::max)
    }).reduce(f64::max)
}

// ------------------------------------------------------------------ readiness to train (adaptation engine)

/// One physiological dimension of today's readiness: 0 = green, 1 = amber, 2 = red.
#[derive(Debug, Clone, Serialize)]
pub struct Dimension {
    pub id: &'static str,
    pub label: &'static str,
    pub status: u8,
    pub reasons: Vec<String>,
    pub observed: bool,
}

impl Dimension {
    fn new(id: &'static str, label: &'static str) -> Self {
        Dimension { id, label, status: 0, observed: false, reasons: Vec::new() }
    }
    fn flag(&mut self, status: u8, why: impl Into<String>) {
        self.status = self.status.max(status);
        self.reasons.push(why.into());
    }
}

/// Everything the morning decision looks at.
#[derive(Debug, Clone, Default)]
pub struct ReadinessInputs {
    pub score: Option<f64>,
    pub early_warning: String,
    pub warning_signals: Vec<String>,
    pub hrv_z: Option<f64>,
    pub hrv7_z: Option<f64>,
    pub rhr_z: Option<f64>,
    pub hrv_cv_pct: Option<f64>,
    pub asleep_min: Option<f64>,
    pub debt7_h: Option<f64>,
    pub energy: Option<f64>,
    pub legs: Option<f64>,
    pub strength_yesterday: bool,
    pub hard_run_yesterday: bool,
    pub hard_run_2d: bool,
    pub tennis_yesterday_min: f64,
    pub acwr: Option<f64>,
    pub monotony: Option<f64>,
    pub tsb_ratio: Option<f64>,
    /// yesterday's key session: share inside its target and whether it was too slow (or HR too high)
    pub yesterday_key: Option<(f64, bool)>,
    /// yesterday's hardest session RPE (0-10) and whether an easy run (>= 70 % below the zone 3
    /// threshold) felt hard (>= 7): perceived effort out of proportion to the heart rate
    pub rpe_yesterday: Option<(f64, bool)>,
    /// yesterday's run: heart rate minus the usual heart rate at the same speed (bpm)
    pub hr_response_yesterday: Option<f64>,
    /// verdict of yesterday's key session ("held", "too_fast", "too_slow", "partial")
    pub yesterday_key_verdict: Option<String>,
    /// this week is a recovery week (planned every 4th week, or triggered by the last week's state)
    pub recovery_week: bool,
    /// taper or race week: no extra work
    pub taper: bool,
    /// a night shift began 1 (today is the recovery day) or 2 days ago, and the sleep obtained during
    /// it (minutes, the night record of the recovery day)
    pub night_duty: Option<(i64, Option<f64>)>,
    /// yesterday was a long day at work (weekend day shift, on-call day)
    pub day_duty_yesterday: Option<String>,
    /// a key session of the last 7 days was held at its pace with the heart below its expected band
    pub key_cardio_easy: bool,
    /// yesterday's key session cost the heart more than expected (heart above its band at the pace)
    pub key_cardio_hard_yesterday: bool,
    /// heart-rate recovery at 1 min after yesterday's run against the previous runs (z, >= 3 references)
    pub hrr_z_yesterday: Option<f64>,
}

/// Six dimensions, each from its own literature:
/// - health: illness signals (temperature, resting HR, respiration; Mishra 2020) -> no intensity,
///   "above the neck" rule (Eichner 1993) for mild signs
/// - autonomic: ln RMSSD 7-night trend outside the smallest worthwhile change (0.5 SD; Plews 2013),
///   single-night drop, resting HR up, rising HRV CV with a falling mean (Plews 2012), yesterday's
///   run >= 5 bpm above the usual heart rate at the same speed (Buchheit 2014)
/// - sleep: < 6 h (Fullagar 2015; Milewski 2014: < 8 h raises injury risk 1.7x), 7-night debt
/// - muscular: legs check-in, strength in the last 24 h and hard running in the last 48 h
///   (muscle damage and glycogen: Cheung 2003, Burke 2011), long tennis yesterday (eccentric work)
/// - load: acute:chronic ratio (Gabbett 2016; read with Impellizzeri 2020 caveats), monotony
///   (Foster 1998), Banister balance
/// - energy: subjective energy of the morning (Saw 2016)
/// - response: how the body answered yesterday's session, from three independent channels that would
///   otherwise each flag another dimension for one and the same session: execution (key session too
///   slow), perception (easy run rated >= 7/10 for a low heart rate, Foster 2001; any session >= 9/10)
///   and heart (>= 5 bpm above the usual heart rate at the same speed, Buchheit 2014). Amber with one
///   channel, red when two agree.
pub fn assess(r: &ReadinessInputs) -> Vec<Dimension> {
    let mut health = Dimension::new("health", "Santé");
    match r.early_warning.as_str() {
        "alert" => health.flag(2, format!("plusieurs signes inhabituels en même temps ({})", r.warning_signals.join(", "))),
        "watch" => health.flag(1, format!("deux signaux décalés ({})", r.warning_signals.join(", "))),
        _ => {}
    }
    let mut auto = Dimension::new("autonomic", "Système nerveux");
    if let Some(z) = r.hrv7_z {
        if z <= -1.5 { auto.flag(2, "VFC sur 7 nuits nettement sous ta zone") } else if z <= -0.5 { auto.flag(1, "VFC sur 7 nuits sous ta zone habituelle") }
    }
    if let Some(z) = r.hrv_z {
        if z <= -2.0 { auto.flag(2, "VFC effondrée cette nuit") } else if z <= -1.0 { auto.flag(1, "VFC basse cette nuit") }
    }
    if let Some(z) = r.rhr_z {
        if z >= 2.0 { auto.flag(2, "pouls au repos très élevé") } else if z >= 1.0 { auto.flag(1, "pouls au repos élevé") }
    }
    if r.hrv_cv_pct.is_some_and(|cv| cv >= 12.0) && r.hrv7_z.is_some_and(|z| z < 0.0) {
        auto.flag(1, "VFC instable et en baisse (début de surmenage possible)");
    }
    // The recovery score already contains sleep, load and the check-in, which have their own
    // dimensions: counting it here would count them twice. Only its autonomic part is used: VFC
    // (night, 7 nights) and resting HR degraded together.
    let autonomic: Vec<f64> = [r.hrv_z, r.hrv7_z, r.rhr_z.map(|z| -z)].into_iter().flatten().collect();
    if autonomic.len() >= 2 && autonomic.iter().sum::<f64>() / autonomic.len() as f64 <= -1.5 && auto.status < 2 {
        auto.flag(2, "VFC et pouls au repos nettement dégradés ensemble");
    }
    let mut sleep = Dimension::new("sleep", "Sommeil");
    if let Some(a) = r.asleep_min {
        if a < 360.0 { sleep.flag(2, format!("{} h {:02} de sommeil", (a / 60.0) as i64, (a % 60.0) as i64)) } else if a < 420.0 { sleep.flag(1, "nuit sous 7 h") }
    }
    if r.debt7_h.is_some_and(|d| d >= 5.0) {
        sleep.flag(1, format!("dette de sommeil {:.0} h sur 7 nuits", r.debt7_h.unwrap()));
    }
    let mut muscle = Dimension::new("muscular", "Muscles et tendons");
    match r.legs {
        Some(l) if l <= 1.0 => muscle.flag(2, "jambes très lourdes"),
        Some(l) if l <= 2.0 => muscle.flag(1, "jambes lourdes"),
        _ => {}
    }
    if r.strength_yesterday { muscle.flag(1, "musculation hier") }
    if r.hard_run_yesterday { muscle.flag(1, "séance intense hier") } else if r.hard_run_2d { muscle.flag(0, "séance intense avant-hier") }
    if r.tennis_yesterday_min >= 60.0 { muscle.flag(1, format!("{:.0} min de tennis hier", r.tennis_yesterday_min)) }
    if muscle.reasons.iter().filter(|x| !x.contains("avant-hier")).count() >= 3 { muscle.flag(2, "fatigue musculaire cumulée") }
    let mut load = Dimension::new("load", "Charge");
    if let Some(a) = r.acwr {
        if a > 1.3 {
            let corroborated = muscle.status > 0 || r.energy.is_some_and(|e| e <= 2.0) || auto.status > 0 || sleep.status > 0;
            load.flag(if corroborated { 1 } else { 0 }, format!("charge récente à {:.1} × la moyenne", a));
        }
    }
    if r.monotony.is_some_and(|m| m > 2.0) { load.flag(1, "semaine monotone (peu de vrais jours faciles)") }
    if r.tsb_ratio.is_some_and(|t| t < -0.3) { load.flag(1, "fatigue accumulée (forme de Banister négative)") }
    let mut energy = Dimension::new("energy", "Énergie");
    match r.energy {
        Some(e) if e <= 1.0 => energy.flag(2, "énergie au plus bas"),
        Some(e) if e <= 2.0 => energy.flag(1, "peu d'énergie"),
        _ => {}
    }
    let mut response = Dimension::new("response", "Dernière séance");
    let mut channels = 0;
    if let Some((inside, true)) = r.yesterday_key.filter(|k| k.0 < 50.0) {
        response.flag(1, format!("séance clé d'hier tenue à {inside:.0} % seulement"));
        channels += 1;
    }
    match r.rpe_yesterday {
        Some((rpe, true)) => { response.flag(1, format!("footing d'hier ressenti dur ({rpe:.0}/10) pour un pouls bas")); channels += 1 }
        Some((rpe, false)) if rpe >= 9.0 => { response.flag(1, format!("séance d'hier ressentie à {rpe:.0}/10")); channels += 1 }
        _ => {}
    }
    // the heart channel, once: heart rate above the usual one at that speed, or above the band of the
    // key session at its pace
    let heart_high = r.hr_response_yesterday.filter(|d| *d >= 5.0);
    if let Some(d) = heart_high {
        response.flag(1, format!("pouls d'hier {d:+.0} bpm au-dessus de ton habituel à la même allure"));
    }
    if r.key_cardio_hard_yesterday {
        response.flag(1, "séance clé d'hier plus coûteuse que prévu pour le cœur");
    }
    // a heart that comes down slower than usual after a run: lagging parasympathetic reactivation
    // (Stanley 2013; Lamberts 2011), same heart channel
    let slow_recovery = r.hrr_z_yesterday.filter(|z| *z <= -1.5);
    if slow_recovery.is_some() {
        response.flag(1, "pouls redescendu plus lentement que d'habitude après la course d'hier");
    }
    if heart_high.is_some() || r.key_cardio_hard_yesterday || slow_recovery.is_some() { channels += 1 }
    if channels >= 2 { response.flag(2, "signaux concordants de fatigue après la séance d'hier") }
    health.observed = health.status > 0 || (r.rhr_z.is_some() && r.hrv_z.is_some());
    auto.observed = r.hrv_z.is_some() || r.hrv7_z.is_some() || r.rhr_z.is_some() || auto.status > 0;
    sleep.observed = r.asleep_min.is_some() || sleep.status > 0;
    muscle.observed = r.legs.is_some() || muscle.status > 0;
    load.observed = r.acwr.is_some() || r.tsb_ratio.is_some() || load.status > 0;
    energy.observed = r.energy.is_some() || energy.status > 0;
    // no session yesterday is no adverse evidence: this dimension never holds back a green day
    response.observed = true;
    vec![health, auto, sleep, muscle, load, energy, response]
}

fn intensity_class(kind: &str) -> &'static str {
    match kind {
        "intervals" | "threshold" | "race_pace" | "goal_pace" | "test" | "hills" | "fartlek" | "race" => "high",
        "long" => "long",
        "rest" => "rest",
        "strength" => "strength",
        _ => "easy",
    }
}

/// Retain whole repetitions when possible. A small reduction on 2 × 25 min
/// otherwise rounds back to the original dose, so shorten work only, preserving rests.
fn scale(sess: &Value, f: f64) -> Value {
    let mut x = sess.clone();
    if let Some(steps) = x["steps"].as_array_mut() {
        for st in steps {
            if st["work_min"].as_f64().is_none() { continue }
            let reps = st["reps"].as_u64().unwrap_or(1);
            let new = ((reps as f64 * f).round() as u64).max(2);
            if reps >= 2 && new != reps {
                st["reps"] = json!(new);
            } else {
                resize_work(st, f);
            }
        }
    }
    finish_resize(x)
}

fn resize_work(st: &mut Value, f: f64) {
    if let (Some(w), Some(m)) = (st["work_min"].as_f64(), st["minutes"].as_f64()) {
        let new = (w * f * 60.0).round().max(1.0) / 60.0;
        st["work_min"] = json!(new);
        st["minutes"] = json!(new + (m - w).max(0.0));
    }
}

fn finish_resize(mut x: Value) -> Value {
    let mut total = 0.0;
    let mut km = 0.0;
    let mut summary = None;
    for st in x["steps"].as_array_mut().into_iter().flatten() {
        let m = st["minutes"].as_f64().unwrap_or(0.0);
        let reps = st["reps"].as_u64().unwrap_or(1);
        total += m * reps as f64;
        let work = st["work_min"].as_f64();
        if let (Some(a), Some(b)) = (st["pace_lo"].as_f64(), st["pace_hi"].as_f64()) {
            let w = work.unwrap_or(m);
            km += (w + (m - w) / 1.35) * reps as f64 * 120.0 / (a + b);
        }
        if let Some(w) = work {
            let duration = if w.fract() == 0.0 { format!("{w} min") } else { say_duration(60.0 * w) };
            let rest = if m - w > 0.01 { format!(" · {} {}", st["rest_label"].as_str().unwrap_or("Repos"), say_duration((m - w) * 60.0)) } else { String::new() };
            let name = st["work_label"].as_str().unwrap_or("Effort");
            let target = cue_target(st).map(|v| format!(" · {v}")).unwrap_or_default();
            let count = if reps > 1 { format!("{reps} × ") } else { String::new() };
            summary = Some(format!("{count}{duration} {name}{target}{rest}"));
            st["label"] = json!(format!("{duration} {name}{rest}"));
        }
    }
    if let Some(summary) = summary {
        x["minutes"] = json!(total.round());
        x["km_est"] = json!((km > 0.0).then(|| round(km, 1)));
        x["summary"] = json!(summary);
    }
    x
}

fn lengthen(sess: &Value, f: f64) -> Value {
    let mut x = sess.clone();
    for st in x["steps"].as_array_mut().into_iter().flatten() { resize_work(st, f); }
    finish_resize(x)
}

/// What happens to each planned session today, with the reason for every change.
pub struct Adapted {
    pub sessions: Vec<Value>,
    pub level: &'static str,
    pub changes: Vec<String>,
    pub boost: Option<String>,
    /// the key session could not be done today: move it to a later day of the week
    pub reschedule: Option<Value>,
}

/// One reduction asked by one dimension. Group 0: whole-body physiology (health, nervous system,
/// sleep: a short night lowers the HRV, an infection raises the resting HR); group 1: mechanical
/// strain (legs, training load, yesterday's response: the same sessions feed all three); group 2:
/// subjective energy.
struct Cut {
    group: u8,
    factor: f64,
    label: &'static str,
    why: String,
    action: &'static str,
}

impl Cut {
    fn new(group: u8, factor: f64, label: &'static str, why: String, action: &'static str) -> Self {
        Cut { group, factor, label, why, action }
    }
}

/// Reductions of correlated dimensions do not stack: within a group the strongest one applies, the
/// groups multiply. In a recovery week the volume is already 30 % lower: amber cuts count half.
fn combine_cuts(cuts: &[Cut], recovery_week: bool) -> (f64, Vec<String>) {
    let mut f = 1.0;
    let mut notes = Vec::new();
    for g in 0..3u8 {
        let mut in_group: Vec<&Cut> = cuts.iter().filter(|c| c.group == g).collect();
        if in_group.is_empty() { continue }
        in_group.sort_by(|a, b| a.factor.total_cmp(&b.factor));
        let main = in_group[0];
        let factor = if recovery_week && main.factor >= 0.7 { 1.0 - (1.0 - main.factor) / 2.0 } else { main.factor };
        f *= factor;
        let action = if (factor - main.factor).abs() > 1e-9 { format!("{} % en moins (semaine déjà allégée)", ((1.0 - factor) * 100.0).round()) } else { main.action.to_string() };
        notes.push(format!("{} : {} → {action}.", main.label, main.why));
        for c in &in_group[1..] {
            notes.push(format!("{} : {} → déjà couvert (même cause, pas de baisse supplémentaire).", c.label, c.why));
        }
    }
    (f, notes)
}

fn adapt_day(planned: &[Value], dims: &[Dimension], p: &Paces, r: &ReadinessInputs) -> Adapted {
    let st = |id: &str| dims.iter().find(|d| d.id == id).map_or(0, |d| d.status);
    let why = |id: &str| dims.iter().find(|d| d.id == id).map(|d| d.reasons.join(", ")).unwrap_or_default();
    let as_value = |x: Session| serde_json::to_value(x).unwrap_or(Value::Null);
    let (health, auto, sleep, muscle, load, energy, response) = (st("health"), st("autonomic"), st("sleep"), st("muscular"), st("load"), st("energy"), st("response"));
    let mut changes: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    let mut reschedule = None;
    let mut level = "go";
    let hm = |m: f64| format!("{} h {:02}", (m / 60.0) as i64, (m % 60.0) as i64);
    // the day after a night shift: decided from the sleep obtained during the shift (Fullagar 2015:
    // sleep loss lowers endurance performance; shift workers recover over 24-48 h)
    // health first: an illness alert outranks every other rule, the post-shift one included
    if health == 2 {
        let moved = planned.iter().find(|x| x["key"] == true && x["kind"] != "race").cloned();
        return Adapted {
            sessions: vec![as_value(rest("Repos complet : pas d'effort tant que les signaux de maladie persistent. Hydrate-toi, dors."))],
            level: "rest", changes: vec![format!("Santé : {}. S'entraîner malade prolonge la maladie et expose à des complications.", why("health"))],
            boost: None, reschedule: moved,
        };
    }
    if let Some((1, slept)) = r.night_duty {
        let (sess, lvl, msg) = match slept {
            _ if health == 1 => (rest("Repos : sieste, hydratation, coucher tôt."), "rest",
                format!("Garde de nuit et santé à surveiller ({}) → repos aujourd'hui.", why("health"))),
            Some(m) if m < 180.0 => (rest("Repos : sieste de 20 min, hydratation, coucher tôt."), "rest",
                format!("Garde de nuit : {} de sommeil pendant la garde → repos aujourd'hui.", hm(m))),
            Some(m) if m < 300.0 => (recovery_run(p, 20.0), "easy",
                format!("Garde de nuit : {} de sommeil pendant la garde → 20 min très faciles au plus, facultatif.", hm(m))),
            Some(m) => (recovery_run(p, 30.0), "easy",
                format!("Garde de nuit : {} de sommeil pendant la garde → footing facile de 30 min si l'envie est là.", hm(m))),
            None => (recovery_run(p, 20.0), "easy", "Garde de nuit : sommeil de la garde inconnu → 20 min très faciles au plus, facultatif.".to_string()),
        };
        let mut out: Vec<Value> = vec![as_value(sess)];
        out.extend(planned.iter().filter(|x| x["run"] != true && x["kind"] != "rest" && x["kind"] != "strength").cloned());
        return Adapted { sessions: out, level: lvl, changes: vec![msg], boost: None, reschedule: None };
    }
    // a shift the day before (or a night two days before) weighs on today's key session; it belongs to
    // the whole-body group, with sleep: no double cut with the sleep dimension
    let duty_cut = || -> Option<Cut> {
        match (r.night_duty, &r.day_duty_yesterday) {
            (Some((2, Some(m))), _) if m < 180.0 => Some(Cut::new(0, 0.8, "Garde de nuit", format!("{} de sommeil pendant la garde d'avant-hier", hm(m)), "20 % de volume en moins")),
            (Some((2, Some(m))), _) if m < 300.0 => Some(Cut::new(0, 0.9, "Garde de nuit", format!("{} de sommeil pendant la garde d'avant-hier", hm(m)), "10 % de volume en moins")),
            (Some((2, None)), _) => Some(Cut::new(0, 0.9, "Garde de nuit", "avant-hier, sommeil inconnu".to_string(), "10 % de volume en moins")),
            (_, Some(label)) => Some(Cut::new(0, 0.9, "Garde", format!("{} hier", label.to_lowercase()), "10 % de volume en moins")),
            _ => None,
        }
    };
    for sess in planned {
        let kind = sess["kind"].as_str().unwrap_or("");
        let class = intensity_class(kind);
        let mins = sess["minutes"].as_f64().unwrap_or(0.0);
        match class {
            "rest" => out.push(sess.clone()),
            "strength" => {
                if muscle == 2 || auto == 2 || health == 1 {
                    let mut x = as_value(strength("taper"));
                    x["title"] = json!("Mobilité + gainage (haut du corps)");
                    out.push(x);
                    changes.push(format!("Renforcement : jambes épargnées ({}).", if muscle == 2 { why("muscular") } else if auto == 2 { why("autonomic") } else { why("health") }));
                } else {
                    out.push(sess.clone());
                }
            }
            "high" => {
                if health == 1 {
                    out.push(as_value(recovery_run(p, 20.0)));
                    changes.push(format!("Santé : {} → 20 min très lentes au plus, seulement sans fièvre, courbatures ni gêne respiratoire ; sinon repos (consensus CIO 2022).", why("health")));
                    reschedule = Some(sess.clone());
                    level = "easy";
                } else if auto == 2 || sleep == 2 || muscle == 2 || energy == 2 || response == 2 {
                    let cause = [("autonomic", auto), ("sleep", sleep), ("muscular", muscle), ("energy", energy), ("response", response)].iter().filter(|c| c.1 == 2).map(|c| why(c.0)).collect::<Vec<_>>().join(", ");
                    out.push(as_value(easy(p, (mins * 0.7).clamp(25.0, 45.0), "Footing facile")));
                    changes.push(format!("Séance intense remplacée par de l'endurance ({cause}). L'intensité sur un organisme non récupéré n'apporte pas d'adaptation et augmente le risque de blessure (Kiviniemi 2007)."));
                    reschedule = Some(sess.clone());
                    level = "easy";
                } else {
                    let mut x = sess.clone();
                    let mut cuts: Vec<Cut> = Vec::new();
                    // one intensity notch covers the whole physiological group (sleep included)
                    let mut notch = false;
                    if auto == 1 {
                        // HRV below its band: lower the intensity one notch rather than only the volume
                        if kind == "intervals" {
                            let reps = sess["steps"][1]["reps"].as_u64().unwrap_or(5) as u32;
                            let len = sess["steps"][1]["work_min"].as_f64().unwrap_or(3.0);
                            // same work time at a lower intensity: a real reduction (5 x 3 min VO2max
                            // used to become 5 x 5 min at threshold, 25 min of work instead of 15)
                            x = as_value(threshold(p, reps.max(2), len));
                            x["title"] = json!("Seuil (au lieu du fractionné)");
                            changes.push(format!("Système nerveux : {} → fractionné VO₂max remplacé par du seuil (intensité un cran plus bas, Javaloyes 2019).", why("autonomic")));
                            notch = true;
                        } else {
                            cuts.push(Cut::new(0, 0.8, "Système nerveux", why("autonomic"), "20 % de volume intense en moins, reste en bas de fourchette"));
                        }
                    }
                    if sleep == 1 {
                        if notch { changes.push(format!("Sommeil : {} → déjà couvert par la baisse d'intensité (même cause).", why("sleep"))) }
                        else { cuts.push(Cut::new(0, 0.85, "Sommeil", why("sleep"), "objectif de réduction de 15 % du travail intense")) }
                    }
                    if muscle == 1 {
                        if kind == "hills" {
                            x = as_value(strides(p, mins, 6));
                            changes.push(format!("Muscles : {} → côtes remplacées par des lignes droites sur le plat (moins d'excentrique).", why("muscular")));
                        } else {
                            cuts.push(Cut::new(1, 0.85, "Muscles", why("muscular"), "15 % de répétitions en moins"));
                        }
                    }
                    match load {
                        2 => cuts.push(Cut::new(1, 0.7, "Charge", why("load"), "30 % de volume en moins (pic de charge)")),
                        1 => cuts.push(Cut::new(1, 0.85, "Charge", why("load"), "15 % de volume en moins")),
                        _ => {}
                    }
                    if response == 1 { cuts.push(Cut::new(1, 0.9, "Dernière séance", why("response"), "10 % de volume en moins")) }
                    if energy == 1 { cuts.push(Cut::new(2, 0.9, "Énergie", why("energy"), "10 % de volume en moins")) }
                    cuts.extend(duty_cut());
                    let (f, notes) = combine_cuts(&cuts, r.recovery_week);
                    changes.extend(notes);
                    if f < 0.6 || (f < 1.0 && matches!(kind, "test" | "race")) {
                        // too many cuts: a diluted key session brings little; endurance today, the key
                        // session moves to a fresher day
                        out.push(as_value(easy(p, (mins * 0.7).clamp(25.0, 45.0), "Footing facile")));
                        changes.push("Séance maintenue en endurance car le format intense ne peut pas être réduit suffisamment.".into());
                        reschedule = Some(sess.clone());
                        level = "easy";
                    } else {
                        if f < 0.999 {
                            let title = x["title"].as_str().unwrap_or("Séance").to_string();
                            x = scale(&x, f);
                            if !title.contains("au lieu") { x["title"] = json!(format!("{title} (ajustée)")) }
                        }
                        if !changes.is_empty() { level = "modulated" }
                        out.push(x);
                    }
                }
            }
            "long" | "easy" if health == 1 => {
                out.push(as_value(recovery_run(p, 20.0)));
                changes.push(format!("Santé : {} → 20 min très faciles au plus, seulement sans fièvre, courbatures ni gêne respiratoire. Sinon repos.", why("health")));
                level = "easy";
            }
            "long" => {
                let mut cuts: Vec<Cut> = Vec::new();
                match auto { 2 => cuts.push(Cut::new(0, 0.6, "Système nerveux", why("autonomic"), "40 % plus courte")),
                             1 => cuts.push(Cut::new(0, 0.85, "Système nerveux", why("autonomic"), "15 % plus courte, allure facile stricte")), _ => {} }
                if sleep == 2 { cuts.push(Cut::new(0, 0.75, "Sommeil", why("sleep"), "25 % plus courte")) }
                match muscle { 2 => cuts.push(Cut::new(1, 0.6, "Muscles", why("muscular"), "40 % plus courte")),
                               1 => cuts.push(Cut::new(1, 0.9, "Muscles", why("muscular"), "10 % plus courte")), _ => {} }
                if load == 2 { cuts.push(Cut::new(1, 0.75, "Charge", why("load"), "25 % plus courte")) }
                match response { 2 => cuts.push(Cut::new(1, 0.8, "Dernière séance", why("response"), "20 % plus courte")),
                                 1 => cuts.push(Cut::new(1, 0.9, "Dernière séance", why("response"), "10 % plus courte")), _ => {} }
                if energy == 2 { cuts.push(Cut::new(2, 0.8, "Énergie", why("energy"), "20 % plus courte")) }
                cuts.extend(duty_cut());
                let (f, notes) = combine_cuts(&cuts, r.recovery_week && health == 0);
                changes.extend(notes);
                if f < 0.999 {
                    let mut x = as_value(easy(p, mins * f, "Sortie longue (raccourcie)"));
                    x["kind"] = json!("long");
                    x["key"] = json!(true);
                    out.push(x);
                    level = if f <= 0.65 { "easy" } else { "modulated" };
                } else {
                    out.push(sess.clone());
                }
            }
            _ => {
                if health == 1 || auto == 2 || sleep == 2 {
                    out.push(as_value(recovery_run(p, (mins * 0.7).max(20.0))));
                    changes.push(format!("Footing transformé en récupération très lente ({}).", [why("health"), why("autonomic"), why("sleep")].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(", ")));
                    level = "easy";
                } else {
                    out.push(sess.clone());
                }
            }
        }
    }
    // Green day with positive physiological evidence: one more repetition (or 10 % more time) on the
    // key session, as HRV-guided training does on good days (Kiviniemi 2007, Javaloyes 2019). Never
    // in a recovery or taper week, never on a load spike; the key session held yesterday adds
    // confidence but is not enough alone (adherence is not readiness).
    let mut positives: Vec<String> = Vec::new();
    if r.hrv7_z.is_some_and(|z| z >= 0.5) { positives.push("VFC sur 7 nuits au-dessus de ta zone".into()) }
    if let Some(d) = r.hr_response_yesterday.filter(|d| *d <= -3.0) { positives.push(format!("pouls d'hier {d:.0} bpm sous ton habituel à la même allure")) }
    if r.tsb_ratio.is_some_and(|t| t >= 0.1) { positives.push("fraîcheur (forme de Banister positive)".into()) }
    if r.key_cardio_easy { positives.push("dernière séance clé facile pour le cœur (pouls sous sa cible à l'allure prévue)".into()) }
    if r.hrr_z_yesterday.is_some_and(|z| z >= 1.0) { positives.push("pouls redescendu plus vite que d'habitude après la course d'hier".into()) }
    // Do not treat several measurements of the same run as independent votes.
    let response_positive = r.key_cardio_easy || r.hr_response_yesterday.is_some_and(|v| v <= -3.0)
        || r.hrr_z_yesterday.is_some_and(|v| v >= 1.0);
    let physiological = r.hrv7_z.is_some_and(|v| v >= 0.5)
        && (response_positive || r.tsb_ratio.is_some_and(|v| v >= 0.1))
        && r.energy.is_some_and(|v| v >= 4.0) && r.legs.is_some_and(|v| v >= 4.0);
    if matches!(r.yesterday_key_verdict.as_deref(), Some("held") | Some("too_fast")) { positives.push("séance clé d'hier tenue".into()) }
    let mut boost = None;
    let green = dims.iter().all(|d| d.observed && d.status == 0);
    if level == "go" && green && physiological && duty_cut().is_none() && !r.recovery_week && !r.taper && r.acwr.is_none_or(|a| a <= 1.3) {
        if let Some(i) = out.iter().position(|x| matches!(x["kind"].as_str(), Some("threshold" | "intervals" | "race_pace" | "goal_pace" | "fartlek"))) {
            let x = &out[i];
            let reps = x["steps"].as_array().and_then(|a| a.iter().filter_map(|s| s["reps"].as_u64()).max()).unwrap_or(1);
            // at most +20 % of work: a whole repetition only when there are 5 or more (2 x 25 min
            // would become 3 x 25, +50 %); otherwise each effort 10 % longer
            let (mut y, what) = if reps >= 5 { (scale(x, (reps + 1) as f64 / reps as f64), format!("une répétition de plus ({} au lieu de {reps})", reps + 1)) }
                else { (lengthen(x, 1.1), "chaque effort 10 % plus long".to_string()) };
            let title = x["title"].as_str().unwrap_or("Séance").to_string();
            y["title"] = json!(format!("{title} (renforcée)"));
            out[i] = y;
            let text = format!("Feu vert renforcé ({}) : {what}.", positives.join(", "));
            changes.push(text.clone());
            boost = Some(text);
            level = "boosted";
        }
    }
    Adapted { sessions: out, level, changes, boost, reschedule }
}

// ------------------------------------------------------------------ plan

pub struct PlanInputs<'a> {
    pub conn: &'a Connection,
    pub days: &'a [Value],
    pub now: i64,
    pub off: i64,
    pub age: f64,
}

fn store_week(conn: &Connection, key: &str, v: &Value, now: i64) -> GooseResult<()> {
    conn.execute("INSERT OR REPLACE INTO training_weeks (week_start, plan_json, created_at) VALUES (?1, ?2, ?3)", params![key, v.to_string(), now])?;
    Ok(())
}

fn stored_week(conn: &Connection, key: &str) -> GooseResult<Option<Value>> {
    let v: Option<String> = conn.query_row("SELECT plan_json FROM training_weeks WHERE week_start = ?1", [key], |r| r.get(0)).optional()?;
    Ok(v.and_then(|s| serde_json::from_str(&s).ok()))
}


/// Session moves decided by the morning adaptation: a key session moved to a later day
/// ("reschedule", with what replaced it on its own day) or a missed one caught up ("catchup"). Kept
/// in `training_state` so a move survives the next days and the rebuilds of the week, and a missed
/// session is caught up once at most.
fn load_moves(conn: &Connection) -> GooseResult<Vec<Value>> {
    let v: Option<String> = conn.query_row("SELECT value FROM training_state WHERE key = 'moves'", [], |r| r.get(0)).optional()?;
    Ok(v.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

fn save_moves(conn: &Connection, moves: &[Value], today: i64) -> GooseResult<()> {
    // three weeks of history are enough for the weeks on screen
    let kept: Vec<&Value> = moves.iter().filter(|m| m["to"].as_str().and_then(dn_of_key).is_some_and(|d| d >= today - 21)).collect();
    conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('moves', ?1)", [json!(kept).to_string()])?;
    Ok(())
}

/// Replays the stored moves on a week (by date). A rescheduled session whose original day was done
/// anyway (hard minutes recorded) is not moved again.
fn apply_moves(week: &mut Value, mon: i64, moves: &[Value], actuals: &std::collections::BTreeMap<i64, Actual>) {
    let idx = |k: &Value| k.as_str().and_then(dn_of_key).map(|d| d - mon).filter(|d| (0..7).contains(d)).map(|d| d as usize);
    for m in moves {
        let from_dn = m["from"].as_str().and_then(dn_of_key).unwrap_or(0);
        let to_dn = m["to"].as_str().and_then(dn_of_key).unwrap_or(0);
        if m["kind"] == "reschedule" && actuals.get(&from_dn).is_some_and(|a| a.high_min >= 8.0) { continue }
        let keep_others = |day: &Value| day["sessions"].as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["run"] != true && x["kind"] != "rest").collect::<Vec<_>>();
        if let Some(f) = idx(&m["from"]) {
            if m["kind"] == "reschedule" {
                let mut list: Vec<Value> = m["replacement"].as_array().cloned().unwrap_or_default();
                let extra: Vec<Value> = keep_others(&week["days"][f]).into_iter().filter(|x| !list.iter().any(|y| y["title"] == x["title"])).collect();
                list.extend(extra);
                week["days"][f]["sessions"] = json!(list);
                week["days"][f]["moved_to"] = json!(WD_LONG[(to_dn - monday(to_dn)).clamp(0, 6) as usize]);
            } else {
                week["days"][f]["caught_up_on"] = json!(WD_LONG[(to_dn - monday(to_dn)).clamp(0, 6) as usize]);
            }
        }
        if let Some(t) = idx(&m["to"]) {
            let mut list = vec![m["session"].clone()];
            list.extend(keep_others(&week["days"][t]));
            week["days"][t]["sessions"] = json!(list);
            week["days"][t][if m["kind"] == "reschedule" { "moved_from" } else { "caught_up_from" }] = json!(WD_LONG[(from_dn - monday(from_dn)).clamp(0, 6) as usize]);
        }
        if let Some(e) = idx(&m["eased"]["date"]) {
            let others: Vec<Value> = week["days"][e]["sessions"].as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["kind"] != "long").collect();
            let mut list = vec![m["eased"]["session"].clone()];
            list.extend(others);
            week["days"][e]["sessions"] = json!(list);
        }
    }
}

/// A day whose run was started from the plan shows the session that was actually prescribed and
/// done, not what the day became later: the week is rebuilt when the level or the volume moves (a
/// new run gives new paces), and the rebuild must not rewrite a session already run. Other sessions
/// of the day (strength) stay.
fn apply_prescriptions(week: &mut Value, mon: i64, actuals: &std::collections::BTreeMap<i64, Actual>) {
    let Some(ds) = week["days"].as_array_mut() else { return };
    for (d, day) in ds.iter_mut().enumerate() {
        let Some(a) = actuals.get(&(mon + d as i64)) else { continue };
        let mut done: Vec<Value> = Vec::new();
        for r in &a.runs {
            let p = &r["prescription"];
            if p.is_object() && !done.iter().any(|x| x["title"] == p["title"]) { done.push(p.clone()) }
        }
        if done.is_empty() { continue }
        let planned = day["sessions"].as_array().cloned().unwrap_or_default();
        if planned.iter().filter(|x| x["run"] == true).map(|x| &x["title"]).eq(done.iter().map(|x| &x["title"])) { continue }
        done.extend(planned.into_iter().filter(|x| x["run"] != true && x["kind"] != "rest"));
        day["sessions"] = json!(done);
    }
}

/// Day statuses, what was really done, and the week's summary.
fn annotate_week(week: &mut Value, mon: i64, today: i64, start_dn: i64, actuals: &std::collections::BTreeMap<i64, Actual>, days: &[Value]) {
    let by_key = |k: &str| days.iter().find(|d| d["date"] == k);
    let (mut planned_min, mut done_min, mut key_planned, mut key_done, mut load) = (0.0, 0.0, 0, 0, 0.0);
    let mut zones = (0.0, 0.0, 0.0);
    if let Some(ds) = week["days"].as_array_mut() {
        for (d, day) in ds.iter_mut().enumerate() {
            let dn = mon + d as i64;
            let a = actuals.get(&dn).cloned().unwrap_or_default();
            let sessions = day["sessions"].as_array().cloned().unwrap_or_default();
            let run_plan: f64 = sessions.iter().filter(|x| x["run"] == true).map(|x| x["minutes"].as_f64().unwrap_or(0.0)).sum();
            let is_key = sessions.iter().any(|x| x["key"] == true && x["run"] == true);
            let strength_plan = sessions.iter().any(|x| x["kind"] == "strength");
            planned_min += run_plan;
            done_min += a.run_min;
            zones.0 += a.low_min;
            zones.1 += a.mid_min;
            zones.2 += a.high_min;
            if is_key { key_planned += 1 }
            let status = if dn < start_dn {
                if a.run_min > 0.0 || a.strength || a.tennis { "extra" } else { "before_plan" }
            } else if run_plan > 0.0 {
                if a.run_min >= 0.6 * run_plan { if is_key { key_done += 1 } "done" }
                else if a.run_min > 0.0 { "partial" }
                else if dn < today { if a.tennis || a.strength || a.other_min > 20.0 { "replaced" } else { "missed" } }
                else if dn == today { "today" } else { "planned" }
            } else if a.run_min > 0.0 { "extra" } else if dn < today { if strength_plan && !a.strength { "missed" } else { "rest_done" } } else if dn == today { "today" } else { "planned" };
            let trimp = by_key(&key_of(dn)).and_then(|x| x["day"]["edwards_trimp"].as_f64());
            load += trimp.unwrap_or(0.0);
            day["status"] = json!(status);
            day["label"] = json!(WD[d]);
            day["is_today"] = json!(dn == today);
            day["trimp"] = json!(trimp.map(|v| round(v, 0)));
            day["actual"] = json!({"run_min": round(a.run_min, 0), "run_km": round(a.run_km, 1), "strength": a.strength, "tennis": a.tennis,
                                   "other_min": round(a.other_min, 0), "runs": a.runs, "trimp": round(a.trimp, 0),
                                   "srpe": (!a.rpe.is_empty()).then(|| a.rpe.iter().map(|(r, m, _)| r * m).sum::<f64>().round())});
        }
    }
    let total_z = zones.0 + zones.1 + zones.2;
    week["summary"] = json!({
        "planned_run_min": planned_min.round(), "done_run_min": done_min.round(),
        "compliance_pct": (planned_min > 0.0).then(|| (100.0 * done_min / planned_min).round()),
        "key_planned": key_planned, "key_done": key_done, "load": load.round(),
        "intensity": (total_z >= 20.0).then(|| json!({"low_pct": (100.0 * zones.0 / total_z).round(), "mid_pct": (100.0 * zones.1 / total_z).round(), "high_pct": (100.0 * zones.2 / total_z).round()})),
    });
}

/// Daily loads on consecutive calendar days ending yesterday. A missing day is not a rest day, and
/// compressing the calendar would distort the Banister time constants. A single isolated missing
/// day (strap charging) is filled with the median of the surrounding observed days; two missing
/// days in a row end the series, and so does a missing yesterday (possibly not synced yet).
fn recent_load(days: &[Value], today: i64) -> Vec<f64> {
    let by_date: std::collections::BTreeMap<_, _> = days.iter().filter_map(|d| {
        let date = dn_of_key(d["date"].as_str()?)?;
        if d["day"]["coverage_h"].as_f64()? < crate::weekly::MIN_COVERAGE_H { return None; }
        let load = d["day"]["edwards_trimp"].as_f64()?;
        (load.is_finite() && load >= 0.0).then_some((date, load))
    }).collect();
    let mut loads: Vec<Option<f64>> = Vec::new();
    let mut day = today - 1;
    loop {
        match by_date.get(&day) {
            Some(&v) => loads.push(Some(v)),
            None if by_date.contains_key(&(day - 1)) && loads.last().is_some_and(|x| x.is_some()) => loads.push(None),
            None => break,
        }
        day -= 1;
    }
    loads.reverse();
    let observed: Vec<f64> = loads.iter().flatten().copied().collect();
    (0..loads.len()).map(|k| loads[k].unwrap_or_else(|| {
        let near: Vec<f64> = observed.iter().copied().skip(k.saturating_sub(14)).take(28).collect();
        median(&near).unwrap_or(0.0)
    })).collect()
}

pub fn plan(i: &PlanInputs) -> GooseResult<Value> {
    ensure_tables(i.conn)?;
    let s = load_settings(i.conn)?;
    let today = (i.now + i.off).div_euclid(DAY);
    let today_key = key_of(today);
    let race_dn = dn_of_key(&s.race_date).unwrap_or(today + 180);
    let start_dn = s.start_date.as_deref().and_then(dn_of_key).unwrap_or(today);
    if s.start_date.is_none() {
        let mut st = s.clone();
        st.start_date = Some(today_key.clone());
        i.conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap_or_default()])?;
    }
    let plan_monday = monday(start_dn);
    let week0 = monday(today);
    let race_monday = monday(race_dn);
    let by_key = |k: &str| i.days.iter().find(|d| d["date"] == k);

    // ---- physiology (own data only)
    let rhrs: Vec<f64> = i.days.iter().rev().filter_map(|d| d["night"]["resting_hr_bpm"].as_f64()).take(7).collect();
    let rest_hr = median(&rhrs).unwrap_or(55.0);
    let observed_max = i.days.iter().rev().take(60).filter_map(|d| d["day"]["hr_max"].as_f64()).fold(0.0, f64::max);
    let hrmax = s.hr_max.unwrap_or_else(|| (208.0 - 0.7 * i.age).max(observed_max));
    let lthr_test = s.result.as_ref().filter(|r| r.kind == "test30").and_then(|r| r.avg_hr);
    let lthr_prior = (rest_hr + 0.85 * (hrmax - rest_hr)).round();
    let lthr0 = lthr_test.or(s.threshold_hr).or(s.auto_lthr).unwrap_or(lthr_prior);
    let ph0 = Physio { rest: rest_hr, hrmax, lthr: lthr0 };
    let actuals = load_actuals(i.conn, week0 - 91, i.off, &ph0)?;
    let recent_runs: Vec<&Value> = actuals.range(today - 56..=today).flat_map(|(_, a)| a.runs.iter()).collect();
    // threshold heart rate from the sessions: a sustained 20-min effort sits at or below it (Friel)
    let lthr_auto = best_20min_hr(&recent_runs).map(|b| b.min(0.93 * hrmax).max(lthr_prior).round());
    let lthr = lthr_test.or(s.threshold_hr).or(lthr_auto).unwrap_or(lthr_prior);
    if lthr_auto.is_some() && lthr_auto != s.auto_lthr {
        let mut st = load_settings(i.conn)?;
        st.auto_lthr = lthr_auto;
        i.conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap_or_default()])?;
    }
    let ph = Physio { rest: rest_hr, hrmax, lthr };
    // aerobic threshold from DFA-α1 (sport/dfa.rs): median of the last 5 runs where it was reliable
    let vt1_runs: Vec<f64> = recent_runs.iter().rev().filter(|r| r["dfa"]["reliable"] == true).filter_map(|r| r["dfa"]["vt1_hr"].as_f64()).take(5).collect();
    let vt1_hr = median(&vt1_runs).filter(|v| *v > 0.70 * lthr && *v < lthr);
    let vt1_unverified: Vec<f64> = recent_runs.iter().rev().filter(|r| r["dfa"]["reliable"] != true).filter_map(|r| r["dfa"]["vt1_hr"].as_f64()).take(5).collect();
    let aerobic_threshold = json!({
        "hr": vt1_hr.map(|v| v.round()), "runs": vt1_runs.len(),
        "unverified_hr": median(&vt1_unverified).map(|v| v.round()), "unverified_runs": vt1_unverified.len(),
        "used_for_easy_zone": vt1_hr.is_some(),
        "method": "DFA-α1 = 0.75 (HRVT1, Rogers 2021), median of the last 5 runs with verified beats; caps the top of the easy zone",
    });
    // heart rate at equal speed, run by run, against the runs of the 6 previous weeks
    let all_runs: Vec<&Value> = actuals.values().flat_map(|a| a.runs.iter()).collect();
    let mut hr_resp = serde_json::Map::new();
    for r in &all_runs {
        let start = r["start"].as_f64().unwrap_or(0.0);
        let refs: Vec<&Value> = all_runs.iter().copied().filter(|x| x["start"].as_f64().is_some_and(|t| t < start && t >= start - 42.0 * DAY as f64)).collect();
        if let (Some(id), Some(v)) = (r["id"].as_str(), hr_response(r, &refs, rest_hr)) { hr_resp.insert(id.to_string(), v); }
    }

    // ---- running level: updated by every session, never by a single test
    let hist = s.history.clone().unwrap_or(Value::Null);
    // starting point: the level before the last break on the date of the last run (the model then
    // applies the detraining itself), or the current estimate today
    let prior: Option<(i64, f64)> = match (hist["last_run"].as_str().and_then(dn_of_key), hist["pre_break_vdot"].as_f64(), hist["current_vdot"].as_f64()) {
        (Some(dn), Some(v), _) => Some((dn, v)),
        (_, _, Some(v)) => Some((today, v)),
        _ => s.threshold_pace_s_km.map(|p| (today, vo2_of_speed(60_000.0 / p) / 0.88)),
    };
    let mut obs: Vec<LevelObs> = Vec::new();
    // each run: VO2 of its grade-adjusted pace over the share of the heart-rate reserve (Swain)
    for (dn, a) in actuals.range(today - 56..=today) {
        for r in a.runs.iter().filter(|r| r["level_ok"] != false) {
            // a structured session started from the plan: the level read on its work blocks (pace and
            // heart rate of the efforts only), not diluted by the warm-up and the recoveries; held with a
            // low heart rate, it lifts the level at once (weight 1.5)
            let work = r["prescription"].is_object().then(|| execution(r, &r["prescription"])).flatten()
                .filter(|e| e["by"] == "pace" && e["key"] == true);
            let work_v = work.as_ref().and_then(|e| {
                let (pace, hr) = (e["work_pace_s_km"].as_f64()?, e["work_hr"].as_f64()?);
                let frac = (hr - ph.rest) / (ph.hrmax - ph.rest).max(1.0);
                (0.6..=0.98).contains(&frac).then(|| 3.5 + (vo2_of_speed(60_000.0 / pace) - 3.5) / frac)
                    .map(|v| (v, (e["work_min"].as_f64().unwrap_or(0.0) / e["planned_work_min"].as_f64().unwrap_or(1.0).max(1.0)).min(1.0), e["cardio"].as_str().unwrap_or("").to_string()))
            });
            if let Some((v, coverage, cardio)) = work_v {
                obs.push(LevelObs { dn: *dn, value: v, weight: 1.5 * coverage.max(0.5), kind: "run",
                    note: format!("blocs d'effort de la séance clé{}", if cardio == "easy" { " (pouls sous la cible)" } else { "" }) });
                continue;
            }
            if let Some(v) = run_vdot(r, &ph) {
                let m = r["moving_min"].as_f64().or(r["minutes"].as_f64()).unwrap_or(0.0);
                obs.push(LevelObs { dn: *dn, value: v, weight: (m / 40.0).clamp(0.3, 1.0), kind: "run", note: format!("sortie de {:.0} min", m) });
            }
        }
    }
    // the heart rate / speed relation of the last 6 weeks: speed at threshold heart rate
    let rel_runs: Vec<&Value> = actuals.range(today - 42..=today).flat_map(|(_, a)| a.runs.iter()).filter(|r| r["level_ok"] != false).collect();
    if let (Some((v, conf, n)), Some(last)) = (hr_speed_level(&rel_runs, lthr, rest_hr), actuals.range(today - 42..=today).filter(|(_, a)| !a.runs.is_empty()).map(|(d, _)| *d).last()) {
        // built from the same runs as the per-run observations above: half weight, so that one run
        // does not move the level twice
        if n >= 2 { obs.push(LevelObs { dn: last, value: v, weight: 0.75 * conf, kind: "relation", note: format!("relation allure–FC sur {n} sorties") }) }
    }
    // a race (or a time trial) entered by the user: the strongest evidence
    if let (Some(r), Some(dn)) = (s.result.as_ref(), s.result.as_ref().and_then(|r| dn_of_key(&r.date))) {
        let v = if r.kind == "test30" { vo2_of_speed(r.distance_km * 1000.0 / 30.0) / sustainable_fraction(30.0) } else { vdot_from_race(r.distance_km * 1000.0, r.time_s) };
        obs.push(LevelObs { dn, value: v, weight: 3.0, kind: "race", note: format!("course de {} km", r.distance_km) });
    }
    // Adherence describes execution. Fitness observations require measured performance.
    let level_obs = obs;
    let (vdot, trace) = level_model(prior, &level_obs, today);
    // a race (or time trial) of the last 4 weeks is a direct measure: the paces follow it at once
    // instead of moving part of the way (Kalman gain), never below the model if the model is higher
    let recent_race = s.result.as_ref().filter(|r| r.date.as_str() >= key_of(today - 28).as_str())
        .map(|r| if r.kind == "test30" { vo2_of_speed(r.distance_km * 1000.0 / 30.0) / sustainable_fraction(30.0) } else { vdot_from_race(r.distance_km * 1000.0, r.time_s) });
    let vdot = match (vdot, recent_race) { (Some(m), Some(r)) => Some(m.max(r)), (m, r) => m.or(r) };
    let run_obs = level_obs.iter().filter(|o| o.kind == "run").count();
    let source: &str = if s.result.is_some() { "course + sorties" } else if run_obs >= 3 { "tes sorties" } else if prior.is_some() { "historique + sorties" } else { "calibration" };
    // provisional while fewer than 3 sessions carry the estimate
    let provisional = run_obs < 3 && s.result.is_none();
    let run_estimates: Vec<(i64, f64)> = level_obs.iter().filter(|o| o.kind == "run").map(|o| (o.dn, o.value)).collect();
    let vdot = vdot.map(|v| round(v, 1));
    let calibrated = vdot.is_some();
    let d_m = s.distance_km * 1000.0;
    let goal_pace = s.target_s / s.distance_km;
    let required = vdot_from_race(d_m, s.target_s);
    // ---- trajectory: from the level at the start of the plan to the goal level on race day. Returning
    // runners regain fastest at first (time constant 16 weeks). Paces follow the measured level, pushed
    // toward the trajectory by at most 2 VDOT points (the monthly test resets the measured level).
    let start_v = s.start_vdot.or(vdot);
    if s.start_vdot.is_none() && vdot.is_some() {
        let mut st = load_settings(i.conn)?;
        st.start_vdot = vdot;
        i.conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap_or_default()])?;
    }
    let total_weeks = ((race_dn - plan_monday) as f64 / 7.0).max(1.0);
    let traj = |w: f64| -> Option<f64> {
        let v0 = start_v?;
        let tau = 16.0;
        let f = ((1.0 - (-w.max(0.0) / tau).exp()) / (1.0 - (-total_weeks / tau).exp())).clamp(0.0, 1.0);
        Some(v0 + (required - v0).max(0.0) * f)
    };
    let train_vdot = |w: f64| -> Option<f64> {
        let v = vdot?;
        Some(if s.ambitious { traj(w).map_or(v, |t| v.max(t.min(v + 2.0))) } else { v })
    };
    let paces_for = |w: f64| {
        let tv = train_vdot(w).map(|v| round(v, 1));
        let mut p = paces(tv, lthr, hrmax, tv.map(|v| race_time(v, d_m) / s.distance_km), goal_pace);
        // endurance stays under the measured aerobic threshold
        if let Some(v) = vt1_hr.filter(|v| *v >= p.easy.hr.0 + 3.0) {
            p.easy.hr.1 = p.easy.hr.1.min(v.round());
        }
        p
    };
    let p = paces_for(((week0 - plan_monday) / 7) as f64);
    let calibration = json!({
        "done": calibrated && !provisional, "provisional": provisional, "gps_runs": run_obs, "runs_needed": 3, "has_race": s.result.is_some(),
        "how": "Chaque sortie enregistrée (GPS + pouls) met ton niveau à jour : relation allure–pouls et niveau estimé sur la séance. Il se précise dès 3 sorties.",
    });

    let ef: Vec<f64> = actuals.values().flat_map(|a| a.runs.iter()).filter_map(|r| {
        if let Some(e) = r["ef"].as_f64() { return Some(e) }
        let (d, m, h) = (r["distance_m"].as_f64()?, r["minutes"].as_f64()?, r["hr_mean"].as_f64()?);
        (d >= 2000.0 && m >= 12.0 && h > 0.0).then(|| d / m / h)
    }).collect();
    let progression = if ef.len() >= 6 {
        let (a, b) = (mean(&ef[ef.len() - 6..ef.len() - 3]).unwrap_or(0.0), mean(&ef[ef.len() - 3..]).unwrap_or(0.0));
        let d = 100.0 * (b / a.max(1e-9) - 1.0);
        json!({"status": if d >= 2.0 { "up" } else if d <= -2.0 { "down" } else { "stable" }, "ef_change_pct": round(d, 1), "runs": ef.len()})
    } else {
        json!({"status": "pending", "runs": ef.len(), "needed": 6})
    };

    // ---- goal
    let weeks_left = ((race_dn - today) as f64 / 7.0).max(0.0);
    let w_now = ((today - plan_monday) / 7) as f64;
    let checkpoints: Vec<Value> = (1..=((total_weeks / 4.0).ceil() as i64)).filter_map(|m| {
        let w = (m as f64 * 4.0).min(total_weeks);
        let v = traj(w)?;
        let date = (plan_monday + (w * 7.0) as i64 - 1).min(race_dn);
        Some(json!({"date": key_of(date), "week": w, "vdot": round(v, 1), "ten_k_s": race_time(v, 10_000.0).round(), "goal_s": race_time(v, d_m).round(), "past": date < today}))
    }).collect();
    let expected_now = traj(w_now);
    let status = match (vdot, expected_now) {
        (None, _) => "pending",
        _ if provisional => "to_confirm",
        (Some(v), Some(e)) if v >= e + 0.5 => "ahead",
        (Some(v), Some(e)) if v >= e - 1.0 => "on_track",
        (Some(_), Some(_)) => "behind",
        _ => "pending",
    };
    let goal = json!({
        "feasibility": status, "trajectory": checkpoints, "expected_vdot_now": expected_now.map(|v| round(v, 1)),
        "gain_needed": vdot.map(|v| round(required - v, 1)), "start_vdot": start_v.map(|v| round(v, 1)),
    });
    let mut goal = goal;
    for (k, v) in [("race", json!(s.race_name)), ("date", json!(s.race_date)), ("distance_km", json!(s.distance_km)), ("target_s", json!(s.target_s)),
                   ("target_text", json!(fmt_time(s.target_s))), ("target_pace_s_km", json!(round(s.target_s / s.distance_km, 0))),
                   ("days_left", json!(race_dn - today)), ("weeks_left", json!(round(weeks_left, 1))), ("required_vdot", json!(round(required, 1)))] {
        goal[k] = v;
    }

    // ---- weeks
    let weeks_out = (race_monday - week0) / 7;
    let week_index = (week0 - plan_monday) / 7;
    let phase = phase_of(weeks_out);
    let k_in_phase = |w_out: i64, w_idx: i64| -> i64 {
        match phase_of(w_out) { "base" => w_idx.max(0), "build" => 15 - w_out, "specific" => 7 - w_out, _ => 0 }
    };
    let weekly_run = |mon: i64| -> f64 { actuals.range(mon..mon + 7).map(|(_, a)| a.run_min).sum() };
    // on-call rota; sessions are only moved onto days still to come (today included unless done)
    let duties = duty_map(&s);
    let first_free = if actuals.get(&today).is_some_and(|a| a.run_min > 0.0 || a.strength) { today + 1 } else { today };
    let recent = mean(&[weekly_run(week0 - 21), weekly_run(week0 - 14), weekly_run(week0 - 7)]).unwrap_or(0.0);
    let base_min = 30.0 * s.runs_per_week as f64 + 10.0;
    let start_min = match s.start_min {
        Some(m) => m,
        None => {
            let m = if recent > 0.0 { base_min.max(recent) } else {
                // back after a break: restart from ~110 % of the last weeks on record, never below 90 min
                hist["recent_weekly_min"].as_f64().map_or(base_min, |m| (m * 1.1).clamp(90.0, base_min))
            };
            let mut st = load_settings(i.conn)?;
            st.start_min = Some(m.round());
            i.conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap_or_default()])?;
            m.round()
        }
    };
    // volume really run lately, for the taper (a reduction of what was tolerated, Wang 2023)
    let tolerated = (recent > 0.0).then_some(recent);
    let cap_of = |ph_: &str| -> f64 { if s.ambitious { match ph_ { "base" => 300.0, "build" => 380.0, _ => 420.0 } } else { phase_cap(ph_) } };
    // the week's running time from a loading volume: taper, race and recovery weeks reduce it
    let target_from = |load: f64, w_idx: i64, w_out: i64| -> (f64, bool) {
        let ph_ = phase_of(w_out);
        let recovery = matches!(ph_, "base" | "build" | "specific") && w_idx % 4 == 3;
        let mut t = load.min(cap_of(ph_));
        // taper: 40-60 % less than the volume really tolerated before (Wang 2023), intensity kept
        if ph_ == "taper" { t = (t * 0.6).min(tolerated.map_or(f64::MAX, |v| v * 0.6)) }
        else if ph_ == "race" { t = (t * 0.4).min(tolerated.map_or(f64::MAX, |v| v * 0.4)) }
        if recovery { t *= 0.7 }
        (t.round(), recovery)
    };
    // the theoretical curve from the start volume (previews and the first week)
    let target_of = |w_idx: i64, w_out: i64| -> (f64, bool) {
        let load_weeks = (0..w_idx.max(0)).filter(|w| w % 4 != 3).count() as i32;
        target_from(start_min * (if s.ambitious { 1.10_f64 } else { 1.07 }).powi(load_weeks), w_idx, w_out)
    };
    let week_json = |mon: i64, w_out: i64, w_idx: i64, target_override: Option<f64>, recovery_override: Option<bool>, ff: i64| -> Value {
        let (t, planned_recovery) = target_of(w_idx, w_out);
        let recovery = recovery_override.unwrap_or(planned_recovery);
        let target = target_override.unwrap_or(t);
        let ph_ = phase_of(w_out);
        let k = k_in_phase(w_out, w_idx);
        let ctx = WeekCtx {
            phase: ph_, weeks_out: w_out, k, recovery_week: recovery, target_min: target,
            // no field test: the level comes from every session (see level_model)
            test_needed: false, first_week: w_idx == 0,
            ambitious: s.ambitious, test_week: false,
        };
        // more runs as the plan goes (sub-1:15 runners run 6-7 times a week; Seiler 2010)
        let mut sw = s.clone();
        if s.ambitious {
            sw.runs_per_week = match ph_ { "base" if k < 3 => s.runs_per_week, "base" | "build" | "taper" => s.runs_per_week.max(5), "specific" => s.runs_per_week.max(6), _ => s.runs_per_week };
            if ph_ == "specific" { sw.strength_per_week = s.strength_per_week.min(1) }
        }
        let pw = paces_for(w_idx as f64);
        let days = build_week(&sw, &ctx, &pw);
        let mut days_json: Vec<Value> = days.iter().enumerate().map(|(d, list)| json!({"date": key_of(mon + d as i64), "weekday": d + 1, "label": WD[d], "sessions": list})).collect();
        let duty_notes = place_around_duties(&mut days_json, mon, &duties, ff, &pw);
        let dose = intensity_envelope(&mut days_json, &pw.easy, !matches!(ph_, "taper" | "race"));
        json!({
            "start": key_of(mon), "phase": ctx.phase, "phase_name": phase_name(ctx.phase), "weeks_out": ctx.weeks_out, "index": w_idx,
            "recovery_week": recovery, "target_min": target, "rev": s.rev, "version": PLAN_VERSION, "vdot": train_vdot(w_idx as f64).map(|v| round(v, 1)),
            "runs": sw.runs_per_week, "test_week": ctx.test_week, "duty_notes": duty_notes, "dose": dose, "placed_from": ff,
            "days": days_json,
        })
    };
    let trimps = recent_load(i.days, today);
    let n = trimps.len();
    let bn = crate::health_indices::banister(&trimps);
    let tsb_ratio = (n >= crate::health_indices::BANISTER_CALIBRATION_DAYS).then(|| bn.last().map(|b| b.2 / b.0.max(1.0))).flatten();
    let wk_key = key_of(week0);
    let stored = stored_week(i.conn, &wk_key)?;
    // what was done of last week's plan, in bands: a late sync that moves it to another band
    // re-decides this week's volume (the rest of the weekly decision is kept)
    let last_planned: Option<f64> = stored_week(i.conn, &key_of(week0 - 7))?.and_then(|w| w["target_min"].as_f64());
    let last_done = weekly_run(week0 - 7);
    let compliance = last_planned.filter(|lp| *lp > 0.0).map(|lp| last_done / lp);
    let band = match compliance { None => "none", Some(c) if c < 0.7 => "low", Some(c) if c < 0.9 => "mid", _ => "full" };
    let volume_rule = |t: f64| -> (f64, Option<String>) {
        match (last_planned, compliance) {
            (Some(_), Some(c)) if c < 0.7 => (t.min((last_done * 1.15).max(start_min)), Some(format!("Semaine dernière faite à {:.0} % : le volume repart de ce qui a été couru.", c * 100.0))),
            (Some(lp), Some(c)) if c < 0.9 => (t.min(lp), Some(format!("Semaine dernière faite à {:.0} % : volume maintenu, pas de hausse.", c * 100.0))),
            _ => (t, None),
        }
    };
    let mut week = match stored {
        Some(w) if w["rev"].as_u64() == Some(s.rev as u64) && w["version"] == PLAN_VERSION && w["vdot"] == json!(train_vdot(week_index as f64).map(|v| round(v, 1)))
            && w["basis_band"].as_str().is_none_or(|b| b == band) => w,
        // the level moved during the week (new paces) or last week's total changed band after a late
        // sync (new volume); the kind of week stays as decided on its first day, so it does not flip-flop
        Some(w) if w["rev"].as_u64() == Some(s.rev as u64) && matches!(w["version"].as_str(), Some(PLAN_VERSION | "plan-6")) => {
            let band_changed = w["basis_band"].as_str().is_some_and(|b| b != band);
            let recovery = w["recovery_week"].as_bool();
            let (target, note) = if band_changed {
                let (t, _) = match w["load_target"].as_f64() { Some(l) => target_from(l, week_index, weeks_out), None => target_of(week_index, weeks_out) };
                let (t, note) = volume_rule(t);
                (if w["deload_reason"].is_string() || recovery == Some(true) { (t * 0.7).max(start_min * 0.6) } else { t }, note)
            } else { (w["target_min"].as_f64().unwrap_or(0.0), w["volume_note"].as_str().map(String::from)) };
            // placed around the rota as on the week's first day (same moves, same notes), new paces and
            // volume for the days to come; the days already lived keep what was announced
            let mut nw = week_json(week0, weeks_out, week_index, Some(target.round()), recovery, w["placed_from"].as_i64().unwrap_or(week0));
            for d in 0..7usize {
                if week0 + (d as i64) < first_free && w["days"][d].is_object() { nw["days"][d] = w["days"][d].clone() }
            }
            nw["deload_reason"] = w["deload_reason"].clone();
            nw["volume_note"] = json!(note);
            nw["basis_band"] = json!(band);
            nw["load_target"] = w["load_target"].clone();
            nw["growth"] = w["growth"].clone();
            store_week(i.conn, &wk_key, &nw, i.now)?;
            nw
        }
        _ => {
            // Week to week: growth only on what was really done, and an early recovery week when
            // the last days show accumulated fatigue (autoregulated periodisation).
            // Week to week, the loading volume grows from last week's, faster when last week shows it was
            // absorbed: done (≥ 95 %), a key session easy for the heart, a long run without cardiac drift
            // (≤ 5 %), recovery and Banister balance fine → +15 %; otherwise +10 % (+7 % in standard mode).
            // A recovery week keeps the loading volume for the week after it.
            let prev_w = stored_week(i.conn, &key_of(week0 - 7))?;
            let prev_load = prev_w.as_ref().and_then(|w| w["load_target"].as_f64().or(if w["recovery_week"] == true { None } else { w["target_min"].as_f64() }));
            let prev_recovery = prev_w.as_ref().is_some_and(|w| w["recovery_week"] == true);
            let last_runs: Vec<&Value> = actuals.range(week0 - 7..week0).flat_map(|(_, a)| a.runs.iter()).collect();
            let easy_keys = last_runs.iter().filter(|r| r["prescription"].is_object())
                .filter_map(|r| execution(r, &r["prescription"])).filter(|e| e["key"] == true && e["cardio"] == "easy").count();
            let long_drift = last_runs.iter().filter(|r| r["level_ok"] != false && r["moving_min"].as_f64().unwrap_or(0.0) >= 60.0).filter_map(|r| r["decoupling_pct"].as_f64().map(f64::abs)).reduce(f64::max);
            let rec7: Vec<f64> = (1..=7).filter_map(|k| by_key(&key_of(today - k)).and_then(|d| d["indices"]["recovery"]["score"].as_f64())).collect();
            let rec7_mean = (rec7.len() >= 4).then(|| mean(&rec7)).flatten();
            let absorbed = s.ambitious && compliance.is_some_and(|c| c >= 0.95) && easy_keys >= 1
                && long_drift.is_some_and(|d| d <= 5.0) && rec7_mean.is_some_and(|m| m >= 60.0)
                && tsb_ratio.is_some_and(|t| t >= -0.1);
            let growth = if !s.ambitious { 1.07 } else if absorbed { 1.15 } else { 1.10 };
            let load = match prev_load {
                Some(l) if prev_recovery => l,
                Some(l) => l * growth,
                None => start_min,
            }.min(cap_of(phase_of(weeks_out)));
            let (t, planned_recovery) = target_from(load, week_index, weeks_out);
            let (mut target, mut note) = volume_rule(t);
            if absorbed && note.is_none() && prev_load.is_some() && !prev_recovery {
                note = Some(format!("Semaine dernière bien absorbée ({easy_keys} séance(s) clé facile(s) pour le cœur) : volume +15 %."));
            }
            let today_rec = by_key(&today_key).map(|d| d["indices"]["recovery"].clone()).unwrap_or(Value::Null);
            let hrv7 = today_rec["components"]["hrv_7d"]["z"].as_f64();
            let deload_reason = if planned_recovery || !matches!(phase_of(weeks_out), "base" | "build" | "specific") { None }
                else if rec7_mean.is_some_and(|m| m < 45.0) { Some(format!("récupération moyenne de {:.0} sur 7 jours", rec7_mean.unwrap_or(0.0))) }
                else if tsb_ratio.is_some_and(|t| t < -0.3) { Some("fatigue accumulée (forme de Banister nettement négative)".to_string()) }
                else if hrv7.is_some_and(|z| z <= -1.0) { Some("VFC sur 7 nuits nettement sous ta zone".to_string()) }
                else { None };
            if deload_reason.is_some() {
                target = (target.min(last_planned.unwrap_or(target)) * 0.7).max(start_min * 0.6);
                note = None;
            }
            let mut w = week_json(week0, weeks_out, week_index, Some(target.round()), deload_reason.is_some().then_some(true), first_free);
            w["deload_reason"] = json!(deload_reason);
            w["volume_note"] = json!(note);
            w["basis_band"] = json!(band);
            w["load_target"] = json!(load.round());
            w["growth"] = json!(growth);
            store_week(i.conn, &wk_key, &w, i.now)?;
            w
        }
    };
    let mut moves = load_moves(i.conn)?;
    apply_moves(&mut week, week0, &moves, &actuals);
    apply_prescriptions(&mut week, week0, &actuals);
    annotate_week(&mut week, week0, today, start_dn, &actuals, i.days);
    let mut prev = stored_week(i.conn, &key_of(week0 - 7))?.unwrap_or_else(|| json!({
        "start": key_of(week0 - 7), "phase_name": "Avant le plan", "index": week_index - 1, "recovery_week": false, "target_min": null,
        "days": (0..7).map(|d| json!({"date": key_of(week0 - 7 + d), "weekday": d + 1, "label": WD[d as usize], "sessions": []})).collect::<Vec<_>>(),
    }));
    apply_moves(&mut prev, week0 - 7, &moves, &actuals);
    apply_prescriptions(&mut prev, week0 - 7, &actuals);
    annotate_week(&mut prev, week0 - 7, today, start_dn, &actuals, i.days);
    // how each recorded run followed its planned session
    let mut executions = serde_json::Map::new();
    attach_executions(&mut prev, &mut executions);
    attach_executions(&mut week, &mut executions);
    let td0 = (today - week0) as usize;
    let yday = if td0 > 0 { week["days"][td0 - 1].clone() } else { prev["days"][6].clone() };
    let yesterday_exec = yday["sessions"].as_array().is_some_and(|a| a.iter().any(|x| x["key"] == true && x["run"] == true)).then(|| {
        yday["actual"]["runs"].as_array().and_then(|r| r.iter().find_map(|x| x["execution"].as_object().cloned()))
    }).flatten();
    let yesterday_key = yesterday_exec.as_ref().map(|e| (e["in_pct"].as_f64().unwrap_or(100.0), e["verdict"] == "too_slow"));
    let yesterday_key_verdict = yesterday_exec.as_ref().and_then(|e| e["verdict"].as_str()).map(String::from);
    let yday_exec_cardio_hard = yesterday_exec.as_ref().is_some_and(|e| e["cardio"] == "hard");
    let mut next = week_json(week0 + 7, weeks_out - 1, week_index + 1, None, None, first_free);
    annotate_week(&mut next, week0 + 7, today, start_dn, &actuals, i.days);

    // ---- readiness inputs
    let today_day = by_key(&today_key);
    let rec = today_day.map(|d| d["indices"]["recovery"].clone()).unwrap_or(Value::Null);
    let checkins = load_checkins(i.conn)?;
    let ck = checkins.get(&today_key).copied();
    let acwr = (n >= 21).then(|| {
        let a: f64 = trimps[n - 7..].iter().sum();
        let c = mean(&trimps[n.saturating_sub(28)..]).unwrap_or(0.0) * 7.0;
        (c > 1.0).then(|| a / c)
    }).flatten();
    let monotony = (n >= 7).then(|| {
        let w = &trimps[n - 7..];
        let sd = crate::dsp::std_sample(w).unwrap_or(0.0);
        (sd > 1e-6).then(|| mean(w).unwrap_or(0.0) / sd)
    }).flatten();
    let yday = actuals.get(&(today - 1)).cloned().unwrap_or_default();
    let d2 = actuals.get(&(today - 2)).cloned().unwrap_or_default();
    let hard = |a: &Actual| a.high_min >= 8.0 || a.run_min >= 75.0;
    let ri = ReadinessInputs {
        score: rec["score"].as_f64(),
        early_warning: today_day.and_then(|d| d["indices"]["early_warning"]["level"].as_str()).unwrap_or("none").to_string(),
        warning_signals: today_day.and_then(|d| d["indices"]["early_warning"]["signals"].as_array()).map(|a| a.iter().filter_map(|x| x["signal"].as_str()).map(|x| match x {
            "skin_temp_up" => "température", "resting_hr_up" => "pouls", "hrv_down" => "VFC", "respiration_up" => "respiration", "spo2_down" => "SpO₂", o => o,
        }.to_string()).collect()).unwrap_or_default(),
        hrv_z: rec["components"]["hrv_night"]["z"].as_f64(),
        hrv7_z: rec["components"]["hrv_7d"]["z"].as_f64(),
        rhr_z: rec["components"]["resting_hr"]["z"].as_f64().map(|z| -z),
        hrv_cv_pct: today_day.and_then(|d| d["indices"]["fatigue"]["rmssd_cv_7d_pct"].as_f64()),
        asleep_min: today_day.filter(|d| d["night"]["sleep_duration_status"] != "INCOMPLETE_LOWER_BOUND").and_then(|d| d["night"]["asleep_min"].as_f64()),
        debt7_h: rec["sleep_debt_7d_h"].as_f64(),
        energy: ck.and_then(|c| c.0),
        legs: ck.and_then(|c| c.1),
        strength_yesterday: yday.strength,
        hard_run_yesterday: hard(&yday),
        hard_run_2d: hard(&d2),
        tennis_yesterday_min: yday.tennis_minutes,
        acwr, monotony, tsb_ratio,
        yesterday_key,
        rpe_yesterday: yday.rpe.iter().map(|x| x.0).reduce(f64::max)
            .map(|max| (max, yday.rpe.iter().any(|(r, _, low)| *r >= 7.0 && low.is_some_and(|l| l >= 0.7)))),
        hr_response_yesterday: yday.runs.iter().filter_map(|r| hr_resp.get(r["id"].as_str()?)?["delta_bpm"].as_f64()).reduce(f64::max),
        yesterday_key_verdict,
        recovery_week: week["recovery_week"].as_bool().unwrap_or(false),
        taper: matches!(phase, "taper" | "race"),
        night_duty: duties.range(today - 2..today).filter(|(_, k)| *k == "night").map(|(d, _)| *d).last().map(|n| {
            let slept = by_key(&key_of(n + 1)).filter(|d| d["night"]["sleep_duration_status"] != "INCOMPLETE_LOWER_BOUND").and_then(|d| d["night"]["asleep_min"].as_f64());
            (today - n, slept)
        }),
        day_duty_yesterday: duties.get(&(today - 1)).filter(|k| matches!(k.as_str(), "weekend_day" | "astreinte")).map(|k| duty_info(k).0.to_string()),
        key_cardio_easy: [&prev, &week].iter().flat_map(|w| w["days"].as_array().cloned().unwrap_or_default())
            .filter(|d| d["date"].as_str().and_then(dn_of_key).is_some_and(|dn| dn >= today - 7 && dn < today))
            .flat_map(|d| d["actual"]["runs"].as_array().cloned().unwrap_or_default())
            .any(|r| r["execution"]["cardio"] == "easy" && r["execution"]["key"] == true),
        key_cardio_hard_yesterday: yday_exec_cardio_hard,
        hrr_z_yesterday: {
            // only runs ending at a real effort (>= 130 bpm) compare
            let hrr = |r: &Value| r["hrr60"].as_f64().filter(|_| r["hr_end"].as_f64().is_some_and(|h| h >= 130.0));
            let refs: Vec<f64> = actuals.range(today - 43..today - 1).flat_map(|(_, a)| a.runs.iter()).filter_map(hrr).collect();
            let last = yday.runs.iter().rev().find_map(hrr);
            match (last, refs.len() >= 3) {
                (Some(h), true) => mean(&refs).map(|m| (h - m) / crate::dsp::std_sample(&refs).unwrap_or(0.0).max(3.0)),
                _ => None,
            }
        },
    };
    let dims = assess(&ri);

    // ---- today's sessions, adapted; a key session that cannot be done moves to a later easy day
    let td = (today - week0) as usize;
    let planned_today: Vec<Value> = week["days"][td]["sessions"].as_array().cloned().unwrap_or_default();
    let done_today = matches!(week["days"][td]["status"].as_str(), Some("done") | Some("extra"));
    let moved_today = moves.iter().find(|m| m["kind"] == "reschedule" && m["from"] == json!(today_key)).cloned();
    let mut ad = match &moved_today {
        // the key session already left today this morning: keep that decision as it was announced
        Some(m) if !done_today && ri.early_warning == "none" => Adapted { sessions: m["replacement"].as_array().cloned().unwrap_or_default(), level: if m["replacement"][0]["kind"] == "rest" { "rest" } else { "easy" },
            changes: m["changes"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(), boost: None, reschedule: None },
        _ => adapt_day(&planned_today, &dims, &p, &ri),
    };
    let distance_history: Vec<_> = actuals.range(today - 30..today).flat_map(|(_, a)| &a.runs)
        .filter(|r| r["level_ok"] == true && r["gps_available"] == true
            && r["gps_coverage_pct"].as_f64().is_some_and(|pct| pct >= 95.0))
        .filter_map(|r| r["distance_m"].as_f64().filter(|d| *d > 0.0).map(|d| d / 1000.0)).collect();
    let distance_jump = |sessions: &[Value]| dose::exposure(&distance_history, sessions)["above_reference"] == true;
    let untouched = !done_today && actuals.get(&today).is_none_or(|a| a.run_min == 0.0);
    let optional_limit = |proposal: &[Value]| -> Option<&'static str> {
        if !untouched { return Some("course déjà commencée") }
        if week["growth"].as_f64().is_some_and(|g| g > 1.10) { return Some("progression hebdomadaire déjà accélérée") }
        if today_day.is_none_or(|d| d["night"]["hrv_qc"]["grade"] != "good")
            || rec["hrv_nights_7d"].as_u64().unwrap_or(0) < 5 {
            return Some("qualité ou couverture de la VFC insuffisante")
        }
        if distance_jump(proposal) { return Some("distance inhabituelle sur une seule sortie") }
        if !within_budget(&week, td, proposal, &p.easy) { return Some("part de travail intense trop élevée sur la semaine") }
        None
    };
    if ad.boost.is_some() && let Some(reason) = optional_limit(&ad.sessions) {
        ad.sessions = planned_today.clone();
        ad.level = "go";
        ad.boost = None;
        ad.changes = vec![format!("Séance maintenue sans supplément ({reason}).")];
    }
    // Compute eligibility before any edits to the week. Catch-up also requires a
    // green, unchanged easy day, so a reschedule cannot trigger a second move.
    let can_catch_up = optional_limit(&planned_today).is_none();
    let is_key = |d: &Value| d["sessions"].as_array().is_some_and(|a| a.iter().any(|x| x["key"] == true && x["run"] == true));
    let mut moved_to: Option<usize> = None;
    if let Some(k) = ad.reschedule.clone().filter(|x| untouched && !ri.taper && x["kind"] != "race") {
        let days = week["days"].as_array().cloned().unwrap_or_default();
        let mut eased_note: Option<String> = None;
        // never onto a duty day where a key session cannot be done (shift, night, day after a night)
        let open_day = |d: usize| duties.get(&(week0 + d as i64)).is_none_or(|k| matches!(duty_info(k).2, Slot::Full | Slot::NoLong));
        let free = |d: usize| !is_key(&days[d]) && !is_key(&days[d - 1]) && open_day(d)
            && (k["kind"] != "long" || duties.get(&(week0 + d as i64)).is_none_or(|v| duty_info(v).2 == Slot::Full))
            && (d < 6 || !is_key(&next["days"][0]));
        let is_long = |d: usize| days[d]["sessions"].as_array().is_some_and(|a| a.iter().any(|x| x["kind"] == "long"));
        // a free day >= 48 h later; else the day before the long run, which then becomes easy (hard / easy)
        moved_to = (td + 2..7).find(|&d| free(d) && (d + 1 >= 7 || !is_key(&days[d + 1])))
            .or_else(|| (td + 2..6).find(|&d| free(d) && is_long(d + 1)));
        if let Some(d) = moved_to.filter(|d| *d + 1 < 7 && is_long(*d + 1)) {
            let m = days[d + 1]["sessions"].as_array().and_then(|a| a.iter().find(|x| x["kind"] == "long")).and_then(|x| x["minutes"].as_f64()).unwrap_or(60.0);
            let mut eased = serde_json::to_value(easy(&p, m * 0.8, "Sortie longue facile")).unwrap_or(Value::Null);
            eased["kind"] = json!("long");
            let others: Vec<Value> = days[d + 1]["sessions"].as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["kind"] != "long").collect();
            let mut list = vec![eased];
            list.extend(others);
            week["days"][d + 1]["sessions"] = json!(list);
            eased_note = Some(format!("La sortie longue de {} passe en endurance stricte et 20 % plus courte, la veille étant une séance clé.", WD_LONG[d + 1]));
        }
        if let Some(d) = moved_to {
            let mut x = k.clone();
            x["title"] = json!(format!("{} (reportée de {})", k["title"].as_str().unwrap_or("Séance"), WD_LONG[td]));
            let others: Vec<Value> = days[d]["sessions"].as_array().cloned().unwrap_or_default().into_iter().filter(|s| s["run"] != true && s["kind"] != "rest").collect();
            let mut list = vec![x];
            list.extend(others);
            week["days"][d]["sessions"] = json!(list);
            week["days"][d]["moved_from"] = json!(WD_LONG[td]);
            ad.changes.push(format!("La séance clé est reportée à {} : au moins 48 h entre deux séances intenses.", WD_LONG[d]));
            ad.changes.extend(eased_note.take());
            let eased = (d + 1 < 7 && is_long(d + 1)).then(|| json!({"date": key_of(week0 + d as i64 + 1), "session": week["days"][d + 1]["sessions"][0]}));
            moves.retain(|m| m["from"] != json!(today_key));
            moves.push(json!({"kind": "reschedule", "from": today_key, "to": key_of(week0 + d as i64), "session": week["days"][d]["sessions"][0],
                "replacement": ad.sessions, "changes": ad.changes, "eased": eased}));
            save_moves(i.conn, &moves, today)?;
        } else {
            ad.changes.push("Pas de jour libre cette semaine pour la reporter : elle est simplement supprimée, la suite du plan s'adapte.".into());
        }
    }
    // catch-up: a key session missed earlier this week takes an easy day when everything is green
    let caught: Vec<String> = moves.iter().filter(|m| m["kind"] == "catchup" && m["to"] != json!(today_key)).filter_map(|m| m["from"].as_str().map(String::from)).collect();
    let missed: Option<(usize, Value)> = (0..td).rev().find_map(|d| {
        let day = &week["days"][d];
        if day["date"].as_str().is_some_and(|k| caught.iter().any(|c| c == k)) || day["moved_to"].is_string() { return None }
        (day["status"] == "missed" || day["status"] == "replaced").then(|| day["sessions"].as_array().and_then(|a| a.iter().find(|x| x["key"] == true && x["run"] == true && x["kind"] != "long" && x["kind"] != "race")).cloned().map(|x| (d, x))).flatten()
    });
    if let (Some((d, sess)), true) = (&missed, ad.level == "go" && dims.iter().all(|x| x.observed && x.status == 0)) {
        let easy_today = !planned_today.iter().any(|x| x["key"] == true)
            && duties.get(&today).is_none_or(|k| matches!(duty_info(k).2, Slot::Full | Slot::NoLong));
        // across the end of the week too: on Sunday, Monday's key session counts
        let tomorrow_key = if td + 1 < 7 { is_key(&week["days"][td + 1]) } else { is_key(&next["days"][0]) };
        let yesterday_hard = ri.hard_run_yesterday;
        if can_catch_up && !distance_jump(std::slice::from_ref(sess)) && !ri.taper && !ri.recovery_week && easy_today && !tomorrow_key && !yesterday_hard
            && planned_today.iter().any(|x| x["run"] == true)
            && within_budget(&week, td, std::slice::from_ref(sess), &p.easy) {
            let mut x = sess.clone();
            x["title"] = json!(format!("{} (rattrapage de {})", sess["title"].as_str().unwrap_or("Séance"), WD_LONG[*d]));
            let others: Vec<Value> = ad.sessions.iter().filter(|s| s["run"] != true && s["kind"] != "rest").cloned().collect();
            ad.sessions = vec![x];
            ad.sessions.extend(others);
            ad.changes.push(format!("Séance clé de {} manquée : rattrapée aujourd'hui, tout est au vert et demain est facile.", WD_LONG[*d]));
            if !moves.iter().any(|m| m["kind"] == "catchup" && m["to"] == json!(today_key)) {
                moves.push(json!({"kind": "catchup", "from": key_of(week0 + *d as i64), "to": today_key, "session": ad.sessions[0]}));
                save_moves(i.conn, &moves, today)?;
            }
        }
    }
    if !done_today {
        week["days"][td]["planned_sessions"] = json!(planned_today);
        week["days"][td]["sessions"] = json!(ad.sessions);
    }
    let exposure = dose::exposure(&distance_history, &ad.sessions);
    if !done_today && exposure["above_reference"] == true && !ri.taper {
        ad.changes.push(format!("Distance estimée {:.1} km. Ta plus longue sortie GPS sur les 30 derniers jours faisait {:.1} km.",
            exposure["planned_km_est"].as_f64().unwrap_or_default(), exposure["longest_km_30d"].as_f64().unwrap_or_default()));
    }
    refresh_dose(&mut prev, &p.easy);
    refresh_dose(&mut week, &p.easy);
    refresh_dose(&mut next, &p.easy);
    // "go" only when every dimension is green; an unchanged day with something to watch is "kept"
    let level = if done_today { "done" } else if ad.level == "go" && dims.iter().any(|d| !d.observed || d.status > 0) { "kept" } else { ad.level };
    let duty_today = duties.get(&today).map(|k| duty_info(k));
    let reason = match level {
        _ if !done_today && duty_today.is_some_and(|d| d.2 == Slot::Blocked) => {
            let (label, hours, _) = duty_today.unwrap_or(("Garde", "", Slot::Blocked));
            format!("{label} ({hours}) : pas de séance aujourd'hui.")
        }
        _ if !done_today && duty_today.is_some_and(|d| d.2 == Slot::EasyOnly) => "Garde de nuit ce soir : footing facile le matin seulement.".to_string(),
        "done" => "Séance faite. Récupère : sommeil, protéines, glucides.".to_string(),
        "rest" => "Repos aujourd'hui.".to_string(),
        "easy" => "Aujourd'hui, endurance seulement.".to_string(),
        "modulated" => "Séance ajustée à ton état du jour.".to_string(),
        "boosted" => "Feu vert renforcé : ton état du jour permet un peu plus.".to_string(),
        _ => {
            let watch: Vec<&str> = dims.iter().filter(|d| d.status > 0).map(|d| d.label).collect();
            if planned_today.iter().all(|x| x["kind"] == "rest") { "Jour de repos au programme.".to_string() }
            else if watch.is_empty() && dims.iter().any(|d| !d.observed) { "Séance prévue maintenue. Certaines dimensions restent à renseigner.".to_string() }
            else if watch.is_empty() { "Tout est au vert : séance comme prévue.".to_string() }
            else { format!("Séance maintenue : elle reste adaptée. À surveiller : {}.", watch.join(", ").to_lowercase()) }
        }
    };

    let load = json!({
        "recommended": (n >= 21).then(|| [(mean(&trimps[n.saturating_sub(28)..]).unwrap_or(0.0) * 7.0 * 0.8).round(), (mean(&trimps[n.saturating_sub(28)..]).unwrap_or(0.0) * 7.0 * 1.3).round()]),
        "consecutive_load_days": n,
        "acwr": acwr.map(|v| round(v, 2)), "monotony": monotony.map(|v| round(v, 2)),
        "fitness_trend": if bn.len() >= 15 { let (a, b) = (bn[bn.len() - 15].0, bn[bn.len() - 1].0); let d = 100.0 * (b / a.max(1e-9) - 1.0); if d >= 5.0 { "up" } else if d <= -5.0 { "down" } else { "stable" } } else { "pending" },
    });
    let phases: Vec<Value> = [("base", 16, i64::MAX), ("build", 8, 15), ("specific", 2, 7), ("taper", 1, 1), ("race", 0, 0)].iter().map(|(ph_, lo, hi)| {
        let start = (race_monday - (*hi).min((race_monday - plan_monday) / 7) * 7).max(plan_monday);
        let end = race_monday - lo * 7 + 6;
        json!({"id": ph_, "name": phase_name(ph_), "start": key_of(start), "end": key_of(end.min(race_dn)), "current": *ph_ == phase,
               "weeks": ((end - start + 1) as f64 / 7.0).round().max(0.0)})
    }).collect();
    let zones_json: Vec<Value> = [
        ("recovery", "Récupération", p.recovery, "Très lent, conversation facile"),
        ("easy", "Endurance", p.easy, "80 % de ton temps de course"),
        ("race", "Allure 20 km", p.race, "Ton allure de course actuelle"),
        ("threshold", "Seuil", p.threshold, "« Confortablement dur », ~1 h tenable"),
        ("interval", "VO₂max", p.interval, "Répétitions de 3 à 5 min"),
    ].iter().map(|(id, name, b, note)| json!({"id": id, "name": name, "pace_fast": b.pace.map(|x| x.0.round()), "pace_slow": b.pace.map(|x| x.1.round()),
        "hr_lo": (b.hr.0 > 0.0).then_some(b.hr.0), "hr_hi": (b.hr.1 > 0.0).then_some(b.hr.1), "note": note})).collect();
    let predictions: Vec<Value> = vdot.map(|v| [("5 km", 5000.0), ("10 km", 10000.0), ("20 km", 20000.0), ("Semi", 21097.5)].iter().map(|(nm, d)| {
        let t = race_time(v, *d);
        json!({"name": nm, "time_s": t.round(), "pace_s_km": (t / (d / 1000.0)).round()})
    }).collect()).unwrap_or_default();
    // critical speed from the best efforts of the last 12 weeks (best time per distance)
    let mut efforts: Vec<(&str, f64, f64, i64)> = Vec::new();
    for (name, dist) in [("1 km", 1000.0), ("1 mile", 1609.0), ("5 km", 5000.0), ("10 km", 10_000.0)] {
        let best = actuals.range(today - 84..=today)
            .flat_map(|(dn, a)| a.runs.iter().filter_map(move |r| r["best"][name].as_f64().map(|t| (t, *dn))))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((t, dn)) = best { efforts.push((name, dist, t, dn)) }
    }
    let cs = critical_speed(&efforts, vdot.map(|v| 1000.0 / pace_at(v, 0.88)), d_m / s.target_s);
    let fitness = json!({
        "calibrated": calibrated, "provisional": provisional, "vdot": vdot, "source": source, "run_estimates": run_estimates.len(),
        "trace": trace, "execution_nudge": 0.0, "observations": run_obs,
        "history": if hist.is_null() { Value::Null } else { json!({
            "source": hist["source"], "runs": hist["runs"], "total_km": hist["total_km"], "first_run": hist["first_run"], "last_run": hist["last_run"],
            "days_since_last_run": hist["days_since_last_run"], "current_vdot": hist["current_vdot"], "current_range": hist["current_range"],
            "pre_break_vdot": hist["pre_break_vdot"], "peak_vdot": hist["peak_vdot"], "peak_label": hist["peak_label"], "pbs": hist["pbs"],
            "recent_weekly_km": hist["recent_weekly_km"], "recent_longest_km": hist["recent_longest_km"], "habitual_pace_s_km": hist["habitual_pace_s_km"],
            "years": hist["years"], "notes": hist["notes"],
        }) },
        "threshold_pace_s_km": vdot.map(|v| round(pace_at(v, 0.88), 0)), "threshold_hr": lthr.round(),
        "critical_speed": cs,
        "training_vdot": train_vdot(w_now).map(|v| round(v, 1)),
        "lthr_source": if lthr_test.is_some() { "contre-la-montre" } else if s.threshold_hr.is_some() { "saisie" } else if lthr_auto.is_some() { "déduite de tes efforts de 20 min" } else { "estimée (85 % de ta réserve cardiaque), affinée par tes sorties" },
        "rest_hr": round(rest_hr, 0), "hr_max": hrmax.round(), "progression": progression, "gauge_max": 85.0,
    });

    Ok(json!({
        "available": true,
        "version": PLAN_VERSION,
        "today": {
            "date": today_key, "weekday": weekday(today), "level": level, "reason": reason, "score": rec["score"], "band": rec["band"],
            "distance_exposure": exposure, "dimensions": dims, "changes": ad.changes, "changed": (!ad.changes.is_empty()).then(|| ad.changes.join(" ")), "boost": ad.boost,
            "moved_to": moved_to.map(|d| WD_LONG[d]),
            "planned": planned_today, "sessions": week["days"][td]["sessions"], "done": done_today, "status": week["days"][td]["status"],
            "checkin": ck.map(|c| json!({"energy": c.0, "legs": c.1})),
        },
        "calibration": calibration,
        "executions": executions,
        "hr_response": hr_resp,
        "goal": goal,
        "fitness": fitness,
        "zones": zones_json,
        "aerobic_threshold": aerobic_threshold,
        "predictions": predictions,
        "phase": {"id": phase, "name": phase_name(phase), "weeks_out": weeks_out, "week_index": week_index, "recovery_week": week["recovery_week"]},
        "phases": phases,
        "weeks": [prev, week.clone(), next.clone()],
        "week": week,
        "next_week": next,
        "load": load,
        "settings": serde_json::to_value(&s).unwrap_or(Value::Null),
        "references": [
            "Daniels J. Daniels' Running Formula (VDOT, allures), 3e éd. 2014",
            "Swain DP & Leutholtz BC 1997 — %FC de réserve ≈ %VO₂ de réserve",
            "Plews DJ et al. 2012, 2013 — VFC (ln RMSSD, moyenne et CV sur 7 j) et adaptation",
            "Kiviniemi AM et al. 2007 — entraînement guidé par la VFC",
            "Javaloyes A et al. 2019 — intensité prescrite selon la VFC du jour",
            "Granero-Gallegos A et al. 2020 — méta-analyse entraînement guidé par la VFC",
            "Saw AE et al. 2016 — le ressenti subjectif est un marqueur sensible",
            "Fullagar HH et al. 2015 · Milewski MD et al. 2014 — sommeil, performance et blessures",
            "Cheung K et al. 2003 · Burke LM et al. 2011 — dommages musculaires, glycogène, délais de récupération",
            "Gabbett TJ 2016 · Impellizzeri FM et al. 2020 — ratio de charge aigu/chronique et ses limites",
            "Foster C 1998 — monotonie et contrainte d'entraînement",
            "Schaffarczyk & Sperlich 2026 — individualisation du guidage par la VFC",
            "Frandsen et al. 2025 — distance par séance et sortie la plus longue sur 30 jours",
            "Seiler S 2010 · Stöggl T & Sperlich B 2014 — distribution ~80/20",
            "Bosquet L et al. 2007 — affûtage de 2 semaines",
            "Rønnestad BR & Mujika I 2014 · Blagrove RC et al. 2018 — force et économie de course",
            "Nielsen RO et al. 2014 — progression du volume et blessures",
        ],
    }))
}

// ------------------------------------------------------------------ live guidance

/// Spoken pace: "4 minutes 15" (text-to-speech reads the digits; units in words).
fn say_pace(s: f64) -> String {
    let t = s.round() as i64;
    if t % 60 == 0 { format!("{} minutes", t / 60) } else { format!("{} minutes {:02}", t / 60, t % 60) }
}

/// Spoken duration: "20 secondes", "90 secondes", "2 minutes", "1 minute 30", "12 minutes".
fn say_duration(sec: f64) -> String {
    let t = sec.round() as i64;
    let (m, r) = (t / 60, t % 60);
    if t < 120 && r != 0 { return format!("{t} secondes") }
    let unit = if m == 1 { "minute" } else { "minutes" };
    if r == 0 { format!("{m} {unit}") } else { format!("{m} {unit} {r}") }
}

/// Spoken target: the middle of the pace band ("à 3 minutes 45 au kilomètre"), or the heart-rate band.
fn say_target(p: &Value) -> Option<String> {
    match (p["pace_lo"].as_f64(), p["pace_hi"].as_f64(), p["hr_lo"].as_f64(), p["hr_hi"].as_f64()) {
        (Some(a), Some(b), _, _) => Some(format!("à {} au kilomètre", say_pace((a + b) / 2.0))),
        (_, _, Some(a), Some(b)) => Some(format!("à un pouls de {a:.0} à {b:.0}")),
        _ => None,
    }
}

/// "Premier", "Deuxième" ... ; "12e" beyond twenty.
fn ordinal(n: u64) -> String {
    const W: [&str; 20] = ["Premier", "Deuxième", "Troisième", "Quatrième", "Cinquième", "Sixième", "Septième", "Huitième", "Neuvième", "Dixième",
        "Onzième", "Douzième", "Treizième", "Quatorzième", "Quinzième", "Seizième", "Dix-septième", "Dix-huitième", "Dix-neuvième", "Vingtième"];
    W.get((n as usize).wrapping_sub(1)).map_or(format!("{n}e"), |w| w.to_string())
}

fn cue_target(p: &Value) -> Option<String> {
    match (p["pace_lo"].as_f64(), p["pace_hi"].as_f64(), p["hr_lo"].as_f64(), p["hr_hi"].as_f64()) {
        (Some(a), Some(b), _, _) => Some(format!("{}–{}/km", fmt_pace(a), fmt_pace(b))),
        (_, _, Some(a), Some(b)) => Some(format!("{a:.0}–{b:.0} bpm")),
        _ => None,
    }
}

/// The prescription of a session, expanded into timed phases for the live guidance (screen, Live
/// Activity, voice). `minutes` of a repeated step is the cycle, `work_min` its effort: each cycle
/// gives an effort then a recovery (the last one too). Without `work_min` a repeated step is shown
/// cycle by cycle, never split by guessing from its label. Non-finite or non-positive durations are
/// skipped. Each phase: kind (warmup / steady / work / recovery / cooldown / block), title, rep/reps,
/// start_s, dur_s, targets, cue (target text), say (spoken at its start), pre_say (10 s before,
/// efforts only), short (effort < 60 s: a beep instead of words while sprinting).
pub fn guide_phases(prescription: &Value) -> Value {
    let Some(steps) = prescription["steps"].as_array() else { return json!([]) };
    // the easy pace of the session (warm-up / footing) is the pace of the jogged recoveries
    let easy = steps.iter().find(|st| st["work_min"].is_null() && st["pace_lo"].is_number()).and_then(say_target);
    let mut out: Vec<Value> = Vec::new();
    let mut t = 0.0;
    for (i, st) in steps.iter().enumerate() {
        let Some(minutes) = st["minutes"].as_f64().filter(|m| m.is_finite() && *m > 0.0) else { continue };
        let reps = st["reps"].as_u64().unwrap_or(1).clamp(1, 60);
        let cycle = minutes * 60.0;
        let label = st["label"].as_str().unwrap_or("Bloc");
        let targets = json!({"pace_lo": st["pace_lo"], "pace_hi": st["pace_hi"], "hr_lo": st["hr_lo"], "hr_hi": st["hr_hi"]});
        let target = cue_target(st);
        let spoken = say_target(st);
        let with_targets = |mut ph: Value| -> Value {
            if let (Some(o), Some(tg)) = (ph.as_object_mut(), targets.as_object()) { for (k, v) in tg { o.insert(k.clone(), v.clone()); } }
            ph
        };
        let work = st["work_min"].as_f64().filter(|w| w.is_finite() && *w > 0.0).map(|w| (w * 60.0).min(cycle));
        match work {
            Some(w) => {
                let work_label = st["work_label"].as_str().unwrap_or("Effort");
                let rest_label = st["rest_label"].as_str().unwrap_or("Récupération");
                let walk = rest_label.to_lowercase().contains("march");
                let short = w < 60.0;
                for r in 1..=reps {
                    // "Premier bloc sur 6", then "Deuxième bloc", ..., "Dernier bloc"
                    let name = if reps == 1 { "Bloc".to_string() } else if r == 1 { format!("Premier bloc sur {reps}") }
                        else if r == reps { "Dernier bloc".to_string() } else { format!("{} bloc", ordinal(r)) };
                    let what = match (&spoken, short) {
                        (_, true) => format!("{}, {}", work_label.to_lowercase(), say_duration(w)),
                        (Some(s), false) if r == 1 => format!("{}, {s}", say_duration(w)),
                        (Some(s), false) => s.clone(),
                        (None, false) if r == 1 => say_duration(w),
                        (None, false) => String::new(),
                    };
                    let say = if short { String::new() } else if what.is_empty() { format!("{name}.") } else { format!("{name}, {what}.") };
                    let pre_say = if short { format!("{name}, {what}, départ au bip dans dix secondes.") }
                        else { format!("{name} dans dix secondes.") };
                    out.push(with_targets(json!({"kind": "work", "title": work_label, "rep": r, "reps": reps, "start_s": t, "dur_s": w,
                        "cue": target, "say": say, "pre_say": pre_say, "short": short})));
                    if cycle - w >= 1.0 {
                        let mut say = match (&easy, walk) {
                            (_, true) => format!("Repos en marchant, {}.", say_duration(cycle - w)),
                            (Some(e), false) => format!("Repos {e}, {}.", say_duration(cycle - w)),
                            (None, false) => format!("Repos en trottinant, {}.", say_duration(cycle - w)),
                        };
                        if short && r < reps { say += " Prochain départ au bip."; }
                        out.push(json!({"kind": "recovery", "title": "Repos", "detail": rest_label, "rep": r, "reps": reps,
                            "start_s": t + w, "dur_s": cycle - w, "cue": null, "say": say, "short": false}));
                    }
                    t += cycle;
                }
            }
            None => {
                let kind = if label.starts_with("Retour") { "cooldown" } else if i == 0 && label.starts_with("Échauffement") { "warmup" }
                    else if reps > 1 { "block" } else { "steady" };
                let title = match kind { "warmup" => "Échauffement", "cooldown" => "Retour au calme", _ => label };
                for r in 1..=reps {
                    let mut say = if reps > 1 { format!("{title}, {r} sur {reps}, {}", say_duration(cycle)) } else { format!("{title}, {}", say_duration(cycle)) };
                    if let Some(s) = &spoken { say += &format!(", {s}") }
                    say += ".";
                    let mut ph = json!({"kind": kind, "title": label, "start_s": t, "dur_s": cycle, "cue": target, "say": say, "short": false});
                    if reps > 1 { ph["rep"] = json!(r); ph["reps"] = json!(reps); }
                    out.push(with_targets(ph));
                    t += cycle;
                }
            }
        }
    }
    json!(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real analysis JSON (GOOSE_FORME_JSON): recovery v2 vs v3 per day, then today's plan, with the
    /// phone's sessions, check-ins and settings when GOOSE_DB points to a copy of goose.sqlite.
    #[test]
    #[ignore]
    fn real_results() {
        let path = std::env::var("GOOSE_FORME_JSON").unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let days = root["days"].as_array().unwrap().clone();
        // GOOSE_DB: a COPY of the phone database (goose.sqlite) for the recorded sessions, the
        // morning check-ins, the stored weeks and settings; never the phone's own file (plan() writes).
        let conn = match std::env::var("GOOSE_DB") {
            Ok(db) => Connection::open(db).unwrap(),
            Err(_) => Connection::open_in_memory().unwrap(),
        };
        let checkins = load_checkins(&conn).unwrap();
        let series: Vec<crate::health_indices::DaySeries> = days.iter().map(|d| {
            let ck = d["date"].as_str().and_then(|k| checkins.get(k)).copied();
            let n = &d["night"];
            crate::health_indices::DaySeries {
                ln_rmssd: n["hrv_night"]["ln_rmssd"].as_f64(), rhr: n["resting_hr_bpm"].as_f64(), resp: n["respiration"]["rpm"].as_f64(),
                skin: n["skin_temp_c"].as_f64(), spo2: n["spo2"]["median_pct"].as_f64(), asleep_min: n["asleep_min"].as_f64(), need_min: 480.0,
                load_missing: d["day"]["coverage_h"].as_f64().is_none_or(|h| h < crate::weekly::MIN_COVERAGE_H),
                trimp: d["day"]["edwards_trimp"].as_f64().unwrap_or(0.0), hrr60: None, morning_ln_rmssd: n["morning_hrv"]["ln_rmssd"].as_f64(),
                sleep_score: n["sleep_score"]["quality_score"].as_f64(), energy: ck.and_then(|c| c.0), legs: ck.and_then(|c| c.1),
                vascular: None,
            }
        }).collect();
        let mut out = days.clone();
        for i in 0..series.len() {
            let ew = d_level(&days[i]);
            let v3 = crate::health_indices::recovery_v3(&series[..=i], ew.as_deref());
            println!("{} v2 {:>4} v3 {:>4} z {:>5} conf {:>4} drivers {}", days[i]["date"].as_str().unwrap(), days[i]["indices"]["recovery"]["score"], v3["score"], v3["composite_z"], v3["confidence"],
                v3["drivers"].as_array().map(|a| a.iter().map(|x| format!("{}{}", if x["effect"] == "up" { "+" } else { "-" }, x["label"].as_str().unwrap())).collect::<Vec<_>>().join(", ")).unwrap_or_default());
            out[i]["indices"]["recovery"] = v3;
        }
        // without the phone database, the Strava history (GOOSE_HISTORY) seeds the settings
        if let (Err(_), Ok(h)) = (std::env::var("GOOSE_DB"), std::env::var("GOOSE_HISTORY")) {
            ensure_tables(&conn).unwrap();
            let mut st = PlanSettings::default();
            st.history = serde_json::from_str(&std::fs::read_to_string(h).unwrap()).ok();
            conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
        }
        let now = root["generated"].as_i64().unwrap();
        let v = plan(&PlanInputs { conn: &conn, days: &out, now, off: 3600, age: 30.0 }).unwrap();
        if let Ok(o) = std::env::var("GOOSE_OUT") {
            let mut r = root.clone();
            r["days"] = json!(out);
            r["training"] = v.clone();
            std::fs::write(o, r.to_string()).unwrap();
        }
        println!("{}", serde_json::to_string_pretty(&json!({"today": v["today"], "goal": v["goal"], "fitness": v["fitness"], "phase": v["phase"], "predictions": v["predictions"], "zones": v["zones"], "advice": v["advice"]})).unwrap());
        for d in v["week"]["days"].as_array().unwrap() {
            println!("{} {} {:>10} {}", d["date"], d["label"], d["status"], d["sessions"].as_array().unwrap().iter().map(|s| format!("{} [{}] {}", s["title"].as_str().unwrap(), s["minutes"], s["summary"].as_str().unwrap())).collect::<Vec<_>>().join(" + "));
        }
        println!("target {} min, next week:", v["week"]["target_min"]);
        for d in v["next_week"]["days"].as_array().unwrap() {
            println!("  {} {}", d["date"], d["sessions"].as_array().unwrap().iter().map(|s| format!("{} [{}]", s["title"].as_str().unwrap(), s["minutes"])).collect::<Vec<_>>().join(" + "));
        }
        println!("{}", serde_json::to_string(&v["phases"]).unwrap());
    }

    #[test]
    fn a_run_started_from_the_plan_keeps_its_session_on_the_day() {
        // the week was rebuilt after the run (new level): Saturday's long run became an easy run
        let long = json!({"title": "Sortie longue (raccourcie)", "kind": "long", "run": true, "key": true, "minutes": 20});
        let mut week = json!({"days": [{"sessions": [{"title": "Footing facile", "kind": "easy", "run": true, "minutes": 20},
                                                     {"title": "Renforcement général", "kind": "strength", "minutes": 45}]},
                                       {"sessions": [{"title": "Repos", "kind": "rest"}]}]});
        let mut actuals = std::collections::BTreeMap::new();
        actuals.insert(10, Actual { run_min: 20.0, runs: vec![json!({"id": "a", "prescription": long}), json!({"id": "b", "prescription": null})], ..Default::default() });
        apply_prescriptions(&mut week, 10, &actuals);
        let titles: Vec<&str> = week["days"][0]["sessions"].as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Sortie longue (raccourcie)", "Renforcement général"]);
        assert_eq!(week["days"][1]["sessions"][0]["title"], "Repos");
    }

    fn d_level(d: &Value) -> Option<String> {
        d["indices"]["early_warning"]["level"].as_str().map(String::from)
    }

    #[test]
    fn vdot_matches_daniels_tables() {
        // Daniels: VDOT 50 <-> 5 km 19:57, half marathon 1:32:24
        assert!((vdot_from_race(5000.0, 19.0 * 60.0 + 57.0) - 50.0).abs() < 0.3);
        assert!((race_time(50.0, 21097.5) - (92.0 * 60.0 + 24.0)).abs() < 60.0);
        // threshold pace at VDOT 50 ~ 4:15/km
        assert!((pace_at(50.0, 0.88) - 255.0).abs() < 8.0);
    }

    #[test]
    fn load_history_preserves_real_zero_and_stops_at_missing_dates() {
        let row = |d, v| json!({"date": key_of(d), "day": {"edwards_trimp": v, "coverage_h": 20}});
        let days = [row(3, Some(40)), row(5, None), row(6, Some(0)), row(7, Some(60))];
        // days 4 and 5 missing in a row end the series; a real zero stays a zero
        assert_eq!(recent_load(&days, 8), vec![0.0, 60.0]);
        assert!(recent_load(&days, 5).is_empty());
        let days = [row(1, Some(40)), row(2, Some(60)), row(4, Some(80)), row(5, Some(20))];
        // a single missing day is filled with the median of the observed days, not with zero
        assert_eq!(recent_load(&days, 6), vec![40.0, 60.0, 50.0, 80.0, 20.0]);
    }

    fn steady_run(start: f64, speeds_hr: &[(f64, f64)]) -> Value {
        // 15-s bins, 40 min, alternating the given (pace s/km, hr) blocks of 5 min, flat
        let n = 160;
        let blk = |i: usize| speeds_hr[(i / 20) % speeds_hr.len()];
        json!({"start": start, "series": {
            "t": (0..n).map(|i| start + 15.0 * i as f64).collect::<Vec<_>>(),
            "pace": (0..n).map(|i| blk(i).0).collect::<Vec<_>>(),
            "hr": (0..n).map(|i| blk(i).1).collect::<Vec<_>>(),
            "alt": vec![json!(50.0); n]}})
    }

    #[test]
    fn heart_rate_at_equal_speed_against_previous_runs() {
        let usual = [(300.0, 140.0), (270.0, 150.0)];
        let refs = [steady_run(0.0, &usual), steady_run(86_400.0, &usual)];
        let refs: Vec<&Value> = refs.iter().collect();
        let tired = steady_run(2.0 * 86_400.0, &[(300.0, 147.0), (270.0, 157.0)]);
        let r = hr_response(&tired, &refs, 50.0).unwrap();
        assert_eq!(r["delta_bpm"], 7.0, "{r}");
        assert_eq!(r["ref_runs"], 2);
        // a speed never run before has no reference: no verdict
        assert!(hr_response(&steady_run(0.0, &[(240.0, 165.0)]), &refs, 50.0).is_none());
        // one reference run is not enough
        assert!(hr_response(&tired, &refs[..1], 50.0).is_none());
        let other = steady_run(0.0, &[(240.0, 165.0)]);
        assert!(hr_response(&tired, &[refs[0], &other], 50.0).is_none());
        let mut sparse = tired.clone();
        sparse["gps_coverage_pct"] = json!(60);
        assert!(hr_response(&sparse, &refs, 50.0).is_none());
        let mut unstable = tired.clone();
        unstable["series"]["pace"] = json!((0..160).map(|i| if i % 2 == 0 { 300 } else { 270 }).collect::<Vec<_>>());
        assert!(hr_response(&unstable, &refs, 50.0).is_none());
    }

    #[test]
    fn guidance_expands_efforts_and_recoveries_with_exact_boundaries() {
        // 15 min + 6 x (90 s effort / 120 s trot) + 10 min
        let rx = json!({"steps": [
            {"label": "Échauffement", "minutes": 15, "reps": 1, "pace_lo": 330, "pace_hi": 370},
            {"label": "90 s allure objectif, 2 min trot", "minutes": 3.5, "reps": 6, "work_min": 1.5, "pace_lo": 222, "pace_hi": 228, "work_label": "Allure objectif", "rest_label": "Trot"},
            {"label": "Retour au calme", "minutes": 10, "reps": 1, "pace_lo": 330, "pace_hi": 370},
        ]});
        let ph = guide_phases(&rx);
        let a = ph.as_array().unwrap();
        assert_eq!(a.len(), 1 + 12 + 1);
        assert_eq!(a[0]["kind"], "warmup");
        assert_eq!(a[0]["say"], "Échauffement, 15 minutes, à 5 minutes 50 au kilomètre.");
        assert_eq!(a[1]["kind"], "work");
        assert_eq!(a[1]["start_s"], 900.0);
        // the number of blocks only with the first one, its duration once
        assert_eq!(a[1]["say"], "Premier bloc sur 6, 90 secondes, à 3 minutes 45 au kilomètre.");
        assert_eq!(a[1]["pre_say"], "Premier bloc sur 6 dans dix secondes.");
        assert_eq!(a[2]["kind"], "recovery");
        assert_eq!(a[2]["start_s"], 990.0);
        assert_eq!(a[2]["say"], "Repos à 5 minutes 50 au kilomètre, 2 minutes.");
        assert_eq!(a[3]["say"], "Deuxième bloc, à 3 minutes 45 au kilomètre.");
        assert_eq!(a[3]["start_s"], 1110.0);
        assert_eq!(a[9]["say"], "Cinquième bloc, à 3 minutes 45 au kilomètre.");
        assert_eq!(a[11]["say"], "Dernier bloc, à 3 minutes 45 au kilomètre.");
        assert_eq!(a[11]["pre_say"], "Dernier bloc dans dix secondes.");
        // the last recovery exists
        assert_eq!(a[12]["kind"], "recovery");
        assert_eq!(a[13]["kind"], "cooldown");
        assert_eq!(a[13]["say"], "Retour au calme, 10 minutes, à 5 minutes 50 au kilomètre.");
        assert_eq!(a[13]["start_s"], 900.0 + 6.0 * 210.0);
        // sprints: no words while sprinting, a beep announced beforehand
        let strides = json!({"steps": [
            {"label": "Footing", "minutes": 20, "reps": 1, "hr_lo": 130, "hr_hi": 145},
            {"label": "Accélération 20 s, retour en marchant", "minutes": 1.5, "reps": 4, "work_min": 0.3333333, "work_label": "Accélération", "rest_label": "Retour en marchant"},
        ]});
        let s = guide_phases(&strides);
        assert_eq!(s[0]["say"], "Footing, 20 minutes, à un pouls de 130 à 145.");
        assert_eq!(s[1]["short"], true);
        assert_eq!(s[1]["say"], "");
        assert_eq!(s[1]["pre_say"], "Premier bloc sur 4, accélération, 20 secondes, départ au bip dans dix secondes.");
        assert_eq!(s[2]["say"], "Repos en marchant, 70 secondes. Prochain départ au bip.");
        assert_eq!(s[7]["pre_say"], "Dernier bloc, accélération, 20 secondes, départ au bip dans dix secondes.");
        // a repeated step without work_min is not split by guessing; invalid steps are skipped
        let legacy = json!({"steps": [{"label": "3 min vite, 2 min trot", "minutes": 5, "reps": 3}, {"label": "x", "minutes": -1}, {"label": "y"}]});
        let l = guide_phases(&legacy);
        assert_eq!(l.as_array().unwrap().len(), 3);
        assert_eq!(l[1]["kind"], "block");
        assert_eq!(l[1]["say"], "3 min vite, 2 min trot, 2 sur 3, 5 minutes.");
        assert_eq!(guide_phases(&json!({})), json!([]));
        assert_eq!(ordinal(2), "Deuxième");
        assert_eq!(ordinal(25), "25e");
        // every generated session expands with continuous boundaries
        let p = paces(Some(45.0), 170.0, 190.0, Some(280.0), 225.0);
        for sess in [intervals(&p, 5, 3.0), threshold(&p, 3, 8.0), fartlek(&p, 40.0, 6), hills(&p, 40.0, 6), goal_reps(&p, 8), race_pace(&p, 3, 10.0)] {
            let v = serde_json::to_value(&sess).unwrap();
            let ph = guide_phases(&v);
            let a = ph.as_array().unwrap();
            let total: f64 = v["steps"].as_array().unwrap().iter().map(|s| s["minutes"].as_f64().unwrap() * 60.0 * s["reps"].as_f64().unwrap()).sum();
            let end = a.last().map(|x| x["start_s"].as_f64().unwrap() + x["dur_s"].as_f64().unwrap()).unwrap();
            assert!((end - total).abs() < 1e-6, "{}", sess.kind);
            for w in a.windows(2) {
                assert!((w[0]["start_s"].as_f64().unwrap() + w[0]["dur_s"].as_f64().unwrap() - w[1]["start_s"].as_f64().unwrap()).abs() < 1e-6, "{}", sess.kind);
            }
        }
    }

    #[test]
    fn critical_speed_from_best_efforts() {
        // CS 4.5 m/s (3'42"/km), D' 200 m
        let e = |name, d: f64| (name, d, (d - 200.0) / 4.5, 0_i64);
        let efforts = [e("1 km", 1000.0), e("1 mile", 1609.0), e("5 km", 5000.0)];
        let cs = critical_speed(&efforts, Some(4.4), 20_000.0 / 4500.0);
        assert_eq!(cs["status"], "ok", "{cs}");
        assert_eq!(cs["cs_pace_s_km"], 222.0);
        assert_eq!(cs["d_prime_m"], 200.0);
        // easy training efforts far below the threshold speed are not a measure of capacity
        assert_eq!(critical_speed(&efforts, Some(5.2), 4.44)["status"], "submaximal");
        assert_eq!(critical_speed(&efforts[..2], Some(4.4), 4.44)["status"], "pending");
    }

    #[test]
    fn calendar_round_trip_and_weekday() {
        let dn = dn_of_key("2027-05-30").unwrap();
        assert_eq!(key_of(dn), "2027-05-30");
        assert_eq!(weekday(dn), 7);
        assert_eq!(weekday(dn_of_key("2026-12-01").unwrap()), 2);
        assert_eq!(key_of(monday(dn_of_key("2026-12-01").unwrap())), "2026-11-30");
    }

    #[test]
    fn week_has_runs_strength_and_one_long_run() {
        let s = PlanSettings::default();
        let p = paces(Some(30.0), 170.0, 190.0, Some(420.0), 225.0);
        for (phase, w_out) in [("base", 20), ("build", 12), ("specific", 5), ("taper", 1), ("race", 0)] {
            let c = WeekCtx { phase, weeks_out: w_out, k: 2, recovery_week: false, target_min: 200.0, test_needed: false, first_week: false, ambitious: true, test_week: false };
            let w = build_week(&s, &c, &p);
            let runs = w.iter().flatten().filter(|x| x.run).count();
            assert!(runs >= 4, "{phase}: {runs} runs");
            if phase != "race" {
                assert_eq!(w[6].iter().filter(|x| x.kind == "long").count(), 1, "{phase}");
            } else {
                assert_eq!(w[6][0].kind, "race");
            }
            // never two key run sessions on consecutive days except long after a rest day
            for d in 0..6 {
                let k1 = w[d].iter().any(|x| x.key && x.run);
                let k2 = w[d + 1].iter().any(|x| x.key && x.run);
                assert!(!(k1 && k2), "{phase}: key sessions on days {d} and {}", d + 1);
            }
        }
    }

    fn days_from(start: &str, n: i64, score: f64, comps: Value, ew: &str) -> Vec<Value> {
        (0..n).map(|k| json!({"date": key_of(dn_of_key(start).unwrap() + k), "night": {"resting_hr_bpm": 45.0, "asleep_min": 470.0}, "day": {"edwards_trimp": 80.0, "coverage_h": 20, "hr_max": 175.0},
            "indices": {"recovery": {"score": score, "band": "green", "components": comps}, "early_warning": {"level": ew, "signals": []}}})).collect()
    }

    #[test]
    fn plan_without_runs_calibrates_on_heart_rate_and_starts_with_a_test() {
        let conn = Connection::open_in_memory().unwrap();
        let now = dn_of_key("2026-12-01").unwrap() * DAY + 8 * 3600;
        let days = days_from("2026-11-12", 20, 72.0, json!({"hrv_7d": {"z": 0.2}}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["phase"]["id"], "base");
        assert_eq!(v["fitness"]["calibrated"], false);
        assert!(v["fitness"]["vdot"].is_null());
        assert_eq!(v["goal"]["feasibility"], "pending");
        assert!(v["predictions"].as_array().unwrap().is_empty());
        let wk = v["week"]["days"].as_array().unwrap();
        // no field test: the level comes from the sessions
        assert!(!wk.iter().any(|d| d["sessions"].as_array().unwrap().iter().any(|s| s["kind"] == "test")));
        // heart-rate targets only, no pace borrowed from anywhere
        let easy = wk[5]["sessions"][0]["steps"][0].clone();
        assert!(easy["pace_lo"].is_null() && easy["hr_lo"].is_number(), "{easy}");
        assert_eq!(v["today"]["level"], "kept");
        assert_eq!(v["weeks"].as_array().unwrap().len(), 3);
        let v2 = plan(&PlanInputs { conn: &conn, days: &days, now: now + 3600, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["week"]["days"], v2["week"]["days"]);
    }

    #[test]
    fn a_test_result_calibrates_paces_and_goal() {
        let conn = Connection::open_in_memory().unwrap();
        let now = dn_of_key("2026-12-04").unwrap() * DAY + 8 * 3600;
        ensure_tables(&conn).unwrap();
        let mut st = PlanSettings::default();
        st.result = Some(RaceResult { distance_km: 6.0, time_s: 1800.0, date: "2026-12-03".into(), avg_hr: Some(168.0), kind: "test30".into() });
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
        let days = days_from("2026-11-15", 20, 72.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        let vd = v["fitness"]["vdot"].as_f64().unwrap();
        assert!((38.0..44.0).contains(&vd), "{vd}");
        assert_eq!(v["fitness"]["threshold_hr"], 168.0);
        assert!(v["goal"]["trajectory"].as_array().is_some_and(|t| !t.is_empty()));
        assert_eq!(v["predictions"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn strava_history_gives_a_provisional_level_a_ceiling_and_a_restart_volume() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_tables(&conn).unwrap();
        let mut st = PlanSettings::default();
        st.history = Some(json!({"source": "Strava", "current_vdot": 42.7, "current_range": [40.7, 44.7], "peak_vdot": 54.8, "recent_weekly_min": 66}));
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
        let now = dn_of_key("2026-12-01").unwrap() * DAY + 8 * 3600;
        let days = days_from("2026-11-12", 20, 72.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["fitness"]["vdot"], 42.7);
        assert_eq!(v["fitness"]["provisional"], true);
        assert_eq!(v["calibration"]["done"], false);
        // restart volume ~ 90 min (66 x 1.1, floor 90), not the default 130
        assert_eq!(v["week"]["target_min"], 90.0);
        // provisional until the test; the trajectory ends on the goal level (1:15 -> VDOT 58.9)
        assert_eq!(v["goal"]["feasibility"], "to_confirm");
        let t = v["goal"]["trajectory"].as_array().unwrap();
        assert!((t.last().unwrap()["vdot"].as_f64().unwrap() - 58.9).abs() < 0.2, "{}", t.last().unwrap());
        assert!((t.last().unwrap()["goal_s"].as_f64().unwrap() - 4500.0).abs() < 30.0);
        // fastest gains first: the first month asks more than a quarter of the gain... no more than half
        let g1 = t[0]["vdot"].as_f64().unwrap() - 42.7;
        assert!((2.0..8.0).contains(&g1), "{g1}");
        // paces pushed toward the trajectory, at most +2 VDOT above the measured level
        let tv = v["fitness"]["training_vdot"].as_f64().unwrap();
        assert!((42.7..=44.7).contains(&tv), "{tv}");
        // easy pace stays slower than the habitual 4'43
        assert!(v["zones"][1]["pace_fast"].as_f64().unwrap() > 283.0);
    }

    #[test]
    fn ambitious_weeks_add_runs_goal_pace_and_monthly_tests() {
        let s = PlanSettings::default();
        assert!(s.ambitious);
        let p = paces(Some(50.0), 170.0, 190.0, Some(260.0), 225.0);
        let ctx = |phase: &'static str, k: i64, recovery: bool| WeekCtx { phase, weeks_out: 5, k, recovery_week: recovery, target_min: 400.0, test_needed: false, first_week: false, ambitious: true, test_week: recovery };
        let mut s6 = s.clone();
        s6.runs_per_week = 6;
        let w = build_week(&s6, &ctx("specific", 0, false), &p);
        assert_eq!(w.iter().flatten().filter(|x| x.run).count(), 6);
        assert!(w.iter().flatten().any(|x| x.kind == "goal_pace"));
        let total: f64 = w.iter().flatten().filter(|x| x.run).map(|x| x.minutes).sum();
        assert!(total >= 330.0, "{total}");
        // recovery week = trajectory checkpoint: Thursday is the 30-min test
        let w = build_week(&s, &ctx("build", 3, true), &p);
        assert_eq!(w[3][0].kind, "test");
    }

    #[test]
    fn the_level_follows_the_sessions_and_decays_without_them() {
        let obs = |dn: i64, v: f64, w: f64| LevelObs { dn, value: v, weight: w, kind: "run", note: String::new() };
        // start 45 on day 0; three runs saying 48 move it most of the way up
        let (v, trace) = level_model(Some((0, 45.0)), &[obs(3, 48.0, 1.0), obs(6, 48.0, 1.0), obs(9, 48.0, 1.0)], 10);
        let v = v.unwrap();
        assert!((46.8..48.0).contains(&v), "{v}");
        assert_eq!(trace.len(), 4);
        // a race weighs more than a run
        let (r, _) = level_model(Some((0, 45.0)), &[obs(3, 50.0, 3.0)], 4);
        let (q, _) = level_model(Some((0, 45.0)), &[obs(3, 50.0, 1.0)], 4);
        assert!(r.unwrap() > q.unwrap());
        // 7 weeks without running: about -6 %
        let (d, _) = level_model(Some((0, 45.0)), &[], 49);
        assert!((42.0..42.6).contains(&d.unwrap()), "{d:?}");
    }

    #[test]
    fn heart_rate_speed_relation_gives_the_threshold_speed() {
        // speed rises 2 m/min per bpm: 200 m/min at 140 bpm -> 260 m/min at 170 bpm (LTHR)
        let mut t = vec![]; let mut p = vec![]; let mut h = vec![];
        for i in 0..200 {
            let hr = 130.0 + (i % 30) as f64;
            t.push(json!(i as f64 * 15.0)); h.push(json!(hr)); p.push(json!(60_000.0 / (200.0 + 2.0 * (hr - 140.0))));
        }
        let run = json!({"series": {"t": t, "pace": p, "hr": h}});
        let (v, conf, n) = hr_speed_level(&[&run, &run], 170.0, 50.0).unwrap();
        let expected = vo2_of_speed(260.0) / 0.88;
        assert!((v - expected).abs() < 1.0, "{v} vs {expected}");
        assert_eq!(conf, 1.0);
        assert_eq!(n, 2);
    }

    #[test]
    fn execution_compares_the_recorded_run_with_its_target() {
        let p = paces(Some(50.0), 170.0, 190.0, Some(260.0), 225.0);
        let planned = serde_json::to_value(threshold(&p, 1, 20.0)).unwrap();
        let band = (planned["steps"][1]["pace_lo"].as_f64().unwrap(), planned["steps"][1]["pace_hi"].as_f64().unwrap());
        let mk = |pace: f64| json!({"start": 0, "series": {"t": (0..180).map(|i| i*15).collect::<Vec<_>>(), "pace": (0..180).map(|i| if i < 60 || i >= 140 { json!(400.0) } else { json!(pace) }).collect::<Vec<_>>(), "hr": vec![json!(160); 180]}});
        let held = execution(&mk(0.5 * (band.0 + band.1)), &planned).unwrap();
        assert_eq!(held["verdict"], "held", "{held}");
        assert_eq!(held["in_pct"], 100.0);
        assert_eq!(held["work_min"], 20.0);
        let slow = execution(&mk(band.1 + 25.0), &planned).unwrap();
        assert_eq!(slow["verdict"], "too_slow");
        let fast = execution(&mk(band.0 - 25.0), &planned).unwrap();
        assert_eq!(fast["verdict"], "too_fast");
        // repetitions started 60 s late: the plan is aligned on the recorded pace, then judged
        let planned = serde_json::to_value(intervals(&p, 5, 3.0)).unwrap();
        let st = planned["steps"][1].clone();
        let (cycle, work) = (st["minutes"].as_f64().unwrap() * 60.0, st["work_min"].as_f64().unwrap() * 60.0);
        let target = 0.5 * (st["pace_lo"].as_f64().unwrap() + st["pace_hi"].as_f64().unwrap());
        let late = json!({"start": 0, "series": {"t": (0..240).map(|i| i * 15).collect::<Vec<_>>(), "hr": vec![json!(170); 240],
            "pace": (0..240).map(|i| {
                let e = (i * 15) as f64 - 18.0 * 60.0 - 60.0;
                json!(if e >= 0.0 && e < 5.0 * cycle && e.rem_euclid(cycle) < work { target } else { 420.0 })
            }).collect::<Vec<_>>()}});
        let e = execution(&late, &planned).unwrap();
        assert_eq!(e["shift_s"], 60.0, "{e}");
        assert_eq!(e["verdict"], "held", "{e}");
        // a slow key session yesterday is a response signal today
        let r = ReadinessInputs { early_warning: "none".into(), yesterday_key: Some((20.0, true)), ..Default::default() };
        assert_eq!(assess(&r).iter().find(|d| d.id == "response").unwrap().status, 1);
    }

    #[test]
    fn dimensions_drive_the_adaptation() {
        let p = paces(Some(40.0), 170.0, 190.0, Some(330.0), 225.0);
        let key = serde_json::to_value(intervals(&p, 6, 3.0)).unwrap();
        let base = ReadinessInputs { early_warning: "none".into(), ..Default::default() };
        // all green: unchanged
        let a = adapt_day(&[key.clone()], &assess(&base), &p, &base);
        assert_eq!(a.level, "go");
        assert_eq!(a.sessions[0]["kind"], "intervals");
        // HRV trend below its band: one intensity notch down (intervals -> threshold)
        let r = ReadinessInputs { hrv7_z: Some(-0.8), ..base.clone() };
        let a = adapt_day(&[key.clone()], &assess(&r), &p, &r);
        assert_eq!(a.sessions[0]["kind"], "threshold");
        assert_eq!(a.level, "modulated");
        // short night + load spike: fewer repetitions, never below 2
        let r = ReadinessInputs { asleep_min: Some(400.0), acwr: Some(1.6), ..base.clone() };
        let a = adapt_day(&[key.clone()], &assess(&r), &p, &r);
        let reps = a.sessions[0]["steps"][1]["reps"].as_u64().unwrap();
        assert!((2..6).contains(&reps), "{reps}");
        let ratio_only = ReadinessInputs { acwr: Some(1.8), ..base.clone() };
        // a low recovery score made of a short night stays a sleep matter, not a nervous-system red
        let short = ReadinessInputs { score: Some(20.0), asleep_min: Some(300.0), hrv_z: Some(0.2), rhr_z: Some(0.1), ..base.clone() };
        let d = assess(&short);
        assert_eq!(d.iter().find(|x| x.id == "autonomic").unwrap().status, 0);
        assert_eq!(d.iter().find(|x| x.id == "sleep").unwrap().status, 2);
        let both = ReadinessInputs { hrv_z: Some(-1.4), hrv7_z: Some(-1.2), rhr_z: Some(1.9), ..base.clone() };
        assert_eq!(assess(&both).iter().find(|x| x.id == "autonomic").unwrap().status, 2);
        // yesterday's session is judged once, in its own dimension, whatever the channel
        let st = |r: &ReadinessInputs, id: &str| assess(r).iter().find(|d| d.id == id).unwrap().status;
        let hot = ReadinessInputs { hr_response_yesterday: Some(6.0), ..base.clone() };
        assert_eq!(st(&hot, "response"), 1);
        assert_eq!(st(&hot, "autonomic"), 0);
        let felt = |rpe, easy| ReadinessInputs { rpe_yesterday: Some((rpe, easy)), ..base.clone() };
        assert_eq!(st(&felt(8.0, true), "response"), 1);
        assert_eq!(st(&felt(8.0, true), "energy"), 0);
        assert_eq!(st(&felt(8.0, false), "response"), 0);
        assert_eq!(st(&felt(9.0, false), "response"), 1);
        assert_eq!(st(&felt(9.0, false), "muscular"), 0);
        // a heart coming down slower than usual after yesterday's run is the heart channel, counted once
        let slow = ReadinessInputs { hrr_z_yesterday: Some(-2.0), hr_response_yesterday: Some(6.0), ..base.clone() };
        assert_eq!(st(&slow, "response"), 1);
        let slow_and_felt = ReadinessInputs { hrr_z_yesterday: Some(-2.0), rpe_yesterday: Some((8.0, true)), ..base.clone() };
        assert_eq!(st(&slow_and_felt, "response"), 2);
        // two channels agree (heart and perception): red
        let both = ReadinessInputs { hr_response_yesterday: Some(6.0), rpe_yesterday: Some((8.0, true)), ..base.clone() };
        assert_eq!(st(&both, "response"), 2);
        assert_eq!(assess(&ratio_only).iter().find(|d| d.id == "load").unwrap().status, 0);
        // heavy legs: intensity replaced by endurance, key session to move later
        let r = ReadinessInputs { legs: Some(1.0), ..base.clone() };
        let a = adapt_day(&[key.clone()], &assess(&r), &p, &r);
        assert_eq!(a.sessions[0]["kind"], "easy");
        assert!(a.reschedule.is_some());
        // illness: rest
        let r = ReadinessInputs { early_warning: "alert".into(), warning_signals: vec!["température".into()], ..base.clone() };
        let a = adapt_day(&[key], &assess(&r), &p, &r);
        assert_eq!(a.level, "rest");
        assert_eq!(a.sessions[0]["kind"], "rest");
    }

    #[test]
    fn correlated_signals_do_not_stack_and_green_days_add_work() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let key = serde_json::to_value(goal_reps(&p, 10)).unwrap();
        let reps = |a: &Adapted| a.sessions[0]["steps"][1]["reps"].as_u64().unwrap();
        let base = ReadinessInputs { early_warning: "none".into(), ..Default::default() };
        // nervous system amber alone: -20 %
        let auto = ReadinessInputs { hrv_z: Some(-1.2), ..base.clone() };
        assert_eq!(reps(&adapt_day(&[key.clone()], &assess(&auto), &p, &auto)), 8);
        // + a short night (same physiology): still -20 %, not -32 %
        let both = ReadinessInputs { asleep_min: Some(400.0), ..auto.clone() };
        let a = adapt_day(&[key.clone()], &assess(&both), &p, &both);
        assert_eq!(reps(&a), 8);
        assert!(a.changes.iter().any(|c| c.contains("déjà couvert")), "{:?}", a.changes);
        // heavy legs (another group) do add up
        let legs = ReadinessInputs { legs: Some(2.0), ..both.clone() };
        assert_eq!(reps(&adapt_day(&[key.clone()], &assess(&legs), &p, &legs)), 7);
        // in a recovery week the amber cut counts half
        let soft = ReadinessInputs { recovery_week: true, ..auto.clone() };
        assert_eq!(reps(&adapt_day(&[key.clone()], &assess(&soft), &p, &soft)), 9);
        // every dimension observed and green, HRV and form rising: one more repetition, applied
        let green = ReadinessInputs { hrv_z: Some(0.3), hrv7_z: Some(0.6), rhr_z: Some(-0.2), asleep_min: Some(470.0), legs: Some(4.0),
            energy: Some(4.0), acwr: Some(1.0), tsb_ratio: Some(0.1), ..base.clone() };
        let a = adapt_day(&[key.clone()], &assess(&green), &p, &green);
        assert_eq!(a.level, "boosted");
        assert_eq!(reps(&a), 11);
        assert!(a.boost.as_deref().is_some_and(|b| b.contains("VFC")), "{:?}", a.boost);
        // not in a recovery week, not on a load spike, not on adherence alone
        let isolated = ReadinessInputs { tsb_ratio: Some(0.0), ..green.clone() };
        assert_eq!(adapt_day(&[key.clone()], &assess(&isolated), &p, &isolated).level, "go");
        let r = ReadinessInputs { recovery_week: true, ..green.clone() };
        assert_eq!(adapt_day(&[key.clone()], &assess(&r), &p, &r).level, "go");
        let r = ReadinessInputs { acwr: Some(1.4), ..green.clone() };
        assert_ne!(adapt_day(&[key.clone()], &assess(&r), &p, &r).level, "boosted");
        let r = ReadinessInputs { hrv7_z: Some(0.2), yesterday_key_verdict: Some("held".into()), ..green.clone() };
        assert_eq!(adapt_day(&[key.clone()], &assess(&r), &p, &r).level, "go");
    }

    #[test]
    fn a_tired_week_becomes_a_recovery_week_and_stays_one() {
        let conn = Connection::open_in_memory().unwrap();
        // Monday 7 Dec 2026, base phase, week 0 of the plan (not a planned recovery week)
        let now = dn_of_key("2026-12-07").unwrap() * DAY + 8 * 3600;
        let days = days_from("2026-11-17", 20, 38.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["week"]["recovery_week"], true, "{}", v["week"]);
        assert!(v["week"]["deload_reason"].as_str().is_some_and(|r| r.contains("récupération moyenne")));
        // the decision is kept for the week (no flip-flop)
        let fresh = days_from("2026-11-17", 20, 80.0, json!({}), "none");
        let v2 = plan(&PlanInputs { conn: &conn, days: &fresh, now: now + DAY, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v2["week"]["recovery_week"], true);
        // a rested week is a normal one
        let conn = Connection::open_in_memory().unwrap();
        let v = plan(&PlanInputs { conn: &conn, days: &fresh, now, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["week"]["recovery_week"], false);
        assert!(v["week"]["deload_reason"].is_null());
    }

    fn with_duties(conn: &Connection, duties: &[(&str, &str)]) {
        ensure_tables(conn).unwrap();
        let st = PlanSettings { start_date: Some("2026-12-07".into()), duties: duties.iter().map(|(d, k)| Duty { date: d.to_string(), kind: k.to_string() }).collect(), ..Default::default() };
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
    }

    fn kinds(day: &Value) -> Vec<String> {
        day["sessions"].as_array().unwrap().iter().map(|x| x["kind"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn weekend_shifts_move_the_long_run_to_the_free_friday() {
        let conn = Connection::open_in_memory().unwrap();
        with_duties(&conn, &[("2027-02-05", "weekend_recovery"), ("2027-02-06", "weekend_day"), ("2027-02-07", "weekend_day")]);
        let now = dn_of_key("2027-02-01").unwrap() * DAY + 8 * 3600;
        let days = days_from("2027-01-12", 20, 65.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        let wk = v["week"]["days"].as_array().unwrap();
        // no session on the two shift days
        for d in [5, 6] {
            assert_eq!(kinds(&wk[d]), vec!["rest"], "{}", wk[d]);
            assert_eq!(wk[d]["duty"]["kind"], "weekend_day");
        }
        // the long run is on the free Friday, said moved from Sunday
        assert!(kinds(&wk[4]).contains(&"long".to_string()), "{}", wk[4]);
        assert_eq!(wk[4]["moved_from"], "dimanche");
        // still two key sessions (or the long run) in the week, never two hard days in a row
        let hard = |d: &Value| d["sessions"].as_array().unwrap().iter().any(|x| x["key"] == true || x["kind"] == "long");
        assert!(wk.windows(2).all(|w| !(hard(&w[0]) && hard(&w[1]))), "{:?}", wk.iter().map(kinds).collect::<Vec<_>>());
        assert!(!v["week"]["duty_notes"].as_array().unwrap().is_empty());
    }

    #[test]
    fn on_call_and_night_shift_keep_only_what_fits() {
        let conn = Connection::open_in_memory().unwrap();
        with_duties(&conn, &[("2027-01-25", "astreinte"), ("2027-01-26", "night"), ("2027-01-27", "recovery")]);
        let now = dn_of_key("2027-01-25").unwrap() * DAY + 6 * 3600;
        let days = days_from("2027-01-05", 20, 65.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        let wk = v["week"]["days"].as_array().unwrap();
        assert_eq!(kinds(&wk[0]), vec!["rest"]);
        assert_eq!(v["today"]["reason"], "Astreinte (8 h–21 h) : pas de séance aujourd'hui.");
        // night shift: no key session, at most a short easy run in the morning
        assert!(wk[1]["sessions"].as_array().unwrap().iter().all(|x| x["key"] != true && x["minutes"].as_f64().unwrap_or(0.0) <= 45.0), "{}", wk[1]);
        // the day after the night: a recovery run decided in the morning
        assert!(wk[2]["sessions"][0]["title"].as_str().unwrap().contains("sommeil de garde"), "{}", wk[2]);
        assert!(wk[2]["sessions"].as_array().unwrap().iter().all(|x| x["key"] != true));
    }

    #[test]
    fn race_week_with_a_night_shift_keeps_the_race_on_sunday() {
        let conn = Connection::open_in_memory().unwrap();
        with_duties(&conn, &[("2027-05-24", "astreinte"), ("2027-05-25", "night"), ("2027-05-26", "recovery")]);
        let now = dn_of_key("2027-05-24").unwrap() * DAY + 6 * 3600;
        let days = days_from("2027-05-04", 20, 65.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        let wk = v["week"]["days"].as_array().unwrap();
        assert_eq!(wk[6]["sessions"][0]["kind"], "race", "{}", wk[6]);
        assert!(wk[1]["sessions"].as_array().unwrap().iter().all(|x| x["key"] != true), "{}", wk[1]);
        // a free day of the rota is a plain rest day when nothing is planned, never "no session"
        assert!(wk[2]["sessions"].as_array().unwrap().iter().all(|x| x["key"] != true));
    }

    #[test]
    fn the_day_after_a_night_follows_the_sleep_of_the_shift() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let key = serde_json::to_value(goal_reps(&p, 10)).unwrap();
        let rec = serde_json::to_value(recovery_run(&p, 25.0)).unwrap();
        let base = ReadinessInputs { early_warning: "none".into(), ..Default::default() };
        let day = |slept: f64| { let r = ReadinessInputs { night_duty: Some((1, Some(slept))), ..base.clone() }; adapt_day(&[rec.clone()], &assess(&r), &p, &r) };
        assert_eq!(day(150.0).level, "rest");
        assert_eq!(day(240.0).sessions[0]["minutes"], 20.0);
        assert_eq!(day(400.0).sessions[0]["minutes"], 30.0);
        // two days after, a short sleep on duty trims the key session; with a low HRV (same cause) no stacking
        let reps = |r: &ReadinessInputs| adapt_day(&[key.clone()], &assess(r), &p, r).sessions[0]["steps"][1]["reps"].as_u64().unwrap();
        let after = ReadinessInputs { night_duty: Some((2, Some(150.0))), ..base.clone() };
        assert_eq!(reps(&after), 8);
        let after_low_hrv = ReadinessInputs { hrv_z: Some(-1.2), ..after.clone() };
        assert_eq!(reps(&after_low_hrv), 8);
        // a 12-hour day shift yesterday: -10 %
        let shift = ReadinessInputs { day_duty_yesterday: Some("Garde de jour de week-end".into()), ..base.clone() };
        assert_eq!(reps(&shift), 9);
    }

    #[test]
    fn a_moved_key_session_survives_the_next_days() {
        let conn = Connection::open_in_memory().unwrap();
        let now = dn_of_key("2026-12-03").unwrap() * DAY + 8 * 3600;
        let red = days_from("2026-11-14", 20, 60.0, json!({"hrv_7d": {"z": -1.8}}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &red, now, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["today"]["moved_to"], "samedi");
        // same morning again: the decision announced stays the same
        let again = plan(&PlanInputs { conn: &conn, days: &red, now: now + 600, off: 0, age: 30.0 }).unwrap();
        assert_eq!(again["today"]["sessions"], v["today"]["sessions"]);
        assert_eq!(again["week"]["days"][5]["sessions"][0]["title"], v["week"]["days"][5]["sessions"][0]["title"]);
        // the next day, with a green morning: the session is still on Saturday, Thursday shows what replaced it
        let green = days_from("2026-11-15", 20, 70.0, json!({}), "none");
        let v2 = plan(&PlanInputs { conn: &conn, days: &green, now: now + DAY, off: 0, age: 30.0 }).unwrap();
        let wk = v2["week"]["days"].as_array().unwrap();
        assert!(wk[5]["sessions"][0]["title"].as_str().unwrap().contains("reportée de jeudi"), "{}", wk[5]);
        assert_eq!(wk[5]["moved_from"], "jeudi");
        assert!(wk[3]["sessions"].as_array().unwrap().iter().all(|x| x["key"] != true), "{}", wk[3]);
        assert_eq!(wk[3]["moved_to"], "samedi");
    }

    #[test]
    fn stored_moves_replay_and_a_session_done_anyway_stays() {
        let mon = dn_of_key("2026-12-07").unwrap();
        let day = |sessions: Value| json!({"sessions": sessions});
        let key = json!({"title": "Seuil", "kind": "threshold", "key": true, "run": true, "minutes": 50});
        let easy = json!({"title": "Footing", "kind": "easy", "key": false, "run": true, "minutes": 40});
        let week = json!({"days": [day(json!([])), day(json!([key.clone()])), day(json!([])), day(json!([key.clone()])), day(json!([])), day(json!([easy.clone()])), day(json!([]))]});
        let moved = json!({"title": "Seuil (reportée de jeudi)", "kind": "threshold", "key": true, "run": true, "minutes": 50});
        let moves = vec![
            json!({"kind": "reschedule", "from": key_of(mon + 3), "to": key_of(mon + 5), "session": moved, "replacement": [easy.clone()]}),
            json!({"kind": "catchup", "from": key_of(mon + 1), "to": key_of(mon + 4), "session": key.clone()}),
        ];
        let mut w = week.clone();
        apply_moves(&mut w, mon, &moves, &Default::default());
        assert_eq!(w["days"][3]["sessions"][0]["kind"], "easy");
        assert_eq!(w["days"][3]["moved_to"], "samedi");
        assert_eq!(w["days"][5]["sessions"][0]["title"], "Seuil (reportée de jeudi)");
        assert_eq!(w["days"][4]["caught_up_from"], "mardi");
        assert_eq!(w["days"][1]["caught_up_on"], "vendredi");
        // Thursday was run hard anyway: the move is not replayed
        let mut done = std::collections::BTreeMap::new();
        done.insert(mon + 3, Actual { high_min: 20.0, ..Default::default() });
        let mut w = week.clone();
        apply_moves(&mut w, mon, &moves, &done);
        assert_eq!(w["days"][3]["sessions"][0]["kind"], "threshold");
        assert_eq!(w["days"][5]["sessions"][0]["kind"], "easy");
    }

    #[test]
    fn a_key_session_counts_by_its_work_not_by_its_minutes() {
        let key = json!([{"title": "Seuil", "kind": "threshold", "key": true, "run": true, "minutes": 50, "steps": []}]);
        let series = |n: usize| json!({"t": (0..n).map(|i| i * 15).collect::<Vec<_>>(), "pace": vec![json!(330); n], "hr": vec![json!(140); n]});
        let day = |runs: Value| json!({"status": "done", "sessions": key, "actual": {"runs": runs}});
        let mut week = json!({"summary": {"key_done": 3}, "days": [
            // 30 min of steady easy running recorded: the threshold work is measurably not there
            day(json!([{"id": "a", "minutes": 30, "series": series(120)}])),
            // a run without pace or heart rate: done, intensity unknown
            day(json!([{"id": "b", "minutes": 45}])),
        ]});
        let mut out = serde_json::Map::new();
        attach_executions(&mut week, &mut out);
        assert_eq!(week["days"][0]["key_quality"], "not_met");
        assert_eq!(week["days"][1]["key_quality"], "unknown");
        assert_eq!(week["summary"]["key_done"], 0);
        assert_eq!(week["summary"]["key_unverified"], 1);
    }

    fn work(x: &Value) -> f64 {
        x["steps"].as_array().unwrap().iter().filter_map(|st| st["work_min"].as_f64().map(|w| w * st["reps"].as_f64().unwrap_or(1.0))).sum()
    }

    #[test]
    fn reductions_reduce_and_boosts_stay_bounded() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let base = ReadinessInputs { early_warning: "none".into(), ..Default::default() };
        // a lower intensity notch keeps the work time (5 x 3 min VO2max -> 5 x 3 min threshold)
        let vo2 = serde_json::to_value(intervals(&p, 5, 3.0)).unwrap();
        let r = ReadinessInputs { hrv7_z: Some(-0.8), ..base.clone() };
        let a = adapt_day(&[vo2.clone()], &assess(&r), &p, &r);
        assert_eq!(a.sessions[0]["kind"], "threshold");
        assert!((work(&a.sessions[0]) - work(&vo2)).abs() < 1e-6, "{} vs {}", work(&a.sessions[0]), work(&vo2));
        // a green day on 2 x 25 min: each effort 10 % longer, not a third repetition (+50 %)
        let green = ReadinessInputs { hrv_z: Some(0.3), hrv7_z: Some(0.6), rhr_z: Some(-0.2), asleep_min: Some(470.0), legs: Some(4.0),
            energy: Some(4.0), acwr: Some(1.0), tsb_ratio: Some(0.1), ..base.clone() };
        let two = serde_json::to_value(threshold(&p, 2, 25.0)).unwrap();
        let a = adapt_day(&[two.clone()], &assess(&green), &p, &green);
        assert_eq!(a.level, "boosted");
        assert_eq!(a.sessions[0]["steps"][1]["reps"], 2);
        assert!((work(&a.sessions[0]) / work(&two) - 1.1).abs() < 0.01);
        // scaling a continuous block keeps its work time and its text consistent
        let cont = serde_json::to_value(threshold(&p, 1, 20.0)).unwrap();
        let x = scale(&cont, 0.8);
        assert_eq!(x["steps"][1]["minutes"], 16.0);
        assert_eq!(x["steps"][1]["work_min"], 16.0);
        assert!(x["summary"].as_str().unwrap().starts_with("16 min"), "{}", x["summary"]);
        assert!(x["km_est"].as_f64().unwrap() < cont["km_est"].as_f64().unwrap());
        // the distance counts the recoveries at a trot
        let all_fast: f64 = vo2["steps"].as_array().unwrap().iter().map(|st| {
            let pace = 0.5 * (st["pace_lo"].as_f64().unwrap() + st["pace_hi"].as_f64().unwrap());
            st["minutes"].as_f64().unwrap() * st["reps"].as_f64().unwrap() * 60.0 / pace
        }).sum();
        assert!(vo2["km_est"].as_f64().unwrap() < all_fast);
    }

    #[test]
    fn watch_applies_to_long_runs_and_easy_days_too() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let r = ReadinessInputs { early_warning: "watch".into(), ..Default::default() };
        for s in [long_run(&p, 110.0, 20.0), easy(&p, 60.0, "EF")] {
            let ad = adapt_day(&[json!(s)], &assess(&r), &p, &r);
            assert_eq!(ad.sessions[0]["kind"], "recovery");
            assert_eq!(ad.sessions[0]["minutes"], 20.0);
        }
    }

    #[test]
    fn an_illness_alert_outranks_the_day_after_a_night() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let rec = serde_json::to_value(recovery_run(&p, 25.0)).unwrap();
        let r = ReadinessInputs { early_warning: "alert".into(), warning_signals: vec!["température".into()], night_duty: Some((1, Some(420.0))), ..Default::default() };
        let a = adapt_day(&[rec.clone()], &assess(&r), &p, &r);
        assert_eq!(a.level, "rest");
        assert!(a.changes[0].starts_with("Santé"), "{:?}", a.changes);
        let r = ReadinessInputs { early_warning: "watch".into(), warning_signals: vec!["pouls".into(), "VFC".into()], night_duty: Some((1, Some(420.0))), ..Default::default() };
        assert_eq!(adapt_day(&[rec], &assess(&r), &p, &r).level, "rest");
    }

    #[test]
    fn race_week_follows_the_race_date_and_ends_with_recovery() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_tables(&conn).unwrap();
        // a Saturday race
        let st = PlanSettings { race_date: "2027-05-29".into(), start_date: Some("2026-12-07".into()), ..Default::default() };
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
        let now = dn_of_key("2027-05-24").unwrap() * DAY + 6 * 3600;
        let days = days_from("2027-05-04", 20, 65.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        let wk = v["week"]["days"].as_array().unwrap();
        assert_eq!(wk[5]["sessions"][0]["kind"], "race", "{}", wk[5]);
        assert_eq!(wk[4]["sessions"][0]["title"], "Déblocage");
        assert!(wk[6]["sessions"][0]["summary"].as_str().unwrap().contains("après la course"));
    }

    #[test]
    fn the_start_volume_is_fixed_and_the_hard_time_stays_in_its_envelope() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_tables(&conn).unwrap();
        let st = PlanSettings { start_date: Some("2026-12-07".into()), ..Default::default() };
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
        // specific phase (6 weeks before the race)
        let now = dn_of_key("2027-04-19").unwrap() * DAY + 6 * 3600;
        let days = days_from("2027-03-30", 20, 65.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        assert!(load_settings(&conn).unwrap().start_min.is_some());
        let dose = &v["week"]["dose"];
        assert!(dose["hard_pct"].as_f64().unwrap() <= 25.5, "{dose}");
        assert!(dose["hard_min"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn a_recent_race_sets_the_level_at_once() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_tables(&conn).unwrap();
        let st = PlanSettings { start_date: Some("2026-12-07".into()),
            result: Some(RaceResult { distance_km: 10.0, time_s: 37.0 * 60.0, date: "2027-01-10".into(), avg_hr: None, kind: "race".into() }), ..Default::default() };
        conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
        let now = dn_of_key("2027-01-14").unwrap() * DAY + 6 * 3600;
        let days = days_from("2026-12-25", 20, 65.0, json!({}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        let race = vdot_from_race(10_000.0, 37.0 * 60.0);
        assert!(v["fitness"]["vdot"].as_f64().unwrap() >= (race * 10.0).round() / 10.0 - 0.05, "{} vs {race}", v["fitness"]["vdot"]);
    }

    /// A finished run in the database: `prescription` started from the plan, 15-s series of pace and
    /// heart rate given by a function of the minute.
    fn insert_run(conn: &Connection, id: &str, start: i64, minutes: i64, prescription: Option<&Value>, f: &dyn Fn(f64) -> (f64, f64)) {
        crate::sport::ensure_tables(conn).unwrap();
        let n = (minutes * 4) as usize;
        let pts: Vec<(f64, f64)> = (0..n).map(|i| f(i as f64 / 4.0)).collect();
        let dist: f64 = pts.iter().map(|(p, _)| 15.0 * 1000.0 / p).sum();
        let summary = json!({"duration_min": minutes, "hr_mean": 150, "metrics": {
            "gps": {"available": true, "distance_m": dist, "moving_s": minutes * 60, "pace_s_km": minutes as f64 * 60.0 / (dist / 1000.0), "coverage_pct": 100},
            "hr": {"moving_mean": pts.iter().map(|x| x.1).sum::<f64>() / n as f64},
            "series": {"t": (0..n).map(|i| start + 15 * i as i64).collect::<Vec<_>>(), "pace": pts.iter().map(|x| x.0).collect::<Vec<_>>(), "hr": pts.iter().map(|x| x.1).collect::<Vec<_>>()}}});
        conn.execute("INSERT INTO sport_sessions (id, start_ts, end_ts, status, source, label_type, label_status, summary_json, engine_version, created_at, updated_at) VALUES (?1, ?2, ?3, 'ended', 'manual', 'course', 'manual', ?4, 'test', ?2, ?2)",
            params![id, start, start + minutes * 60, summary.to_string()]).unwrap();
        if let Some(p) = prescription {
            conn.execute("INSERT INTO sport_prescriptions VALUES (?1, ?2, ?3)", params![id, start, p.to_string()]).unwrap();
        }
    }

    #[test]
    fn the_heart_rate_of_the_efforts_says_how_hard_a_key_session_was() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let planned = serde_json::to_value(threshold(&p, 1, 20.0)).unwrap();
        let (lo, hi) = (planned["steps"][1]["pace_lo"].as_f64().unwrap(), planned["steps"][1]["pace_hi"].as_f64().unwrap());
        let hr_lo = planned["steps"][1]["hr_lo"].as_f64().unwrap();
        let mk = |hr: f64| json!({"start": 0, "series": {"t": (0..180).map(|i| i * 15).collect::<Vec<_>>(),
            "pace": (0..180).map(|i| if (60..140).contains(&i) { json!(0.5 * (lo + hi)) } else { json!(400.0) }).collect::<Vec<_>>(),
            "hr": (0..180).map(|i| if (60..140).contains(&i) { json!(hr) } else { json!(130.0) }).collect::<Vec<_>>()}});
        let easy = execution(&mk(hr_lo - 12.0), &planned).unwrap();
        assert_eq!(easy["cardio"], "easy", "{easy}");
        assert_eq!(easy["work_hr"], hr_lo - 12.0);
        let hard = execution(&mk(planned["steps"][1]["hr_hi"].as_f64().unwrap() + 8.0), &planned).unwrap();
        assert_eq!(hard["cardio"], "hard");
    }

    #[test]
    fn a_key_session_can_lift_level_but_cannot_replace_missing_load_and_drift() {
        let setup = |work_hr: f64| -> Value {
            let conn = Connection::open_in_memory().unwrap();
            ensure_tables(&conn).unwrap();
            let st = PlanSettings { start_date: Some("2027-01-04".into()), start_min: Some(100.0), ..Default::default() };
            conn.execute("INSERT OR REPLACE INTO training_state (key, value) VALUES ('settings', ?1)", [serde_json::to_string(&st).unwrap()]).unwrap();
            // last week, as planned: 100 min, stored
            store_week(&conn, "2027-01-04", &json!({"target_min": 100.0, "load_target": 100.0, "recovery_week": false, "days": []}), 0).unwrap();
            let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
            let mut key = serde_json::to_value(threshold(&p, 2, 15.0)).unwrap();
            key["key"] = json!(true);
            let (lo, hi) = (key["steps"][1]["pace_lo"].as_f64().unwrap(), key["steps"][1]["pace_hi"].as_f64().unwrap());
            // Tuesday: 15 min warm-up, 2 x (15 min at threshold pace + 2 min trot), 10 min cool-down
            let t0 = dn_of_key("2027-01-05").unwrap() * DAY + 18 * 3600;
            insert_run(&conn, "key", t0, 59, Some(&key), &|m| {
                let e = m - 15.0;
                if e >= 0.0 && e < 34.0 && e.rem_euclid(17.0) < 15.0 { (0.5 * (lo + hi), work_hr) } else { (360.0, 135.0) }
            });
            // Thursday and Saturday: easy runs
            insert_run(&conn, "e1", t0 + 2 * DAY, 25, None, &|_| (360.0, 135.0));
            insert_run(&conn, "e2", t0 + 4 * DAY, 25, None, &|_| (360.0, 135.0));
            let now = dn_of_key("2027-01-11").unwrap() * DAY + 6 * 3600;
            let days = days_from("2026-12-22", 20, 70.0, json!({}), "none");
            plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap()
        };
        let easy = setup(140.0);
        let expected = setup(168.0);
        // the level read on the work blocks: the low heart rate at that pace says a higher level
        assert!(easy["fitness"]["vdot"].as_f64().unwrap() > expected["fitness"]["vdot"].as_f64().unwrap() + 1.0,
            "{} vs {}", easy["fitness"]["vdot"], expected["fitness"]["vdot"]);
        assert!(easy["fitness"]["trace"].to_string().contains("pouls sous la cible"));
        // Neither a long-run comparison nor a calibrated load is available.
        assert_eq!(easy["week"]["load_target"], 110.0, "{}", easy["week"]["volume_note"]);
        assert_eq!(expected["week"]["load_target"], 110.0);
    }

    #[test]
    fn red_morning_moves_the_key_session_later_in_the_week() {
        let conn = Connection::open_in_memory().unwrap();
        // Thursday 3 Dec 2026: the test day of the first week
        let now = dn_of_key("2026-12-03").unwrap() * DAY + 8 * 3600;
        let days = days_from("2026-11-14", 20, 60.0, json!({"hrv_7d": {"z": -1.8}}), "none");
        let v = plan(&PlanInputs { conn: &conn, days: &days, now, off: 0, age: 30.0 }).unwrap();
        assert_eq!(v["today"]["level"], "easy");
        assert_eq!(v["today"]["sessions"][0]["kind"], "easy");
        assert_eq!(v["today"]["moved_to"], "samedi");
        assert_eq!(v["week"]["days"][5]["sessions"][0]["kind"], "fartlek");
        let d = v["today"]["dimensions"].as_array().unwrap().iter().find(|d| d["id"] == "autonomic").unwrap().clone();
        assert_eq!(d["status"], 2);
    }
}
