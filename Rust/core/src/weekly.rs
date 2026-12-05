//! Weekly summary (Saturday -> Friday), shown in Indicateurs and sent as a notification every
//! Friday evening: sessions by type, energy, steps, sleep, recovery, HRV, resting HR, strain, and
//! the change from the previous week. Inputs: the daily analysis the app already holds
//! (`whoop_lab.analyze` result: days with night / day / indices) and `sport_sessions`.
//! Nothing is estimated for missing days: averages are over the days that have the value, and
//! the number of days is reported with each.

use crate::GooseResult;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const ALGORITHM_VERSION: &str = "weekly-2";
/// sleep need used across the app (training readiness, smart wake)
const SLEEP_NEED_MIN: f64 = 480.0;
const DAY: i64 = 86_400;
/// a day counts for calories and steps only when the strap was worn most of it (today: so far)
pub(crate) const MIN_COVERAGE_H: f64 = 12.0;

#[derive(Debug, Deserialize)]
pub struct SummaryArgs {
    pub database_path: String,
    /// `whoop_lab.analyze` result (days: [{date, night, day, indices}])
    #[serde(default)]
    pub analysis: Value,
    pub utc_offset_seconds: i64,
    #[serde(default)]
    pub now_unix: Option<i64>,
    /// 0 = the week ending this Friday (Mon-Fri) or last Friday (Sat / Sun); 1 = the one before...
    #[serde(default)]
    pub weeks_back: i64,
}

/// [start, end) local day numbers (days since 1970-01-01) of the Saturday -> Friday week, and
/// whether it is over.
pub fn week_bounds(now: i64, off: i64, weeks_back: i64) -> (i64, i64, bool) {
    let today = (now + off).div_euclid(DAY);
    // Monday = 0 ... Friday = 4, Saturday = 5, Sunday = 6 (1970-01-01 was a Thursday)
    let wd = (today + 3).rem_euclid(7);
    let end = if wd <= 4 { today + (4 - wd) + 1 } else { today - (wd - 5) } - 7 * weeks_back;
    (end - 7, end, (now + off).div_euclid(DAY) >= end)
}

pub fn date_key(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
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

const MONTHS: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];

fn label(start: i64, end: i64) -> String {
    let (_, m1, d1) = civil_from_days(start);
    let (_, m2, d2) = civil_from_days(end - 1);
    if m1 == m2 {
        format!("{d1} – {d2} {}", MONTHS[(m2 - 1) as usize])
    } else {
        format!("{d1} {} – {d2} {}", MONTHS[(m1 - 1) as usize], MONTHS[(m2 - 1) as usize])
    }
}

#[derive(Debug, Default, Clone)]
struct Acc {
    sum: f64,
    n: usize,
}

impl Acc {
    fn add(&mut self, v: Option<f64>) {
        if let Some(v) = v.filter(|v| v.is_finite()) {
            self.sum += v;
            self.n += 1;
        }
    }
    fn mean(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / self.n as f64)
    }
    fn total(&self) -> Option<f64> {
        (self.n > 0).then_some(self.sum)
    }
}

fn r(v: Option<f64>, d: i32) -> Value {
    v.map_or(Value::Null, |v| {
        let f = 10f64.powi(d);
        json!((v * f).round() / f)
    })
}

#[derive(Debug, Clone)]
struct Session {
    id: String,
    kind: String,
    start: i64,
    minutes: f64,
    reps: Option<f64>,
    /// runs: distance (GPS, estimate, or the treadmill's figures)
    km: Option<f64>,
    /// a treadmill run without the machine's figures
    indoor_unknown: bool,
}

