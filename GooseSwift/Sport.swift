import Charts
import Combine
import Foundation
import SwiftUI

// MARK: - Model

struct SportSegment: Identifiable, Hashable {
  let id: String
  let kind: String
  let start: Date
  let end: Date
  let repsPred: Int?
  let repsLabel: Int?
  let exercisePred: String?
  let exerciseConf: Double?
  let exerciseLabel: String?
  let confidence: Double?
  let labelStatus: String
  let periodS: Double?
  let upS: Double?
  let downS: Double?
  let holdS: Double?
  let concentric: String
  let strokes: Int?
  let cluster: Int?

  init(_ d: [String: Any]) {
    id = d["id"] as? String ?? UUID().uuidString
    kind = d["kind"] as? String ?? "set"
    start = Date(timeIntervalSince1970: d["start_ts"] as? Double ?? 0)
    end = Date(timeIntervalSince1970: d["end_ts"] as? Double ?? 0)
    repsPred = d["reps_pred"] as? Int
    repsLabel = d["reps_label"] as? Int
    exercisePred = d["exercise_pred"] as? String
    exerciseConf = d["exercise_conf"] as? Double
    exerciseLabel = d["exercise_label"] as? String
    confidence = d["confidence"] as? Double
    labelStatus = d["label_status"] as? String ?? "pending"
    let detail = d["detail"] as? [String: Any] ?? [:]
    periodS = detail["period_s"] as? Double
    upS = detail["up_s"] as? Double
    downS = detail["down_s"] as? Double
    holdS = detail["hold_s"] as? Double
    concentric = detail["concentric"] as? String ?? "up"
    strokes = detail["strokes"] as? Int
    cluster = detail["cluster"] as? Int
  }

  var reps: Int? { repsLabel ?? repsPred }
  var exercise: String? { exerciseLabel ?? exercisePred }
  var isValidated: Bool { labelStatus == "confirmed" || labelStatus == "corrected" }
}

struct SportSession: Identifiable, Hashable {
  let id: String
  let start: Date
  let end: Date?
  let status: String
  let source: String
  let predicted: String?
  let confidence: Double?
  let probs: [String: Double]
  let label: String?
  let labelStatus: String
  let modelVersion: String?
  let rpe: Int?
  let durationMin: Double?
  let hrMean: Double?
  let hrMax: Double?
  let strokes: Int?
  let sets: Int?
  let reps: Int?
  let cadence: Double?
  let imuMinutes: Double?
  let gpsDistanceM: Double?
  let gpsPaceSPerKm: Double?
  let gpsGainM: Double?
  let restHR: Double?
  let maxHR: Double?
  let hrSeries: [(Date, Double)]
  let segments: [SportSegment]
  /// summary.metrics (Rust sport/metrics.rs): GPS track, splits, zones, cadence, physiology
  let metrics: J
  /// sauna (R18 temperatures): skin and outer-sensor peaks, minutes with the skin >= 38 degC
  let skinMaxC: Double?
  let outerMaxC: Double?
  let skinAbove38Min: Int?
  let hrStart: Double?
  let skinSeries: [(Date, Double)]
  /// run on a treadmill (no GPS displacement, or the machine's figures given)
  let indoor: Bool
  /// treadmill console figures given by the athlete (summary.machine)
  let machine: J?
  /// "outdoor" (the GPS followed a run), "suspect" (running in place: asked at once) or "unknown"
  let treadmillCheck: String?
  /// the athlete's answer to "sur tapis ?": "tapis" / "dehors"
  let indoorAnswer: String?

  init(_ d: [String: Any]) {
    id = d["id"] as? String ?? ""
    start = Date(timeIntervalSince1970: TimeInterval(d["start_ts"] as? Int ?? 0))
    end = (d["end_ts"] as? Int).map { Date(timeIntervalSince1970: TimeInterval($0)) }
    status = d["status"] as? String ?? ""
    source = d["source"] as? String ?? "auto"
    predicted = d["predicted_type"] as? String
    confidence = d["confidence"] as? Double
    probs = (d["probs"] as? [String: Any] ?? [:]).compactMapValues { $0 as? Double }
    label = d["label_type"] as? String
    labelStatus = d["label_status"] as? String ?? "pending"
    modelVersion = d["model_version"] as? String
    let s = d["summary"] as? [String: Any] ?? [:]
    rpe = d["rpe"] as? Int
    durationMin = s["duration_min"] as? Double
    hrMean = s["hr_mean"] as? Double
    hrMax = s["hr_max"] as? Double
    strokes = s["strokes"] as? Int
    sets = s["sets"] as? Int
    reps = s["reps"] as? Int
    cadence = s["cadence_spm"] as? Double
    imuMinutes = s["imu_minutes"] as? Double
    let gps = s["gps"] as? [String: Any] ?? [:]
    gpsDistanceM = gps["distance_m"] as? Double
    gpsPaceSPerKm = gps["pace_s_per_km"] as? Double
    gpsGainM = gps["elevation_gain_m"] as? Double
    let prof = s["profile"] as? [String: Any] ?? [:]
    restHR = prof["rest_hr"] as? Double
    maxHR = prof["hr_max"] as? Double
    hrSeries = (s["hr_series"] as? [[Any]] ?? []).compactMap { p in
      guard p.count == 2, let t = (p[0] as? Int).map(Double.init) ?? (p[0] as? Double), let v = p[1] as? Double else { return nil }
      return (Date(timeIntervalSince1970: t), v)
    }
    segments = (d["segments"] as? [[String: Any]] ?? []).map(SportSegment.init)
    metrics = J(s["metrics"])
    let heat = s["heat"] as? [String: Any] ?? [:]
    skinMaxC = heat["skin_max_c"] as? Double
    outerMaxC = heat["outer_max_c"] as? Double
    skinAbove38Min = heat["skin_above_38_min"] as? Int
    hrStart = s["hr_start"] as? Double
    indoor = (s["indoor"] as? String) != nil
    machine = (s["machine"] as? [String: Any]).map { J($0) }
    treadmillCheck = s["treadmill_check"] as? String
    indoorAnswer = s["indoor_answer"] as? String
    skinSeries = (s["temp_series"] as? [[Any]] ?? []).compactMap { p in
      guard p.count >= 2, let t = (p[0] as? Int).map(Double.init) ?? (p[0] as? Double), let v = p[1] as? Double else { return nil }
      return (Date(timeIntervalSince1970: t), v)
    }
  }

  static func == (a: SportSession, b: SportSession) -> Bool { a.id == b.id && a.labelStatus == b.labelStatus && a.label == b.label && a.rpe == b.rpe && a.segments == b.segments && a.indoor == b.indoor && a.gpsDistanceM == b.gpsDistanceM }
  func hash(into h: inout Hasher) { h.combine(id) }

  var type: String { label ?? predicted ?? "autre" }

