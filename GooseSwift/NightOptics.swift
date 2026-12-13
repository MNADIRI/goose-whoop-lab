import Combine
import Foundation
import SwiftUI

/// Night optical windows (Rust/core/src/night_optics.rs), a 4-night test agreed by the user on
/// 17 Nov (cmd 153) and 19 Nov (with ENABLE_OPTICAL_DATA 107 / live optical mode 108): on nights
/// 1 and 3, the full optical frame is recorded for 70 s around each of the strap's own SpO2
/// measurements (30 s every 20 min during its sleep), plus a control window every third cycle;
/// nights 2 and 4 are the battery reference. Frames reach the phone with the normal history sync
/// (and live in mode B).
///
/// Series 2 (9 Dec 2026: the user agreed to full night sensor activation): 14 nights from the
/// install, windows every night except nights 2 and 4 (battery reference). No window opens while
/// the strap battery is under 25 %.
///
/// Safety: the end of the open window is persisted; every tick (and every launch) sends OFF once
/// it has passed, until the strap acknowledges it. Optical frames arriving long after the last
/// OFF also trigger an OFF. After the last night nothing is switched on any more.
@MainActor
final class NightOpticsController: ObservableObject {
  static let shared = NightOpticsController()

  struct Window: Codable {
    var night: String
    var kind: String
    var start: Int
    var end: Int
    var on_at: Int?
    var off_at: Int?
    var on_result: Int?
    /// "A": ENABLE_OPTICAL_DATA + persistent R20; "B": + live optical mode
    var mode: String?
  }

  struct Battery: Codable {
    var ts: Int
    var pct: Double
  }

  struct Night: Codable {
    var night: String
    var on: Bool
  }

  @Published private(set) var report: [String: Any] = [:]
  @Published private(set) var status = ""

  /// set by GooseAppModel: a sport session is recording (its optical stream must not be cut)
  var activityActive: () -> Bool = { false }
  private weak var ble: GooseBLEClient?
  private var bag = Set<AnyCancellable>()
  private let queue = DispatchQueue(label: "night-optics", qos: .utility)
  private let defaults = UserDefaults.standard
  private var windows: [Window] = []
  private var battery: [Battery] = []
  private(set) var nights: [Night] = []
  private var next: [[String: Any]] = []
  private var lastPlanAt = Date.distantPast
  private var r20LastTs: Int?
  /// a command waiting for the strap or its answer
  private var pending: (on: Bool, at: Date)?
  /// OFF sent without an answer: after 5, the window is closed anyway (the frame check above
  /// sends a new OFF if the strap kept recording)
  private var offAttempts = 0
  /// mode of a test window
  private var modeOverride: String?
  /// last ON sent during the night: re-sent every 5 min, whatever else may have switched the stream off
  private var lastAssert = Date.distantPast

  private enum Key {
    static let windows = "nightOptics.windows"
    static let battery = "nightOptics.battery"
    static let nights = "nightOptics.nights"
    static let onUntil = "nightOptics.r20OnUntil"
    static let since = "nightOptics.since"
    static let mode = "nightOptics.mode"
    static let series = "nightOptics.series"
  }

  /// current series: 1 = the 4 nights of 17-20 Nov, 2 = 14 nights from 9 Dec
  static let currentSeries = 3
  static let seriesNights = 14
  /// nights without windows (battery reference), by index in the series
  /// 9 Dec (Marwan: "les flux optiques ne doivent jamais être arrêtés la nuit"): no reference night any more
  static let referenceNights: Set<Int> = []
  /// no window under this strap battery level
  static let minBatteryPct = 25.0

  /// A until the report shows that mode-A windows bring no frame, then B (live optical mode too)
  private var mode: String {
    get { defaults.string(forKey: Key.mode) ?? "A" }
    set { defaults.set(newValue, forKey: Key.mode) }
  }

  /// end of the window the strap is recording (persisted: an OFF is owed until acknowledged)
  private var onUntil: Int? {
    get { defaults.object(forKey: Key.onUntil) as? Int }
    set { defaults.set(newValue, forKey: Key.onUntil) }
  }

