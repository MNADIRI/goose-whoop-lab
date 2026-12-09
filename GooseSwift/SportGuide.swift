import ActivityKit
import AVFoundation
import Combine
import SwiftUI
import UIKit

// MARK: - projection

/// One timed phase of the session, expanded by the engine (`training_plan::guide_phases`).
struct GuidePhase: Equatable {
  let kind: String
  let title: String
  let rep: Int?
  let reps: Int?
  let start: TimeInterval
  let duration: TimeInterval
  let cue: String?
  let say: String
  let preSay: String?
  let short: Bool
  let paceLo: Double?
  let paceHi: Double?
  let hrLo: Double?
  let hrHi: Double?

  init?(_ j: J) {
    guard let start = j["start_s"].d, let duration = j["dur_s"].d, start.isFinite, duration.isFinite, duration > 0 else { return nil }
    kind = j["kind"].s ?? "steady"
    title = j["title"].s ?? "Bloc"
    rep = j["rep"].i
    reps = j["reps"].i
    self.start = start
    self.duration = duration
    cue = j["cue"].s
    say = j["say"].s ?? ""
    preSay = j["pre_say"].s
    short = j["short"].b ?? false
    paceLo = j["pace_lo"].d
    paceHi = j["pace_hi"].d
    hrLo = j["hr_lo"].d
    hrHi = j["hr_hi"].d
  }

  var end: TimeInterval { start + duration }
  var isWork: Bool { kind == "work" }
  /// "Allure objectif · 3/6"
  var label: String {
    if let rep, let reps, reps > 1 { return "\(title) · \(rep)/\(reps)" }
    return title
  }
  /// "Trot · 2 min"
  var nextText: String { "\(label) · \(GuideFormat.duration(duration))" }
}

/// Time since the planned start → phase. A phase holds [start, end): at an exact boundary the next one
/// begins. Past the last phase the plan is finished while the recording goes on.
struct GuideProjection: Equatable {
  let sessionID: String
  let plannedStart: Date
  let phases: [GuidePhase]

  enum Position: Equatable {
    case before
    case phase(Int)
    case finished
  }

  func position(at date: Date) -> Position {
    let t = date.timeIntervalSince(plannedStart)
    if t < 0 { return .before }
    if let i = phases.firstIndex(where: { t >= $0.start && t < $0.end }) { return .phase(i) }
    return t >= (phases.last?.end ?? 0) ? .finished : .before
  }

  func phaseStart(_ i: Int) -> Date { plannedStart.addingTimeInterval(phases[i].start) }
  func phaseEnd(_ i: Int) -> Date { plannedStart.addingTimeInterval(phases[i].end) }
}

enum GuideFormat {
  static func pace(_ s: Double?) -> String {
    guard let s, s.isFinite, s > 0 else { return "—" }
    let t = Int(s.rounded())
    return "\(t / 60)'\(String(format: "%02d", t % 60))\""
  }
  static func duration(_ s: TimeInterval) -> String {
    let t = Int(s.rounded())
    if t < 60 { return "\(t) s" }
    if t % 60 == 0 { return "\(t / 60) min" }
    if t < 600 { return "\(t / 60) min \(String(format: "%02d", t % 60))" }
    return "\(Int((Double(t) / 60).rounded())) min"
  }
  /// treadmill speed of a pace: 281 s/km -> "12,8"
  static func speed(_ pace: Double) -> String {
    String(format: "%.1f", 3600 / pace).replacingOccurrences(of: ".", with: ",")
  }
  static func speedRange(_ lo: Double, _ hi: Double) -> String { "\(speed(hi))–\(speed(lo)) km/h" }
  static func km(_ m: Double) -> String {
    m >= 1000 ? String(format: "%.2f km", m / 1000).replacingOccurrences(of: ".", with: ",") : "\(Int(m.rounded())) m"
  }
}

// MARK: - runner

