//! Dry sauna detection from the strap's three R18 thermometers (docs/SENSORS.md, "Temperature").
//!
//! Worn normally the skin thermistor reads 29-35 degC and the two board sensors sit 2-5 degC lower
//! (heat flows from the wrist outwards). In a hot room the gradient inverts: the outer sensor
//! (aux 1) climbs 2-2.5 degC/min past the skin and stays above it (15 Nov sauna: aux 1 45.4, aux 2
//! 42.8, skin 40.8 degC) while the heart rate rises with no movement. Charging on the battery pack
//! also heats the strap (13 Nov: aux 2 led, aux 1 reached 43 degC) but the heart rate stays at rest
//! and CHARGING_ON / BATTERY_PACK events bracket it, so both are required to be absent.
//! A hot bath or a steam room gives the same picture and is reported as a sauna too.

use super::*;

/// a minute is "hot" when the outer sensor is above this, at or above the skin (worn normally it is
/// 2-5 degC below), and the skin itself is hot. 17 Nov: a milder 10-minute sauna peaked at aux 1
/// 40.2 / skin 39.4 degC, an inversion of 0.6-0.9 degC, missed by the former +1 degC above 38 degC;
/// over 9-17 Nov this adds no other block (13 Nov charging stays out: resting heart rate)
const HOT_AUX_C: f64 = 37.5;
const INVERSION_C: f64 = 0.0;
const HOT_SKIN_C: f64 = 35.5;
/// entry / exit: the outer sensor moves faster than this (degC per minute)
const RAMP_C_PER_MIN: f64 = 1.0;
const MIN_HOT_MIN: usize = 5;
/// a short or mild sauna (5 Dec: 10 min, outer sensor peaking at 38.5 degC, 4 hot minutes) is kept
/// when the strap was seen heating from outside on the way in: the outer sensor climbing at least
/// ENTRY_RISE_C over the ENTRY_WINDOW_MIN minutes before the first hot one, with ENTRY_STEEP_MIN
/// minutes at >= RAMP_C_PER_MIN. Worn normally it never moves that fast (exercise: +1.5 degC in 6 min)
const MIN_HOT_MIN_WITH_ENTRY: usize = 4;
const ENTRY_WINDOW_MIN: usize = 8;
const ENTRY_RISE_C: f64 = 8.0;
const ENTRY_STEEP_MIN: usize = 3;
/// the top of the way in, where the outer sensor nears the room's heat, rises slower than the ramp
const ENTRY_SLOPE_C_PER_MIN: f64 = 0.5;
/// worn normally the outer sensor is 2-5 degC below the skin
const WORN_GAP_C: f64 = 4.0;
const MAX_GAP_MIN: i64 = 2;
/// median heart rate over the hot minutes, above the awake resting heart rate
const HR_RISE_BPM: f64 = 20.0;
/// CHARGING_ON/OFF, EXTERNAL_5V_ON/OFF, BATTERY_PACK_CONNECTED/REMOVED, BATTERY_PACK_INFO
const CHARGE_EVENTS: &str = "5,6,7,8,21,22,109";
const CHARGE_MARGIN_S: i64 = 10 * 60;
pub const SAUNA_SOURCE: &str = "auto_heat";

#[derive(Debug, Clone, Copy, Default)]
pub struct TempMinute {
    pub t: i64,
    pub n: usize,
    pub skin: Option<f64>,
    pub aux1: Option<f64>,
    pub aux2: Option<f64>,
    pub hr: Option<f64>,
    pub hr_max: Option<f64>,
    pub dyn_g: Option<f64>,
}

impl TempMinute {
    pub fn hot(&self) -> bool {
        matches!((self.aux1, self.skin), (Some(a), Some(s)) if a >= HOT_AUX_C && a >= s + INVERSION_C && s >= HOT_SKIN_C)
    }
}