  func attach(ble: GooseBLEClient) {
    self.ble = ble
    load()
    if !nights.isEmpty, defaults.integer(forKey: Key.series) == 2 {
      // series 2 -> 3 (9 Dec): same nights, every one of them on, the stream continuous all night
      for i in nights.indices { nights[i].on = true }
      defaults.set(Self.currentSeries, forKey: Key.series)
      save()
      ble.record(source: "night_optics", title: "series.continuous", body: "every night on, optical stream 21 h -> 10 h")
    }
    if nights.isEmpty || defaults.integer(forKey: Key.series) < Self.currentSeries {
      // a new series from tonight; the windows of the previous one stay in the log
      let first = Self.nightKey(Int(Date().timeIntervalSince1970))
      nights = (0..<Self.seriesNights).map { Night(night: Self.addDays(first, $0), on: !Self.referenceNights.contains($0)) }
      defaults.set(Int(Date().timeIntervalSince1970), forKey: Key.since)
      defaults.set(Self.currentSeries, forKey: Key.series)
      mode = "A"
      save()
      ble.record(source: "night_optics", title: "series.started", body: "series \(Self.currentSeries) from \(first), \(Self.seriesNights) nights")
    }
    // 10 s: a window opens 20 s before the strap's 30 s SpO2 measurement
    Timer.publish(every: 10, tolerance: 2, on: .main, in: .common).autoconnect().sink { [weak self] _ in self?.tick() }.store(in: &bag)
    Timer.publish(every: 20 * 60, tolerance: 60, on: .main, in: .common).autoconnect().sink { [weak self] _ in self?.refreshReport() }.store(in: &bag)
    tick()
    refreshReport()
  }

  // MARK: schedule

  /// 21 h -> 10 h local (same hours as night_optics::plan_from and the battery report)
  static func isNightHours(_ d: Date = Date()) -> Bool {
    !(10..<21).contains(Calendar.current.component(.hour, from: d))
  }

  /// the next 10:00 local after `now`
  static func nightEnd(_ now: Int) -> Int {
    let d = Date(timeIntervalSince1970: TimeInterval(now))
    let cal = Calendar.current
    let ten = cal.date(bySettingHour: 10, minute: 0, second: 0, of: d) ?? d
    return Int((ten > d ? ten : cal.date(byAdding: .day, value: 1, to: ten) ?? ten).timeIntervalSince1970)
  }

  // Continuous night (9 Dec, Marwan: "assure-toi que les flux optiques ne soient jamais arrêtés ni
  // pendant la nuit ni pendant les séances"): 107 + 153 (+ 108 in mode B) from 21 h to 10 h, one
  // window per night in the log, the ON set re-sent every 5 min (an OFF from anywhere else is
  // refused by GooseBLEClient.opticalOffBlocked, this catches what slips through: a strap reboot,
  // a reconnection). The OFF comes after 10 h only, and never during a sport session.
  private func tick() {
    let now = Int(Date().timeIntervalSince1970)
    if let p = pending, Date().timeIntervalSince(p.at) > 25 { pending = nil }
    if Date().timeIntervalSince(lastPlanAt) > 600 { plan() }
    if Self.isNightHours() {
      offAttempts = 0
      if onUntil == nil {
        windows.append(Window(night: Self.nightKey(now), kind: "continuous", start: now, end: Self.nightEnd(now), mode: "live"))
        onUntil = Self.nightEnd(now)
        save()
        lastAssert = Date()
        send(on: true)
      } else if Date().timeIntervalSince(lastAssert) > 300, pending == nil {
        lastAssert = Date()
        send(on: true)
      }
      return
    }
    // daytime: close the night once, after any sport session
    // a development test window closes at its own end; the night's window as soon as the day starts
    guard let until = onUntil, now >= until || windows.last?.kind == "continuous", !activityActive() else { return }
    if offAttempts >= 5, pending == nil {
      closeWindow(at: now)
    } else {
      send(on: false)
    }
  }