  /// Valid strength sets grouped by exercise (named, else the engine's movement group), in order.
  var exerciseGroups: [(name: String?, key: String, sets: [SportSegment])] {
    var out: [(name: String?, key: String, sets: [SportSegment])] = []
    for s in segments where s.kind == "set" && s.labelStatus != "rejected" {
      let key = s.exercise ?? "groupe-\(s.cluster ?? -1)"
      if let i = out.firstIndex(where: { $0.key == key }) { out[i].sets.append(s) } else { out.append((s.exercise, key, [s])) }
    }
    return out
  }

  /// "3 exercices · 9 séries · 84 rép." for strength sessions with sets.
  var strengthLine: String? {
    let g = exerciseGroups
    guard SportKind.of(type) == .musculation, !g.isEmpty else { return nil }
    let sets = g.reduce(0) { $0 + $1.sets.count }
    let reps = g.reduce(0) { $0 + $1.sets.reduce(0) { $0 + ($1.reps ?? 0) } }
    return "\(g.count) exercice\(g.count > 1 ? "s" : "") · \(sets) série\(sets > 1 ? "s" : "") · \(reps) rép."
  }
  var isValidated: Bool { ["confirmed", "corrected", "manual", "rejected"].contains(labelStatus) }
}

enum SportKind: String, CaseIterable, Identifiable {
  case course, tennis, musculation, sauna, autre
  var id: String { rawValue }
  var title: String {
    switch self {
    case .course: "Course"
    case .tennis: "Tennis"
    case .musculation: "Musculation"
    case .sauna: "Sauna"
    case .autre: "Autre"
    }
  }
  var icon: String {
    switch self {
    case .course: "figure.run"
    case .tennis: "figure.tennis"
    case .musculation: "dumbbell.fill"
    case .sauna: "flame.fill"
    case .autre: "figure.mixed.cardio"
    }
  }
  var tint: Color {
    switch self {
    case .course: .orange
    case .tennis: .green
    case .musculation: .purple
    case .sauna: .red
    case .autre: .blue
    }
  }
  static func of(_ s: String?) -> SportKind { SportKind(rawValue: s ?? "") ?? .autre }
}

// MARK: - Controller

/// Runs the Rust sport engine (`sport.update`, Rust/core/src/sport.rs) every 30 s and after each
/// history sync; switches the live HR + IMU streams on while a session is plausible or running
/// (watch / active / ending, which includes the post-activity buffer) and off afterwards. The
/// pre-activity buffer comes from R18 (always recorded on the strap). Errors are retried silently.
@MainActor
final class SportController: ObservableObject {
  @Published private(set) var state = "idle"
  @Published private(set) var current: [String: Any] = [:]
  @Published private(set) var sessions: [SportSession] = []
  @Published private(set) var reviewQueue: [String] = []
  @Published private(set) var exercises: [String] = []
  @Published private(set) var dataset: [String: Int] = [:]
  @Published private(set) var capturing = false
  @Published private(set) var liveHR: Int?
  /// End of the still recovery measurement after « Terminer » (3 min). Kept here and on disk, not
  /// in the live sheet: leaving the app (or iOS relaunching it) closed the sheet and lost the panel,
  /// 10 Dec. The streams stay on until then whatever the screen does.
  @Published private(set) var recoveryUntil: Date? = {
    let t = UserDefaults.standard.double(forKey: SportController.recoveryKey)
    return t > Date().timeIntervalSince1970 ? Date(timeIntervalSince1970: t) : nil
  }()
  static let recoveryKey = "sport.recoveryUntil"

  func setRecovery(_ until: Date?) {
    recoveryUntil = until
    UserDefaults.standard.set(until?.timeIntervalSince1970 ?? 0, forKey: Self.recoveryKey)
  }

  /// streams off once the recovery measurement is over (timer, or the next time the app runs)
  func endRecoveryIfDue() {
    if let u = recoveryUntil, u > Date() { return }
    if recoveryUntil != nil { setRecovery(nil) }
    if state == "idle", capturing { setStreams(false) }
  }
  /// "stopped" (closed by the athlete) or "cancelled" (deleted, triple tap): sent before the state
  /// turns idle so the guidance can tell a summary from a removal
  let lifecycle = PassthroughSubject<String, Never>()
  /// Off by default since 8 Dec: 4 runs and a strength session (1-5 Dec) with the profile on gave
  /// 0 R-R in motion on every path (live, standard profile, strap history). New key, so the old
  /// default (on) is not kept.
  static let standardHRKey = "sport.standardHRProfile.v2"
  /// live optical stream (cmds 107 + 108) during sessions: the beats in motion come from it
  /// (Rust sport::ppg_motion), the strap's own R-R stopping as soon as the wrist moves
  static let opticalRRKey = "sport.opticalRR"
  @Published private(set) var lagSeconds: Int?
  @Published var enabled: Bool = UserDefaults.standard.object(forKey: "sport.enabled") as? Bool ?? true {
    didSet { UserDefaults.standard.set(enabled, forKey: "sport.enabled") }
  }

  private weak var ble: GooseBLEClient?
  /// phone GPS: started for a run (manual, or as soon as the engine sees running), its fixes stored
  /// with the session's other streams at every engine call
  private weak var tracker: ActivityLocationTracker?
  private var gpsOwned = false
  private weak var smartWake: SmartWakeController?
  private weak var export: WhoopLabAutoExport?
  private let queue = DispatchQueue(label: "sport.engine", qos: .utility)
  nonisolated(unsafe) private var pendingLive: [Int: (hr: Double?, rr: [Double])] = [:]
  nonisolated(unsafe) private var pendingIMU: [(Double, String)] = []
  nonisolated(unsafe) private var pendingOptical: [(Double, String)] = []
  /// arrival of the latest live IMU frame (stream watchdog)
  nonisolated(unsafe) private var lastIMUAt = Date.distantPast
  /// a stream command is waiting for the strap (whenFreeForCommands gives up after 120 s)
  private var streamsQueuedAt: Date?
  private var lastStreamKick = Date.distantPast
  nonisolated private let lock = NSLock()
  private var timer: Timer?
  private var running = false
  private var lastSync = Date.distantPast
  private var syncInterval: TimeInterval = 300
  private var streamsOwned = false

  func attach(ble: GooseBLEClient, smartWake: SmartWakeController, export: WhoopLabAutoExport, tracker: ActivityLocationTracker? = nil) {
    self.ble = ble
    self.tracker = tracker
    self.smartWake = smartWake
    self.export = export
    ble.sportLiveSampleSink = { [weak self] date, hr, rr, source in self?.collect(date: date, hr: hr, rr: rr, source: source) }
    ble.sportIMUSink = { [weak self] hex, date in self?.collectIMU(hex: hex, at: date) }
    ble.sportOpticalSink = { [weak self] hex, date in self?.collectOptical(hex: hex, at: date) }
    timer = Timer.scheduledTimer(withTimeInterval: 30, repeats: true) { [weak self] _ in Task { @MainActor in self?.tick() } }
    refresh()
    DispatchQueue.main.asyncAfter(deadline: .now() + 15) { [weak self] in self?.backfill() }
  }

