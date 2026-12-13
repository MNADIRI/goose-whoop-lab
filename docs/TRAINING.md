# Integrated recovery score and training plan

Rust: `Rust/core/src/health_indices.rs` (`recovery_v3`), `Rust/core/src/training_plan.rs` (bridge `training.settings`,
`training.checkin`; the plan is part of `whoop_lab.analyze` → `training`) · Swift: `GooseSwift/FormeTrainingView.swift`
(Plan tab), Today → "Ta journée", widget card "Journée" (`daily_context.rs` metric `workout`).

Current policy, rationale, test cases and next experiments are documented in [the plan-7 review](review/PLAN_7.md). Older numbered sections record the evolution of the engine.

**Integration of plan 7 (13 Dec).** The athlete asked to be pushed to the goal, not protected by default. Kept from the
review: measurement fixes (non-wear is not rest, no self-baseline for the 7-night HRV, morning cut-off for HRR and load,
HRR and HR-speed coverage gates, per-run reference medians, honest 2 × 25 min reductions, frozen validation of the
state model and of the recovery weights). Not kept, the former rules stay: boosts on any one physiological positive
(not HRV trend + form + energy and legs >= 4 together); +15 % volume unless a *measured* drift, low recovery or deep
fatigue says otherwise (missing data does not block it); a "watch" health day halves the long run instead of 20 min
easy; a test or race is replaced only when the cuts go below 60 %; boosts and catch-ups are not vetoed by HRV
quality, single-run distance or the weekly hard share; tests, races and long-run finishes do not count against the
25 % envelope; the sleep-debt term keeps its bonus on a week with a missing night.

## 1. Recovery v3 (`indices.recovery`; v2 kept as `indices.recovery_v2`)

Night physiology uses the previous ≤ 30 nights. From seven values the reference uses the median and 1.4826 × MAD. Sleep duration, debt, load and subjective ratings have separate scales. These weights are engineering priors.

| Signal | Weight | Direction | Literature |
|---|---|---|---|
| ln RMSSD tonight | 0.22 | higher = better | Plews 2012/2013, Buchheit 2014 |
| ln RMSSD 7-night rolling mean vs the nights before | 0.13 | higher = better | Plews 2013, Kiviniemi 2007, Javaloyes 2019 |
| Resting HR | 0.13 | lower = better | Buchheit 2014 |
| Sleep duration / need (480 min) | 0.12 | ((a/need)∧1.1 − 0.90)/0.10 | Fullagar 2015, Mah 2011 |
| Sleep score | 0.08 | (score − 75)/12 | |
| Sleep debt over 7 nights | 0.05 | −(h/3 − 0.5) | Van Dongen 2003, Belenky 2003 |
| Residual load: yesterday + ½ day before vs 1.5 × daily mean (28 d), blended 60/40 with Banister TSB/CTL once calibrated | 0.12 | less = better | Banister 1991, Busso 2003 |
| Respiration above baseline | 0.04 | only upward deviations | |
| Skin temperature above baseline (> 0.5 SD) | 0.03 | only upward deviations | Mishra 2020 |
| HR recovery 60 s after the latest effort | 0.03 | higher = better | Lamberts 2011, Daanen 2012 |
| Morning check-in: energy + legs (1–5) | 0.15 | ((e−3)+(l−3))/2 × 1.2 | Saw 2016, Hooper & Mackinnon 1995 |
| Vascular: night diastolic delay adjusted on HR, respiration and HRV (`blood_pressure.rs`) | 0 (shadow) → 0.04 | longer = better | Vlachopoulos 2005 |

**Personalisation** (`recovery_validation`). Fit each eligible component on at least 30 paired mornings before the last 10.
Retain the bounded multipliers only if the positive correlation of the objective composite with reported energy/legs
improves by ≥0.02 on the reserved mornings. Pulse shape additionally requires partial r ≥0.30 in training and incremental
benefit on all ten paired mornings. Neither predictor includes the subjective component. This is model selection.
The check-in still counts in the displayed score. HRR and load are taken from prior days only.

