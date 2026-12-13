//! Accounting for prescribed work. Actual HR-zone time is a different measurement.
use super::{Band, Value, hard_minutes, json, scale};

const LIMIT: f64 = 0.25;

#[derive(Default)]
struct Dose {
    run: f64,
    hard: f64,
    hard_days: usize,
    keys: usize,
}

impl Dose {
    fn add(&mut self, sessions: &[Value], easy: &Band) {
        let mut hard = 0.0;
        for x in sessions.iter().filter(|x| x["run"] == true) {
            self.run += x["minutes"].as_f64().unwrap_or_default();
            hard += hard_minutes(x, easy);
            self.keys += usize::from(x["key"] == true);
        }
        self.hard += hard;
        self.hard_days += usize::from(hard >= 5.0);
    }

    fn fits(&self) -> bool {
        self.hard <= self.run * LIMIT + 1e-8
    }

    fn report(&self, applies: bool, trimmed: bool) -> Value {
        json!({
            "run_min": self.run.round(), "hard_min": self.hard.round(),
            "hard_pct": (self.run > 0.0).then(|| (1000.0 * self.hard / self.run).round() / 10.0),
            "hard_days": self.hard_days, "envelope_pct": LIMIT * 100.0,
            "applies": applies, "trimmed": trimmed, "over_budget": applies && !self.fits(),
        })
    }
}