/// Follows the current Sport session and drives the three guidance outputs from one projection: the
/// live screen, the Live Activity and the voice. Ticks every second while a session is open; the app
/// keeps running in the background during a session thanks to the GPS (runs) and the strap's Bluetooth.
@MainActor
final class SportGuideRunner: ObservableObject {
  static let shared = SportGuideRunner()

  @Published private(set) var projection: GuideProjection?
  @Published private(set) var position: GuideProjection.Position = .before

  private weak var sport: SportController?
  private weak var ble: GooseBLEClient?
  private weak var tracker: ActivityLocationTracker?
  private var bag = Set<AnyCancellable>()
  private var timer: Timer?
  private var sessionID: String?
  private var sessionStart: Date?
  private var kind: SportKind = .autre
  private var title = ""
  private var spoken = Set<String>()
  private var lastPublish = Date.distantPast
  private var lastPublished: SportGuideAttributes.ContentState?
  private var paceStatus: String?
  private var hrStatus: String?
  private var paceSamples: [(Date, Double)] = []
  /// running without moving: a treadmill. Targets are then given as belt speeds (km/h), the heart
  /// rate is the live measure and the GPS is not reported missing.
  @Published private(set) var indoor = false
  private var indoorChecked = Date.distantPast

  private init() {}

  func attach(sport: SportController, ble: GooseBLEClient, tracker: ActivityLocationTracker) {
    self.sport = sport
    self.ble = ble
    self.tracker = tracker
    sport.$state.combineLatest(sport.$current)
      .receive(on: RunLoop.main)
      .sink { [weak self] state, current in self?.reconcile(state: state, current: current) }
      .store(in: &bag)
    sport.lifecycle
      .receive(on: RunLoop.main)
      .sink { [weak self] event in self?.finish(cancelled: event == "cancelled", manual: event == "stopped") }
      .store(in: &bag)
    SportLiveActivity.shared.cleanUpOrphans(keeping: nil)
  }

  // MARK: session lifecycle

  private func reconcile(state: String, current: [String: Any]) {
    let c = J(current)
    let open = state == "active" || state == "ending"
    guard open, let id = c["id"].s ?? c["session_id"].s else {
      if state == "idle", sessionID != nil { finish(cancelled: false) }
      return
    }
    if id != sessionID { begin(id: id, current: c) }
    // the prescription arrives with the engine's first tick after a manual start
    if let start = c["planned_start"].d, projection == nil {
      let phases = c["guide"].arr.compactMap(GuidePhase.init)
      if !phases.isEmpty {
        projection = GuideProjection(sessionID: id, plannedStart: Date(timeIntervalSince1970: start), phases: phases)
        title = c["prescription"]["title"].s ?? title
        tick(force: true)
      }
    }
    kind = c["label_type"].s.map(SportKind.of) ?? kind
  }