  private func send(on: Bool) {
    guard let ble, pending == nil else { return }
    pending = (on, Date())
    ble.whenFreeForCommands(timeout: 20) { [weak self] ble in
      guard let self else { return }
      typealias K = GooseBLEClient.SensorStreamCommandKind
      // the record flag alone records nothing (17 Nov): the optical feed (107) goes with it, and the
      // live optical mode (108) in mode B; OFF closes all three, recording flag first
      let live = (self.modeOverride ?? self.mode) == "B"
      // 13 Dec: the night runs on the live optical stream (107 + 108), stored by the app as it comes,
      // and the strap's recording (153) is switched OFF at every assert. On 12 Dec the link was lost
      // at 08:11 with the recording on: the OFF due at 10 h could not be sent, the strap recorded
      // R20 (one 2 140-B frame a second) for 29 h: ~100 000 frames to download at ~12 frames/s. A live stream
      // stops when the link drops; nothing piles up on the strap.
      let continuous = self.windows.last?.kind == "continuous" && self.modeOverride == nil
      let cmds: [K] = on && continuous
        ? [K(commandNumber: 107, payload: K.revisionBoolean(true), name: "ENABLE_OPTICAL_DATA_ON"),
           K(commandNumber: 108, payload: K.revisionBoolean(true), name: "TOGGLE_OPTICAL_MODE_ON"),
           K(commandNumber: 153, payload: K.revisionBoolean(false), name: "TOGGLE_PERSISTENT_R20_OFF")]
        : on
        ? [K(commandNumber: 107, payload: K.revisionBoolean(true), name: "ENABLE_OPTICAL_DATA_ON")]
          + (live ? [K(commandNumber: 108, payload: K.revisionBoolean(true), name: "TOGGLE_OPTICAL_MODE_ON")] : [])
          + [K(commandNumber: 153, payload: K.revisionBoolean(true), name: "TOGGLE_PERSISTENT_R20_ON")]
        : [K(commandNumber: 153, payload: K.revisionBoolean(false), name: "TOGGLE_PERSISTENT_R20_OFF"),
           K(commandNumber: 108, payload: K.revisionBoolean(false), name: "TOGGLE_OPTICAL_MODE_OFF"),
           K(commandNumber: 107, payload: K.revisionBoolean(false), name: "ENABLE_OPTICAL_DATA_OFF")]
      self.pending = (on, Date())
      if on, let i = self.windows.indices.last, self.windows[i].on_at == nil {
        self.windows[i].on_at = Int(Date().timeIntervalSince1970)
        self.save()
      }
      if !on { self.offAttempts += 1 }
      ble.writeSensorStreamCommands(cmds, requestedStatus: "Fenêtre optique", updatePhysiologyStatus: false)
      ble.record(source: "night_optics", title: on ? "r20.on" : "r20.off", body: "mode=\(self.mode) until=\(self.onUntil ?? 0)")
    }
  }

  /// development: one window now, through the same commands and safety as the night ones
  func testWindow(seconds: Int, mode testMode: String) {
    guard onUntil == nil, pending == nil else { return }
    let now = Int(Date().timeIntervalSince1970)
    modeOverride = testMode
    windows.append(Window(night: Self.nightKey(now), kind: "test", start: now, end: now + seconds, mode: testMode))
    onUntil = now + seconds
    save()
    send(on: true)
  }

  /// strap answer to cmd 153 (GooseBLEClient+HistoricalHandlers)
  func acknowledged(result: Int) {
    guard let p = pending else { return }
    pending = nil
    let now = Int(Date().timeIntervalSince1970)
    if p.on {
      if let i = windows.indices.last, windows[i].on_result == nil { windows[i].on_result = result }
      if result != 1 { lastAssert = Date().addingTimeInterval(-240) }
      save()
    } else if result == 1 {
      closeWindow(at: now)
    }
    status = p.on ? "on \(result)" : "off \(result)"
  }

  private func closeWindow(at now: Int) {
    if let i = windows.indices.last, windows[i].on_at != nil, windows[i].off_at == nil { windows[i].off_at = now }
    onUntil = nil
    offAttempts = 0
    modeOverride = nil
    save()
    // the window's frames come with the next syncs: report (and escalation) a few minutes later
    DispatchQueue.main.asyncAfter(deadline: .now() + 8 * 60) { [weak self] in self?.refreshReport() }
  }

  private func plan() {
    lastPlanAt = Date()
    let args: [String: Any] = ["database_path": HealthDataStore.defaultDatabasePath(), "utc_offset_seconds": TimeZone.current.secondsFromGMT()]
    queue.async { [weak self] in
      let r = try? GooseRustBridge().request(method: "night_optics.plan", args: args)
      Task { @MainActor in
        guard let self, let r else { return }
        self.next = r["next"] as? [[String: Any]] ?? []
        self.r20LastTs = r["r20_last_ts"] as? Int
        let reason = r["reason"] as? String ?? ""
        // in the log: why a test night opened no window (19 Nov opened none and left no trace)
        if reason != self.status, self.nights.contains(where: { $0.night == Self.nightKey(Int(Date().timeIntervalSince1970)) && $0.on }) {
          self.ble?.record(source: "night_optics", title: "plan", body: "\(reason) next=\(self.next.count)")
        }
        self.status = reason
      }
    }
  }

  // MARK: battery