Weighted mean of the available z (clamped ±3, weights renormalised), score = 100 / (1 + e^(−1.6 (z + 0.3))) so z = 0 → 62.
Caps: early-warning "alert" → 33, "watch" → 60, < 5 h of sleep → 50, HRV ≤ −2 SD with resting HR ≥ +1 SD → 40. No score
without 3 HRV nights. Output: components (weight, z, contribution), the 3 strongest drivers in words, caps, confidence
(share of the total weight available).

Real data 14 Nov – 1 Dec 2026 (v2 → v3): same direction every day, fewer extremes (16 Nov 4 → 10, 25 Nov 83 → 73),
short-sleep nights pulled down (28 Nov 36 → 33), drivers named (1 Dec: HRV of the night −, sleep debt −, sleep duration +).

## 2. Training plan (`training_plan.rs`, `plan-2`)

UI: one **Sport** tab (`FormeSportView`, replaces the former Effort and Plan tabs; the day-strain detail stays reachable
from Today). Week strip with ‹ › (last / this / next week) and selectable days; the selected day shows every session in
full (steps, paces or heart rate, intensity profile), then what was recorded that day; today adds the morning check-in
and "Pourquoi cette séance" (dimensions to watch + changes). Then the week (run volume, key sessions, intensity split,
load), progression (calibration or level + predictor, goal and phases, zones), history, settings. While today's session
is on screen the tab bar's ▶︎ turns into a pulsing green "Démarrer" that starts it directly (GPS for a run).

- **No borrowed data.** Running level = VDOT (Daniels & Gilbert) from the user's own measurements only: a 30-min field
  test or a race entered in the app, or ≥ 2 GPS runs of ≥ 20 min (VO2 of the pace / %HRR, Swain & Leutholtz 1997).
  Until then the plan is in **calibration**: every target is a heart-rate range from the threshold HR, estimated at 85 %
  of the heart-rate reserve (rest = 7-night median, max = observed or Tanaka) and replaced by the test. Predictions and
  the goal projection appear once calibrated. (plan-1 had seeded the level from screenshots of another person's app;
  `load_settings` removes that reference.)
- **Paces** once calibrated: recovery 55–62 %, easy 62–74 %, threshold 86–90 %, VO2max 95–100 %, speed 104–108 % of
  VDOT; heart rate from the threshold HR (easy 80–89 %, threshold 95–102 %, VO2max 102–108 %).
- **Periodisation** back from race day (base ≥ 16 weeks out, build 8–15, specific 2–7, taper 1, race week), every 4th
  week ×0.7, volume +7 %/loading week from max(30 × runs + 10, last 3 weeks), capped 260/320/340 min, reset to what was
  done × 1.15 when last week reached < 70 % of its plan. 4 runs default (Tue, Thu key; Sat easy; Sun long), strength
  Tue + Fri; a test every base week until calibrated.

### Morning adaptation: six dimensions (green / amber / red)

| Dimension | Amber | Red | Literature |
|---|---|---|---|
| Health | 2 signals off ("watch") | illness signals ("alert"); the decoded optical SpO₂ is kept out of the vote until validated | Mishra 2020; Eichner 1993 "neck check" |
| Nervous system | 7-night ln RMSSD ≤ −0.5 SD (outside the SWC band), tonight ≤ −1 SD, RHR ≥ +1 SD, CV ≥ 12 % with a falling mean, yesterday's run ≥ 5 bpm above the usual heart rate at the same speed | 7-night ≤ −1.5 SD, tonight ≤ −2 SD, RHR ≥ +2 SD, mean of the HRV and RHR z-scores ≤ −1.5 | Plews 2012/2013, Kiviniemi 2007, Buchheit 2014 |
| Sleep | < 7 h, 7-night debt ≥ 5 h | < 6 h | Fullagar 2015, Milewski 2014 |
| Muscles & tendons | legs 2/5, strength yesterday, hard run yesterday, ≥ 60 min tennis yesterday | legs 1/5, 3 causes together | Cheung 2003, Burke 2011 |
| Load | ACWR > 1.3 only with another sign of fatigue (muscles, sleep, nervous system, energy ≤ 2), monotony > 2, TSB/CTL < −0.3 | — | Gabbett 2016 read with Impellizzeri 2020, Foster 1998, Banister |
| Energy | 2/5; easy run yesterday (≥ 70 % below zone 3) rated ≥ 7/10 | 1/5 | Saw 2016; session RPE, Foster 2001 |

