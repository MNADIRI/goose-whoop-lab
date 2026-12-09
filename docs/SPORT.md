# Sport Intelligence Engine

Rust: `Rust/core/src/sport.rs` (bridge `sport.*`) · Swift: `GooseSwift/Sport.swift` (controller + Sport tab) ·
offline: `lab/sport/` · sensor facts: docs/SENSORS.md.

## 1. Inputs and acquisition (tiered)

| Tier | Stream | Rate | When | Role |
|---|---|---|---|---|
| 1 | R18 history (HR, steps, firmware still/walk/run, cadence, dynamic accel, gravity) | 1 Hz | always (strap memory), reaches the phone at each sync | detection, pre-activity buffer, backdating |
| 2 | packet 40 live HR + R-R | 1 Hz | `watch` → end of post-buffer | real-time HR (no sync lag) |
| 2 | R21 live IMU (accel ±8 g, gyro ±2000 °/s) | 100 Hz | `watch` → end of post-buffer | strokes, sets, reps, phases, exercise signature |

- Sync interval: 300 s at rest, **120 s** while `watch`/`active`/`ending` (R18 lag ≤ 2 min).
- Streams: `3 [1]` + `106 [1,1]` on; `106 [1,0]` then `3 [0]` off. Never touched while the smart wake is armed.
- Stored as received: `sport_live` (ts, hr, rr, arrival), `sport_imu` (record ts = u32 + u16/32768, arrival, full
  CRC-checked frame). Strap clock for every event; phone arrival kept for latency studies. Raw frames also go to the
  whoop-lab raw export as before.
- Buffers: pre 120 s (R18 always exists; IMU only from `watch`), post 180 s (streams stay on through `ending`).

## 2. Online detection (`sport.update`, every 30 s and after each sync)

Per-minute features → minute score (logistic on %HR reserve + motion, `minute_score`):
- %HRR = (HR − rest)/(HRmax − rest); rest = p5 of sleep HR (7 d), HRmax = max(Tanaka, observed p99.98, 30 d).
- motion = max(steps, R18 dynamic accel, IMU dynamic accel, gravity-vector change).
- ≥ 120 steps/min or firmware "run" → active.

Heart rate + motion only open the **watch** (IMU on). A session needs the **signature of a sport** (`signature`), because
an active life is full of short efforts (stairs, running to the kitchen / the office) — 11 Nov 16:53 was one:
- running: ≥ 3 of the last 5 minutes at ≥ 140 steps/min or firmware "run";
- tennis: ≥ 3 isolated strokes in the last 5 minutes (IMU);
- strength: ≥ 2 periodic sets of ≥ 4 reps in the last 10 minutes (IMU);
- sustained: ≥ 8 of the last 10 minutes at ≥ 50 % HRR (other sports, days without IMU).
Replay 10–12 Nov (R18 only): 24 watch episodes, 23 dropped, 1 session = the tennis match (11:57–13:35, tennis 0.90).

State machine: `idle → watch` (any minute > 0.35 in the last 3) · `watch → active` (≥ 3 active of 6 **and** a sport
signature; start backdated to the first active minute, gaps ≤ 2 min, minus pre-buffer) · `watch → idle` after 8 quiet
minutes or 20 min without signature, or 8 min with nothing promising (heart-rate reserve < 0.3 and no stroke, set,
running, play or sustained minute), followed by a 15 min cool-down that only a clear effort (minute > 0.7) overrides
(logged with the signature values as a negative example) · `active → ending`
after 6 min quiet (rests between sets / games) · `→ ended` after 10 min quiet (end = last active minute + post-buffer) ·
sessions shorter than 8 min are discarded (stairs, a sprint to the bus). Manual start/stop overrides everything and is a
label.

**After a manual stop** nothing opens automatically until the body has settled: ≥ 20 min after the stop and 5 calm
minutes in a row (minute score ≤ 0.35: heart rate near rest, no sustained motion), at most 3 h; only minutes after
that calm can start a session, so none is backdated into the closed one (1 Dec: a run stopped at 20:23 reopened at
once as a "musculation" session backdated to 19:57). Cancelling the current session blocks detection 30 min, like a
triple tap. A session closed by hand is analysed at the stop, before its post-exercise minutes exist; it is analysed
again once the strap has delivered them (≥ 90 s of heart rate between +60 and +180 s, within 6 h): heart-rate
recovery at 1–2 min and recovery HRV.