  /// Retrospective detection on the history the phone already holds (incremental, resumes where
  /// the last run stopped). Labels the user gave outside the app are applied once.
  private static let seedKey = "sport.seed.v1"
  private func backfill() {
    lastBackfill = Date()
    let seeded = UserDefaults.standard.bool(forKey: Self.seedKey)
    // 11 Nov 2026 tennis match (confirmed by the user)
    let labels: [[String: Any]] = seeded ? [] : [["ts": 1_794_398_400, "type": "tennis"]]
    call("sport.backfill", ["days": 14, "labels": labels]) { [weak self] r in
      if !seeded, r["labelled"] as? Int ?? 0 > 0 { UserDefaults.standard.set(true, forKey: Self.seedKey) }
      // replay cut by its 20 s budget (a long one got the app killed in the background, 9 Dec)
      if r["more"] as? Bool == true {
        DispatchQueue.main.asyncAfter(deadline: .now() + 60) { [weak self] in self?.backfill() }
      }
      self?.refresh()
      if (r["sessions"] as? [Any])?.isEmpty == false { self?.exportDataset() }
    }
  }

  /// last time the proprietary stream (packet 40) delivered R-R: while it does, the standard profile's
  /// R-R are the same beats and are not added twice
  nonisolated(unsafe) private var lastPacket40RR: TimeInterval = 0

  nonisolated private func collect(date: Date, hr: Int?, rr: [Double], source: String = "") {
    let ts = Int(date.timeIntervalSince1970)
    lock.lock()
    var e = pendingLive[ts] ?? (nil, [])
    if let hr { e.hr = Double(hr) }
    if source == "whoop.packet40", !rr.isEmpty { lastPacket40RR = date.timeIntervalSince1970 }
    if source != "ble.hr.standard" || date.timeIntervalSince1970 - lastPacket40RR > 5 { e.rr += rr }
    pendingLive[ts] = e
    lock.unlock()
  }

  nonisolated private func collectIMU(hex: String, at date: Date) {
    lock.lock()
    pendingIMU.append((date.timeIntervalSince1970, hex))
    lastIMUAt = Date()
    lock.unlock()
  }

  nonisolated private func collectOptical(hex: String, at date: Date) {
    lock.lock()
    if capturingFlag { pendingOptical.append((date.timeIntervalSince1970, hex)) }
    lock.unlock()
  }

  /// `capturing` for the BLE queue (the published value is main-actor only)
  nonisolated(unsafe) private var capturingFlag = false

  func historicalSyncProgressed() {
    guard ble?.isHistoricalSyncing == false else { return }
    tick(force: true)
    // history that arrived after a gap (strap out of range, phone off, app killed) is replayed by
    // the retrospective detector, not only at launch; it resumes where the last run stopped and
    // never goes past the newest synced second
    // 21 Nov: after a 4 h gap the backlog came in at 17:13, the launch backfill had already run at
    // 17:11 and the 20 min spacing then a watch (from 18:04) kept the next one away: the afternoon
    // session was never replayed. A large backlog (> ~30 min of history) replays at once, and a
    // watch does not block it (the replay never reaches what the live engine follows and restores
    // its state; both run on the same serial queue).
    let backlog = (ble?.historicalPacketCount ?? 0) > 2_000
    if (backlog || Date().timeIntervalSince(lastBackfill) >= 20 * 60), state == "idle" || state == "watch" {
      backfill()
    }
  }

  private var lastBackfill = Date.distantPast

  private var paused: Bool { !enabled || smartWake?.session != nil }

  private var lastUpdateAt = Date.distantPast

  private func tick(force: Bool = false) {
    guard let ble, ble.connectionState == "ready" || force else { return }
    // idle in the background: new strap history only comes with a sync (which forces a tick), so
    // the 30 s timer just stores live heart rate — every 2 min is enough (each run is a transaction:
    // ~0.14 MB written and a CPU wake every 30 s, about 400 MB a day)
    if !force, state == "idle", !capturing, AppForegroundState.isBackground,
       Date().timeIntervalSince(lastUpdateAt) < 120 {
      return
    }
    if capturing || state != "idle", ble.canStartPeriodicSync, Date().timeIntervalSince(lastSync) >= syncInterval {
      lastSync = Date()
      ble.syncHistoricalPackets()
    }
    update()
  }

  private func update() {
    guard !running else { return }
    running = true
    lastUpdateAt = Date()
    lock.lock()
    let live = pendingLive.sorted { $0.key < $1.key }.map { [$0.key, $0.value.hr ?? 0, $0.value.rr] as [Any] }
    pendingLive.removeAll()
    let imu = pendingIMU.map { [$0.0, $0.1] as [Any] }
    pendingIMU.removeAll()
    let optical = pendingOptical.map { [$0.0, $0.1] as [Any] }
    pendingOptical.removeAll()
    lock.unlock()
    let gps = tracker?.drainPoints() ?? []
    let args: [String: Any] = ["database_path": HealthDataStore.defaultDatabasePath(), "live": live, "imu": imu, "optical": optical, "gps": gps, "capturing": capturing, "paused": paused]
    queue.async { [weak self] in
      let r = try? GooseRustBridge().request(method: "sport.update", args: args)
      Task { @MainActor in
        if r == nil { self?.tracker?.requeue(gps) }
        self?.apply(r, retry: (live, imu, optical))
      }
    }
  }