  private func begin(id: String, current c: J) {
    if sessionID != nil { finish(cancelled: false) }
    sessionID = id
    kind = SportKind.of(c["label_type"].s ?? c["guess"].s)
    title = kind == .course ? "Course à pied" : kind.title
    sessionStart = c["start_ts"].d.map { Date(timeIntervalSince1970: $0) } ?? Date()
    projection = nil
    position = .before
    spoken = []
    paceStatus = nil
    hrStatus = nil
    paceSamples = []
    indoor = false
    indoorChecked = .distantPast
    lastPublished = nil
    SportLiveActivity.shared.start(sessionID: id, sport: kind, title: title, state: makeState(Date()))
    timer?.invalidate()
    timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
      Task { @MainActor in self?.tick(force: false) }
    }
    // a session without a plan: its start is said once (with a plan, the first phase speaks)
    if c["planned_start"].d == nil {
      DispatchQueue.main.asyncAfter(deadline: .now() + 3) { [weak self] in
        guard let self, self.sessionID == id, self.projection == nil, !self.spoken.contains("start") else { return }
        self.spoken.insert("start")
        SportVoiceCoach.shared.say("Séance \(self.kind == .course ? "de course" : self.kind.title.lowercased()) démarrée.")
      }
    }
  }

  /// Stop (summary kept 5 min on the lock screen) or cancel (card removed at once).
  private func finish(cancelled: Bool, manual: Bool = false) {
    guard let id = sessionID else { return }
    timer?.invalidate()
    timer = nil
    SportVoiceCoach.shared.cancelAll()
    if cancelled {
      SportLiveActivity.shared.end(sessionID: id, final: nil)
    } else {
      var st = makeState(Date())
      st.kind = "ended"
      st.phase = "Séance terminée"
      st.phaseStart = nil
      st.phaseEnd = nil
      st.finalSeconds = sessionStart.map { Date().timeIntervalSince($0) }
      st.target = nil
      st.next = nil
      st.metricStatus = nil
      st.sensor = nil
      if kind == .course, let d = tracker?.distanceMeters, d > 50 {
        st.metricLabel = "Distance"
        st.metricValue = GuideFormat.km(d).replacingOccurrences(of: " km", with: "")
        st.metricUnit = d >= 1000 ? "km" : nil
        st.secondary = nil
      }
      SportLiveActivity.shared.end(sessionID: id, final: st)
      if let start = sessionStart {
        let minutes = Int((Date().timeIntervalSince(start) / 60).rounded())
        var text = "Séance terminée, \(minutes) minutes"
        if kind == .course, let d = tracker?.distanceMeters, d >= 500 {
          text += ", " + String(format: "%.1f", d / 1000).replacingOccurrences(of: ".", with: ",") + " kilomètres"
        }
        SportVoiceCoach.shared.say(text + (manual ? ". Reste immobile trois minutes pour mesurer ta récupération." : "."))
      }
    }
    sessionID = nil
    sessionStart = nil
    projection = nil
    position = .before
  }

  // MARK: tick

  private func tick(force: Bool) {
    guard sessionID != nil else { return }
    let now = Date()
    samplePace(now)
    updateIndoor(now)
    if let p = projection {
      let pos = p.position(at: now)
      if pos != position {
        position = pos
        phaseChanged(p, pos, now)
        publish(now, force: true)
        return
      }
      // 10 s before an effort
      if case .phase(let i) = pos, i + 1 < p.phases.count {
        let next = p.phases[i + 1]
        let left = p.phaseStart(i + 1).timeIntervalSince(now)
        if next.isWork, let pre = next.preSay, (7...10.5).contains(left), p.phases[i].duration >= 20,
           !spoken.contains("pre-\(i + 1)") {
          spoken.insert("pre-\(i + 1)")
          SportVoiceCoach.shared.say(pre)
        }
      }
    }
    publish(now, force: force)
  }

  private func phaseChanged(_ p: GuideProjection, _ pos: GuideProjection.Position, _ now: Date) {
    paceStatus = nil
    hrStatus = nil
    paceSamples.removeAll()
    switch pos {
    case .phase(let i):
      let ph = p.phases[i]
      // a phase missed while the app was suspended is never announced late
      guard now.timeIntervalSince(p.phaseStart(i)) < 5, !spoken.contains("say-\(i)") else { return }
      spoken.insert("say-\(i)")
      if ph.short {
        SportVoiceCoach.shared.beep()
      } else if !ph.say.isEmpty {
        SportVoiceCoach.shared.say(spoken(ph), replacing: true)
      }
    case .finished:
      guard !spoken.contains("finished") else { return }
      spoken.insert("finished")
      if let last = p.phases.last, now.timeIntervalSince(p.plannedStart.addingTimeInterval(last.end)) < 5 {
        SportVoiceCoach.shared.say("Séance prévue terminée. Tu peux arrêter l'enregistrement.", replacing: true)
      }
    case .before:
      break
    }
  }

  /// On a treadmill the pace said is the belt's speed: "à 4'40 au kilomètre" -> "tapis à 12,9".
  private func spoken(_ ph: GuidePhase) -> String {
    guard indoor, let lo = ph.paceLo, let hi = ph.paceHi,
          let r = ph.say.range(of: #"à [^,.]* au kilomètre"#, options: .regularExpression) else { return ph.say }
    return ph.say.replacingCharacters(in: r, with: "tapis à \(GuideFormat.speed((lo + hi) / 2))")
  }

  /// A run that does not move: after 3 min, less than 150 m covered by the GPS in the last 3 min (or no
  /// fix at all) while the heart works. Re-checked every 15 s, so a long red light outdoors only
  /// changes the display until the run moves on.
  private func updateIndoor(_ now: Date) {
    guard kind == .course, let start = sessionStart, now.timeIntervalSince(start) >= 180,
          now.timeIntervalSince(indoorChecked) >= 15 else { return }
    indoorChecked = now
    let recent = (tracker?.locations ?? []).filter { now.timeIntervalSince($0.timestamp) <= 180 && $0.horizontalAccuracy >= 0 && $0.horizontalAccuracy <= 65 }
    var path = 0.0
    for (a, b) in zip(recent, recent.dropFirst()) { path += b.distance(from: a) }
    let still = recent.count < 5 || path < 150
    let working = (freshHR ?? 0) >= 110
    let was = indoor
    if still, working { indoor = true } else if !still { indoor = false }
    guard indoor != was else { return }
    if indoor, !spoken.contains("indoor") {
      spoken.insert("indoor")
      SportVoiceCoach.shared.say("Course sur tapis : je te donne les vitesses en kilomètres heure.")
    }
    publish(now, force: true)
  }

  // MARK: measures

  private var freshHR: Int? {
    guard let ble, ble.connectionState == "ready", let at = ble.liveHeartRateUpdatedAt,
          Date().timeIntervalSince(at) <= 10 else { return nil }
    return ble.liveHeartRateBPM
  }

  private var gpsFresh: Bool {
    guard let tracker, tracker.isActive, let last = tracker.locations.last else { return false }
    return Date().timeIntervalSince(last.timestamp) <= 10
  }

  private func samplePace(_ now: Date) {
    guard gpsFresh, let pace = tracker?.currentPaceSecondsPerKilometer, pace.isFinite, (150...900).contains(pace) else { return }
    paceSamples.append((now, pace))
    paceSamples.removeAll { now.timeIntervalSince($0.0) > 10 }
  }

  /// Pace status with a stabilisation delay and hysteresis: nothing during the first 20 s of a phase,
  /// then the median of the last 10 s, and 3 s/km of margin before leaving "in".
  private func paceVerdict(_ ph: GuidePhase, since: TimeInterval) -> String? {
    guard let lo = ph.paceLo, let hi = ph.paceHi, !ph.short, since >= 20, paceSamples.count >= 5 else { return nil }
    let v = paceSamples.map(\.1).sorted()[paceSamples.count / 2]
    let margin = paceStatus == "in" ? 3.0 : 0.0
    let s = v < lo - margin ? "fast" : (v > hi + margin ? "slow" : "in")
    paceStatus = s
    return s
  }

  /// Heart rate is judged only on efforts of 3 min or more, after 2 min (the heart lags the effort).
  private func hrVerdict(_ ph: GuidePhase, since: TimeInterval, hr: Int?) -> String? {
    guard let hr, let lo = ph.hrLo, let hi = ph.hrHi, ph.duration >= 180, since >= 120 else { return nil }
    let margin = hrStatus == "in" ? 2.0 : 0.0
    let v = Double(hr)
    let s = v < lo - margin ? "low" : (v > hi + margin ? "high" : "in")
    hrStatus = s
    return s
  }

  // MARK: state

  func makeState(_ now: Date) -> SportGuideAttributes.ContentState {
    let start = sessionStart ?? now
    var st = SportGuideAttributes.ContentState(kind: "free", phase: title.isEmpty ? kind.title : title, sessionStart: start)
    let hr = freshHR
    let distance = tracker.map { $0.isActive ? $0.distanceMeters : 0 } ?? 0
    let running = kind == .course
    var secondary: [String] = []
    if let p = projection {
      switch position {
      case .phase(let i):
        let ph = p.phases[i]
        st.kind = ph.kind
        st.phase = ph.title
        st.rep = ph.rep
        st.reps = ph.reps
        st.phaseStart = p.phaseStart(i)
        st.phaseEnd = p.phaseEnd(i)
        st.target = ph.cue
        st.next = i + 1 < p.phases.count ? p.phases[i + 1].nextText : "Fin du plan"
        let since = now.timeIntervalSince(p.phaseStart(i))
        if running, indoor, let lo = ph.paceLo, let hi = ph.paceHi, !ph.short {
          st.target = "Tapis \(GuideFormat.speedRange(lo, hi))"
          if let hr {
            st.metricLabel = "Pouls"
            st.metricValue = "\(hr)"
            st.metricUnit = "bpm"
            st.metricStatus = hrVerdict(ph, since: since, hr: hr)
          }
        } else if running, ph.paceLo != nil, !ph.short, ph.kind != "recovery" {
          st.metricLabel = "Allure"
          if gpsFresh, let pace = tracker?.currentPaceSecondsPerKilometer {
            st.metricValue = GuideFormat.pace(pace)
            st.metricUnit = "/km"
            st.metricStatus = paceVerdict(ph, since: since)
          }
          if let hr { secondary.append("\(hr) bpm") }
        } else if ph.hrLo != nil, !ph.short, ph.kind != "recovery" {
          st.metricLabel = "Pouls"
          if let hr {
            st.metricValue = "\(hr)"
            st.metricUnit = "bpm"
            st.metricStatus = hrVerdict(ph, since: since, hr: hr)
          }
        } else if let hr, !ph.short {
          st.metricLabel = "Pouls"
          st.metricValue = "\(hr)"
          st.metricUnit = "bpm"
        }
      case .finished:
        st.kind = "done"
        st.phase = "Plan terminé"
      case .before:
        break
      }
    }
    if st.metricLabel == nil {
      // free session (or between phases): the most useful live measure of the sport
      if running, !indoor, gpsFresh, let pace = tracker?.currentPaceSecondsPerKilometer {
        st.metricLabel = "Allure"
        st.metricValue = GuideFormat.pace(pace)
        st.metricUnit = "/km"
        if let hr { secondary.append("\(hr) bpm") }
      } else if let hr {
        st.metricLabel = "Pouls"
        st.metricValue = "\(hr)"
        st.metricUnit = "bpm"
      } else if kind == .musculation, let sets = sport?.current["sets_last10"] as? Int, sets > 0 {
        st.metricLabel = "Séries · 10 min"
        st.metricValue = "\(sets)"
      } else if kind == .tennis, let strokes = sport?.current["strokes_last10"] as? Int, strokes > 0 {
        st.metricLabel = "Frappes · 10 min"
        st.metricValue = "\(strokes)"
      }
    }
    if running, !indoor, distance >= 50 { secondary.insert(GuideFormat.km(distance), at: 0) }
    if running, indoor { secondary.insert("Tapis", at: 0) }
    st.secondary = secondary.isEmpty ? nil : Array(secondary.prefix(2))
    if running, !indoor, tracker?.isActive == true, !gpsFresh {
      st.sensor = "GPS indisponible"
    } else if ble?.connectionState != "ready" {
      st.sensor = "Bracelet déconnecté"
    }
    return st
  }

  /// Phase changes go out at once; measures are coalesced every 15 s (or when a verdict changes).
  private func publish(_ now: Date, force: Bool) {
    guard let id = sessionID else { return }
    let st = makeState(now)
    let changed = st.metricStatus != lastPublished?.metricStatus || st.sensor != lastPublished?.sensor || st.kind != lastPublished?.kind
    guard force || changed || now.timeIntervalSince(lastPublish) >= 15 else { return }
    lastPublish = now
    lastPublished = st
    SportLiveActivity.shared.update(sessionID: id, state: st)
  }
}