  /// every strap battery reading during the test (GooseBLEClient.applyBatteryLevel)
  func battery(percent: Int, at: Date) {
    guard let last = nights.last, Self.nightKey(Int(at.timeIntervalSince1970)) <= Self.addDays(last.night, 1) else { return }
    let ts = Int(at.timeIntervalSince1970)
    if let b = battery.last, b.pct == Double(percent), ts - b.ts < 1800 { return }
    battery.append(Battery(ts: ts, pct: Double(percent)))
    if battery.count > 3000 { battery.removeFirst(battery.count - 3000) }
    save()
  }

  // MARK: report

  func refreshReport() {
    guard !nights.isEmpty else { return }
    let args: [String: Any] = [
      "database_path": HealthDataStore.defaultDatabasePath(),
      "utc_offset_seconds": TimeZone.current.secondsFromGMT(),
      "windows": Self.plain(windows), "battery": Self.plain(battery), "nights": Self.plain(nights),
    ]
    queue.async { [weak self] in
      let r = try? GooseRustBridge().request(method: "night_optics.report", args: args)
      Task { @MainActor in
        guard let self, let r else { return }
        self.report = r
        if r["escalate"] as? Bool == true, self.mode == "A" {
          self.mode = "B"
          self.ble?.record(source: "night_optics", title: "mode.escalated", body: "A brought no frame: live optical mode added")
        }
      }
    }
  }

  private static func plain<T: Encodable>(_ v: T) -> Any {
    (try? JSONSerialization.jsonObject(with: JSONEncoder().encode(v))) ?? []
  }

  // MARK: storage

  private func load() {
    let dec = JSONDecoder()
    if let d = defaults.data(forKey: Key.windows), let v = try? dec.decode([Window].self, from: d) { windows = v }
    if let d = defaults.data(forKey: Key.battery), let v = try? dec.decode([Battery].self, from: d) { battery = v }
    if let d = defaults.data(forKey: Key.nights), let v = try? dec.decode([Night].self, from: d) { nights = v }
  }

  private func save() {
    let enc = JSONEncoder()
    defaults.set(try? enc.encode(windows), forKey: Key.windows)
    defaults.set(try? enc.encode(battery), forKey: Key.battery)
    defaults.set(try? enc.encode(nights), forKey: Key.nights)
  }

  /// date of the evening: local date 12 h earlier (same rule as night_optics::night_key)
  static func nightKey(_ ts: Int) -> String {
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US_POSIX")
    f.timeZone = .current
    f.dateFormat = "yyyy-MM-dd"
    return f.string(from: Date(timeIntervalSince1970: TimeInterval(ts - 12 * 3600)))
  }

  static func nightDate(_ key: String) -> Date {
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US_POSIX")
    f.timeZone = .current
    f.dateFormat = "yyyy-MM-dd HH"
    return f.date(from: key + " 12") ?? Date()
  }

  static func addDays(_ key: String, _ n: Int) -> String {
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US_POSIX")
    f.timeZone = TimeZone(identifier: "UTC")
    f.dateFormat = "yyyy-MM-dd"
    guard let d = f.date(from: key) else { return key }
    return f.string(from: d.addingTimeInterval(TimeInterval(n * 86_400)))
  }
}

/// Respiration et pouls: the 4-night test, night by night.
struct FormeNightOpticsCard: View {
  @ObservedObject var store: NightOpticsController

  var body: some View {
    let r = J(store.report)
    if !store.nights.isEmpty {
      SectionTitle(title: "Capteurs optiques la nuit", subtitle: "Flux optique continu de 21 h à 10 h : pouls vert toute la nuit, paire rouge + infrarouge de chaque mesure SpO₂ du bracelet")
      FrostCard(radius: 32, padding: 18, spacing: 8) {
        let byNight = Dictionary(r["nights"].arr.compactMap { n in n["night"].s.map { ($0, n) } }, uniquingKeysWith: { a, _ in a })
        ForEach(store.nights, id: \.night) { n in
          let x = byNight[n.night]
          FormeRow(label: FF.day(NightOpticsController.nightDate(n.night), "EEE d MMM") + (x?["continuous"].exists == true ? " · continu" : n.on ? " · avec fenêtres" : " · référence"),
                   sub: sub(x, on: n.on),
                   value: x?["battery_pct_per_h"].d.map { "\(FF.num($0, 2)) %/h" } ?? "—")
          if let t = x?["continuous"]["timeline"], t.exists {
            SensorTimelineView(t: t).padding(.bottom, 6)
          }
        }
        ForEach(Array(r["conclusions"].arr.enumerated()), id: \.offset) { i, c in
          if i == 0 { FormeDivider() }
          Text(c.s ?? "").font(Forme.sans(13, .regular, relativeTo: .footnote)).foregroundStyle(Forme.ink2).fixedSize(horizontal: false, vertical: true)
        }
      }
      .padding(.top, 12)
    }
  }