fn sessions(day: &Value) -> &[Value] {
    day["sessions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn measure(days: &[Value], easy: &Band) -> Dose {
    let mut total = Dose::default();
    for day in days {
        total.add(sessions(day), easy);
    }
    total
}

/// Simulate before committing optional changes. Missed sessions cannot buy hard minutes.
/// (13 Dec: no longer a veto on boosts and catch-ups; kept for the report and tests.)
#[allow(dead_code)]
pub(super) fn within_budget(week: &Value, today: usize, proposal: &[Value], easy: &Band) -> bool {
    let Some(days) = week["days"].as_array() else {
        return false;
    };
    if today >= days.len() {
        return false;
    }
    let mut total = Dose::default();
    for (i, day) in days.iter().enumerate() {
        if i == today {
            total.add(proposal, easy);
        } else if !matches!(
            day["status"].as_str(),
            Some("missed" | "before_plan" | "replaced")
        ) {
            total.add(sessions(day), easy);
        }
    }
    total.fits()
}

/// Never rewrite an existing prescription at display time. Count what the athlete sees,
/// including saved moves, the final morning decision and prescriptions actually started.
pub(super) fn refresh_dose(week: &mut Value, easy: &Band) {
    let Some(days) = week["days"].as_array() else {
        return;
    };
    let total = measure(days, easy);
    let applies = !matches!(week["phase"].as_str(), Some("taper" | "race"));
    week["dose"] = total.report(applies, week["dose"]["trimmed"] == true);
    week["summary"]["planned_run_min"] = json!(total.run.round());
    week["summary"]["key_planned"] = json!(total.keys);
    let done = week["summary"]["done_run_min"].as_f64().unwrap_or_default();
    week["summary"]["compliance_pct"] =
        json!((total.run > 0.0).then(|| (100.0 * done / total.run).round()));
}

/// Re-measure both numerator and denominator after each discrete prescription change.
/// Keep the largest feasible candidate on a 1% grid. Never truncate a race or a test.
pub(super) fn intensity_envelope(days: &mut [Value], easy: &Band, applies: bool) -> Value {
    let mut dose = measure(days, easy);
    if !applies || dose.fits() {
        return dose.report(applies, false);
    }
    let mut keys = Vec::new();
    for (d, day) in days.iter().enumerate() {
        for (k, x) in sessions(day).iter().enumerate() {
            if x["run"] == true
                && x["key"] == true
                && !matches!(x["kind"].as_str(), Some("race" | "test" | "long"))
                && hard_minutes(x, easy) > 0.0
            {
                keys.push((d, k, x.clone()));
            }
        }
    }
    if keys.is_empty() {
        return dose.report(applies, false);
    }
    let original = dose.hard;
    let mut best = Vec::new();
    for pct in (50..100).rev() {
        for (d, k, x) in &keys {
            days[*d]["sessions"][*k] = scale(x, pct as f64 / 100.0);
        }
        let candidate = measure(days, easy);
        if (candidate.fits() && (!dose.fits() || candidate.hard > dose.hard))
            || (!dose.fits()
                && candidate.hard - LIMIT * candidate.run < dose.hard - LIMIT * dose.run)
        {
            dose = candidate;
            best = keys
                .iter()
                .map(|(d, k, _)| days[*d]["sessions"][*k].clone())
                .collect();
        }
    }
    for (i, (d, k, x)) in keys.into_iter().enumerate() {
        days[d]["sessions"][k] = best.get(i).cloned().unwrap_or(x);
    }
    dose.report(applies, dose.hard < original)
}

/// Compare the proposed single-session distance to actual recorded runs, never to
/// a weekly ratio. Three qualifying runs is a data sufficiency heuristic only.
pub(super) fn exposure(reference: &[f64], proposal: &[Value]) -> Value {
    let longest = reference.iter().copied().reduce(f64::max);
    let planned = proposal
        .iter()
        .filter(|x| x["run"] == true)
        .filter_map(|x| x["km_est"].as_f64())
        .reduce(f64::max);
    let ratio = planned
        .zip(longest)
        .filter(|(_, l)| *l > 0.0 && reference.len() >= 3)
        .map(|(p, l)| p / l);
    json!({
        "reference_runs": reference.len(), "longest_km_30d": longest.map(|v| super::round(v, 2)),
        "planned_km_est": planned, "ratio": ratio.map(|v| super::round(v, 3)),
        "above_reference": ratio.map(|r| r > 1.10),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{easy, guide_phases, paces, test_session, threshold};
    use super::*;

    #[test]
    fn distance_comparison_is_per_run_and_can_abstain() {
        let session = [json!({"run":true,"km_est":11.1})];
        assert!(exposure(&[10.0], &session)["above_reference"].is_null());
        assert_eq!(
            exposure(&[10.0, 6.0, 8.0], &session)["above_reference"],
            true
        );
        assert_eq!(
            exposure(&[11.0, 6.0, 8.0], &session)["above_reference"],
            false
        );
    }

    #[test]
    fn small_cut_matches_the_guide_and_preserves_jogs() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let x = scale(&json!(threshold(&p, 2, 25.0)), 0.8);
        assert!(x["summary"].as_str().unwrap().starts_with("2 × 20 min"));
        assert_eq!(x["minutes"], 69.0);
        let phases = guide_phases(&x);
        let seconds = |kind: &str| {
            phases
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| s["kind"] == kind)
                .map(|s| s["dur_s"].as_f64().unwrap())
                .sum::<f64>()
        };
        assert_eq!(seconds("work"), 2400.0);
        assert_eq!(seconds("recovery"), 240.0);
    }

    #[test]
    fn budget_uses_the_new_denominator_and_skips_missed_credit() {
        let p = paces(Some(45.0), 170.0, 190.0, Some(300.0), 225.0);
        let mut days = vec![
            json!({"sessions":[threshold(&p, 2, 25.0)]}),
            json!({"sessions":[easy(&p, 90.0, "EF")]}),
        ];
        let report = intensity_envelope(&mut days, &p.easy, true);
        assert_eq!(report["trimmed"], true);
        assert_eq!(report["over_budget"], false);
        assert!(measure(&days, &p.easy).fits());
        days[1]["status"] = json!("missed");
        assert!(!within_budget(
            &json!({"days":days}),
            0,
            sessions(&days[0]),
            &p.easy
        ));
        let mut fixed = vec![json!({"sessions":[test_session(&p)]})];
        // a 30-min test is never truncated and does not count against the 25 % envelope (13 Dec)
        let report = intensity_envelope(&mut fixed, &p.easy, true);
        assert_eq!(report["over_budget"], false);
        assert_eq!(report["trimmed"], false);
    }
}