The recovery score itself is not a vote: it already contains sleep, load and the check-in, which have their own
dimensions (no composite counted together with its components). A dimension without data is "not observed", never green: the day stays "kept" (not "go"), and the boost and the
catch-up of a missed key session need every dimension observed and green. A session rated ≥ 9/10 yesterday is a
muscular amber.

The daily load series (ACWR, monotony, Banister) keeps the calendar: a day counts only with ≥ 12 h of wear, one
isolated missing day is filled with the median of the observed days, two missing days in a row (or a missing
yesterday) end the series. The recommended weekly load appears after 21 consecutive days.

Rules by session type (each change is written out with its cause):
- **Health red** → rest, the key session is moved. **Health amber** → ≤ 30 min very easy, key session moved.
- **Intense session**: any red in nervous system / sleep / muscles / energy → easy run (70 %, 25–45 min) and the key
  session moves to the first later day that is not key and not next to a key day (or the day before the long run, which
  then becomes easy and 20 % shorter); amber nervous system → one intensity notch down (VO2max intervals → threshold,
  Javaloyes 2019) or −20 % intense volume; amber sleep −15 %; amber muscles −15 % (hills → flat strides); amber energy
  −10 %; load amber −15 % / red −30 %; factors multiply, never below 2 repetitions.
- **Long run**: red nervous system or muscles −40 %; amber −15 % / −10 %; red sleep or load −25 %; easy pace only.
- **Easy run**: red nervous system or sleep, or amber health → recovery run (70 %).
- **Strength**: red muscles / nervous system or amber health → upper body + core only.
- All green with at least one physiological positive → "one more repetition possible" (13 Dec).
- A key session missed earlier in the week is caught up on an easy day when everything is green, yesterday was not hard
  and tomorrow is not key. Levels: go (all green) / kept (unchanged, something to watch) / modulated / easy / rest.

Tracking: days matched to the recorded sport sessions (done / partial / missed / other sport), compliance, key sessions,
intensity split from run HR (target ≈ 80 % easy, Seiler 2010), efficiency factor trend, weekly load vs 0.8–1.3 × chronic.
The stored week (`training_weeks`) is fixed at first computation and rebuilt when the settings, the engine version or
the calibrated level change.

## 3. Calibration from the Strava archive (`plan-3`, `lab/strava/`)

`parse.py` reads every run of a Strava export (GPX / TCX / FIT, gzipped or not; GPS jumps > 8 m/s dropped) and finds the
best efforts (400 m … half marathon) with an exact-distance two-pointer on the track; `analyse.py` prints volumes, records,
races, quarterly VDOT and the last year run by run; `calibrate.py` writes `strava_history.json`:
- level before the break = median of {95th percentile of the training best efforts 3–10 km of the last 120 days (sub-
  maximal), habitual 6–11 km pace read as 80 % and 85 % of VO2max} (the export has no heart rate);
- detraining: −1.2 %/week beyond 2 weeks without running, capped at −8 % (Mujika & Padilla 2000; strength and tennis kept);
- peak = official race (20 km de Bruxelles 2024, 1:19:50 → VDOT 54.8), never a GPS segment;
- recent volume = last 10 weeks before the break.
The file is copied to the app's Documents (`devicectl device copy to … Documents/strava_history.json`); at launch
`TrainingHistoryImport` stores it in the plan settings (`history`) and deletes the file. The plan then uses it as a
provisional level (source "historique Strava") until the 30-min test or 2 GPS runs exist (the test stays planned), the
previous best as the projection ceiling (a runner who has been fitter regains faster), and 110 % of the recent weekly
minutes (floor 90) as the restart volume.