**Catch-up (`sport.backfill`)** replays history the live engine did not see (app stopped, strap out of range), up to
10 min before the newest synced second, never into what the live engine follows. A session still open at the end of the
synced history is dropped and its window replayed once the rest has arrived; sessions left open by an earlier replay are
cleaned up the same way (17 Nov: the app was killed by iOS at 19:24, the 19:35 gym session sat "active" and invisible).

**Type without IMU (R18 only)** — labelled sessions, active minutes: tennis ≈ 100 steps/min, firmware "walk" ~90 %,
0.6 g; strength 45–55 steps/min, "walk"/"still" half and half, gravity path 13–21; walks 90–100 steps/min, low path.
`rules_v1` uses these (the 15 Nov gym, typed tennis by the former rule, is now strength).

**Sauna** (`sport/heat.rs`): outer sensor ≥ 37.5 °C and at or above the skin (≥ 35.5 °C) for ≥ 5 min, heart rate ≥ rest +
20 bpm, no charging. The former +1 °C inversion missed the milder 17 Nov sauna (0.6–0.9 °C). A sport session running into
a sauna is cut at its entry and re-analysed.

## 3. Analysis (`sport.analyze`, at the end of a session and after a type correction)

- **Strokes (tennis)**: isolated swing — gyro peak > 600 °/s, acceleration > 3 g within 150 ms, no rival peak within
  ±0.5 s (rejects shaking and strap taps: 0 false strokes on the sensor session), ≥ 0.8 s apart; exchanges = strokes < 25 s apart.
- **Sets (strength, engine sport-2)**: from repetitions, not energy — 8 s windows every 1 s, period 0.8–4 s
  (overlap-normalised, detrended autocorrelation of vertical accel / PCA accel / PCA gyro; the gyro period wins when the
  accel shows half of it), repeating windows (r ≥ 0.45, energy ≥ 15, not walking) grown while orientation (< 0.4) and
  tempo (± 30 %) stay the same; per set only the longest run of repetitions in the set's own orientation is kept;
  rejected: < 5 reps, < 9 s, r < 0.5, net orientation change ≥ 0.5 (transition), walking (strap steps ≥ 1/s, arm hanging
  palm out, 0.8–1.8 s swing), overlaps. The strap step counter also counts arm repetitions: it only separates walking.
- **Name guess** before any label (wrist orientation, strap x along the forearm: +1 hanging, −1 overhead; tempo; steps):
  Tractions, Squats / thrusters, Curls biceps, Pompes, Dips, Squats bulgares / fentes — shown with "?", one tap confirms.