// MARK: - Live Activity

/// One card per session, identified by the engine's session id. Updates are serialised; a card the
/// user removed is not started again for the same session.
@MainActor
final class SportLiveActivity {
  static let shared = SportLiveActivity()
  private var activity: Activity<SportGuideAttributes>?
  private var dismissed = Set<String>()
  private var chain: Task<Void, Never>?

  private init() {}

  /// Removes cards of sessions that are no longer open (app killed, crash) and legacy workout cards.
  func cleanUpOrphans(keeping id: String?) {
    for a in Activity<SportGuideAttributes>.activities where a.attributes.sessionID != id {
      Task { await a.end(nil, dismissalPolicy: .immediate) }
    }
    for a in Activity<WorkoutLiveActivityAttributes>.activities {
      Task { await a.end(nil, dismissalPolicy: .immediate) }
    }
  }

  func start(sessionID: String, sport: SportKind, title: String, state: SportGuideAttributes.ContentState) {
    guard ActivityAuthorizationInfo().areActivitiesEnabled, !dismissed.contains(sessionID) else { return }
    // relaunch: the card of this session is still there
    if let existing = Activity<SportGuideAttributes>.activities.first(where: { $0.attributes.sessionID == sessionID }) {
      activity = existing
      watch(existing)
      cleanUpOrphans(keeping: sessionID)
      return
    }
    cleanUpOrphans(keeping: nil)
    let attributes = SportGuideAttributes(sessionID: sessionID, sport: sport.rawValue, title: title, systemImage: sport.icon)
    do {
      let a = try Activity.request(attributes: attributes, content: ActivityContent(state: state, staleDate: stale(state)), pushType: nil)
      activity = a
      watch(a)
    } catch {
      NSLog("mn health: Live Activity refused: \(error)")
    }
  }