1 Dec 2026 (450 runs since 2019, 3 974 km): pre-break VDOT 45.5, 49 days without running → current 42.7 (40.7–44.7);
easy 5'33"–6'23"/km (the habitual 4'43"/km is a moderate pace), threshold 4'45"–4'55"/km; 20 km now ≈ 1:39; projection
for 30 May 2027 1:19:50–1:32:46, realistic ≈ 1:26; 1:15 needs VDOT 58.9, above the lifetime best.

## 4. Goal-driven plan (`plan-4`, `ambitious`, default on)

The plan is built backwards from the target time instead of from a cautious projection.
- **Trajectory**: from the level at the start of the plan (`start_vdot`) to the goal level (1:15 → VDOT 58.9) on race
  day, v(w) = v0 + (goal − v0)·(1 − e^(−w/16)) / (1 − e^(−W/16)): the fastest gains come first, as for a runner returning
  to a level already reached. A checkpoint every 4 weeks (10 km and 20 km equivalents); each recovery week replaces
  Thursday's key session by a **30-min test**, which resets the measured level. Status: ahead (≥ +0.5), on track
  (≥ −1), behind, to confirm (level still from history).
- **Paces**: from the measured level pushed toward the trajectory, never more than +2 VDOT above what was measured
  (Daniels: raise the VDOT used for training by small steps, confirmed by a race or a test).
- **Volume**: +10 % per loading week (1 lighter week in 4), caps 300 / 380 / 420 min (base / build / specific, ≈ 80 km
  at the peak); runs per week rise with the phase: as set for the first 3 weeks, then ≥ 5, ≥ 6 in the specific phase
  (strength 1×/week there); long run up to 90 / 115 / 120 min, finishing at 20 km pace in the build and specific phases.
- **Key sessions**: base = strides, hill sprints, cruise intervals 4 × 5 min, threshold 3 × 6 → 25 min; build = VO2max
  5 × 3 → 6 × 5 min and threshold 3 × 10 → 40 min; specific = goal-pace repetitions (10 + k × 90 s at 3'45"/km, full
  jog recovery) alternating with 20 km-pace blocks 3 × 15 → 3 × 20 min, plus threshold; taper = race pace 4 × 5 min and
  6 goal-pace repetitions.
- The morning adaptation (six dimensions) is unchanged: ambition never overrides a red signal.

## 5. Dynamic level (`plan-6`): no field test

The level is no longer set by a 30-min test. `level_model` keeps it as a state updated by every piece of evidence,
like a one-dimensional Kalman filter (gain 0.35 × weight, bounded 0.05–0.7), with detraining between observations
(−1.2 %/week beyond 2 weeks, at most −8 %):
- **each run** (≥ 15 min moving): VO2 of its grade-adjusted pace ÷ share of the heart-rate reserve (Swain), weight =
  moving minutes / 40 (0.3–1);
- **heart-rate / speed relation** of the last 6 weeks (15 s samples after the first 5 min, 4-bpm bins, weighted line
  through ≥ 3 bins over ≥ 12 bpm): speed at the threshold heart rate → VDOT = VO2(v_T) / 0.88, weight 1.5 (0.75 when
  extrapolated > 15 bpm above the highest bin);
- **a race** entered by the user (or a 30-min time trial, optional), weight 3;
- execution (held, too fast, too slow) no longer moves the level: the run already counts through its own pace and
  heart rate, and adherence to a target is not a fitness measure (`plan-6`). A run whose GPS covers < 90 % of the
  session, or whose heart rate covers < 80 % of the GPS points, gives no level.
Start: the level before the last break on the date of the last run (history), so the model applies the detraining to
today itself. Provisional until 3 observations. The threshold heart rate rises to the best 20-min mean heart rate of
the last 8 weeks (bounded by 0.93 × HRmax, never below 85 % of the reserve) and is stored (`auto_lthr`) so the session
zones use it. The plan never schedules a test; the trace (curve + the last sessions that moved the level) is shown in
Sport › Progression.