- **Evaluation, 12 Nov gym session** (49 min, ground truth = the user's programme, 47 sets / 550 reps):

  | Exercise | Truth sets × reps | sport-1 (energy) | sport-2 |
  |---|---|---|---|
  | Pull-ups | 13 × 10 | — | 10 sets, 7–12 reps |
  | Push-ups | 8 × 10 | — | 5 sets, 11–15 reps (over-count until labelled) |
  | Biceps curls | 5 × 10 + 3 × 20 | — | 5 × 9–10 and 18 / 19 / 18 |
  | Thrusters | 5 × 10 | — | 3 sets, 8–9 reps |
  | Weighted squats | 3 × 10 | — | 1 set, 9 reps |
  | Dips | 5 × 10 | — | 4 sets, 9–11 reps |
  | Bulgarian split squats | 5 × (10 + 10) | — | 2 sets, 5 reps (slow, little wrist motion) |
  | total | 47 sets | 13 "sets" (circuits welded by walking), 369 reps | 39 sets (≈ 35 real), 401 reps |

  Circuit 1 of block A found in order (pull-ups 7, push-ups 13, curls 10, thrusters 8). Labelling one set per exercise
  calibrates its period (search bounded to [0.75 T, 1.4 T]) and fixes the push-up over-count.
- **Repetitions**: most periodic of {vertical dynamic accel, PCA-1 accel, PCA-1 gyro}; period = first autocorrelation peak
  ≥ 85 % of the best in 0.8–8 s; periodic if r ≥ 0.4 and ≥ 2.5 periods; reps = peak count (distance ≥ 0.6 T) or
  duration / T when they disagree by > 30 %. Confidence = r.
- **Phases**: vertical velocity (integrated, high-passed over one period) → up / down / hold time per repetition;
  concentric = up by default, switchable per set ("concentrique en descente": pull-downs…).
- **Exercise** (few-shot, personal library = the training set): 17-d set signature — shape (14: wrist orientation
  and its spread, movement axis and rotation axis in the strap frame, vertical share, rotation share), tempo (ln period),
  rotation per rep, vertical velocity per rep. Recognition = distance-weighted vote of the 3 nearest validated sets,
  confidence × exp(−1.2 d), named when ≥ 0.35; unseen movements stay "Exercice n ?".
- **Groups**: sets of one session are clustered by signature (consecutive sets favoured): naming one set names its
  group (prediction 0.9 for the others), the group header renames all its sets at once.
- **Personal rep counting**: the shape of a set finds the closest validated set; its true period (duration / reps
  given by the user) bounds the autocorrelation search to [0.6 T, 1.7 T] — no half / double period errors.
- Literature (Nov 2026): no open-weight wrist model recognises arbitrary gym exercises; closed-set CNN / 1D-ResNet reach
  F1 ≈ 0.97 with ±1 rep in ~90 % of sets once trained on the target exercises (Soro 2019, MDPI 2024, Processes 2025);
  few-shot metric learning (arXiv 2410.00407) and exemplar-based class-agnostic counting (CaRaCount, TPAMI 2025, code
  without published weights) are the closest to a personal library. Next step once ~5 labelled sets per exercise exist:
  a 1D-ResNet / prototypical network on 6-axis 100 Hz windows trained on the exported dataset, compared offline with
  this signature + autocorrelation baseline.
- IMU check (12 Nov watch, 10 min): 626 frames at 1.000 s, 100 accel + 100 gyro samples each, |a| 1.001 g, 3.5 s
  latency, 98 % coverage (gaps = app reinstalls only) — sufficient for sets, reps and phases.
- **Session type**: feature vector `FEATURES` (16 values) → active personal model if installed, else `rules-v1`.
  Probabilities and the model version are stored with the session.

## 4. Human validation (Sport tab)

- Live card: current session, live guess, HR, reps/strokes of the last 10 min, sensors 1 Hz / 100 Hz, stop button;
  idle: auto-detection switch + one-tap manual start (Course / Tennis / Musculation / Autre).
- **À vérifier**: finished unlabelled sessions, **least confident first**; one tap confirms ("Oui, tennis"), one tap
  corrects (other type), one tap rejects ("Pas une séance").
- Session detail: HR curve with sets/exchanges shaded, probabilities, per-set exercise menu (+ new exercise), reps − / +,
  ✓ / ✕, concentric direction.

## 5. Personal dataset and learning

Tables: `sport_sessions` (prediction, probabilities, features, engine + model version, label, label status),
`sport_segments` (sets / exchanges with predictions and labels; labelled segments are never re-derived),
`sport_annotations` (append-only: old / new / predicted value, confidence, model version, source),
`sport_models` (versioned, one active), `sport_acquisition` (stream on/off log, incl. unconfirmed `watch` = negatives).

Export after every session (and on demand) to `whoop-lab/sport/` (iCloud folder) or `Documents/sport_dataset`:
`sessions.jsonl`, `segments.jsonl`, `annotations.jsonl`, `models.jsonl`, `acquisition.jsonl`, `README.json`, and per
session `sessions/<id>/{imu.csv, imu_frames.jsonl, r18.csv, live_hr.csv}` with buffers (written once, immutable).

Learning loop: `lab/sport/train.py <dataset>` → leave-one-session-out vs rules-v1 → `models/<version>.json`; the app
installs the newest file at its next export (`sport.install_model`), later predictions carry that version.

## 6. HARNet (OxWearables ssl-wearables) and model choices

- HARNet-10: ResNet pretrained (self-supervised) on 700 000 person-days of UK Biobank wrist accelerometry; input
  3 × 300 (10 s at 30 Hz, accel in g); open weights. Best candidate for window embeddings with few personal labels.
  Accel only: gyro features are added alongside (tennis and strength depend on rotation).
- `lab/sport/harnet_eval.py` compares HARNet embeddings, handcrafted accel+gyro features and both, leave-one-group-out,
  plus parameters and CPU time per window, on the sensor session (scripted gestures) or on the labelled dataset.
  Run with `--repo <local clone of OxWearables/ssl-wearables>` (weights are in the repository).
- First run (12 Nov, sensor session, 15 windows of scripted gestures — plumbing check, not a benchmark): 131 weight
  tensors loaded, 10.5 M parameters, 1 024-d embedding, 5.4 ms / window on a Mac CPU; leave-one-step-out 1-NN:
  handcrafted 0.73, HARNet 0.67, HARNet + gyro 0.67 (3 of 5 classes have a single window, so they can never be right).
  The real comparison needs ~10 validated sessions per sport.
- Licence: Oxford academic, non-commercial use only (personal research is fine; no redistribution or product use).
- Why not now on the phone: no labels yet; rules-v1 + personal logistic model need none of the 10 M-parameter network.
  Planned once ≥ 10 labelled sessions per class: HARNet embeddings → personal head, converted to Core ML, run only on
  `active` windows.
- Strength exercise models in the literature (CNN on wrist IMU, ~99 % on known exercise sets) all need per-exercise
  training data — the labelled sets collected here are exactly that.

## Sauna right after a workout (21 Nov)

Weight training 16:20-17:05 then a sauna 17:16-17:28: the sauna's heart rate kept the session
active until 17:52, the replay (10 min behind the synced history) found it still open and dropped
it, and the window was skipped afterwards because the sauna, already stored, overlapped it.
- minutes the R18 temperatures mark as hot never count as active (the session ends with the effort);
- saunas no longer block a replay window;
- a large backlog (> ~30 min) replays at once and a watch no longer blocks the replay;
- `BACKFILL_VERSION` 2 replays the last two days once (the 21 Nov session was recovered:
  musculation 16:40-17:09, p = 0.96).

## 7. Session metrics (engine sport-4, `sport/metrics.rs`)

What is recorded during a session:
- **Phone**: every accepted GPS fix (horizontal accuracy ≤ 80 m at capture, ≤ 25 m used) is stored in `sport_gps`
  (ts, lat, lon, altitude, horizontal / vertical accuracy, speed), drained by the 30 s engine tick (`sport.update` `gps`)
  and before a manual stop (`sport.gps`). The GPS starts with a manual run, and for detected runs as soon as the engine
  sees one running minute in a watch (or a session guessed / labelled "course"); it stops when the engine is idle.
- **Strap**: R18 1 Hz (heart rate, steps, cadence, skin temperature, motion) from the history, live packet 40 (heart rate
  + R-R) from the watch to the end of the post-buffer, live IMU 100 Hz (sets, strokes).

Computed once per session (`summary.metrics`): GPS distance (plus the uncovered start estimated from steps × the stride
measured with GPS), elapsed / moving time, pace, grade-adjusted pace (Minetti 2002), max speed over 30 s, elevation
gain / loss (median of 7, 2 m hysteresis), 1 km splits (pace, GAP, HR, cadence, height change), best efforts (400 m … half),
route (≤ 400 points with local pace), 15 s series (pace, HR, cadence, altitude), HR mean / max / moving mean, time in the
5 zones of the threshold HR (Friel; same threshold as the plan), Edwards TRIMP and effort %, cadence and stride length,
efficiency factor (m/min per bpm), aerobic decoupling (first vs second half, sessions ≥ 20 min), VDOT-equivalent (GAP /
%HRR, ≥ 15 min), HR recovery at 1 and 2 min, RMSSD 60–180 s after the end (the streams stay on ~200 s after
« Terminer » and the guided stillness lasts 3 min: on 8 Dec they were cut 3 s after the stop and the recovery HRV was
empty), optical R-R during motion (`rr_optical`, see STRAP_LAB.md), respiration from R-R sinus arrhythmia (64 s
windows, HR < 140, peak ≥ 25 % of the band power), skin temperature start / max / change.

The plan uses them: distance, moving time and zone minutes per day, VDOT from the run metrics, efficiency trend, and
an **execution** per run (share of the main block inside its target pace band ± 5 s, or HR band ± 3 bpm before
calibration; too fast / too slow; work minutes vs planned), shown on the session and fed to the next morning (a key
session held < 50 % and too slow → amber "Charge"; two key sessions too fast → test earlier).

Session screen (runs): distance hero, route coloured by pace (tap = full screen), plan execution, one chart with a
metric picker (pace / HR / altitude / cadence), splits, best efforts, numbers, zones, physiology.

## Guidance during a session

The prescription started from Sport is expanded by the engine into timed phases (`training_plan::guide_phases`,
returned as `current.guide`); one runner in the app (`SportGuide.swift`) drives the live screen, the Live Activity
(`SportGuideAttributes`, lock screen and Dynamic Island) and the spoken cues (local text-to-speech mixed over the
music). Details, choices and what is still to be validated on the phone: [IOS_LIVE_ACTIVITIES_SPEC.md](IOS_LIVE_ACTIVITIES_SPEC.md).

## Séances manquées du 5 déc. : renforcement, sauna, tapis

**Ce qui s'est passé.** Course sur tapis lancée à la main (10:11–10:31), renforcement des jambes (10:35–11:04),
sauna (11:04–11:15). Seule la course est apparue.

- **Renforcement masqué par le verrou d'après séance.** Après un arrêt manuel, aucune séance automatique ne s'ouvre
  avant 20 min et 5 minutes calmes (retour à pied du 1er déc.). Le pouls est redescendu à 105–115, puis remonté à
  135–164 pendant 25 min : le verrou a tout couvert, sans flux IMU donc sans séries comptées.
  **Correction :** le verrou tombe dès qu'un nouvel effort commence, c'est-à-dire un pouls revenu sous 45 % de la
  réserve puis remonté à 60 % ou plus sur 4 des 6 dernières minutes. Les seuils sont dans `HOLD_DIP_HRR` et
  `HOLD_EFFORT_HRR`. Après un run, le retour à pied ne remonte jamais aussi haut (1er déc. ≤ 118 bpm, 3 déc. ≤ 127).
- **Rattrapage a posteriori qui sautait la fenêtre.** Une fenêtre contenant déjà une séance était ignorée en entier.
  **Correction (backfill v3) :** elle est rejouée autour des séances connues. La partie qui suit une séance démarre
  verrouillée, comme en direct. Une séance rejouée qui déborde sur une séance connue (échauffement avant un départ
  manuel) est retirée.
  Sur la base du téléphone : renforcement 10:35–11:04 reconnu (musculation, 98 %), sauna 11:04–11:15, aucun doublon
  des runs des 3 et 4 déc.
- **Sauna trop court pour la règle.** Ce sauna durait 10 min, avec le capteur externe au plus à 38,5 °C, soit 4 minutes
  chaudes pour un minimum de 5.
  **Correction :** 4 minutes suffisent quand l'entrée est vue, c'est-à-dire au moins +8 °C en 8 min dont 3 minutes à
  ≥ 1 °C/min. Porté normalement, le bracelet ne chauffe jamais aussi vite.
  L'entrée remonte aussi le haut plus lent de la rampe, et s'arrête quand le capteur s'écarte de plus de 4 °C de la
  peau (retour du froid, 3 déc.). Sur tout l'historique, seul le sauna du 5 déc. s'ajoute.

### Course sur tapis

- **Détection.** Une course de 8 min ou plus à ≥ 140 pas/min, avec un GPS qui avance à moins de 0,8 m/s ou sans
  aucun point, est une course sur tapis (`summary.indoor = "tapis"`). Le 5 déc. : 150 pas/min et 213 m de dérive GPS
  en 20 min.
- **Ce qui change pour une course sur tapis.**
  - La dérive GPS est retirée : distance, allure, tracé, tours et courbe d'allure.
  - Le pouls « en mouvement » est celui de toute la séance.
- **Chiffres de la machine.** Dans la fiche séance, on peut prendre une photo de l'écran du tapis (photothèque ou
  appareil photo).
  - Le texte est lu sur le téléphone (Vision) ; la photo n'est pas gardée.
  - Les valeurs lues (temps, distance, allure ou vitesse, calories, pente) sont toujours montrées pour vérification
    avant d'être enregistrées. Deux valeurs sur trois suffisent : la troisième est calculée.
  - Elles sont enregistrées dans l'annotation `machine`, puis la séance est ré-analysée.
  - Distance et allure de la machine remplacent alors le GPS. Efficacité et VDOT sont calculés avec la vitesse
    moyenne et le pouls moyen ; sans pente, la vitesse compte 3 % de moins, car il n'y a pas d'air à pousser.
  - Une course faite dehors peut aussi recevoir ces chiffres (« Sur tapis ? »).
- **En direct.** Après 3 min, si le GPS a couvert moins de 150 m sur les 3 dernières minutes et que le pouls est
  ≥ 110, le guidage passe en mode tapis :
  - les cibles sont données en vitesse de tapis (« Tapis 12,8–13,3 km/h ») ;
  - la voix dit « tapis à 12,9 » au lieu de l'allure ;
  - la mesure affichée est le pouls, et « GPS indisponible » n'est plus signalé.