fn sessions(conn: &Connection, from: i64, to: i64) -> GooseResult<Vec<Session>> {
    let exists: bool = conn.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name='sport_sessions'", [], |_| Ok(true)).optional()?.unwrap_or(false);
    if !exists {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare(
        "SELECT COALESCE(label_type, predicted_type, 'séance'), start_ts, COALESCE(end_ts, start_ts), summary_json, id FROM sport_sessions
         WHERE start_ts >= ?1 AND start_ts < ?2 AND status != 'discarded' AND status != 'active' AND label_status != 'rejected' ORDER BY start_ts",
    )?;
    let rows = st.query_map(params![from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, String>(4)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (kind, s, e, summary, id) = row?;
        if kind == "aucune" {
            continue;
        }
        let summary: Value = summary.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or(Value::Null);
        let minutes = summary["duration_min"].as_f64().unwrap_or((e - s) as f64 / 60.0);
        let m = &summary["metrics"]["gps"];
        let km = m["distance_est_m"].as_f64().or(m["distance_m"].as_f64()).or(summary["gps"]["distance_m"].as_f64()).map(|v| v / 1000.0);
        let indoor_unknown = summary["indoor"].is_string() && summary["machine"].is_null();
        out.push(Session { id, kind, start: s, minutes, reps: summary["reps"].as_f64(), km: if indoor_unknown { None } else { km }, indoor_unknown });
    }
    Ok(out)
}

/// Metrics of one week from the analysis days and the sessions.
fn week(days: &BTreeMap<String, &Value>, sess: &[Session], start: i64, end: i64, today: i64) -> Value {
    let (mut total, mut active, mut steps, mut strain) = (Acc::default(), Acc::default(), Acc::default(), Acc::default());
    let (mut sleep, mut rec, mut hrv, mut rhr) = (Acc::default(), Acc::default(), Acc::default(), Acc::default());
    let mut best: Option<(String, f64)> = None;
    for d in start..end.min(today + 1) {
        let Some(v) = days.get(&date_key(d)) else { continue };
        let day = &v["day"];
        let worn = day["coverage_h"].as_f64().unwrap_or(0.0);
        if worn >= MIN_COVERAGE_H || (d == today && worn > 0.0) {
            total.add(day["energy"]["total_kcal"].as_f64());
            active.add(day["energy"]["active_kcal"].as_f64());
            steps.add(day["steps"].as_f64());
            if let Some(a) = day["energy"]["active_kcal"].as_f64() {
                if best.as_ref().is_none_or(|b| a > b.1) {
                    best = Some((date_key(d), a));
                }
            }
        }
        if worn >= MIN_COVERAGE_H { strain.add(day["strain_pct"].as_f64()); }
        let n = &v["night"];
        if n["available"] == true {
            if n["sleep_duration_status"] != "INCOMPLETE_LOWER_BOUND" { sleep.add(n["asleep_min"].as_f64()); }
            hrv.add(n["hrv_night"]["rmssd_ms"].as_f64());
            rhr.add(n["resting_hr_bpm"].as_f64());
        }
        rec.add(v["indices"]["recovery"]["score"].as_f64());
    }
    let mut by: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    let mut n_sessions = 0;
    let mut minutes = 0.0;
    let mut reps = 0.0;
    for s in sess {
        n_sessions += 1;
        minutes += s.minutes;
        reps += s.reps.unwrap_or(0.0);
        let e = by.entry(s.kind.clone()).or_default();
        e.0 += 1;
        e.1 += s.minutes;
    }
    let mut types: Vec<Value> = by.iter().map(|(k, (c, m))| json!({"type": k, "count": c, "minutes": m.round()})).collect();
    types.sort_by(|a, b| b["minutes"].as_f64().partial_cmp(&a["minutes"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    json!({
        "sessions": {"count": n_sessions, "minutes": minutes.round(), "by_type": types, "reps": if reps > 0.0 { json!(reps) } else { Value::Null }},
        "energy": {"total_kcal": r(total.total(), 0), "active_kcal": r(active.total(), 0), "per_day_kcal": r(total.mean(), 0), "days": total.n,
                   "best_day": best.map(|b| json!({"date": b.0, "active_kcal": b.1.round()}))},
        "steps": {"total": r(steps.total(), 0), "per_day": r(steps.mean(), 0), "days": steps.n},
        "sleep": {"mean_min": r(sleep.mean(), 0), "nights": sleep.n},
        "recovery": {"mean": r(rec.mean(), 0), "days": rec.n},
        "hrv": {"mean_ms": r(hrv.mean(), 1), "nights": hrv.n},
        "resting_hr": {"mean_bpm": r(rhr.mean(), 1), "nights": rhr.n},
        "strain": {"mean_pct": r(strain.mean(), 0), "days": strain.n},
    })
}

fn dur(min: f64) -> String {
    let m = min.round() as i64;
    if m >= 60 {
        format!("{} h {:02}", m / 60, m % 60)
    } else {
        format!("{m} min")
    }
}

fn thousands(v: f64) -> String {
    let n = v.round() as i64;
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn kind_label(k: &str) -> String {
    match k {
        "musculation" => "muscu".into(),
        "course" => "course".into(),
        "tennis" => "tennis".into(),
        "sauna" => "sauna".into(),
        "velo" | "vélo" => "vélo".into(),
        other => other.to_string(),
    }
}

/// Notification text (title, body): sessions first, then energy, sleep, recovery, with the change
/// from the previous week where both are known.
fn text(cur: &Value, prev: &Value, lbl: &str) -> (String, String) {
    let n = cur["sessions"]["count"].as_i64().unwrap_or(0);
    let pn = prev["sessions"]["count"].as_i64().unwrap_or(0);
    let mut lines: Vec<String> = Vec::new();
    if n == 0 {
        lines.push("Aucune séance enregistrée".into());
    } else {
        let types: Vec<String> = cur["sessions"]["by_type"].as_array().into_iter().flatten().map(|t| format!("{} {}", t["count"], kind_label(t["type"].as_str().unwrap_or("")))).collect();
        let diff = n - pn;
        let cmp = if diff > 0 { format!(" (+{diff})") } else if diff < 0 { format!(" ({diff})") } else { String::new() };
        lines.push(format!("{n} séance{}{cmp} · {} · {}", if n > 1 { "s" } else { "" }, dur(cur["sessions"]["minutes"].as_f64().unwrap_or(0.0)), types.join(", ")));
    }
    if let Some(t) = cur["energy"]["total_kcal"].as_f64() {
        let a = cur["energy"]["active_kcal"].as_f64().map(|a| format!(" dont {} actives", thousands(a))).unwrap_or_default();
        lines.push(format!("{} kcal{a}", thousands(t)));
    }
    let mut tail: Vec<String> = Vec::new();
    if let Some(s) = cur["sleep"]["mean_min"].as_f64() {
        tail.push(format!("sommeil {} / nuit", dur(s)));
    }
    if let Some(rv) = cur["recovery"]["mean"].as_f64() {
        let d = prev["recovery"]["mean"].as_f64().map(|p| rv - p).filter(|d| d.abs() >= 3.0).map(|d| format!(" ({:+.0})", d)).unwrap_or_default();
        tail.push(format!("récup {rv:.0}{d}"));
    }
    if let Some(st) = cur["steps"]["per_day"].as_f64() {
        tail.push(format!("{} pas / jour", thousands(st)));
    }
    if !tail.is_empty() {
        let mut t = tail.join(" · ");
        if let Some(c) = t.get(0..1) {
            t = c.to_uppercase() + &t[1..];
        }
        lines.push(t);
    }
    (format!("Ta semaine · {lbl}"), lines.join("\n"))
}

pub fn summary(args: &SummaryArgs) -> GooseResult<Value> {
    let now = args.now_unix.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0));
    let off = args.utc_offset_seconds;
    let (start, end, complete) = week_bounds(now, off, args.weeks_back.max(0));
    let today = (now + off).div_euclid(DAY);
    let days: BTreeMap<String, &Value> = args.analysis["days"].as_array().into_iter().flatten().filter_map(|d| d["date"].as_str().map(|k| (k.to_string(), d))).collect();
    let conn = if std::path::Path::new(&args.database_path).exists() { Some(Connection::open(&args.database_path)?) } else { None };
    let load = |a: i64, b: i64| -> GooseResult<Vec<Session>> {
        match &conn {
            Some(c) => sessions(c, a * DAY - off, b * DAY - off),
            None => Ok(Vec::new()),
        }
    };
    let cur_s = load(start, end)?;
    let prev_s = load(start - 7, start)?;
    let cur = week(&days, &cur_s, start, end, today);
    let prev = week(&days, &prev_s, start - 7, start, today);
    let lbl = label(start, end);
    let (title, mut body) = text(&cur, &prev, &lbl);
    let rv = review(&Ctx { cur: &cur, prev: &prev, days: &days, start, end, today, sess: &cur_s, prev_sess: &prev_s, analysis: &args.analysis });
    if let Some(n) = rv["next_week"]["headline"].as_str() {
        body.push_str(&format!("\n→ {n}"));
    }
    // Friday 19:00 local: when the notification is due
    let notify_at = (end - 1) * DAY - off + 19 * 3600;
    Ok(json!({
        "algorithm_version": ALGORITHM_VERSION,
        "week": {"start": date_key(start), "end": date_key(end - 1), "label": lbl, "complete": complete, "start_ts": start * DAY - off, "end_ts": end * DAY - off},
        "current": cur,
        "previous": prev,
        "sessions": cur_s.iter().map(|s| json!({"type": s.kind, "start_ts": s.start, "minutes": s.minutes.round(), "km": r(s.km, 2)})).collect::<Vec<_>>(),
        "review": rv,
        "notification": {"title": title, "body": body, "at": notify_at, "id": format!("weekly-{}", date_key(end - 1))},
    }))
}

// ------------------------------------------------------------------ conclusions

struct Ctx<'a> {
    cur: &'a Value,
    prev: &'a Value,
    days: &'a BTreeMap<String, &'a Value>,
    start: i64,
    end: i64,
    today: i64,
    sess: &'a [Session],
    prev_sess: &'a [Session],
    /// the whole daily analysis: `training` is the plan (training_plan.rs) computed with it
    analysis: &'a Value,
}

/// 4.27 -> "4,3" (French decimal comma)
fn fr(v: f64, d: usize) -> String {
    format!("{v:.d$}").replace('.', ",")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// Conclusions of the week from the athlete's own data: training (sessions, plan followed, how the
/// runs were executed, level), recovery (score, HRV and resting heart rate against the personal
/// baselines) and sleep (duration against the 8 h need, debt, regularity); then how the plan
/// changes next week and why, and at most four pieces of advice, most important first. Every
/// sentence is backed by a figure of the week; nothing is said about what was not measured.
fn review(c: &Ctx) -> Value {
    let t = &c.analysis["training"];
    let mut sport: Vec<String> = Vec::new();
    let mut recovery: Vec<String> = Vec::new();
    let mut sleep: Vec<String> = Vec::new();
    let mut advice: Vec<(u8, String)> = Vec::new();

    // ---- training
    let runs: Vec<&Session> = c.sess.iter().filter(|s| s.kind == "course").collect();
    let prev_runs = c.prev_sess.iter().filter(|s| s.kind == "course").count();
    let count = |k: &str| c.sess.iter().filter(|s| s.kind == k).count();
    let km: f64 = runs.iter().filter_map(|s| s.km).sum();
    let run_min: f64 = runs.iter().map(|s| s.minutes).sum();
    let prev_km: f64 = c.prev_sess.iter().filter(|s| s.kind == "course").filter_map(|s| s.km).sum();
    if runs.is_empty() {
        sport.push("Aucune course enregistrée cette semaine.".into());
    } else {
        let d = if prev_runs > 0 && prev_km > 0.5 { format!(" ({:+.0} % vs la semaine d'avant)", 100.0 * (km - prev_km) / prev_km) } else { String::new() };
        sport.push(format!("{} · {} km · {} de course{d}.", plural(runs.len(), "sortie", "sorties"), fr(km, 1), dur(run_min)));
    }
    let others: Vec<String> = [("musculation", "renforcement", "renforcements"), ("tennis", "tennis", "tennis"), ("sauna", "sauna", "saunas")]
        .iter().filter(|(k, _, _)| count(k) > 0).map(|(k, one, many)| plural(count(k), one, many)).collect();
    if !others.is_empty() {
        sport.push(format!("En plus : {}.", others.join(", ")));
    }
    let ws = &t["week"]["summary"];
    if let (Some(done), Some(planned)) = (ws["done_run_min"].as_f64(), ws["planned_run_min"].as_f64()) {
        if planned > 0.0 {
            let keys = match (ws["key_done"].as_i64(), ws["key_planned"].as_i64()) { (Some(a), Some(b)) if b > 0 => format!(", {a}/{b} séances clés"), _ => String::new() };
            sport.push(format!("Plan de la semaine suivi à {:.0} % ({:.0} / {:.0} min de course{keys}).", 100.0 * done / planned, done, planned));
        }
    }
    // how the runs were executed against their prescription
    let ex = &t["executions"];
    let mine: Vec<&Value> = c.sess.iter().filter_map(|s| ex.get(&s.id)).collect();
    let fast: Vec<&&Value> = mine.iter().filter(|e| e["verdict"] == "too_fast").collect();
    let easy_fast: Vec<&&Value> = fast.iter().filter(|e| e["key"] != true).copied().collect();
    if !mine.is_empty() {
        if fast.is_empty() {
            sport.push(format!("Allures respectées sur les {} séances du plan.", mine.len()));
        } else {
            // the easy runs first: an easy run gone fast is what costs recovery
            let pool: &Vec<&&Value> = if easy_fast.is_empty() { &fast } else { &easy_fast };
            let worst = pool.iter().max_by(|a, b| a["fast_pct"].as_f64().partial_cmp(&b["fast_pct"].as_f64()).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
            let hr = match (worst["work_hr"].as_f64(), worst["hr_band"][1].as_f64()) { (Some(h), Some(hi)) => format!(", pouls {h:.0} pour un plafond de {hi:.0}"), _ => String::new() };
            sport.push(format!("{} sur {} courue{} trop vite ({} : {:.0} % du temps au-dessus de la cible{hr}).",
                plural(fast.len(), "séance", "séances"), mine.len(), if fast.len() > 1 { "s" } else { "" }, worst["session"].as_str().unwrap_or("séance").to_lowercase(), worst["fast_pct"].as_f64().unwrap_or(0.0)));
        }
    }
    if let Some(high) = ws["intensity"]["high_pct"].as_f64() {
        if high > 25.0 && run_min >= 40.0 {
            sport.push(format!("{high:.0} % du temps de course en zone haute : beaucoup pour une phase de {}.", t["week"]["phase_name"].as_str().unwrap_or("préparation").to_lowercase()));
            advice.push((2, "Courir lentement les jours faciles : c'est là que se construit l'endurance du 20 km. Fie-toi au plafond de pouls, pas à l'allure.".into()));
        }
    }
    if !easy_fast.is_empty() && !advice.iter().any(|a| a.0 == 2) {
        let cap = easy_fast.iter().filter_map(|e| e["hr_band"][1].as_f64()).fold(f64::NAN, f64::min);
        advice.push((2, if cap.is_finite() { format!("Footings sous {cap:.0} bpm, même si l'allure paraît lente : un footing trop rapide fatigue sans faire progresser plus.") } else { "Footings vraiment faciles : un footing trop rapide fatigue sans faire progresser plus.".into() }));
    }
    // level over the week (the plan's VDOT trace)
    let wk = |date: &str| -> bool { (date_key(c.start).as_str()..=date_key(c.end - 1).as_str()).contains(&date) };
    let trace: Vec<&Value> = t["fitness"]["trace"].as_array().into_iter().flatten().filter(|p| p["date"].as_str().is_some_and(wk)).collect();
    let before = t["fitness"]["trace"].as_array().into_iter().flatten().filter(|p| p["date"].as_str().is_some_and(|d| d < date_key(c.start).as_str())).next_back();
    if let Some(v1) = trace.last().and_then(|p| p["vdot"].as_f64()) {
        let v0 = before.and_then(|p| p["vdot"].as_f64()).or(trace.first().and_then(|p| p["vdot"].as_f64())).unwrap_or(v1);
        let pred = t["predictions"].as_array().into_iter().flatten().find(|p| p["name"] == "20 km").and_then(|p| p["time_s"].as_f64());
        let p = pred.map(|s| format!(", 20 km estimé en {}", hms(s))).unwrap_or_default();
        let trend = if v1 - v0 >= 0.5 { "en hausse" } else if v0 - v1 >= 0.5 { "en baisse" } else { "stable" };
        sport.push(format!("Niveau {trend} : VDOT {} → {}{p}.", fr(v0, 1), fr(v1, 1)));
    }
    let load = &t["load"];
    if let Some(days) = load["consecutive_load_days"].as_i64().filter(|d| *d >= 10) {
        sport.push(format!("{days} jours d'affilée avec de la charge, sans vrai jour off."));
        advice.push((3, "Un vrai jour off par semaine (marche seulement) : c'est pendant le repos que l'organisme s'adapte.".into()));
    }
    if runs.iter().any(|s| s.indoor_unknown) {
        advice.push((5, "Course sur tapis sans les chiffres de la machine : ajoute la photo de l'écran pour qu'elle compte dans ton niveau.".into()));
    }

    // ---- recovery
    let days_in = |f: &dyn Fn(&Value) -> Option<f64>| -> Vec<f64> {
        (c.start..c.end.min(c.today + 1)).filter_map(|d| c.days.get(&date_key(d)).and_then(|v| f(v))).collect()
    };
    let bands: Vec<String> = (c.start..c.end.min(c.today + 1)).filter_map(|d| c.days.get(&date_key(d)).and_then(|v| v["indices"]["recovery"]["band"].as_str().map(String::from))).collect();
    if let Some(rm) = c.cur["recovery"]["mean"].as_f64() {
        let d = c.prev["recovery"]["mean"].as_f64().map(|p| format!(" ({:+.0} vs la semaine d'avant)", rm - p)).unwrap_or_default();
        let n = |b: &str| bands.iter().filter(|x| x.as_str() == b).count();
        let split = if bands.is_empty() { String::new() } else { format!(" : {} vert{}, {} jaune{}, {} rouge{}", n("green"), if n("green") > 1 { "s" } else { "" }, n("yellow"), if n("yellow") > 1 { "s" } else { "" }, n("red"), if n("red") > 1 { "s" } else { "" }) };
        recovery.push(format!("Récupération moyenne {rm:.0}/100{d}{split}."));
    }
    // personal baselines of the last night of the week
    let last_night = (c.start..c.end.min(c.today + 1)).rev().filter_map(|d| c.days.get(&date_key(d))).find(|v| v["night"]["available"] == true);
    let base = |k: &str| last_night.and_then(|v| v["night"]["baselines"][k]["baseline"].as_f64());
    let hrv = c.cur["hrv"]["mean_ms"].as_f64();
    let rhr = c.cur["resting_hr"]["mean_bpm"].as_f64();
    let mut strained = 0;
    if let (Some(h), Some(b)) = (hrv, base("hrv_rmssd")) {
        let pct = 100.0 * (h - b) / b;
        if pct <= -5.0 { strained += 1; }
        recovery.push(format!("VFC nocturne {} ms, {} ta normale ({b:.0} ms).", fr(h, 0), if pct.abs() < 5.0 { "dans".to_string() } else if pct < 0.0 { format!("{:.0} % sous", -pct) } else { format!("{pct:.0} % au-dessus de") }));
    }
    if let (Some(h), Some(b)) = (rhr, base("resting_hr")) {
        if h - b >= 2.0 { strained += 1; }
        recovery.push(format!("Pouls de repos {} bpm (normale {}).", fr(h, 1), fr(b, 1)));
    }
    let conclusion = match strained {
        2 => "VFC basse et pouls de repos haut ensemble : l'organisme n'a pas fini d'absorber la charge.",
        1 => "Un signal de fatigue sur deux : charge encaissée, mais sans marge.",
        _ if hrv.is_some() => "Les marqueurs nocturnes sont dans ta normale : la charge est bien absorbée.",
        _ => "",
    };
    if !conclusion.is_empty() { recovery.push(conclusion.into()); }
    if strained >= 1 {
        advice.push((1, "Les matins où la VFC reste basse, le plan raccourcit la séance : suis-le, et garde l'intensité pour les jours au vert.".into()));
    }

    // ---- sleep
    let asleep = days_in(&|v| (v["night"]["available"] == true && v["night"]["sleep_duration_status"] != "INCOMPLETE_LOWER_BOUND").then(|| v["night"]["asleep_min"].as_f64()).flatten());
    if !asleep.is_empty() {
        let mean = asleep.iter().sum::<f64>() / asleep.len() as f64;
        let debt: f64 = asleep.iter().map(|m| (SLEEP_NEED_MIN - m).max(0.0)).sum::<f64>() / 60.0;
        let short = asleep.iter().filter(|m| **m < 360.0).count();
        let d = c.prev["sleep"]["mean_min"].as_f64().map(|p| format!(" ({:+.0} min vs la semaine d'avant)", mean - p)).unwrap_or_default();
        sleep.push(format!("{} de sommeil en moyenne sur {}{d}.", dur(mean), plural(asleep.len(), "nuit", "nuits")));
        if debt >= 1.0 {
            sleep.push(format!("Dette de {} h sur la semaine par rapport à 8 h par nuit{}.", fr(debt, 0), if short > 0 { format!(", dont {} sous 6 h", plural(short, "nuit", "nuits")) } else { String::new() }));
        }
        if debt >= 5.0 {
            advice.push((0, "Priorité au sommeil : 30 à 45 min plus tôt au lit, surtout la veille des séances clés et après les gardes. C'est le levier de récupération le plus fort.".into()));
        }
    }
    let eff = days_in(&|v| (v["night"]["available"] == true).then(|| v["night"]["efficiency_pct"].as_f64()).flatten());
    if !eff.is_empty() {
        let e = eff.iter().sum::<f64>() / eff.len() as f64;
        sleep.push(format!("Efficacité {e:.0} % : {}.", if e >= 90.0 { "sommeil continu, peu d'éveils" } else if e >= 85.0 { "correcte" } else { "beaucoup de temps éveillé au lit" }));
    }
    if let Some(sd) = c.analysis["sleep_regularity"]["wake_sd_min"].as_f64() {
        if sd >= 45.0 {
            sleep.push(format!("Heures de lever très variables (écart type {}), en partie liées aux gardes.", dur(sd)));
            if !advice.iter().any(|a| a.0 == 0) {
                advice.push((4, "Hors gardes, garde une heure de lever fixe (± 30 min), même le week-end : l'horloge interne règle la qualité du sommeil.".into()));
            }
        }
    }

    // ---- next week
    let nw = &t["next_week"];
    let mut next: Vec<String> = Vec::new();
    let mut headline: Option<String> = None;
    if nw.is_object() {
        let planned = nw["dose"]["run_min"].as_f64().or(nw["summary"]["planned_run_min"].as_f64()).unwrap_or(0.0);
        let this = t["week"]["dose"]["run_min"].as_f64().or(ws["planned_run_min"].as_f64()).unwrap_or(0.0);
        let phase = nw["phase_name"].as_str().unwrap_or("");
        let weeks_out = nw["weeks_out"].as_i64();
        let change = if this > 0.0 { 100.0 * (planned - this) / this } else { 0.0 };
        let keys = nw["summary"]["key_planned"].as_i64().unwrap_or(0);
        let hard = nw["dose"]["hard_min"].as_f64();
        let kind = if nw["recovery_week"] == true { "semaine allégée".to_string() } else if nw["test_week"] == true { "semaine de test".to_string() } else if change >= 3.0 { format!("{:+.0} % de course", change) } else if change <= -3.0 { format!("{:.0} % de course", change) } else { "volume maintenu".to_string() };
        headline = Some(format!("Semaine prochaine : {} min de course, {} ({kind}).", planned.round(), plural(keys as usize, "séance clé", "séances clés")));
        next.push(format!("{}{} : {:.0} min de course prévues ({kind}), {}{}.",
            if phase.is_empty() { "Semaine prochaine".to_string() } else { format!("Phase {phase}") },
            weeks_out.map(|w| format!(", {w} semaines avant le 20 km")).unwrap_or_default(),
            planned, plural(keys as usize, "séance clé", "séances clés"),
            hard.map(|h| format!(" dont {h:.0} min d'intensité")).unwrap_or_default()));
        // why: what this week's data changed
        let compliance = ws["compliance_pct"].as_f64();
        let mut why: Vec<String> = Vec::new();
        if nw["recovery_week"] == true {
            why.push(nw["deload_reason"].as_str().or(t["week"]["deload_reason"].as_str()).map(String::from).unwrap_or_else(|| "semaine de récupération du cycle : l'organisme assimile les semaines de charge".into()));
        } else if change >= 3.0 {
            if let Some(cp) = compliance.filter(|v| *v >= 85.0) { why.push(format!("plan suivi à {cp:.0} %")); }
            if let Some(a) = load["acwr"].as_f64().filter(|a| (0.8..=1.3).contains(a)) { why.push(format!("charge dans la zone sûre (rapport aigu/chronique {})", fr(a, 2))); }
        } else if let Some(cp) = compliance.filter(|v| *v < 85.0) {
            why.push(format!("plan suivi à {cp:.0} % : le volume n'augmente pas avant d'être tenu"));
        }
        if strained >= 1 { why.push("les signaux de fatigue de la semaine restent surveillés chaque matin".into()); }
        if !easy_fast.is_empty() || !fast.is_empty() { why.push("les allures restent plafonnées par le pouls tant que les footings partent trop vite".into()); }
        if !why.is_empty() {
            let mut w = why.join(" ; ");
            if let Some(f) = w.get(0..1) { w = f.to_uppercase() + &w[1..]; }
            next.push(format!("{w}."));
        }
        let moved: Vec<String> = nw["duty_notes"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        next.extend(moved);
        let duties: Vec<String> = nw["days"].as_array().into_iter().flatten().filter_map(|d| {
            let k = d["duty"]["kind"].as_str()?;
            matches!(k, "night" | "weekend_day" | "astreinte").then(|| format!("{} {}", d["label"].as_str().unwrap_or(""), d["duty"]["label"].as_str().unwrap_or("garde").to_lowercase()))
        }).collect();
        if !duties.is_empty() {
            next.push(format!("Gardes : {}. Les séances sont placées autour, et le lendemain d'une nuit de garde la séance s'adapte au sommeil que tu auras eu.", duties.join(", ")));
        }
        if count("musculation") > 0 && keys > 0 {
            advice.push((6, "Renforcement des jambes au moins 24 h avant une séance clé, jamais la veille.".into()));
        }
    }
    advice.sort_by_key(|a| a.0);
    let advice: Vec<String> = advice.into_iter().map(|a| a.1).take(4).collect();
    json!({
        "sport": sport, "recovery": recovery, "sleep": sleep,
        "next_week": {"headline": headline, "lines": next},
        "advice": advice,
    })
}

fn hms(s: f64) -> String {
    let t = s.round() as i64;
    format!("{}:{:02}:{:02}", t / 3600, t % 3600 / 60, t % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tuesday 17 Nov 2026 14:00 local (UTC+1)
    const NOW: i64 = 1_794_920_400;
    const OFF: i64 = 3600;

    #[test]
    fn bounds_saturday_to_friday() {
        let (s, e, done) = week_bounds(NOW, OFF, 0);
        assert_eq!((date_key(s).as_str(), date_key(e - 1).as_str(), done), ("2026-11-14", "2026-11-20", false));
        // Saturday 21 Nov: the week that just ended
        let (s, e, done) = week_bounds(NOW + 4 * DAY, OFF, 0);
        assert_eq!((date_key(s).as_str(), date_key(e - 1).as_str(), done), ("2026-11-14", "2026-11-20", true));
        // Friday 20 Nov 23:30 local: still this week
        let (_, e, _) = week_bounds(NOW + 3 * DAY + 9 * 3600 + 1800, OFF, 0);
        assert_eq!(date_key(e - 1), "2026-11-20");
        let (s, _, _) = week_bounds(NOW, OFF, 1);
        assert_eq!(date_key(s), "2026-11-07");
        assert_eq!(label(s + 7, s + 14), "14 – 20 nov.");
    }

    fn day(date: &str, total: f64, active: f64, steps: f64, asleep: Option<f64>, rec: Option<f64>) -> Value {
        json!({"date": date, "day": {"coverage_h": 20.0, "energy": {"total_kcal": total, "active_kcal": active}, "steps": steps, "strain_pct": 40.0},
               "night": {"available": asleep.is_some(), "asleep_min": asleep, "hrv_night": {"rmssd_ms": 50.0}, "resting_hr_bpm": 48.0},
               "indices": {"recovery": {"score": rec}}})
    }

    #[test]
    fn summary_counts_sessions_and_days() {
        let dir = std::env::temp_dir().join(format!("weekly-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("w.sqlite");
        let _ = std::fs::remove_file(&db);
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE sport_sessions (id TEXT PRIMARY KEY, start_ts INTEGER NOT NULL, end_ts INTEGER, status TEXT NOT NULL, source TEXT NOT NULL, predicted_type TEXT, summary_json TEXT, label_type TEXT, label_status TEXT NOT NULL DEFAULT 'pending');",
        )
        .unwrap();
        let ins = |id: &str, s: i64, min: i64, st: &str, ty: &str, label: Option<&str>, ls: &str| {
            conn.execute("INSERT INTO sport_sessions VALUES (?1, ?2, ?3, ?4, 'auto', ?5, NULL, ?6, ?7)", params![id, s, s + min * 60, st, ty, label, ls]).unwrap();
        };
        // this week: gym Sat 14 (corrected), sauna Sun 15, a discarded bout, a rejected one
        ins("a", 1_794_656_160, 43, "ended", "musculation", None, "pending");
        ins("b", 1_794_741_480, 59, "ended", "tennis", Some("musculation"), "corrected");
        ins("c", 1_794_745_680, 14, "ended", "sauna", Some("sauna"), "confirmed");
        ins("d", 1_794_907_020, 8, "discarded", "course", None, "auto_discarded");
        ins("e", 1_794_562_380, 10, "ended", "autre", Some("aucune"), "rejected");
        // previous week: tennis Wed 11
        ins("f", 1_794_394_500, 98, "ended", "tennis", Some("tennis"), "confirmed");
        drop(conn);
        let analysis = json!({"days": [
            day("2026-11-11", 3400.0, 1300.0, 14000.0, Some(560.0), Some(70.0)),
            day("2026-11-14", 2900.0, 900.0, 11000.0, Some(440.0), Some(55.0)),
            day("2026-11-15", 3100.0, 1100.0, 12000.0, Some(450.0), Some(60.0)),
            day("2026-11-16", 2600.0, 600.0, 9000.0, Some(370.0), Some(48.0)),
            day("2026-11-17", 1500.0, 300.0, 4000.0, Some(385.0), None),
        ]});
        let v = summary(&SummaryArgs { database_path: db.to_string_lossy().into(), analysis, utc_offset_seconds: OFF, now_unix: Some(NOW), weeks_back: 0 }).unwrap();
        let c = &v["current"];
        assert_eq!(c["sessions"]["count"], 3);
        assert_eq!(c["sessions"]["by_type"][0]["type"], "musculation");
        assert_eq!(c["sessions"]["by_type"][0]["count"], 2);
        assert_eq!(c["energy"]["total_kcal"], 10_100.0);
        assert_eq!(c["energy"]["days"], 4);
        assert_eq!(c["energy"]["best_day"]["date"], "2026-11-15");
        assert_eq!(c["sleep"]["nights"], 4);
        assert_eq!(c["recovery"]["mean"], 54.0);
        assert_eq!(v["previous"]["sessions"]["count"], 1);
        assert_eq!(v["week"]["complete"], false);
        assert_eq!(v["notification"]["id"], "weekly-2026-11-20");
        // Friday 20 Nov 19:00 local
        assert_eq!(v["notification"]["at"], 1_795_197_600);
        let body = v["notification"]["body"].as_str().unwrap();
        assert!(body.starts_with("3 séances (+2) · 1 h 56 · 2 muscu, 1 sauna"), "{body}");
        assert!(body.contains("10\u{202f}100 kcal dont 2\u{202f}900 actives"), "{body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// the phone's analysis (GOOSE_FORME_JSON) and database copy (GOOSE_DB): the review as the app shows it
    #[test]
    #[ignore]
    fn real_review() {
        let (Ok(j), Ok(db)) = (std::env::var("GOOSE_FORME_JSON"), std::env::var("GOOSE_DB")) else { return };
        let analysis: Value = serde_json::from_str(&std::fs::read_to_string(j).unwrap()).unwrap();
        let now = std::env::var("GOOSE_NOW").ok().and_then(|v| v.parse().ok());
        let v = summary(&SummaryArgs { database_path: db, analysis, utc_offset_seconds: 3600, now_unix: now, weeks_back: 0 }).unwrap();
        println!("{}\n{}", v["notification"]["title"], v["notification"]["body"].as_str().unwrap());
        println!("{}", serde_json::to_string_pretty(&v["review"]).unwrap());
    }

    #[test]
    fn review_speaks_from_the_week() {
        let mk = |date: &str, asleep: f64, hrv: f64, rhr: f64, band: &str| json!({"date": date,
            "day": {"coverage_h": 20.0, "energy": {"total_kcal": 3000.0, "active_kcal": 900.0}, "steps": 10000.0},
            "night": {"available": true, "asleep_min": asleep, "efficiency_pct": 91.0, "hrv_night": {"rmssd_ms": hrv}, "resting_hr_bpm": rhr,
                      "baselines": {"hrv_rmssd": {"baseline": 50.0}, "resting_hr": {"baseline": 44.6}}},
            "indices": {"recovery": {"score": 50.0, "band": band}}});
        let days: Vec<Value> = (0..7).map(|i| mk(&format!("2026-11-{:02}", 28 + i).replace("2026-11-31", "2026-12-01").replace("2026-11-32", "2026-12-02").replace("2026-11-33", "2026-12-03").replace("2026-11-34", "2026-12-04"), 390.0, 44.0, 47.0, "yellow")).collect();
        let analysis = json!({"days": days, "sleep_regularity": {"wake_sd_min": 81.0}, "training": {
            "week": {"summary": {"done_run_min": 98.0, "planned_run_min": 104.0, "key_done": 2, "key_planned": 2, "compliance_pct": 94.0, "intensity": {"high_pct": 43.0}}, "phase_name": "Fondation", "dose": {"run_min": 104.0}},
            "executions": {"sp-1": {"verdict": "too_fast", "key": false, "session": "Footing", "fast_pct": 88.0, "work_hr": 170.0, "hr_band": [133.0, 148.0]}},
            "load": {"acwr": 1.05, "consecutive_load_days": 25},
            "next_week": {"phase_name": "Fondation", "weeks_out": 24, "dose": {"run_min": 127.0, "hard_min": 8.0}, "summary": {"key_planned": 2}, "days": [{"label": "Dim.", "duty": {"kind": "weekend_day", "label": "Garde de jour de week-end"}}]}}});
        let mins: Vec<Value> = vec![];
        let _ = mins;
        let dmap: BTreeMap<String, &Value> = analysis["days"].as_array().unwrap().iter().map(|d| (d["date"].as_str().unwrap().to_string(), d)).collect();
        let (start, end, _) = week_bounds(1_796_481_700, 3600, 0);
        let sess = vec![Session { id: "sp-1".into(), kind: "course".into(), start: 0, minutes: 24.0, reps: None, km: Some(4.95), indoor_unknown: false },
                        Session { id: "sp-2".into(), kind: "course".into(), start: 0, minutes: 20.0, reps: None, km: None, indoor_unknown: true }];
        let cur = week(&dmap, &sess, start, end, end);
        let prev = week(&dmap, &[], start - 7, start, end);
        let rv = review(&Ctx { cur: &cur, prev: &prev, days: &dmap, start, end, today: end, sess: &sess, prev_sess: &[], analysis: &analysis });
        let all = rv.to_string();
        assert!(all.contains("1 séance sur 1 courue trop vite"), "{all}");
        assert!(all.contains("Plan de la semaine suivi à 94 %"), "{all}");
        assert!(all.contains("12 % sous ta normale"), "{all}");
        assert!(all.contains("+22 % de course"), "{all}");
        assert!(all.contains("Dim. garde de jour de week-end"), "{all}");
        let advice = rv["advice"].as_array().unwrap();
        assert!(advice.len() <= 4 && advice[0].as_str().unwrap().starts_with("Priorité au sommeil"), "{advice:?}");
        assert!(advice.iter().any(|a| a.as_str().unwrap().contains("148 bpm") || a.as_str().unwrap().contains("Courir lentement")), "{advice:?}");
    }
}