  private func sub(_ x: J?, on: Bool) -> String {
    guard let x else { return on ? "à venir" : "batterie seule" }
    var parts: [String] = []
    let c = x["continuous"]
    if c.exists {
      parts.append("\((c["green_pi_minutes"].i ?? 0) / 60) h de pouls")
      if let p = c["green_pi_median"].d { parts.append("perfusion \(FF.num(p, 2)) %") }
      if let d = c["desaturation"]["odi3_per_h"].d {
        parts.append("\(FF.num(d, 1)) désaturations/h")
        if let n = c["desaturation"]["nadir_pct"].d { parts.append("minimum \(FF.num(n, 0)) %") }
      } else if let m = c["spo2_raw_median"].d {
        parts.append("SpO₂ \(FF.num(m, 0)) % sur \(c["spo2_points"].i ?? 0) mesures")
      }
    } else if on {
      parts.append("\(x["windows"].i ?? 0) fenêtres · \((x["r20_seconds"].i ?? 0) / 60) min enregistrées")
      if (x["r20_seconds"].i ?? 0) > 0 {
        parts.append((x["spo2_seconds"].i ?? 0) > 0 ? "rouge + infrarouge présents" : "rouge + infrarouge absents")
      } else if (x["windows"].i ?? 0) > 0 {
        parts.append("aucune trame reçue")
      }
    }
    if let h = x["battery_hours"].d { parts.append("batterie sur \(FF.num(h, 1)) h") }
    return parts.isEmpty ? "en cours" : parts.joined(separator: " · ")
  }
}

/// One night of the strap's sensor sequence (Rust night_optics::sensor_timeline): SpO2 measurements
/// (red), green bursts (green), the green LED setting changes (ticks), then the counts in words.
struct SensorTimelineView: View {
  let t: J

  var body: some View {
    let from = t["from"].d ?? 0, to = t["to"].d ?? 1
    VStack(alignment: .leading, spacing: 6) {
      Canvas { ctx, size in
        let x = { (ts: Double) in CGFloat((ts - from) / max(1, to - from)) * size.width }
        ctx.fill(Path(roundedRect: CGRect(x: 0, y: size.height / 2 - 1, width: size.width, height: 2), cornerRadius: 1), with: .color(Forme.sunken))
        for (key, color, y) in [("bursts", Color.green, 0.0), ("spo2", Color.red, size.height / 2)] as [(String, Color, CGFloat)] {
          for s in t[key]["starts"].arr {
            let a = s[0].d ?? 0, len = s[1].d ?? 1
            ctx.fill(Path(CGRect(x: x(a), y: y, width: max(1.5, x(a + len) - x(a)), height: size.height / 2)), with: .color(color.opacity(0.8)))
          }
        }
        for c in t["green_config"].arr.dropFirst() {
          let a = x(c["ts"].d ?? 0)
          ctx.stroke(Path { p in p.move(to: CGPoint(x: a, y: 0)); p.addLine(to: CGPoint(x: a, y: size.height)) }, with: .color(Forme.ink), lineWidth: 1)
        }
      }
      .frame(height: 16)
      .accessibilityLabel(summary)
      Text(summary).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
    }
  }

  private var summary: String {
    var parts: [String] = []
    let s = t["spo2"], b = t["bursts"]
    if let n = s["count"].i, n > 0 {
      parts.append("\(n) mesures SpO₂ de \(FF.num(s["median_s"].d)) s" + (s["period_s"].d.map { " toutes les \(FF.num($0 / 60)) min" } ?? ""))
    }
    if let n = b["count"].i, n > 0 {
      parts.append("\(n) rafales vertes de \(FF.num(b["median_s"].d)) s" + (b["period_s"].d.map { " toutes les \(FF.num($0 / 60)) min" } ?? ""))
    }
    if let o = t["overlap_spo2_burst_s"].i, o > 0 { parts.append("\(o) s de chevauchement") }
    if let c = t["green_config_changes"].i, t["green_config"].arr.count > 0 { parts.append("vert réglé \(c) fois") }
    let rr = t["rr_still_sleep_pct"]
    if let o = rr["outside"].d {
      var r = "R-R \(FF.num(o)) % hors mesures"
      if let m = rr["spo2"].d { r += ", \(FF.num(m)) % pendant la SpO₂" }
      parts.append(r)
    }
    return parts.joined(separator: " · ")
  }
}