  private func apply(_ r: [String: Any]?, retry: ([[Any]], [[Any]], [[Any]])) {
    running = false
    guard let r else {
      // engine busy (database locked): keep the samples for the next call, no message
      lock.lock()
      for row in retry.0 {
        if let ts = row[0] as? Int { pendingLive[ts] = (row[1] as? Double, row[2] as? [Double] ?? []) }
      }
      pendingIMU.insert(contentsOf: retry.1.compactMap { row in (row[0] as? Double).flatMap { a in (row[1] as? String).map { (a, $0) } } }, at: 0)
      pendingOptical.insert(contentsOf: retry.2.compactMap { row in (row[0] as? Double).flatMap { a in (row[1] as? String).map { (a, $0) } } }, at: 0)
      if pendingOptical.count > 600 { pendingOptical.removeFirst(pendingOptical.count - 600) }
      lock.unlock()
      return
    }
    // published only when they change: every assignment re-renders the screens observing the
    // controller (the Today screen), and the lag changes at each 30 s tick
    let newState = r["state"] as? String ?? state
    if r["event"] as? String == "cancelled" { lifecycle.send("cancelled") }
    if newState != state { state = newState }
    let newCurrent = r["current"] as? [String: Any] ?? [:]
    if !(newCurrent as NSDictionary).isEqual(to: current) { current = newCurrent }
    let newLag = r["lag_s"] as? Int
    // the lag and live HR are only shown during a session
    let shownLag = newState == "idle" ? nil : newLag
    if shownLag != lagSeconds { lagSeconds = shownLag }
    syncInterval = TimeInterval(r["sync_interval_s"] as? Int ?? 300)
    let newHR = ble?.liveHeartRateBPM
    let shownHR = newState == "idle" ? nil : newHR
    if shownHR != liveHR { liveHR = shownHR }
    followGPS(state: newState, signature: r["signature"] as? [String: Any], current: newCurrent)
    // the recovery measurement after « Terminer » keeps them on: the engine is already idle then and
    // its 30-s tick switched them off before the 3 minutes were over (10 Dec)
    let want = (r["want_streams"] as? Bool ?? false) || (recoveryUntil.map { $0 > Date() } ?? false)
    if want && !capturing { setStreams(true) }
    if !want && capturing { setStreams(false) }
    if let event = r["event"] as? String, event == "end" || event == "start" || event == "cancelled" || event == "reanalyzed" {
      if event == "start" {
        buzz(Self.startAlert, "start")
      } else if event == "cancelled" {
        buzz(Self.cancelAck, "cancelled")
        current = [:]
      }
      refresh()
      if event != "start" && event != "reanalyzed" { exportDataset() }
    }
    // a triple tap cancels an auto-detected session for 10 minutes after the alert: read the live
    // IMU every 5 s meanwhile so the cancel is felt quickly
    // a sauna found in the temperatures is stored as a finished session
    if (r["saunas"] as? [Any])?.isEmpty == false {
      refresh()
      exportDataset()
    }
    if r["tap_cancel_open"] as? Bool == true {
      DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in self?.update() }
    }
    watchStreams()
  }

  /// The strap sometimes stops the live IMU stream (reconnection, history sync) while the app still
  /// believes it is on: 15 Nov, a whole tennis watch got 0 s of IMU; 17 Nov, 60 % of the tap window
  /// had none. Without a frame for 20 s, the stream request is sent again (at most every 30 s).
  private func watchStreams() {
    guard capturing, let ble, ble.connectionState == "ready" else { return }
    lock.lock()
    let last = lastIMUAt
    lock.unlock()
    let now = Date()
    guard now.timeIntervalSince(last) > 20, now.timeIntervalSince(lastStreamKick) > 30 else { return }
    lastStreamKick = now
    ble.record(source: "sport", title: "streams.kick", body: "no IMU for \(Int(now.timeIntervalSince(last))) s")
    sendStreams()
  }

  /// Auto-detected session started: three strong vibrations (two 100 % buzzes each, 0.5 s apart).
  /// Effect 47 = buzz 100 %, 0x80 | n = wait n x 10 ms (WHOOP's default pattern uses 47 / 152).
  static let startAlert = GooseBLEClient.AlarmHapticsPattern(waveformEffects: [47, 47, 178, 47, 47, 178, 47, 47], loopControl: 0, overallLoop: 0, durationSeconds: 8)
  /// Session cancelled by a triple tap: one long, smooth 100 % vibration.
  static let cancelAck = GooseBLEClient.AlarmHapticsPattern(waveformEffects: [64, 64, 64, 64, 64, 0, 0, 0], loopControl: 0, overallLoop: 0, durationSeconds: 8)

  /// Played on the strap clock 3 s ahead through alarm slot 3. Slot 1 is the user's alarm and the
  /// smart-wake deadline; slots 2 / 3 are the smart-wake ramp, which only plays while a smart wake is
  /// armed, and auto-detection is paused then, so the slots never overlap.
  private func buzz(_ pattern: GooseBLEClient.AlarmHapticsPattern, _ why: String) {
    ble?.whenFreeForCommands(timeout: 60) { ble in
      ble.setWhoopAlarm(at: Date().addingTimeInterval(3), alarmID: 3, pattern: pattern)
      ble.record(source: "sport", title: "haptic.\(why)")
    }
  }

  private func setStreams(_ on: Bool) {
    guard let ble else { return }
    // the smart wake owns the streams while it is armed
    if !on, smartWake?.session != nil { capturing = false; lock.lock(); capturingFlag = false; lock.unlock(); streamsOwned = false; return }
    capturing = on
    lock.lock(); capturingFlag = on; lock.unlock()
    streamsOwned = on
    if on { lastStreamKick = Date() }
    ble.record(source: "sport", title: on ? "streams.on" : "streams.off", body: "state=\(state)")
    sendStreams()
  }

  /// One pending stream command at a time, built when the strap is free from the state wanted at
  /// that moment: an "off" queued behind a history sync can no longer land after the next "on"
  /// (15 Nov 19:10, watch restarted 5 s after a drop: streams left off for the whole watch).
  private func sendStreams() {
    guard let ble else { return }
    if let q = streamsQueuedAt, Date().timeIntervalSince(q) < 125 { return }
    streamsQueuedAt = Date()
    ble.whenFreeForCommands(timeout: 120) { [weak self] ble in
      guard let self else { return }
      self.streamsQueuedAt = nil
      if !self.capturing, self.smartWake?.session != nil { return }
      typealias K = GooseBLEClient.SensorStreamCommandKind
      // the strap withholds R-R in motion on its own stream; the generic heart-rate profile (the
      // standard BLE broadcast, cmd 14) is a second path, tried during sessions only
      let generic = UserDefaults.standard.object(forKey: Self.standardHRKey) as? Bool ?? false
      let optical = UserDefaults.standard.object(forKey: Self.opticalRRKey) as? Bool ?? true
      var cmds: [K] = self.capturing
        ? [K(commandNumber: 3, payload: [1], name: "TOGGLE_REALTIME_HR_ON"), K(commandNumber: 106, payload: K.revisionBoolean(true), name: "TOGGLE_IMU_MODE_ON")]
          + (optical ? [K(commandNumber: 107, payload: K.revisionBoolean(true), name: "ENABLE_OPTICAL_DATA_ON"), K(commandNumber: 108, payload: K.revisionBoolean(true), name: "TOGGLE_OPTICAL_MODE_ON")] : [])
        // off in the order that stops everything (docs/SENSORS.md §1): optical always, it costs nothing when already off
        : [K(commandNumber: 108, payload: K.revisionBoolean(false), name: "TOGGLE_OPTICAL_MODE_OFF"), K(commandNumber: 107, payload: K.revisionBoolean(false), name: "ENABLE_OPTICAL_DATA_OFF"),
           K(commandNumber: 106, payload: K.revisionBoolean(false), name: "TOGGLE_IMU_MODE_OFF"), K(commandNumber: 3, payload: [0], name: "TOGGLE_REALTIME_HR_OFF")]
      if generic || !self.capturing {
        cmds.append(K(commandNumber: 14, payload: [self.capturing ? 1 : 0], name: self.capturing ? "TOGGLE_GENERIC_HR_PROFILE_ON" : "TOGGLE_GENERIC_HR_PROFILE_OFF"))
      }
      ble.writeSensorStreamCommands(cmds, requestedStatus: "Sport", updatePhysiologyStatus: false)
      if self.capturing && generic {
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) { [weak ble] in ble?.rediscoverStandardHeartRate() }
      }
    }
  }

  // MARK: user actions

  func startManual(_ kind: SportKind, prescription: Data? = nil) {
    var args: [String: Any] = ["action": "start", "sport": kind.rawValue]
    if let prescription { args["prescription"] = try? JSONSerialization.jsonObject(with: prescription) }
    call("sport.manual", args) { [weak self] r in
      self?.state = r["state"] as? String ?? "active"
      if !(self?.capturing ?? true) { self?.setStreams(true) }
      self?.update()
      self?.refresh()
    }
  }

  /// GPS for runs the engine finds by itself: on from the first running minute of a watch (or a session
  /// guessed / labelled as running), off once the engine is idle again. A manual run owns it already.
  private func followGPS(state: String, signature: [String: Any]?, current: [String: Any]) {
    guard let tracker else { return }
    let running = (signature?["run_minutes"] as? Int ?? 0) >= 1 || current["guess"] as? String == "course" || current["label_type"] as? String == "course"
    if ["watch", "active", "ending"].contains(state), running, !tracker.isActive {
      tracker.startIfAuthorized(reset: true)
      gpsOwned = tracker.isActive
      if gpsOwned { ble?.record(source: "sport", title: "gps.start", body: "auto, state \(state)") }
    } else if state == "idle", gpsOwned {
      tracker.stop()
      gpsOwned = false
      ble?.record(source: "sport", title: "gps.stop", body: "auto")
    }
  }

  /// Ends the running session; an outdoor GPS summary (distance, pace, elevation) is attached to it.
  /// A stop the engine could not write (database busy with a history sync) is retried: 8 Dec, a
  /// session closed by hand must never be left running or lost.
  func stopManual(gps: [String: Double]? = nil, attempt: Int = 0) {
    // the last fixes go in before the stop, so the session analysis sees the whole track
    if attempt == 0, let points = tracker?.drainPoints(), !points.isEmpty {
      call("sport.gps", ["points": points]) { _ in }
    }
    if attempt == 0 {
      setRecovery(Date().addingTimeInterval(180))
      lifecycle.send("stopped")
    }
    call("sport.manual", ["action": "stop"], failed: { [weak self] in
      self?.ble?.record(level: .warn, source: "sport", title: "stop.retry", body: "attempt \(attempt + 1)")
      guard attempt < 5 else { return }
      DispatchQueue.main.asyncAfter(deadline: .now() + 3) { self?.stopManual(gps: gps, attempt: attempt + 1) }
    }) { [weak self] r in
      if let gps, let id = r["session_id"] as? String,
         let data = try? JSONSerialization.data(withJSONObject: gps), let text = String(data: data, encoding: .utf8) {
        self?.annotate("session", id, "gps", text)
      }
      self?.state = "idle"
      self?.current = [:]
      // keep the post-activity buffer: streams off when the recovery measurement ends
      let wait = max(0, (self?.recoveryUntil ?? Date()).timeIntervalSinceNow) + 1
      DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in self?.endRecoveryIfDue() }
      self?.refresh()
      self?.exportDataset()
    }
  }

  /// Permanently removes a session started by mistake (its deletion stays in the annotation log).
  func delete(_ id: String) {
    call("sport.delete", ["id": id]) { [weak self] r in
      guard let self else { return }
      if r["stopped"] as? Bool == true {
        self.setRecovery(nil)
        self.lifecycle.send("cancelled")
        self.state = "idle"
        self.current = [:]
        if self.capturing { self.setStreams(false) }
      }
      self.sessions.removeAll { $0.id == id }
      self.reviewQueue.removeAll { $0 == id }
      self.refresh()
      self.exportDataset()
    }
  }

  func annotate(_ target: String, _ id: String, _ field: String, _ value: String? = nil) {
    var args: [String: Any] = ["target": target, "id": id, "field": field]
    if let value { args["value"] = value }
    call("sport.annotate", args) { [weak self] _ in
      self?.refresh()
      self?.scheduleExport()
    }
  }

  func refresh() {
    call("sport.list", ["days": 60]) { [weak self] r in
      guard let self else { return }
      self.sessions = (r["sessions"] as? [[String: Any]] ?? []).map(SportSession.init)
      self.reviewQueue = r["review_queue"] as? [String] ?? []
      self.exercises = r["exercises"] as? [String] ?? []
      self.dataset = (r["dataset"] as? [String: Any] ?? [:]).compactMapValues { $0 as? Int }
      if (r["reanalyzed"] as? Int ?? 0) > 0 { self.scheduleExport() }
    }
  }

  private var exportWork: DispatchWorkItem?
  /// Several answers in a row (a whole exercise group) give a single export.
  private func scheduleExport() {
    exportWork?.cancel()
    let w = DispatchWorkItem { [weak self] in self?.exportDataset() }
    exportWork = w
    DispatchQueue.main.asyncAfter(deadline: .now() + 5, execute: w)
  }

  /// Dataset to the whoop-lab folder (iCloud) under sport/, else to the app's Documents.
  func exportDataset() {
    var dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("sport_dataset", isDirectory: true)
    var scoped: URL?
    if let folder = export?.resolveFolder(), folder.startAccessingSecurityScopedResource() {
      scoped = folder
      dir = folder.appendingPathComponent("sport", isDirectory: true)
    }
    // A personal model trained offline (lab/sport/train.py) placed in <dataset>/models is validated
    // by the engine (feature contract, dimensions) before it becomes active.
    let models = dir.appendingPathComponent("models", isDirectory: true)
    let newest = (try? FileManager.default.contentsOfDirectory(at: models, includingPropertiesForKeys: nil))?
      .filter { $0.pathExtension == "json" }.sorted { $0.lastPathComponent < $1.lastPathComponent }.last
    var install: [String: Any]?
    if let newest, let data = try? Data(contentsOf: newest), let m = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
       let version = m["version"] as? String, version != UserDefaults.standard.string(forKey: "sport.installedModel") {
      install = ["version": version, "kind": m["kind"] as? String ?? "logreg", "params": m["params"] ?? [:], "metrics": m["metrics"] ?? [:], "activate": true]
    }
    call("sport.export_dataset", ["output_dir": dir.path]) { _ in scoped?.stopAccessingSecurityScopedResource() }
    if let install {
      call("sport.install_model", install) { result in
        if result["ok"] as? Bool == true { UserDefaults.standard.set(install["version"], forKey: "sport.installedModel") }
      }
    }
  }

  private func call(_ method: String, _ extra: [String: Any], failed: (@MainActor () -> Void)? = nil, _ done: @escaping @MainActor ([String: Any]) -> Void) {
    var args = extra
    args["database_path"] = HealthDataStore.defaultDatabasePath()
    queue.async {
      let r = try? GooseRustBridge().request(method: method, args: args)
      Task { @MainActor in
        if let r { done(r) } else { failed?() }
      }
    }
  }
}