  func update(sessionID: String, state: SportGuideAttributes.ContentState) {
    guard let a = activity, a.attributes.sessionID == sessionID else { return }
    let previous = chain
    chain = Task {
      await previous?.value
      await a.update(ActivityContent(state: state, staleDate: self.stale(state)))
    }
  }

  /// `final` nil: cancelled, removed at once; otherwise a frozen summary kept 5 min.
  func end(sessionID: String, final: SportGuideAttributes.ContentState?) {
    guard let a = activity ?? Activity<SportGuideAttributes>.activities.first(where: { $0.attributes.sessionID == sessionID }) else { return }
    activity = nil
    let previous = chain
    chain = Task {
      await previous?.value
      if let final {
        await a.end(ActivityContent(state: final, staleDate: nil), dismissalPolicy: .after(Date().addingTimeInterval(5 * 60)))
      } else {
        await a.end(nil, dismissalPolicy: .immediate)
      }
    }
  }

  /// The card is stale at the end of its phase: the system greys it if the app could not move it on.
  private nonisolated func stale(_ st: SportGuideAttributes.ContentState) -> Date? {
    if let end = st.phaseEnd { return end.addingTimeInterval(2) }
    return st.kind == "ended" ? nil : Date().addingTimeInterval(120)
  }

  private func watch(_ a: Activity<SportGuideAttributes>) {
    let id = a.attributes.sessionID
    Task { [weak self] in
      for await s in a.activityStateUpdates where s == .dismissed {
        await MainActor.run { _ = self?.dismissed.insert(id) }
      }
    }
  }
}