## 6. Execution of a run (`plan-6`)

Starting today's session from Sport stores the adapted prescription and its start time with the recording
(`sport_prescriptions`); the live screen follows the blocks (label, target, recovery between repetitions) and warns
after 30 s of fresh heart rate above the ceiling of a block ≥ 3 min. A run detected automatically is compared with
the day's planned run (its longest run only, aligned on the run start).

The verdict uses only the work intervals of the main block (`work_min` of each step): a 15-s bin counts when its whole
span (pace: −15 s to +30 s; heart rate: 0 to +15 s) sits inside a work interval, and ≥ 70 % of the planned work time
must be recorded. For repetitions the plan is first aligned on the recorded pace: shift of −2 to +5 min (15-s steps)
that best separates recovery from work, the smallest shift within 2 s/km of the best, only with a contrast ≥ 10 s/km.
Held ≥ 70 % inside the band (pace ± 5 s, heart rate ± 3 bpm), too fast / too slow ≥ 30 % outside.

**Effort ressenti** (session RPE, CR-10): rated 0–10 on any finished session; perceived load = rating × minutes, shown
on the session and summed per day (`actual.srpe`). It feeds the next morning (energy, muscles).

## 7. Heart rate at equal speed and critical speed (`plan-6`)

**Heart rate at equal speed** (`training.hr_response[id]`, Buchheit 2014): for each run, the 15-s bins of minutes
5–45 on flat ground (|grade| ≤ 3 %) are matched by speed (5 m/min bins) with the runs of the 6 previous weeks
(≥ 2 runs, ≥ 8 reference samples per bin); the median difference over ≥ 5 matched minutes is the heart rate above
(+) or below (−) the usual one at that speed. Yesterday's run ≥ +5 bpm is a nervous-system amber the next morning
(fatigue, heat, dehydration, illness). Shown in the session (Physiologie › Pouls à allure égale).

**Critical speed** (`fitness.critical_speed`, Jones & Vanhatalo 2017): linear fit distance = CS × time + D′ on
the best 1 km / 1 mile / 5 km / 10 km of the last 12 weeks lasting 2–25 min (≥ 3 efforts, longest ≥ 3 × shortest).
`ok` when r² ≥ 0.98, 0 ≤ D′ ≤ 500 m and CS ≥ 92 % of the threshold speed of the level; `submaximal` below (training
efforts, not a capacity), `pending` without enough efforts. Informational: the same runs already feed the level, so
it is not a second level observation. Shown in Sport › Progression with the goal pace as a share of CS.

## 8. Dynamics and double counting (`plan-6`)

**Three time scales.**
- *Each session*: the level (VDOT) moves (`level_model`), and with it the paces of the current week (the week is
  rebuilt with the new paces; its volume and type stay as decided on its first day).
- *Each morning*: seven dimensions adjust today's session (cut, intensity notch, endurance instead, key session
  moved, or one more repetition on a green day).
- *Each week* (first day): volume = growth curve (+10 %/loading week, every 4th week −30 %), corrected by what was
  really done (< 70 % → restart from it; 70–90 % → no growth) and by the state of the last days: mean recovery
  score < 45 over 7 days, Banister balance < −0.3 of fitness, or 7-night HRV ≤ −1 SD → recovery week now (`deload_reason`).

**Seventh dimension, `response` (« Dernière séance »)**: yesterday's session judged once — execution (key session
< 50 % in target and too slow), perception (easy run ≥ 7/10 for a low heart rate; any session ≥ 9/10), heart (≥ +5 bpm
at the same speed). Amber with one channel, red when two agree. These signals used to flag the load, energy, muscle
and nervous-system dimensions: one bad session could cut the next day three times.