// MARK: - Views

struct SportView: View {
  @ObservedObject var controller: SportController
  @State private var tick = Date()
  @State private var pendingDelete: String?
  private let clock = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

  private var queue: [SportSession] { controller.reviewQueue.compactMap { id in controller.sessions.first { $0.id == id } } }
  private var history: [SportSession] { controller.sessions.filter { !controller.reviewQueue.contains($0.id) && $0.status == "ended" } }

  var body: some View {
    ScrollView {
      VStack(spacing: 18) {
        liveCard
        if !queue.isEmpty {
          sectionTitle("À vérifier", count: queue.count)
          ForEach(queue) { s in
            ReviewCard(session: s, controller: controller)
              .contextMenu { Button("Supprimer la séance", systemImage: "trash", role: .destructive) { pendingDelete = s.id } }
          }
        }
        if !history.isEmpty {
          sectionTitle("Séances", count: nil)
          ForEach(history) { s in
            NavigationLink(value: s) { SessionRow(session: s) }.buttonStyle(.plain)
              .contextMenu { Button("Supprimer la séance", systemImage: "trash", role: .destructive) { pendingDelete = s.id } }
          }
        }
        datasetCard
      }
      .padding(.horizontal, 16)
      .padding(.vertical, 12)
      .frame(maxWidth: 640)
      .frame(maxWidth: .infinity)
    }
    .gooseScreenBackground()
    .navigationTitle("Sport")
    .navigationDestination(for: SportSession.self) { s in
      SessionDetailView(sessionID: s.id, controller: controller)
    }
    .onAppear { controller.refresh() }
    .onReceive(clock) { tick = $0 }
    .confirmationDialog("Supprimer cette séance ?", isPresented: Binding(get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }), titleVisibility: .visible) {
      Button("Supprimer", role: .destructive) { if let id = pendingDelete { controller.delete(id) }; pendingDelete = nil }
      Button("Annuler", role: .cancel) { pendingDelete = nil }
    } message: {
      Text("Elle disparaît de l'historique et du jeu de données. Cette action est définitive.")
    }
    .refreshable { controller.refresh() }
  }

  private func sectionTitle(_ t: String, count: Int?) -> some View {
    HStack {
      Text(t).font(.title3.weight(.semibold))
      if let count { Text("\(count)").font(.subheadline.weight(.semibold)).padding(.horizontal, 8).padding(.vertical, 2).background(.orange.opacity(0.2), in: Capsule()) }
      Spacer()
    }
  }

  @ViewBuilder private var liveCard: some View {
    let active = controller.state == "active" || controller.state == "ending"
    VStack(alignment: .leading, spacing: 14) {
      if active {
        let kind = SportKind.of(controller.current["label_type"] as? String ?? controller.current["guess"] as? String)
        let start = (controller.current["start_ts"] as? Int).map { Date(timeIntervalSince1970: TimeInterval($0)) } ?? tick
        HStack(spacing: 12) {
          Image(systemName: kind.icon).font(.title).foregroundStyle(kind.tint).frame(width: 48, height: 48).background(kind.tint.opacity(0.15), in: Circle())
          VStack(alignment: .leading, spacing: 2) {
            Text(controller.current["label_type"] == nil ? "\(kind.title) probable" : kind.title).font(.title3.weight(.semibold))
            Text(controller.state == "ending" ? "Fin probable…" : "Séance en cours").font(.subheadline).foregroundStyle(.secondary)
          }
          Spacer()
          Text(elapsed(from: start)).font(.system(.title2, design: .rounded).monospacedDigit().weight(.semibold))
        }
        HStack(spacing: 10) {
          metric("FC", controller.liveHR.map { "\($0)" } ?? "–", "bpm")
          if kind == .musculation {
            metric("Séries", "\(controller.current["sets_last10"] as? Int ?? 0)", "10 min")
            metric("Rép.", "\(controller.current["reps_last10"] as? Int ?? 0)", "10 min")
          }
          if kind == .tennis { metric("Frappes", "\(controller.current["strokes_last10"] as? Int ?? 0)", "10 min") }
          metric("Capteurs", controller.capturing ? "100 Hz" : "1 Hz", controller.capturing ? "IMU" : "historique")
        }
        HStack(spacing: 10) {
          Button(role: .destructive) { controller.stopManual() } label: {
            Label("Terminer la séance", systemImage: "stop.fill").frame(maxWidth: .infinity)
          }.buttonStyle(.bordered).controlSize(.large)
          if let id = controller.current["id"] as? String {
            Button { pendingDelete = id } label: { Label("Annuler", systemImage: "trash") }.buttonStyle(.bordered).controlSize(.large).tint(.gray)
          }
        }
      } else {
        HStack {
          VStack(alignment: .leading, spacing: 2) {
            Text(controller.state == "watch" ? "Activité possible…" : "Aucune séance en cours").font(.title3.weight(.semibold))
            Text(controller.enabled ? "Détection automatique active" : "Détection automatique en pause").font(.subheadline).foregroundStyle(.secondary)
          }
          Spacer()
          Toggle("", isOn: $controller.enabled).labelsHidden()
        }
        LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 10) {
          ForEach(SportKind.allCases) { k in
            Button { controller.startManual(k) } label: {
              HStack {
                Image(systemName: k.icon)
                Text(k.title).fontWeight(.semibold)
                Spacer()
              }
              .padding(.vertical, 12).padding(.horizontal, 14)
              .foregroundStyle(k.tint)
              .background(k.tint.opacity(0.13), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            }.buttonStyle(.plain)
          }
        }
      }
    }
    .padding(18)
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
  }

  private var datasetCard: some View {
    VStack(alignment: .leading, spacing: 8) {
      Label("Jeu de données personnel", systemImage: "externaldrive.badge.checkmark").font(.headline)
      HStack(spacing: 10) {
        metric("Séances", "\(controller.dataset["labelled_sessions"] ?? 0)", "validées")
        metric("Séries", "\(controller.dataset["labelled_sets"] ?? 0)", "validées")
        metric("Réponses", "\(controller.dataset["annotations"] ?? 0)", "au total")
      }
      Text("Enregistré automatiquement après chaque séance et chaque validation.").font(.caption).foregroundStyle(.secondary)
    }
    .padding(16)
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
  }

  private func elapsed(from start: Date) -> String {
    let s = max(0, Int(tick.timeIntervalSince(start)))
    return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
  }
}