pub fn load_minutes(conn: &Connection, from: i64, to: i64) -> GooseResult<Vec<TempMinute>> {
    let mut st = conn.prepare_cached(
        "SELECT ts / 60, COUNT(*), AVG(skin_temp_c), AVG(aux_temp1_c), AVG(aux_temp2_c), AVG(NULLIF(hr, 0)), MAX(hr), AVG(dyn_accel_g)
         FROM whoop5_r18 WHERE ts >= ?1 AND ts < ?2 GROUP BY ts / 60 ORDER BY ts / 60",
    )?;
    let rows = st.query_map(params![from, to], |r| {
        Ok(TempMinute {
            t: r.get::<_, i64>(0)? * 60,
            n: r.get::<_, i64>(1)? as usize,
            skin: r.get(2)?,
            aux1: r.get(3)?,
            aux2: r.get(4)?,
            hr: r.get(5)?,
            hr_max: r.get::<_, Option<i64>>(6)?.filter(|v| *v > 0).map(|v| v as f64),
            dyn_g: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[derive(Debug, Clone)]
pub struct Sauna {
    pub start: i64,
    pub end: i64,
    pub summary: Value,
}

/// Hot blocks -> sauna sessions. `charging` = timestamps of charge / battery-pack events.
pub fn detect(mins: &[TempMinute], rest_hr: f64, charging: &[i64]) -> Vec<Sauna> {
    let mins: Vec<&TempMinute> = mins.iter().filter(|m| m.n >= 20).collect();
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (i, m) in mins.iter().enumerate() {
        if !m.hot() {
            continue;
        }
        match blocks.last_mut() {
            Some(b) if m.t - mins[b.1].t <= 60 * (MAX_GAP_MIN + 1) => b.1 = i,
            _ => blocks.push((i, i)),
        }
    }
    let slope = |i: usize| -> Option<f64> {
        (i > 0 && mins[i].t - mins[i - 1].t == 60).then_some(())?;
        Some(mins[i].aux1? - mins[i - 1].aux1?)
    };
    let mut out = Vec::new();
    for (a, b) in blocks {
        let hot: Vec<&&TempMinute> = mins[a..=b].iter().filter(|m| m.hot()).collect();
        // the way in: steep minutes and total rise of the outer sensor before the first hot minute
        let w0 = a.saturating_sub(ENTRY_WINDOW_MIN);
        let steep = (w0 + 1..=a).filter(|i| slope(*i).is_some_and(|d| d >= RAMP_C_PER_MIN)).count();
        let low = mins[w0..a].iter().filter_map(|m| m.aux1).fold(f64::NAN, f64::min);
        let entry = steep >= ENTRY_STEEP_MIN && mins[a].aux1.is_some_and(|v| v - low >= ENTRY_RISE_C);
        if hot.len() < MIN_HOT_MIN && !(entry && hot.len() >= MIN_HOT_MIN_WITH_ENTRY) {
            continue;
        }
        // entry: back over the slower top of the rise, then to the minute before the steep rise;
        // exit: the minute before the steep fall
        let mut s = a;
        while s > 0 && slope(s).is_some_and(|d| (ENTRY_SLOPE_C_PER_MIN..RAMP_C_PER_MIN).contains(&d)) {
            s -= 1;
        }
        // ... while the strap is still near its worn gradient: coming in from the cold (3 Dec, outer
        // sensor at 16 degC after a winter run) it warms at >= 1 degC/min well before the sauna
        let worn = |m: &TempMinute| matches!((m.aux1, m.skin), (Some(a), Some(k)) if a >= k - WORN_GAP_C);
        while s > 0 && slope(s).is_some_and(|d| d >= RAMP_C_PER_MIN) && worn(mins[s]) {
            s -= 1;
        }
        let mut e = b;
        while e > a && slope(e).is_some_and(|d| d <= -RAMP_C_PER_MIN) {
            e -= 1;
        }
        let (start, end) = (mins[s].t, mins[e].t + 60);
        if charging.iter().any(|t| *t >= start - CHARGE_MARGIN_S && *t <= end + CHARGE_MARGIN_S) {
            continue;
        }
        let inside: Vec<&&TempMinute> = mins[s..=e].iter().collect();
        let hr: Vec<f64> = hot.iter().filter_map(|m| m.hr).collect();
        let Some(hr_med) = median(&hr) else { continue };
        if hr_med < rest_hr + HR_RISE_BPM {
            continue;
        }
        let maxf = |f: &dyn Fn(&TempMinute) -> Option<f64>| inside.iter().filter_map(|m| f(m)).fold(f64::NAN, f64::max);
        let hr_in: Vec<f64> = inside.iter().filter_map(|m| m.hr).collect();
        let first_hr = inside.iter().take(2).filter_map(|m| m.hr).collect::<Vec<_>>();
        let skin_38 = inside.iter().filter(|m| m.skin.is_some_and(|v| v >= 38.0)).count();
        let peak_rise = (s + 1..=e).filter_map(slope).fold(f64::NAN, f64::max);
        let still = inside.iter().filter(|m| m.dyn_g.is_some_and(|d| d < 0.15)).count() as f64 / inside.len() as f64;
        out.push(Sauna {
            start,
            end,
            summary: json!({
                "kind": "sauna",
                "duration_min": round((end - start) as f64 / 60.0, 1),
                "hr_mean": mean(&hr_in).map(|v| round(v, 0)),
                "hr_max": maxf(&|m| m.hr_max).is_finite().then(|| maxf(&|m| m.hr_max)),
                "hr_start": mean(&first_hr).map(|v| round(v, 0)),
                "heat": {
                    "skin_max_c": round(maxf(&|m| m.skin), 1),
                    "outer_max_c": round(maxf(&|m| m.aux1), 1),
                    "inner_max_c": round(maxf(&|m| m.aux2), 1),
                    "skin_above_38_min": skin_38,
                    "hot_minutes": hot.len(),
                    "entry_rise_c_per_min": round(peak_rise, 1),
                    "still_frac": round(still, 2),
                },
                "profile": {"rest_hr": round(rest_hr, 0)},
                "hr_series": inside.iter().filter_map(|m| m.hr.map(|h| json!([m.t, round(h, 0)]))).collect::<Vec<_>>(),
                "temp_series": inside.iter().map(|m| json!([m.t, m.skin.map(|v| round(v, 2)), m.aux1.map(|v| round(v, 1))])).collect::<Vec<_>>(),
                "method": "R18 outer sensor >= 37.5 degC and >= skin (>= 35.5 degC) for >= 5 min (4 after a steep entry), heart rate >= rest + 20 bpm, no charging",
            }),
        });
    }
    out
}

fn charge_events(conn: &Connection, from: i64, to: i64) -> GooseResult<Vec<i64>> {
    crate::whoop5_store::ensure_tables(conn)?;
    let sql = format!("SELECT ts FROM whoop5_events WHERE event_id IN ({CHARGE_EVENTS}) AND ts >= ?1 AND ts < ?2");
    let v = conn.prepare(&sql)?.query_map(params![from, to], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(v)
}

/// Scans [from, to) and stores new saunas as ended sessions (type "sauna", to confirm like any
/// detected session). A sauna the user deleted is not stored again; an automatic sport session
/// running into it is cut at the sauna's entry. Returns the ids created.
pub fn sync(conn: &Connection, from: i64, to: i64, rest_hr: f64, now: i64) -> GooseResult<Vec<String>> {
    let mins = load_minutes(conn, from, to)?;
    if mins.iter().all(|m| !m.hot()) {
        return Ok(Vec::new());
    }
    let charging = charge_events(conn, from - CHARGE_MARGIN_S, to + CHARGE_MARGIN_S)?;
    let mut created = Vec::new();
    for s in detect(&mins, rest_hr, &charging) {
        // still inside: wait for the exit (the block must be followed by cooler minutes)
        if s.end > to - 120 {
            continue;
        }
        let id = format!("sauna-{}", s.start);
        let known: i64 = conn.query_row(
            "SELECT (SELECT COUNT(*) FROM sport_sessions WHERE source = ?1 AND start_ts < ?3 AND COALESCE(end_ts, start_ts) > ?2)
                  + (SELECT COUNT(*) FROM sport_annotations WHERE target = 'session' AND target_id = ?4 AND field = 'deleted')",
            params![SAUNA_SOURCE, s.start, s.end, id],
            |r| r.get(0),
        )?;
        if known > 0 {
            continue;
        }
        let cut: Vec<String> = conn
            .prepare("SELECT id FROM sport_sessions WHERE source = 'auto' AND start_ts < ?1 AND COALESCE(end_ts, ?2) > ?1 AND status = 'ended'")?
            .query_map(params![s.start, now], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        conn.execute(
            "UPDATE sport_sessions SET end_ts = ?1, updated_at = ?2 WHERE source = 'auto' AND start_ts < ?1 AND COALESCE(end_ts, ?2) > ?1 AND status = 'ended'",
            params![s.start, now],
        )?;
        // the session's figures (duration, heart rate, type) without the sauna and the way home
        for id in &cut {
            let _ = super::analyze_session(conn, id, None);
        }
        conn.execute(
            "INSERT OR IGNORE INTO sport_sessions (id, start_ts, end_ts, status, source, predicted_type, probs_json, confidence, summary_json, engine_version, model_version, label_status, analyzed_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'ended', ?4, 'sauna', ?5, ?6, ?7, ?8, 'heat-1', 'pending', ?9, ?9, ?9)",
            params![id, s.start, s.end, SAUNA_SOURCE, json!({"sauna": 1.0}).to_string(), 0.9, s.summary.to_string(), ENGINE_VERSION, now],
        )?;
        created.push(id);
    }
    Ok(created)
}

/// Heat analysis of a stored sauna again (the sport engine's analyses route saunas here): the
/// detection over the session +- 15 min, the block overlapping it. A sauna labelled by hand that the
/// thermometers do not show keeps its bounds and gets the temperature series only.
pub fn reanalyze(conn: &Connection, id: &str, start: i64, end: i64, rest_hr: f64, now: i64) -> GooseResult<Value> {
    let mins = load_minutes(conn, start - 15 * 60, end + 15 * 60)?;
    let found = detect(&mins, rest_hr, &[]).into_iter().filter(|s| s.start < end && s.end > start).max_by_key(|s| s.end.min(end) - s.start.max(start));
    let summary = match found {
        Some(s) => s.summary,
        None => {
            let inside: Vec<&TempMinute> = mins.iter().filter(|m| m.t >= start && m.t < end).collect();
            let hr: Vec<f64> = inside.iter().filter_map(|m| m.hr).collect();
            let mx = |f: &dyn Fn(&TempMinute) -> Option<f64>| inside.iter().filter_map(|m| f(m)).reduce(f64::max).map(|v| round(v, 1));
            json!({"kind": "sauna", "duration_min": round((end - start) as f64 / 60.0, 1), "hr_mean": mean(&hr).map(|v| round(v, 0)),
                   "hr_max": mx(&|m| m.hr_max),
                   "heat": {"skin_max_c": mx(&|m| m.skin), "outer_max_c": mx(&|m| m.aux1), "inner_max_c": mx(&|m| m.aux2),
                            "skin_above_38_min": inside.iter().filter(|m| m.skin.is_some_and(|v| v >= 38.0)).count(), "hot_minutes": inside.iter().filter(|m| m.hot()).count()},
                   "profile": {"rest_hr": round(rest_hr, 0)},
                   "hr_series": inside.iter().filter_map(|m| m.hr.map(|h| json!([m.t, round(h, 0)]))).collect::<Vec<_>>(),
                   "temp_series": inside.iter().map(|m| json!([m.t, m.skin.map(|v| round(v, 2)), m.aux1.map(|v| round(v, 1))])).collect::<Vec<_>>(),
                   "method": "labelled sauna, thermometers below the detection thresholds"})
        }
    };
    conn.execute(
        "UPDATE sport_sessions SET predicted_type = 'sauna', probs_json = ?2, confidence = 0.9, summary_json = ?3, model_version = 'heat-1', engine_version = ?4, analyzed_at = ?5, updated_at = ?5 WHERE id = ?1",
        params![id, json!({"sauna": 1.0}).to_string(), summary.to_string(), ENGINE_VERSION, now],
    )?;
    Ok(json!({"id": id, "predicted": "sauna", "summary": summary}))
}

/// The last minutes are a hot room (used to keep the sport engine from opening an "effort
/// soutenu" session on the sauna's heart rate).
pub fn hot_now(conn: &Connection, now: i64) -> GooseResult<bool> {
    let mins = load_minutes(conn, now - 10 * 60, now + 1)?;
    Ok(mins.iter().filter(|m| m.hot()).count() >= 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(t: i64, skin: f64, aux1: f64, aux2: f64, hr: f64) -> TempMinute {
        TempMinute { t, n: 60, skin: Some(skin), aux1: Some(aux1), aux2: Some(aux2), hr: Some(hr), hr_max: Some(hr + 5.0), dyn_g: Some(0.05) }
    }

    /// 15 Nov 2026 13:20-13:55, per-minute R18 averages (skin, aux 1, aux 2, HR)
    pub(crate) fn sauna_15_nov(t0: i64) -> Vec<TempMinute> {
        let rows: [(f64, f64, f64, f64); 36] = [
            (30.09, 26.2, 27.8, 105.0), (30.2, 26.5, 27.8, 99.0), (30.73, 26.9, 28.2, 102.0), (30.83, 27.1, 28.6, 111.0),
            (31.05, 27.4, 29.0, 103.0), (31.31, 27.6, 29.1, 104.0), (31.56, 27.8, 29.4, 106.0), (31.62, 28.1, 29.4, 104.0),
            (31.9, 28.6, 29.7, 102.0), (32.59, 30.9, 31.0, 98.0), (33.86, 33.3, 32.6, 100.0), (35.37, 35.7, 34.4, 98.0),
            (36.45, 37.9, 36.0, 98.0), (37.37, 39.6, 37.5, 103.0), (38.22, 41.8, 38.8, 108.0), (38.92, 43.4, 39.9, 111.0),
            (39.38, 44.5, 40.7, 110.0), (39.92, 45.1, 41.4, 111.0), (40.22, 45.4, 42.0, 115.0), (40.55, 45.4, 42.3, 112.0),
            (40.82, 45.4, 42.6, 122.0), (40.78, 44.9, 42.7, 127.0), (39.1, 41.5, 40.9, 123.0), (36.76, 38.4, 37.9, 114.0),
            (35.65, 35.5, 35.3, 115.0), (34.82, 33.7, 34.2, 111.0), (34.17, 32.6, 33.3, 104.0), (33.97, 31.8, 32.7, 100.0),
            (33.67, 30.7, 32.1, 109.0), (33.24, 29.3, 31.3, 104.0), (32.77, 28.6, 30.7, 92.0), (32.26, 27.7, 30.0, 98.0),
            (31.99, 27.1, 29.5, 95.0), (31.79, 26.8, 29.3, 97.0), (31.37, 26.5, 29.0, 97.0), (31.19, 26.3, 28.8, 97.0),
        ];
        rows.iter().enumerate().map(|(i, r)| m(t0 + 60 * i as i64, r.0, r.1, r.2, r.3)).collect()
    }

    /// 13 Nov 2026 18:37-19:06: battery pack charging, heart rate at rest
    fn charging_13_nov(t0: i64) -> Vec<TempMinute> {
        let rows: [(f64, f64, f64, f64); 18] = [
            (32.08, 29.4, 30.5, 66.0), (32.76, 29.6, 32.7, 63.0), (33.53, 30.7, 34.8, 56.0), (33.87, 31.9, 35.5, 56.0),
            (34.34, 33.3, 36.3, 57.0), (34.82, 34.6, 37.4, 56.0), (35.22, 35.8, 38.2, 55.0), (35.69, 37.2, 38.9, 55.0),
            (36.13, 38.2, 39.7, 53.0), (36.42, 39.2, 40.3, 55.0), (36.43, 40.0, 40.9, 60.0), (36.71, 40.7, 41.5, 55.0),
            (36.9, 41.8, 42.0, 59.0), (37.17, 42.4, 42.4, 56.0), (36.68, 42.4, 40.1, 57.0), (36.39, 41.5, 38.8, 55.0),
            (36.23, 40.5, 38.4, 55.0), (35.91, 39.9, 39.1, 62.0),
        ];
        rows.iter().enumerate().map(|(i, r)| m(t0 + 60 * i as i64, r.0, r.1, r.2, r.3)).collect()
    }

    #[test]
    fn detects_the_15_nov_sauna_with_its_bounds() {
        let t0 = 1_794_748_800; // stands for 13:20
        let s = detect(&sauna_15_nov(t0), 60.0, &[]);
        assert_eq!(s.len(), 1);
        // entry during 13:28 (steep rise from 13:29), exit after 13:41 (steep fall from 13:42)
        assert_eq!((s[0].start - t0) / 60, 8, "{:?}", s[0]);
        assert_eq!((s[0].end - t0) / 60, 22);
        assert_eq!(s[0].summary["heat"]["skin_max_c"], 40.8);
        assert_eq!(s[0].summary["heat"]["outer_max_c"], 45.4);
        assert_eq!(s[0].summary["duration_min"], 14.0);
    }

    #[test]
    fn detects_the_milder_17_nov_sauna() {
        // 17 Nov 20:00-20:13 (skin, aux 1, aux 2, HR): the outer sensor only 0.6-0.9 degC above the skin
        let rows: [(f64, f64, f64, f64); 14] = [
            (31.6, 26.8, 29.0, 118.0), (32.7, 28.7, 29.9, 100.0), (34.0, 31.5, 32.0, 100.0), (35.4, 34.3, 34.2, 106.0),
            (36.6, 36.2, 35.7, 115.0), (37.7, 37.9, 37.0, 118.0), (38.2, 38.8, 38.0, 118.0), (38.9, 39.5, 38.6, 121.0),
            (39.2, 39.9, 39.0, 122.0), (39.4, 40.2, 39.3, 119.0), (38.5, 39.4, 38.9, 137.0), (36.7, 36.5, 36.6, 127.0),
            (35.9, 34.8, 35.1, 119.0), (35.6, 33.9, 34.4, 116.0),
        ];
        let t0 = 1_794_945_600;
        let mins: Vec<TempMinute> = rows.iter().enumerate().map(|(i, r)| m(t0 + 60 * i as i64, r.0, r.1, r.2, r.3)).collect();
        let s = detect(&mins, 78.0, &[]);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].summary["heat"]["hot_minutes"], 6);
        assert!((9.0..=12.0).contains(&s[0].summary["duration_min"].as_f64().unwrap()), "{:?}", s[0].summary["duration_min"]);
    }

    #[test]
    fn detects_the_short_5_dec_sauna_by_its_entry() {
        // 5 Dec 11:03-11:18 (skin, aux 1, aux 2, HR): 4 hot minutes only, after a +12 degC entry
        let rows: [(f64, f64, f64, f64); 16] = [
            (30.38, 24.72, 27.35, 125.0), (30.67, 25.64, 27.87, 125.0), (32.26, 28.39, 29.51, 106.0), (33.83, 31.01, 31.61, 106.0),
            (35.04, 33.03, 33.41, 107.0), (35.97, 34.63, 34.71, 112.0), (36.94, 36.01, 35.93, 116.0), (37.29, 37.02, 36.76, 111.0),
            (37.55, 37.63, 37.2, 118.0), (37.79, 38.03, 37.43, 113.0), (38.05, 38.33, 37.81, 117.0), (38.26, 38.5, 38.03, 125.0),
            (37.9, 37.44, 37.71, 134.0), (37.12, 35.74, 36.42, 130.0), (36.62, 34.56, 35.45, 127.0), (36.3, 33.99, 34.94, 129.0),
        ];
        let t0 = 1_796_464_980;
        let mins: Vec<TempMinute> = rows.iter().enumerate().map(|(i, r)| m(t0 + 60 * i as i64, r.0, r.1, r.2, r.3)).collect();
        let s = detect(&mins, 52.0, &[]);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].summary["heat"]["hot_minutes"], 4);
        // entry at 11:04 (the rise starts at 11:05), exit after 11:14
        assert_eq!((s[0].start - t0) / 60, 1, "{:?}", s[0].summary);
        assert_eq!((s[0].end - t0) / 60, 12);
        // the same 4 minutes without the way in (strap put on hot): not a session
        let flat: Vec<TempMinute> = mins.iter().enumerate().map(|(i, x)| { let mut x = *x; if i < 8 { x.aux1 = Some(37.0) } x }).collect();
        assert!(detect(&flat, 52.0, &[]).is_empty());
    }

    #[test]
    fn charging_and_resting_heart_rate_are_not_a_sauna() {
        let t0 = 1_794_591_420;
        // heart rate at rest: rejected even without the charging events
        assert!(detect(&charging_13_nov(t0), 52.0, &[]).is_empty());
        // a sauna-like heart rate during charging: rejected by the CHARGING_ON event
        let hot_hr: Vec<TempMinute> = charging_13_nov(t0).into_iter().map(|mut x| { x.hr = Some(110.0); x }).collect();
        assert_eq!(detect(&hot_hr, 52.0, &[]).len(), 1);
        assert!(detect(&hot_hr, 52.0, &[t0 + 60]).is_empty());
        // a short hot spell (3 minutes) is not a session
        let short: Vec<TempMinute> = sauna_15_nov(0).into_iter().enumerate().map(|(i, mut x)| { if !(14..17).contains(&i) { x.aux1 = x.skin.map(|s| s - 3.0) } x }).collect();
        assert!(detect(&short, 60.0, &[]).is_empty());
    }

    fn store(conn: &Connection, mins: &[TempMinute]) {
        ensure_tables(conn).unwrap();
        crate::whoop5_store::ensure_tables(conn).unwrap();
        for x in mins {
            for k in 0..60 {
                conn.execute(
                    "INSERT INTO whoop5_r18 (ts, record_index, frame_id, hr, rr_ms, dyn_accel_g, aux_temp1_c, aux_temp2_c, skin_temp_c, decoder_version) VALUES (?1, ?1, 'f', ?2, '', 0.05, ?3, ?4, ?5, 'v')",
                    params![x.t + k, x.hr.unwrap() as i64, x.aux1, x.aux2, x.skin],
                ).unwrap();
            }
        }
    }

    #[test]
    fn sync_stores_once_and_respects_a_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("t.sqlite")).unwrap();
        let t0 = 1_794_748_800;
        store(&conn, &sauna_15_nov(t0));
        // a workout session that ran on into the sauna is cut at the entry
        conn.execute("INSERT INTO sport_sessions (id, start_ts, end_ts, status, source, engine_version, label_status, created_at, updated_at) VALUES ('sp-1', ?1, ?2, 'ended', 'auto', 'x', 'pending', 0, 0)", params![t0 - 3600, t0 + 900]).unwrap();
        let now = t0 + 36 * 60;
        let ids = sync(&conn, t0 - 600, now, 60.0, now).unwrap();
        assert_eq!(ids, vec![format!("sauna-{}", t0 + 480)]);
        let end: i64 = conn.query_row("SELECT end_ts FROM sport_sessions WHERE id = 'sp-1'", [], |r| r.get(0)).unwrap();
        assert_eq!(end, t0 + 480);
        assert!(sync(&conn, t0 - 600, now, 60.0, now).unwrap().is_empty(), "stored once");
        remove_session(&conn, &ids[0], now, "app").unwrap();
        assert!(sync(&conn, t0 - 600, now, 60.0, now).unwrap().is_empty(), "deleted stays deleted");
        // still in the sauna (data ends while hot): nothing yet
        let conn2 = Connection::open(dir.path().join("t2.sqlite")).unwrap();
        store(&conn2, &sauna_15_nov(t0)[..20]);
        assert!(sync(&conn2, t0 - 600, t0 + 20 * 60, 60.0, t0 + 20 * 60).unwrap().is_empty());
        assert!(hot_now(&conn2, t0 + 20 * 60).unwrap());
    }

    /// every minute of R18 recovered from the phone (GOOSE_HEAT_MINS: table mins + ev, see
    /// scratch scan_mins.py): only the 15 Nov sauna, not the 13 Nov charging
    #[test]
    #[ignore]
    fn real_history() {
        let Ok(path) = std::env::var("GOOSE_HEAT_MINS") else { return };
        let c = Connection::open(path).unwrap();
        let mins: Vec<TempMinute> = c.prepare("SELECT m * 60, n, skin, aux1, aux2, hr, dyn FROM mins ORDER BY m").unwrap()
            .query_map([], |r| Ok(TempMinute { t: r.get(0)?, n: r.get::<_, i64>(1)? as usize, skin: r.get(2)?, aux1: r.get(3)?, aux2: r.get(4)?, hr: r.get(5)?, hr_max: r.get(5)?, dyn_g: r.get(6)? }))
            .unwrap().flatten().collect();
        let charging: Vec<i64> = c.prepare(&format!("SELECT ts FROM ev WHERE event_id IN ({CHARGE_EVENTS})")).unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        let found = detect(&mins, 60.0, &charging);
        let without_events = detect(&mins, 60.0, &[]);
        for s in &found { println!("sauna {} -> {} {}", s.start, s.end, s.summary["heat"]); }
        println!("{} minutes, {} charge events, saunas {} (without charge events {})", mins.len(), charging.len(), found.len(), without_events.len());
        assert_eq!(found.len(), 1);
        assert_eq!(without_events.len(), 1, "the charging spell is rejected by its heart rate alone");
    }

    /// the phone's database (GOOSE_DB, a copy): every sauna the detector finds over its history
    #[test]
    #[ignore]
    fn real_db_scan() {
        let Ok(path) = std::env::var("GOOSE_DB") else { return };
        let c = Connection::open(path).unwrap();
        let (a, b): (i64, i64) = c.query_row("SELECT MIN(ts), MAX(ts) FROM whoop5_r18", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let mins = load_minutes(&c, a, b + 1).unwrap();
        let charging = charge_events(&c, a, b + 1).unwrap();
        for s in detect(&mins, 52.0, &charging) {
            println!("sauna {} {} min {}", s.start, s.summary["duration_min"], s.summary["heat"]);
        }
    }
}