**No stacking of correlated reductions.** Cuts are grouped: 0 = whole-body physiology (health, nervous system, sleep:
a short night lowers HRV, an infection raises resting HR), 1 = mechanical strain (legs, load, yesterday's response:
the same sessions feed all three), 2 = morning energy. Within a group the strongest cut applies, groups multiply,
an intensity notch covers its whole group; < 60 % left → endurance and the key session moves. In a recovery week the
amber cuts count half (the volume is already −30 %).

**Upside (plan-7, as reviewed; not kept 13 Dec, see above).** Require all dimensions green and observed, good night RR quality, five HRV nights,
7-night HRV ≥ +0.5 SD, supportive load balance or exercise response and both reports ≥4/5.
Respect existing shift, ACWR, deload and taper exclusions. Simulate the resulting week, check single-run exposure
and prevent a second increase in accelerated weeks. The same optional limits guard new catch-ups.

**Goal vs state.** The goal acts on the paces (at most +2 VDOT above the measured level, toward the trajectory), the
volume curve, the number of runs and the goal-pace sessions; the state only acts on the day (and on the week through
the deload). The goal never overrides a red signal, and a "behind" status never adds load: it is reported.

**Other double counts removed.** Relation pace–HR: same runs as the per-run level observations → half weight (0.75).
Recovery score: its sleep-quality component excluded the duration it already counted (continuity, regularity,
architecture only, against the athlete's own nights); the score itself is not a vote of the morning dimensions.
Kept on purpose: 7-night HRV includes tonight (acute vs trend, Plews 2013), the safety caps of the recovery score
(ceilings, not additions).

## 9. On-call rota (`settings.duties`)

Each duty day has a kind: `weekend_day` (8–20 h) and `astreinte` (8–21 h) leave no session; `night` (17 h – 8 h) keeps
a short easy run in the morning (≤ 45 min); `recovery` (day after a night) gets a recovery run decided in the
morning; `half_recovery` (back at 14 h) keeps all but the long run; `weekend_recovery` is a free day, preferred for a
key session or the long run. Edited in Sport › Réglages › Gardes et astreintes (a night adds its recovery day), or
imported from `Documents/duties.json`; any change rebuilds the current week (days to come only).

**Placement for compliance** (`place_around_duties`). Sessions that do not fit their day are moved. The hard ones
(long run, key sessions), displaced or still to come, are placed together by trying every combination of allowed
days: fewest hard days in a row (100 per pair), then the smallest moves, the long run preferably on a weekend or a
free day of the rota; the race never moves. Easy runs and strength then take the nearest free day; what finds no
day is dropped and said (`duty_notes`). The weekly template itself now keeps its two key days ≥ 48 h apart and off
the long run's neighbours when possible (with 5 runs it used to put them on Tuesday and Wednesday).

**After a shift** (sleep loss lowers endurance performance, Fullagar 2015; recovery over 24–48 h). Recovery day,
from the sleep recorded during the night shift: < 3 h → rest; 3–5 h → 20 min very easy, optional; ≥ 5 h → 30 min
easy. Two days after: key session −20 % (< 3 h) or −10 % (3–5 h); the day after a 12-hour day shift: −10 %. These
cuts belong to the whole-body group with sleep and the nervous system (no double cut), block the green-day boost,
and no key session is moved or caught up onto a duty day.

## 10. Moves, catch-ups and key-session credit

Key sessions moved by a red morning and catch-ups are stored (`training_state.moves`) and replayed on the weeks
(`apply_moves`): the move survives the next days and the rebuilds, a session run anyway on its day is not moved
again, a missed session is caught up once, and on Sunday the next Monday's key session counts as "tomorrow".
A key day is credited on its specific work (`key_quality`: execution of the main block recorded → `met`; pace or
heart rate recorded without it → `not_met`; neither → `unknown`), never on minutes alone. A late sync that moves
last week's compliance to another band (< 70 / 70–90 / ≥ 90 %) re-decides this week's volume. Only runs labelled as
such, or with a GPS track at running pace, update the level.

## 11. Dose and physiology fixes (review of 2 Dec 2026)

- **Start volume fixed** (`settings.start_min`) when the plan is first computed: the growth curve (+10 %/loading week)
  applies to it. It used to be rebuilt from the last three weeks, which already contained the growth: compounded.
- **A reduction reduces.** An intensity notch keeps the work time (5 × 3 min VO₂max → 5 × 3 min threshold; it
  used to become 5 × 5 min). `scale` updates the continuous block's work time, the summary and the distance.
- **A boost stays within +20 % of work**: one more repetition only from 5 repetitions, otherwise each effort 10 %
  longer (2 × 25 min used to become 3 × 25).
- **Health first**: the illness veto comes before the post-night rule; a health amber gives 20 min very easy at
  most, only without fever, aches or breathing discomfort (IOC consensus 2022), instead of the "above the neck" rule.
- **Race week anchored on the race weekday**: race pace 5 days before, strides 3 days before, rest 2 days before,
  opener the day before, recovery after the race. **Taper** = 40–60 % less than the volume really run over the
  three previous weeks (Wang 2023), intensity kept.
- **Intensity envelope**: prescribed hard minutes (efforts of repeated blocks, continuous blocks faster than easy,
  a long run's fast finish) target ≤ 25 % of the week's running time outside taper and race weeks; above it the key
  sessions other than the long run are re-evaluated at 1% intervals down to half dose. Tests and races are fixed. Infeasibility is explicit. `week.dose` reports run_min,
  hard_min, hard_pct, hard days and whether it trimmed.
- **A race of the last 4 weeks sets the level at once** (the model's 70 % step is skipped upward).
- Estimated distance counts recoveries at a trot (35 % slower than the effort).

Not done (needs data or new inputs): comparing several candidate plans on a 4–6-week horizon, a progression-rate model
from the Strava history, lactate/ventilatory thresholds entered by hand, strength detail (sets, RIR, plyometric
contacts).

## 12. Faster adaptation from the heart rate of each session

- **Cardiac cost of a key session** (`execution`): median heart rate of the efforts only (from a third of each effort,
  at most 1 min, the heart lagging) against the heart-rate band of that pace domain: held (or faster) with the heart
  ≥ 2 bpm under its band → `cardio: easy`; above it → `hard`; otherwise `expected`. Shown on the session.
- **Level from the work blocks**: a key session started from the plan updates the level from the pace and heart rate
  of its efforts (Swain, %HRR 0.6–0.98), weight 1.5 (× work done), instead of the whole-run average diluted by the
  warm-up and the recoveries: a session easy for the heart lifts the level, hence the paces, at the next calculation.
- **Next day**: a key session of the last 7 days easy for the heart is a physiological positive (one more repetition
  or 10 % longer efforts on a fully green morning); a key session harder than expected for the heart is the cardiac
  channel of the « Dernière séance » dimension (counted once with the heart rate at equal speed).
- **Week to week**: the loading volume grows from last week's (`load_target`): +15 % when last week was absorbed —
  done ≥ 95 %, ≥ 1 key session easy for the heart, measured long-run absolute decoupling ≤ 5 %, mean recovery
  ≥ 60, calibrated Banister balance ≥ −0.1 with all conditions observed — otherwise +10 % (+7 % standard); a recovery week keeps it for the week after.
- **Heart-rate recovery** in the recovery score: latest eligible run in the preceding seven days ending at ≥130 bpm.
  Each new HRR window requires ≥8 of 11 seconds. Recovery conditions can still differ.

Measured but not available during runs on this strap: R-R intervals (none sent in motion, so no recovery HRV and no
respiration while running). Wrist cadence is recorded (≈ 146 steps/min at 4'49"/km on 1 Dec, consistent with the step
counter) but not validated against a foot pod, so it informs no decision.

## 13. What a session records, and where the engine uses it

| Variable | Source | Used for |
|---|---|---|
| Heart rate 1 Hz | strap (live packet 40, history R18) | zones, TRIMP/load, work-block cost, HR at equal speed, level (Swain), decoupling, HRR |
| R-R intervals | strap, at rest only (withheld in motion) + generic profile trial | recovery HRV (2–3 min after the stop), recovery breathing, `rr_coverage_*` |
| GPS track, speed, altitude | iPhone | distance, pace, grade-adjusted pace, splits, best efforts, critical speed, execution |
| Elevation gain / grade | iPhone altitude | GAP (level), flat filter of HR at equal speed |
| Cadence, steps | strap (wrist) | shown; not a decision input (not validated) |
| Skin temperature | strap | shown (heat context); not a decision input |
| Accelerometer / gyroscope 100 Hz | strap IMU | detection, sets/strokes, cancel gesture |
| RPE 0–10 | athlete | « Dernière séance » (perception channel), perceived load |
| Execution of the blocks | plan + series | key-session credit, cardiac cost, level from work blocks, next day |
| HRR at 1 min (runs ending ≥ 130 bpm) | strap after the stop | recovery score; « Dernière séance » heart channel (z ≤ −1.5 vs previous runs), positive when z ≥ +1 |
| Decoupling (Pa:HR) | GPS + HR | volume growth (long run ≤ 5 % for +15 %) |

## 14. Bilan de la semaine (`weekly.rs`, `weekly-2`)

Le résumé du samedi au vendredi (carte Indicateurs, notification du vendredi à 19 h) ajoute un bilan. Chaque phrase
s'appuie sur un chiffre de la semaine ; ce qui n'a pas été mesuré n'est pas dit.

- **Sport**
  - Sorties, kilomètres et temps de course, comparés à la semaine précédente, plus les autres séances.
  - Part du plan suivie et séances clés faites.
  - Séances courues trop vite, d'après les exécutions du plan : le footing le plus éloigné de sa cible est cité en
    premier.
  - Part du temps en zone haute.
  - Évolution du VDOT et temps estimé sur 20 km.
  - Jours de charge d'affilée.
- **Récupération**
  - Score moyen et nombre de jours verts, jaunes et rouges.
  - VFC et pouls de repos comparés aux normales personnelles.
  - Conclusion : si VFC basse et pouls haut vont ensemble, la charge n'est pas absorbée ; si un seul des deux
    signaux est là, la charge passe mais sans marge.
- **Sommeil**
  - Durée moyenne et dette par rapport à 8 h, nuits sous 6 h.
  - Efficacité.
  - Régularité de l'heure de lever.
- **Semaine prochaine** (`training.next_week`)
  - Minutes de course prévues et variation, séances clés, minutes d'intensité, phase.
  - Pourquoi : plan suivi et charge sûre (on progresse), plan peu suivi (le volume ne monte pas), fatigue (contrôlée
    chaque matin), allures trop rapides (plafond de pouls).
  - Séances déplacées et gardes de la semaine.
- **Conseils** : 4 au plus, par priorité. Sommeil d'abord si la dette atteint 5 h ou plus, puis fatigue, allures
  faciles, jour off, régularité, photo du tapis manquante, placement du renforcement.

La notification ajoute une ligne « → Semaine prochaine : … ».

## 15. A session already run stays on its day (5 Dec 2026)

On 5 Dec the treadmill run had been started from the plan as "Sortie longue (raccourcie)". Its photo gave the level a new measure (VDOT 45.2 → 44.9). That rebuilt the current week (new paces). The rebuild placed the sessions as if from today. Saturday was already run and so no longer free, so Sunday's long run (Sunday being a weekend duty) found no slot and was dropped. Saturday then showed the default "Footing facile", as if the session run were not the one planned.

- **A day run from the plan shows the prescribed session** (`apply_prescriptions`). It shows the session stored with the run (`sport_prescriptions`), whatever the week later became. Strength on the same day stays.
- **A mid-week rebuild keeps the days already lived.** It places the sessions around the rota as on the week's first day (`placed_from`, stored with the week), so the moves and notes stay the same. Only the days still to come get the new paces and volume.