private func metric(_ title: String, _ value: String, _ unit: String) -> some View {
  VStack(alignment: .leading, spacing: 2) {
    Text(title).font(.caption).foregroundStyle(.secondary)
    Text(value).font(.system(.title3, design: .rounded).weight(.semibold)).monospacedDigit()
    Text(unit).font(.caption2).foregroundStyle(.secondary)
  }
  .frame(maxWidth: .infinity, alignment: .leading)
  .padding(10)
  .background(.background.tertiary, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
}

private func timeRange(_ s: SportSession) -> String {
  let a = s.start.formatted(date: .abbreviated, time: .shortened)
  guard let e = s.end else { return a }
  return a + " – " + e.formatted(date: .omitted, time: .shortened)
}

/// One-tap validation: the predicted type is the first chip; any other chip corrects it.
struct ReviewCard: View {
  let session: SportSession
  @ObservedObject var controller: SportController

  var body: some View {
    let kind = SportKind.of(session.predicted)
    VStack(alignment: .leading, spacing: 12) {
      NavigationLink(value: session) {
        HStack(spacing: 12) {
          Image(systemName: kind.icon).font(.title2).foregroundStyle(kind.tint).frame(width: 42, height: 42).background(kind.tint.opacity(0.15), in: Circle())
          VStack(alignment: .leading, spacing: 2) {
            Text("\(kind.title) ?").font(.headline)
            Text(timeRange(session)).font(.caption).foregroundStyle(.secondary)
            if let line = session.strengthLine { Text(line).font(.caption.weight(.medium)).foregroundStyle(kind.tint) }
          }
          Spacer()
          VStack(alignment: .trailing, spacing: 2) {
            if let c = session.confidence { Text("\(Int((c * 100).rounded())) %").font(.subheadline.weight(.semibold)).foregroundStyle(c < 0.6 ? .orange : .secondary) }
            if let d = session.durationMin { Text("\(Int(d)) min").font(.caption).foregroundStyle(.secondary) }
          }
          Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
        }
      }.buttonStyle(.plain)
      ScrollView(.horizontal, showsIndicators: false) {
        HStack(spacing: 8) {
          chip("Oui, \(kind.title.lowercased())", kind.tint, filled: true) { controller.annotate("session", session.id, "confirm") }
          ForEach(SportKind.allCases.filter { $0 != kind }) { k in
            chip(k.title, k.tint, filled: false) { controller.annotate("session", session.id, "type", k.rawValue) }
          }
          chip("Pas une séance", .gray, filled: false) { controller.annotate("session", session.id, "reject") }
        }
      }
    }
    .padding(16)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
  }

  private func chip(_ t: String, _ c: Color, filled: Bool, _ action: @escaping () -> Void) -> some View {
    Button(action: action) {
      Text(t).font(.subheadline.weight(.semibold)).padding(.horizontal, 14).padding(.vertical, 9)
        .foregroundStyle(filled ? .white : c)
        .background(filled ? AnyShapeStyle(c) : AnyShapeStyle(c.opacity(0.13)), in: Capsule())
    }.buttonStyle(.plain)
  }
}

struct SessionRow: View {
  let session: SportSession
  var body: some View {
    let kind = SportKind.of(session.type)
    HStack(spacing: 12) {
      Image(systemName: session.labelStatus == "rejected" ? "xmark.circle" : kind.icon).foregroundStyle(session.labelStatus == "rejected" ? .gray : kind.tint).frame(width: 36, height: 36).background((session.labelStatus == "rejected" ? Color.gray : kind.tint).opacity(0.13), in: Circle())
      VStack(alignment: .leading, spacing: 2) {
        Text(session.labelStatus == "rejected" ? "Pas une séance" : kind.title).font(.subheadline.weight(.semibold))
        Text(timeRange(session)).font(.caption).foregroundStyle(.secondary)
        if let line = session.strengthLine { Text(line).font(.caption.weight(.medium)).foregroundStyle(kind.tint) }
      }
      Spacer()
      if let d = session.durationMin { Text("\(Int(d)) min").font(.subheadline).foregroundStyle(.secondary) }
      if session.isValidated { Image(systemName: "checkmark.seal.fill").foregroundStyle(.green) }
    }
    .padding(12)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
  }
}

struct SessionDetailView: View {
  let sessionID: String
  @ObservedObject var controller: SportController
  @Environment(\.dismiss) private var dismiss
  @State private var confirmDelete = false
  @State private var newExerciseFor: SportSegment?
  @State private var newExerciseGroup: [SportSegment]?
  @State private var newExercise = ""

  private var session: SportSession? { controller.sessions.first { $0.id == sessionID } }

  var body: some View {
    ScrollView {
      if let s = session {
        VStack(alignment: .leading, spacing: 16) {
          header(s)
          if !s.hrSeries.isEmpty { hrChart(s) }
          if SportKind.of(s.type) == .musculation { setsSection(s) }
          if SportKind.of(s.type) == .tennis { tennisSection(s) }
          if SportKind.of(s.type) == .course, let c = s.cadence, c > 0 {
            HStack { metric("Cadence", "\(Int(c))", "pas/min"); metric("Durée", "\(Int(s.durationMin ?? 0))", "min") }
          }
          if !s.probs.isEmpty { probsSection(s) }
        }
        .padding(16)
        .frame(maxWidth: 640)
        .frame(maxWidth: .infinity)
      }
    }
    .gooseScreenBackground()
    .navigationTitle(SportKind.of(session?.type).title)
    .navigationBarTitleDisplayMode(.inline)
    .confirmationDialog("Supprimer cette séance ?", isPresented: $confirmDelete, titleVisibility: .visible) {
      Button("Supprimer", role: .destructive) { controller.delete(sessionID); dismiss() }
      Button("Annuler", role: .cancel) {}
    } message: {
      Text("Elle disparaît de l'historique et du jeu de données. Cette action est définitive.")
    }
    .alert("Nouvel exercice", isPresented: Binding(get: { newExerciseFor != nil || newExerciseGroup != nil }, set: { if !$0 { newExerciseFor = nil; newExerciseGroup = nil } })) {
      TextField("Nom", text: $newExercise)
      Button("Enregistrer") {
        let name = newExercise.trimmingCharacters(in: .whitespaces)
        if !name.isEmpty {
          for seg in newExerciseGroup ?? (newExerciseFor.map { [$0] } ?? []) { controller.annotate("segment", seg.id, "exercise", name) }
        }
        newExercise = ""
        newExerciseFor = nil
        newExerciseGroup = nil
      }
      Button("Annuler", role: .cancel) { newExerciseFor = nil; newExerciseGroup = nil }
    }
  }

  private func header(_ s: SportSession) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      HStack {
        Menu {
          ForEach(SportKind.allCases) { k in Button(k.title) { controller.annotate("session", s.id, "type", k.rawValue) } }
          Button("Pas une séance") { controller.annotate("session", s.id, "reject") }
          Divider()
          Button("Supprimer la séance", systemImage: "trash", role: .destructive) { confirmDelete = true }
        } label: {
          Label(SportKind.of(s.type).title, systemImage: SportKind.of(s.type).icon).font(.title3.weight(.semibold))
        }
        Spacer()
        if !s.isValidated {
          Button("Valider") { controller.annotate("session", s.id, "confirm") }.buttonStyle(.borderedProminent)
        } else {
          Label("Validée", systemImage: "checkmark.seal.fill").foregroundStyle(.green).font(.subheadline)
        }
      }
      Text(timeRange(s)).font(.subheadline).foregroundStyle(.secondary)
      HStack(spacing: 10) {
        metric("Durée", "\(Int(s.durationMin ?? 0))", "min")
        metric("FC moy.", s.hrMean.map { "\(Int($0))" } ?? "–", "bpm")
        metric("FC max", s.hrMax.map { "\(Int($0))" } ?? "–", "bpm")
      }
    }
    .padding(16)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
  }

  private func hrChart(_ s: SportSession) -> some View {
    Chart {
      ForEach(Array(s.hrSeries.enumerated()), id: \.offset) { _, p in
        LineMark(x: .value("Heure", p.0), y: .value("FC", p.1)).interpolationMethod(.monotone).foregroundStyle(.red)
      }
      ForEach(s.segments.filter { $0.kind == "set" || $0.kind == "exchange" }) { seg in
        RectangleMark(xStart: .value("Début", seg.start), xEnd: .value("Fin", seg.end)).foregroundStyle(SportKind.of(s.type).tint.opacity(0.18))
      }
    }
    .chartYScale(domain: .automatic(includesZero: false))
    .frame(height: 170)
    .padding(16)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
  }

  @ViewBuilder private func setsSection(_ s: SportSession) -> some View {
    let groups = s.exerciseGroups
    VStack(alignment: .leading, spacing: 12) {
      HStack {
        Text("Exercices").font(.headline)
        Spacer()
        if let line = s.strengthLine { Text(line).font(.subheadline).foregroundStyle(.secondary) }
      }
      if groups.isEmpty {
        Text(s.imuMinutes ?? 0 > 0 ? "Aucune série répétitive trouvée" : "Pas de capteurs 100 Hz sur cette séance").font(.subheadline).foregroundStyle(.secondary)
      }
      ForEach(Array(groups.enumerated()), id: \.element.key) { gi, g in
        VStack(alignment: .leading, spacing: 8) {
          HStack(alignment: .firstTextBaseline) {
            let guessed = g.sets.allSatisfy { $0.exerciseLabel == nil }
            Menu {
              if let name = g.name, guessed {
                Button("Oui, \(name)", systemImage: "checkmark") { for set in g.sets { controller.annotate("segment", set.id, "exercise", name) } }
                Divider()
              }
              ForEach(controller.exercises.filter { $0 != g.name }, id: \.self) { e in
                Button(e) { for set in g.sets { controller.annotate("segment", set.id, "exercise", e) } }
              }
              Button("Nouvel exercice…") { newExerciseGroup = g.sets }
            } label: {
              HStack(spacing: 4) {
                Text(g.name.map { guessed ? "\($0) ?" : $0 } ?? "Exercice \(gi + 1) ?").font(.title3.weight(.semibold))
                Image(systemName: "chevron.up.chevron.down").font(.caption)
              }
              .foregroundStyle(guessed ? .orange : .primary)
            }
            Spacer()
            Text("\(g.sets.count) × " + g.sets.map { "\($0.reps ?? 0)" }.joined(separator: " / ")).font(.subheadline.monospacedDigit()).foregroundStyle(.secondary)
          }
          ForEach(Array(g.sets.enumerated()), id: \.element.id) { i, seg in
            SetRow(index: i + 1, seg: seg, exercises: controller.exercises, controller: controller) { newExerciseFor = seg }
          }
        }
        .padding(.bottom, 4)
      }
      let all = groups.flatMap(\.sets).sorted { $0.start < $1.start }
      let rests = zip(all, all.dropFirst()).map { $1.start.timeIntervalSince($0.end) }
      if !rests.isEmpty {
        Text("Repos médian entre séries \(Int(rests.sorted()[rests.count / 2])) s").font(.caption).foregroundStyle(.secondary)
      }
    }
  }

  @ViewBuilder private func tennisSection(_ s: SportSession) -> some View {
    let ex = s.segments.filter { $0.kind == "exchange" }
    VStack(alignment: .leading, spacing: 10) {
      Text("Frappes").font(.headline)
      HStack(spacing: 10) {
        metric("Frappes", "\(s.strokes ?? 0)", "détectées")
        metric("Échanges", "\(ex.count)", "blocs")
        metric("Par échange", ex.isEmpty ? "–" : String(format: "%.1f", Double(ex.compactMap(\.repsPred).reduce(0, +)) / Double(ex.count)), "frappes")
      }
    }
  }

  private func probsSection(_ s: SportSession) -> some View {
    VStack(alignment: .leading, spacing: 6) {
      Text("Probabilités").font(.headline)
      ForEach(SportKind.allCases) { k in
        HStack {
          Text(k.title).font(.subheadline).frame(width: 110, alignment: .leading)
          GeometryReader { g in
            Capsule().fill(k.tint.opacity(0.25)).overlay(alignment: .leading) {
              Capsule().fill(k.tint).frame(width: g.size.width * (s.probs[k.rawValue] ?? 0))
            }
          }.frame(height: 8)
          Text("\(Int(((s.probs[k.rawValue] ?? 0) * 100).rounded())) %").font(.caption.monospacedDigit()).frame(width: 44, alignment: .trailing)
        }
      }
      if let m = s.modelVersion { Text("Modèle \(m)").font(.caption2).foregroundStyle(.secondary) }
    }
    .padding(16)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
  }
}