// MARK: - voice

/// Spoken cues on top of the music: local text-to-speech, mixed with the other apps' audio (optionally
/// ducking them while speaking), session released after each cue so the music returns to its volume.
@MainActor
final class SportVoiceCoach: NSObject, AVSpeechSynthesizerDelegate {
  static let shared = SportVoiceCoach()
  static let enabledKey = "guide.voice.enabled"
  static let duckKey = "guide.voice.duck"
  static let voiceKey = "guide.voice.id"

  private let synth = AVSpeechSynthesizer()
  private var player: AVAudioPlayer?
  private var active = false

  private override init() {
    super.init()
    synth.usesApplicationAudioSession = true
    synth.delegate = self
    NotificationCenter.default.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
      guard (n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt).flatMap(AVAudioSession.InterruptionType.init) == .began else { return }
      Task { @MainActor in self?.cancelAll() }
    }
  }

  var enabled: Bool { UserDefaults.standard.object(forKey: Self.enabledKey) as? Bool ?? true }
  private var duck: Bool { UserDefaults.standard.bool(forKey: Self.duckKey) }

  /// French voices installed on the phone, best quality first.
  static func frenchVoices() -> [AVSpeechSynthesisVoice] {
    AVSpeechSynthesisVoice.speechVoices()
      .filter { $0.language.hasPrefix("fr") }
      .sorted { a, b in
        if a.quality.rawValue != b.quality.rawValue { return a.quality.rawValue > b.quality.rawValue }
        if (a.language == "fr-FR") != (b.language == "fr-FR") { return a.language == "fr-FR" }
        return a.name < b.name
      }
  }

  private var voice: AVSpeechSynthesisVoice? {
    if let id = UserDefaults.standard.string(forKey: Self.voiceKey), let v = AVSpeechSynthesisVoice(identifier: id) { return v }
    return Self.frenchVoices().first ?? AVSpeechSynthesisVoice(language: "fr-FR")
  }

  func say(_ text: String, replacing: Bool = false, force: Bool = false) {
    guard (enabled || force), !text.isEmpty else { return }
    if replacing, synth.isSpeaking { synth.stopSpeaking(at: .word) }
    guard activate() else { return }
    let u = AVSpeechUtterance(string: text)
    u.voice = voice
    u.rate = AVSpeechUtteranceDefaultSpeechRate * 1.02
    u.preUtteranceDelay = 0.05
    u.postUtteranceDelay = 0.1
    synth.speak(u)
  }

  /// Short start signal for sprints (no words while sprinting).
  func beep() {
    guard enabled, activate() else { return }
    if player == nil { player = try? AVAudioPlayer(data: Self.beepWAV()) }
    player?.volume = 1
    player?.currentTime = 0
    player?.play()
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.releaseIfIdle() }
  }

  func preview() {
    say("Premier bloc sur 6, 90 secondes, à 3 minutes 45 au kilomètre.", replacing: true, force: true)
  }

  func cancelAll() {
    synth.stopSpeaking(at: .immediate)
    player?.stop()
    releaseIfIdle()
  }

  private func activate() -> Bool {
    let session = AVAudioSession.sharedInstance()
    do {
      try session.setCategory(.playback, mode: .voicePrompt, options: duck ? [.mixWithOthers, .duckOthers] : [.mixWithOthers])
      try session.setActive(true)
      active = true
      return true
    } catch {
      NSLog("mn health: voice guidance audio session failed: \(error)")
      return false
    }
  }

  private func releaseIfIdle() {
    guard active, !synth.isSpeaking, player?.isPlaying != true else { return }
    active = false
    try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
  }

  nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
    Task { @MainActor in self.releaseIfIdle() }
  }

  nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
    Task { @MainActor in self.releaseIfIdle() }
  }

  /// 880 Hz, 180 ms, faded in and out (16-bit mono WAV in memory).
  private static func beepWAV() -> Data {
    let rate = 44_100
    let n = rate * 18 / 100
    var samples = [Int16](repeating: 0, count: n)
    for i in 0..<n {
      let t = Double(i) / Double(rate)
      let env = min(1, Double(i) / 400, Double(n - i) / 1500)
      samples[i] = Int16(sin(2 * .pi * 880 * t) * env * 0.6 * Double(Int16.max))
    }
    var d = Data()
    func u32(_ v: UInt32) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
    func u16(_ v: UInt16) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
    let bytes = UInt32(n * 2)
    d.append(contentsOf: Array("RIFF".utf8)); u32(36 + bytes); d.append(contentsOf: Array("WAVE".utf8))
    d.append(contentsOf: Array("fmt ".utf8)); u32(16); u16(1); u16(1); u32(UInt32(rate)); u32(UInt32(rate * 2)); u16(2); u16(16)
    d.append(contentsOf: Array("data".utf8)); u32(bytes)
    samples.withUnsafeBytes { d.append(contentsOf: $0) }
    return d
  }
}