struct SetRow: View {
  let index: Int
  let seg: SportSegment
  let exercises: [String]
  @ObservedObject var controller: SportController
  let newExercise: () -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack(alignment: .firstTextBaseline) {
        Text("Série \(index)").font(.subheadline.weight(.semibold))
        Menu {
          ForEach(exercises, id: \.self) { e in Button(e) { controller.annotate("segment", seg.id, "exercise", e) } }
          Button("Nouvel exercice…", action: newExercise)
        } label: {
          HStack(spacing: 4) {
            Text(seg.exercise ?? "Exercice ?")
            Image(systemName: "chevron.up.chevron.down").font(.caption2)
          }
          .font(.subheadline)
          .foregroundStyle(seg.exercise == nil ? .orange : .primary)
        }
        Spacer()
        Text("\(Int(seg.end.timeIntervalSince(seg.start))) s").font(.caption).foregroundStyle(.secondary)
      }
      HStack(spacing: 12) {
        Button { controller.annotate("segment", seg.id, "reps", "\(max(0, (seg.reps ?? 0) - 1))") } label: { Image(systemName: "minus.circle.fill").font(.title2) }.buttonStyle(.plain)
        Text("\(seg.reps ?? 0)").font(.system(.title, design: .rounded).weight(.bold)).monospacedDigit().frame(minWidth: 36)
        Button { controller.annotate("segment", seg.id, "reps", "\((seg.reps ?? 0) + 1)") } label: { Image(systemName: "plus.circle.fill").font(.title2) }.buttonStyle(.plain)
        Text("rép.").font(.subheadline).foregroundStyle(.secondary)
        Spacer()
        if seg.isValidated {
          Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).font(.title2)
        } else {
          Button { controller.annotate("segment", seg.id, "confirm") } label: { Image(systemName: "checkmark.circle").font(.title2) }.buttonStyle(.plain).foregroundStyle(.green)
        }
        Button { controller.annotate("segment", seg.id, "reject") } label: { Image(systemName: "xmark.circle").font(.title2) }.buttonStyle(.plain).foregroundStyle(.secondary)
      }
      if let up = seg.upS, let down = seg.downS {
        let concUp = seg.concentric == "up"
        HStack(spacing: 6) {
          Text("Concentrique \(String(format: "%.1f", concUp ? up : down)) s · excentrique \(String(format: "%.1f", concUp ? down : up)) s · pause \(String(format: "%.1f", seg.holdS ?? 0)) s")
            .font(.caption).foregroundStyle(.secondary)
          Spacer()
          Menu {
            Button("Concentrique en montée") { controller.annotate("segment", seg.id, "concentric", "up") }
            Button("Concentrique en descente") { controller.annotate("segment", seg.id, "concentric", "down") }
          } label: { Image(systemName: "arrow.up.arrow.down.circle").font(.subheadline) }
        }
      }
    }
    .padding(14)
    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
  }
}
