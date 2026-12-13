import Combine
import CoreBluetooth
import CryptoKit
import Foundation
import SwiftUI

// Labo bracelet (7 Dec 2026, asked by Marwan): two runs that need the strap and nothing else.
//
// 1. "Campagne de lecture": every read command of the catalogue that was never tried (7, 26, 67,
//    80, 84, 98, 132, 141, 151 ...), each with the payload forms seen in the APK map (none, revision
//    01), then the keyed reads 121 (device config) and 128 (feature flags): 32-byte keys, tried as
//    zero-padded ASCII names and as SHA-256 of the same names. Every request and answer is written
//    to Documents/strap_lab/read-<date>.json. Reads change nothing on the strap.
//
// 2. "R-R en mouvement": the strap withholds R-R intervals as soon as the arm moves (0 R-R in
//    1 627 s of running on 1 Dec). Each experiment switches one lever on, asks for 40 s of arm
//    movement, counts the R-R received (packet 40 and the standard 0x2A37 profile), the packet
//    types seen and the IMU motion, then switches the lever off. Level 1 = reversible commands
//    (R10/R11, R7, raw data, ECG "Labrador"; the generic profile is out since 8 Dec, measured on
//    real runs); level 2 = writes of the device
//    config / feature flags found by the reading campaign, one key at a time, with the original
//    value written back and read again (Marwan's go-ahead of 7 Dec to bypass the safety gates).
//    Never sent: firmware load (no image exists to load, and a wrong image is the one way to brick
//    the strap), set/force_dp_type (no getter, so no way back to the original history format),
//    force_trim / power cycle (delete stored data).
//
// 4. "ECG / AFE" (9 Dec, Marwan: "accède aux registres ECG et BioZ"): the MAX86176 has an ECG
//    front end (registers 0x90-0xA9) and no BioZ (that is the MAX86178). The 5.0 firmware has no
//    raw register command; what touches the AFE is 39-44 (LED drive, TIA gain, bias offset: the
//    gets answered UNSUPPORTED on 17 Nov, timed out on 8 Dec), the research packet 131/132 (132
//    UNSUPPORTED) and the ECG "Labrador" commands 124 / 125 / 139 (no answer recorded so far). The
//    campaign reads 40/42/44 in every payload form (slot index 0-8), the config / flag keys named
//    after the ECG and AFE, then switches each ECG command on for 30 s (alone, together, and with
//    the optical stream on) and counts every packet type received, packet 16 (raw ECG) above all;
//    each one is switched off again. The setters 39/41/43 are not sent: a wrong LED drive or gain
//    could leave the optical sensor badly configured until a reboot.
//
// 5. "Écriture AFE + balayage" (9 Dec, Marwan: "pousse au maximum le reverse engineering, tu as
//    tous les accès"). The firmware tells a missing command (UNSUPPORTED, 3) from a present one fed a
//    bad payload (FAILURE, 0). Step 1 sends 39/41/43 with incomplete payloads, which a present
//    command rejects without applying anything. Only a command that is present goes to step 2: real
//    writes, each one replaying the value the live optical stream (R20) shows for a slot (a no-op
//    when the guessed layout is right), then the same slot at 90 % for 20 s, the R20 slot table
//    compared before / during / after, the original written back, and the optical mode switched
//    off and on (the firmware reloads its AFE settings then) when the table did not come back.
//    Step 3 sweeps every command number absent from the catalogue with payload 01, only right
//    after a completed history sync (nothing unsynced on the strap), resumable, and a number after
//    which the strap disconnected is never sent again.
//
// 3. Autopilot (Marwan, 7 Dec: "arrange-toi pour que je n'aie rien à faire"): both run by themselves,
//    see `autopilotTick`; the lever that gives R-R in motion is adopted with every movement capture.
//    Every file is also written to the whoop-lab data folder (iCloud Drive), under strap_lab/.

// MARK: - Tap on the BLE stream (thread-safe, used only while an experiment window is open)

final class StrapLabTap: @unchecked Sendable {
  static let shared = StrapLabTap()

  struct Snapshot {
    var packets: [String: Int] = [:]
    var rr: [String: Int] = [:]
    var imuFrames = 0
    var movingFrames = 0
    var motionMeanG = 0.0
  }

  private let lock = NSLock()
  private var active = false
  /// last live optical frame (43/20), kept even when no window is open: the AFE write lab reads it
  private var lastR20: (at: Date, payload: [UInt8])?
  private var current = Snapshot()
  private var motionSum = 0.0

  var isActive: Bool {
    lock.lock()
    defer { lock.unlock() }
    return active
  }

  func start() {
    lock.lock()
    active = true
    current = Snapshot()
    motionSum = 0
    lock.unlock()
  }

  @discardableResult
  func stop() -> Snapshot {
    lock.lock()
    defer { lock.unlock() }
    active = false
    var s = current
    s.motionMeanG = s.imuFrames > 0 ? motionSum / Double(s.imuFrames) : 0
    return s
  }

  /// Every notification of the strap: packet type (and layout for data streams), IMU motion.
  func observe(_ value: Data) {
    // outside an experiment only a live optical frame (43/20, 2 140 bytes) is kept: the frames are
    // not split and copied for every notification (10 Dec, CPU)
    if !isActive {
      guard value.count >= 2140 else { return }
      for frame in GooseBLEClient.v5Frames(in: value) where frame.count == 2140 {
        let i = frame.startIndex
        guard frame[i + 8] == 43, frame[i + 9] == 20, let p = GooseBLEClient.v5Payload(in: frame) else { continue }
        lock.lock()
        lastR20 = (Date(), p)
        lock.unlock()
      }
      return
    }
    for frame in GooseBLEClient.v5Frames(in: value) {
      guard let p = GooseBLEClient.v5Payload(in: frame), let type = p.first else { continue }
      if type == 43, p.count == 2128, p[1] == 20 {
        lock.lock()
        lastR20 = (Date(), p)
        lock.unlock()
      }
      var key = "\(type)"
      if [43, 47, 52].contains(type), p.count > 1 { key += "/\(p[1])" }
      let motion: Double? = (type == 43 && p.count > 1 && p[1] == 21) ? Self.motionG(p) : nil
      lock.lock()
      current.packets[key, default: 0] += 1
      if let m = motion {
        current.imuFrames += 1
        motionSum += m
        if m >= 0.05 { current.movingFrames += 1 }
      }
      lock.unlock()
    }
  }

  /// LED drive / ADC range / DAC offset of the 10 optical slots in the last live R20 frame
  /// (whoop5_records::decode_r20, payload offsets = frame offsets - 8), if it is under `maxAge` s old.
  func r20Config(maxAge: TimeInterval = 5) -> [String: [Int]]? {
    lock.lock()
    let last = lastR20
    lock.unlock()
    guard let last, Date().timeIntervalSince(last.at) <= maxAge else { return nil }
    let p = last.payload
    func u16(_ o: Int) -> Int { Int(p[o]) | Int(p[o + 1]) << 8 }
    func u32(_ o: Int) -> Int { u16(o) | u16(o + 2) << 16 }
    func i16(_ o: Int) -> Int { Int(Int16(bitPattern: UInt16(u16(o)))) }
    var out: [String: [Int]] = [:]
    for (k, fo) in [26, 448, 870, 1292, 1714].enumerated() {
      let b = fo - 8
      out["\(k)a"] = [Int(p[b + 1]), u16(b + 2), Int(p[b + 7]), u32(b + 8), i16(b + 12)]
      out["\(k)b"] = [Int(p[b + 4]), u16(b + 5), Int(p[b + 14]), u32(b + 15), i16(b + 19)]
    }
    return out
  }

  func rr(count: Int, source: String) {
    guard count > 0, isActive else { return }
    lock.lock()
    current.rr[source, default: 0] += count
    lock.unlock()
  }

  /// SD of |acceleration| over one R21 frame (100 samples, planar x/y/z i16 at payload 20/220/420,
  /// 4 096 LSB/g, docs/SENSORS.md §3).
  static func motionG(_ p: [UInt8]) -> Double? {
    guard p.count >= 620 else { return nil }
    func s(_ o: Int) -> Double { Double(Int16(bitPattern: UInt16(p[o]) | UInt16(p[o + 1]) << 8)) / 4096.0 }
    var mags: [Double] = []
    mags.reserveCapacity(100)
    for i in 0..<100 {
      let x = s(20 + 2 * i), y = s(220 + 2 * i), z = s(420 + 2 * i)
      if abs(x) >= 7.99 && abs(y) >= 7.99 { continue } // start-up sentinel
      mags.append((x * x + y * y + z * z).squareRoot())
    }
    guard mags.count >= 20 else { return nil }
    let m = mags.reduce(0, +) / Double(mags.count)
    return (mags.map { ($0 - m) * ($0 - m) }.reduce(0, +) / Double(mags.count)).squareRoot()
  }
}

// MARK: - Raw command path (responses come back through the debug-command handler)

extension GooseBLEClient {
  /// Sends any command number with any payload; the answer (or the 8-s timeout) reaches
  /// `StrapLabController.received`. Returns the sequence, or nil when the strap is not ready.
  func sendLabCommand(number: UInt8, payload: [UInt8], title: String) -> UInt8? {
    guard !isHistoricalSyncing,
          let activePeripheral, let commandCharacteristic,
          connectionState == "ready", supportsV5SensorCommands,
          let writeType = writeType(for: commandCharacteristic) else {
      return nil
    }
    let sequence = nextDebugSequence()
    let frame = Self.buildV5CommandFrame(sequence: sequence, command: number, data: payload)
    let pending = PendingDebugCommand(
      id: "strap_lab.\(number)", title: title, commandNumber: number, sequence: sequence,
      requestedAt: Date(), requestPayloadHex: Data(payload).hexString, requestFrameHex: frame.hexString,
      source: StrapLabController.source
    )
    pendingDebugCommands[sequence] = pending
    scheduleDebugCommandTimeout(pending)
    activePeripheral.writeValue(frame, for: commandCharacteristic, type: writeType)
    emitCommandWrite(
      source: "ble.strap_lab", commandName: title, commandNumber: number, sequence: sequence,
      payload: Data(payload), frame: frame, peripheral: activePeripheral,
      characteristic: commandCharacteristic, writeType: writeType
    )
    record(source: "ble.strap_lab", title: "command.sent", body: "\(title) cmd=\(number) seq=\(sequence) payload=\(Data(payload).hexString)")
    return sequence
  }
}

// MARK: - Controller

/// UserDefaults keys of the lab (outside the main-actor class: GooseBLEClient reads the adopted lever)
enum StrapLabKey {
  static let readDone = "strapLab.readDoneRevision"
  static let keys = "strapLab.keys"
  static let critical = "strapLab.allowCriticalWrites"
  static let criticalBlocked = "strapLab.criticalBlocked"
  static let promoted = "strapLab.promoted"
  static let promotedOn = "strapLab.promotedOn"
  static let promotedOff = "strapLab.promotedOff"
  static let ecgDone = "strapLab.ecgDoneRevision"
  static let afeDone = "strapLab.afeDoneRevision"
  static let sweepDone = "strapLab.sweepDoneRevision"
  static let sweepNext = "strapLab.sweepNext"
  static let sweepSkip = "strapLab.sweepSkip"
  static let afeBlocked = "strapLab.afeBlocked"
}

@MainActor
final class StrapLabController: ObservableObject {
  static let shared = StrapLabController()
  nonisolated static let source = "strap_lab"

  struct Probe {
    let number: UInt8
    let payload: [UInt8]
    let title: String
  }

  struct Answer: Codable {
    var command: Int
    var title: String
    var payload: String
    var status: String
    var result: String
    var body: String
    var ascii: String
    var ms: Int
  }

  struct Lever {
    let id: String
    let title: String
    let level: Int
    let on: [Probe]
    let off: [Probe]
    /// level 2: key written, and the original value the last "off" read must find again
    var key: [UInt8] = []
    var original: [UInt8]? = nil
  }

  @Published private(set) var running = false
  @Published private(set) var status = ""
  @Published private(set) var prompt: String?
  @Published private(set) var countdown = 0
  @Published private(set) var lines: [String] = []
  @Published private(set) var lastFile: URL?
  /// Marwan's go-ahead of 7 Dec: on by default, switched off for good after a write that did not restore
  @Published var allowCriticalWrites = UserDefaults.standard.object(forKey: StrapLabKey.critical) as? Bool ?? true {
    didSet { UserDefaults.standard.set(allowCriticalWrites, forKey: StrapLabKey.critical) }
  }
  @Published private(set) var autopilot = ""
  /// set by GooseAppModel: a recorded activity is running (its HR stream is on) / a health capture owns the streams
  var activityActive: () -> Bool = { false }
  var captureActive: () -> Bool = { false }
  private var windows: [[String: Any]] = []
  private var lastWindowEnd = Date.distantPast
  private var lastProbe = Date.distantPast
  private var bag = Set<AnyCancellable>()
  /// the whoop-lab folder (iCloud Drive) chosen for the raw export: lab files are copied to <folder>/strap_lab
  private weak var export: WhoopLabAutoExport?

  private weak var ble: GooseBLEClient?
  private var waiting: (seq: UInt8, cont: CheckedContinuation<GooseDebugCommandResponse?, Never>)?
  private var stopRequested = false

  func attach(ble: GooseBLEClient, export: WhoopLabAutoExport? = nil) {
    self.ble = ble
    self.export = export
    windows = loadWindows()
    refreshAutopilotStatus()
    Timer.publish(every: 30, tolerance: 5, on: .main, in: .common).autoconnect()
      .sink { [weak self] _ in self?.autopilotTick() }
      .store(in: &bag)
  }

  /// every answer to a lab command (GooseBLEClient.completeDebugCommand, on the main actor)
  func received(_ r: GooseDebugCommandResponse) {
    guard let w = waiting, w.seq == r.sequence else { return }
    waiting = nil
    w.cont.resume(returning: r)
  }

  func cancel() { stopRequested = true }

  // MARK: one command

  private func send(_ p: Probe, timeout: Double = 3.0) async -> Answer {
    if GooseBLEClient.opticalOffBlocked().contains(p.number), p.payload.last == 0 {
      return Answer(command: Int(p.number), title: p.title, payload: Data(p.payload).hexString, status: "kept_on", result: "optical stream kept on (night or session)", body: "", ascii: "", ms: 0)
    }
    var tries = 0
    var seq: UInt8?
    while seq == nil && tries < 20 && !stopRequested {
      seq = ble?.sendLabCommand(number: p.number, payload: p.payload, title: p.title)
      if seq == nil { tries += 1; try? await Task.sleep(nanoseconds: 1_500_000_000) } // sync in progress
    }
    let t0 = Date()
    guard let seq else {
      return Answer(command: Int(p.number), title: p.title, payload: Data(p.payload).hexString, status: "not_sent", result: "strap not ready", body: "", ascii: "", ms: 0)
    }
    let r: GooseDebugCommandResponse? = await withCheckedContinuation { cont in
      self.waiting = (seq, cont)
      Task { @MainActor in
        try? await Task.sleep(nanoseconds: UInt64(timeout * 1e9))
        if let w = self.waiting, w.seq == seq {
          self.waiting = nil
          w.cont.resume(returning: nil)
        }
      }
    }
    let body = r?.responseBodyHex ?? ""
    return Answer(command: Int(p.number), title: p.title, payload: Data(p.payload).hexString,
                  status: r?.status ?? "timeout", result: r?.result ?? "no answer in \(Int(timeout)) s",
                  body: body, ascii: Self.ascii(body), ms: Int(Date().timeIntervalSince(t0) * 1000))
  }

  static func ascii(_ hex: String) -> String {
    var bytes: [UInt8] = []
    var i = hex.startIndex
    while let j = hex.index(i, offsetBy: 2, limitedBy: hex.endIndex), i < hex.endIndex, let b = UInt8(hex[i..<j], radix: 16) {
      bytes.append(b)
      i = j
    }
    let runs = String(bytes.map { (32...126).contains($0) ? Character(UnicodeScalar($0)) : "·" })
    return runs.split(separator: "·").filter { $0.count >= 3 }.joined(separator: " | ")
  }

  // MARK: 1. reading campaign

  static let plainReads: [(UInt8, String)] = [
    (1, "link_valid"), (2, "get_max_protocol_version"), (7, "report_version_info"), (11, "get_clock"),
    (26, "get_battery_level"), (35, "get_hello_harvard"), (40, "get_led_drive"), (42, "get_tia_gain"),
    (44, "get_bias_offset"), (67, "get_alarm_time"), (76, "get_advertising_name_harvard"),
    (80, "get_all_haptics_pattern"), (84, "get_body_location_and_status"), (98, "get_extended_battery_info"),
    (132, "get_research_packet"), (141, "get_advertising_name"), (145, "get_hello"), (151, "get_battery_pack_info"),
  ]

  /// Candidate names for the 32-byte keys of 121 / 128 (firmware subsystems seen in the console log,
  /// commands of the catalogue, features of the WHOOP app).
  static let keyNames: [String] = [
    "rr", "rr_intervals", "rr_in_motion", "rr_motion", "rr_gating", "rr_quality", "hrv", "hrv_motion",
    "beat_detector", "beat_detection", "hr", "hr_algo", "realtime_hr", "generic_hr_profile", "hr_broadcast",
    "research", "research_mode", "research_packet", "r7", "r10", "r11", "r10_r11", "raw_data", "raw_ppg",
    "persistent_r20", "persistent_r21", "optical", "optical_mode", "afe", "afe_config", "spo2", "spo2_interval",
    "imu", "imu_odr", "accel", "gyro", "sleep", "sleepflag", "wear_detect", "sigproc", "skin_temp",
    "labrador", "ecg", "blood_pressure", "haptics", "alarm", "smart_alarm", "high_freq_sync", "dp_type",
    "data_packet_type", "debug", "logging", "console_log", "battery", "supervisor", "ble", "advertising",
    "SIGPROC", "SLEEPFLAG", "SENSORS", "SUPERVISOR", "RR", "HRV", "RESEARCH",
  ]

  static func keys(for name: String) -> [(String, [UInt8])] {
    var ascii = Array(name.utf8.prefix(32))
    ascii += repeatElement(0, count: 32 - ascii.count)
    let hash = Array(SHA256.hash(data: Data(name.utf8)))
    return [("ascii:\(name)", ascii), ("sha256:\(name)", hash)]
  }

  func runReadCampaign() {
    guard !running else { return }
    running = true
    Task { @MainActor in await self.readCampaign(auto: false) }
  }

  /// `running` is already set by the caller.
  private func readCampaign(auto: Bool) async {
    stopRequested = false
    lines = []
    if auto { autopilot = "Campagne de lecture en cours" }
    var answers: [Answer] = []
    var notSentInARow = 0
    func log(_ a: Answer) {
      answers.append(a)
      // strap gone or a long sync: stop, the autopilot tries again later
      notSentInARow = a.status == "not_sent" ? notSentInARow + 1 : 0
      if notSentInARow >= 3 { self.stopRequested = true }
      if a.status == "ok" || answers.count % 10 == 0 {
        self.lines.insert("\(a.command) \(a.title) [\(a.payload.prefix(12))] → \(a.result) \(a.body.prefix(40))\(a.ascii.isEmpty ? "" : " «\(a.ascii.prefix(40))»")", at: 0)
      }
      self.status = "\(answers.count) requêtes · \(answers.filter { $0.status == "ok" }.count) réponses OK"
    }
    for (n, name) in Self.plainReads where !stopRequested {
      for payload in [[], [1]] as [[UInt8]] where !stopRequested {
        log(await send(Probe(number: n, payload: payload, title: name)))
      }
    }
    // 132: indexed research packets
    for k in 0..<8 where !stopRequested {
      log(await send(Probe(number: 132, payload: [1, UInt8(k)], title: "get_research_packet[\(k)]")))
    }
    // keyed reads: first learn how the firmware answers (empty, short, 32 zero bytes, revision + key)
    var zeroKeyBody: [Int: String] = [:]
    let zeros = [UInt8](repeating: 0, count: 32)
    let ones = [UInt8](repeating: 0xff, count: 32)
    for n in [121, 128] as [UInt8] where !stopRequested {
      let t = n == 121 ? "get_device_config_value" : "get_feature_flag_value"
      let forms: [[UInt8]] = [[], [1], [1, 0], zeros, [1] + zeros, [1] + ones]
      for payload in forms where !stopRequested {
        let a = await send(Probe(number: n, payload: payload, title: "\(t) form"))
        if payload == [1] + zeros { zeroKeyBody[Int(n)] = a.body }
        log(a)
      }
      for name in Self.keyNames where !stopRequested {
        for (label, key) in Self.keys(for: name) where !stopRequested {
          log(await send(Probe(number: n, payload: [1] + key, title: "\(t) \(label)"), timeout: 2.0))
        }
      }
    }
    // a key is real when the strap answers it with something else than what it answers an all-zero key
    let found = answers.filter {
      [121, 128].contains($0.command) && $0.status == "ok" && $0.title.contains(":")
        && !$0.body.isEmpty && $0.body != zeroKeyBody[$0.command]
    }
    let complete = !stopRequested
    if complete || !found.isEmpty {
      UserDefaults.standard.set(found.prefix(12).map { "\($0.command)|\($0.title)|\($0.payload)|\($0.body)" }, forKey: StrapLabKey.keys)
    }
    if complete { UserDefaults.standard.set(Self.labRevision, forKey: StrapLabKey.readDone) }
    save(kind: "read", payload: ["answers": answers.map(Self.dict), "keys_found": found.count, "complete": complete, "auto": auto, "lab_revision": Self.labRevision])
    status = "\(complete ? "Terminé" : "Interrompu (reprise automatique)") : \(answers.count) requêtes, \(answers.filter { $0.status == "ok" }.count) réponses OK, \(found.count) clés trouvées"
    running = false
    refreshAutopilotStatus()
  }

  // MARK: 4. ECG / AFE

  static let ecgRevision = 1

  static let ecgKeyNames: [String] = [
    "ecg", "ecg_enabled", "ecg_enable", "ecg_mode", "ecg_config", "ecg_lead", "lead_detect", "lead_off",
    "labrador", "labrador_enabled", "labrador_raw", "labrador_filtered", "afe", "afe_config", "afe_mode",
    "max86176", "max8617x", "ppg_config", "ppg_rate", "ppg_odr", "led_drive", "tia_gain", "bias_offset",
    "spo2_config", "meas1", "meas_config", "bioz", "bia", "impedance", "skin_conductance", "eda",
    "ECG", "LABRADOR", "AFE", "MAX86176", "BIOZ",
  ]

  func runEcgCampaign() {
    guard !running else { return }
    running = true
    Task { @MainActor in await self.ecgCampaign(auto: false) }
  }

  private func ecgCampaign(auto: Bool) async {
    stopRequested = false
    lines = []
    if auto { autopilot = "Campagne ECG / AFE en cours" }
    var answers: [Answer] = []
    func log(_ a: Answer) {
      answers.append(a)
      if a.status != "timeout" || answers.count % 10 == 0 {
        lines.insert("\(a.command) \(a.title) [\(a.payload.prefix(12))] → \(a.result) \(a.body.prefix(40))", at: 0)
      }
      status = "\(answers.count) requêtes · \(answers.filter { $0.status == "ok" }.count) réponses OK"
    }
    // 1. AFE getters in every payload form
    let getters: [(UInt8, String)] = [(40, "get_led_drive"), (42, "get_tia_gain"), (44, "get_bias_offset")]
    var forms: [[UInt8]] = [[], [0], [1], [1, 0], [1, 1]]
    forms += (0..<9).map { [1, UInt8($0)] } + (0..<9).map { [UInt8($0)] }
    for (n, t) in getters where !stopRequested {
      for f in forms where !stopRequested {
        log(await send(Probe(number: n, payload: f, title: t), timeout: 2.0))
      }
    }
    // research packet: indices past the first campaign
    for k in 8..<16 where !stopRequested {
      log(await send(Probe(number: 132, payload: [1, UInt8(k)], title: "get_research_packet[\(k)]"), timeout: 2.0))
    }
    // 2. config / flag keys named after the ECG and the AFE
    let zeros = [UInt8](repeating: 0, count: 32)
    var zeroBody: [UInt8: String] = [:]
    for n in [121, 128] as [UInt8] where !stopRequested {
      let t = n == 121 ? "get_device_config_value" : "get_feature_flag_value"
      let z = await send(Probe(number: n, payload: [1] + zeros, title: "\(t) zero"), timeout: 2.0)
      zeroBody[n] = z.body
      log(z)
      for name in Self.ecgKeyNames where !stopRequested {
        for (label, key) in Self.keys(for: name) where !stopRequested {
          log(await send(Probe(number: n, payload: [1] + key, title: "\(t) \(label)"), timeout: 2.0))
        }
      }
    }
    let keysFound = answers.filter { [121, 128].contains($0.command) && $0.status == "ok" && $0.title.contains(":") && !$0.body.isEmpty && $0.body != zeroBody[UInt8($0.command)] }
    // 3. ECG commands on for 30 s, packets counted, then off
    let on = { (n: UInt8, t: String) in Probe(number: n, payload: [1, 1], title: "\(t)_on") }
    let off = { (n: UInt8, t: String) in Probe(number: n, payload: [1, 0], title: "\(t)_off") }
    let gen = (UInt8(124), "labrador_generation"), save_ = (UInt8(125), "labrador_raw_save"), filt = (UInt8(139), "labrador_filtered")
    let optical = [Probe(number: 107, payload: [1, 1], title: "enable_optical_data_on"), Probe(number: 108, payload: [1, 1], title: "toggle_optical_mode_on")]
    let opticalOff = [Probe(number: 108, payload: [1, 0], title: "toggle_optical_mode_off"), Probe(number: 107, payload: [1, 0], title: "enable_optical_data_off")]
    let tests: [(String, [Probe], [Probe])] = [
      ("control", [], []),
      ("124", [on(gen.0, gen.1)], [off(gen.0, gen.1)]),
      ("125", [on(save_.0, save_.1)], [off(save_.0, save_.1)]),
      ("139", [on(filt.0, filt.1)], [off(filt.0, filt.1)]),
      ("124 + 125 + 139", [on(gen.0, gen.1), on(save_.0, save_.1), on(filt.0, filt.1)], [off(filt.0, filt.1), off(save_.0, save_.1), off(gen.0, gen.1)]),
      ("124 + 139, payload 01", [Probe(number: 124, payload: [1], title: "labrador_generation_on_short"), Probe(number: 139, payload: [1], title: "labrador_filtered_on_short")],
       [Probe(number: 139, payload: [0], title: "labrador_filtered_off_short"), Probe(number: 124, payload: [0], title: "labrador_generation_off_short")]),
      ("optique + 124 + 139", optical + [on(gen.0, gen.1), on(filt.0, filt.1)], [off(filt.0, filt.1), off(gen.0, gen.1)] + opticalOff),
      ("control fin", [], []),
    ]
    var runs: [[String: Any]] = []
    _ = await send(Probe(number: 3, payload: [1], title: "realtime_hr_on"))
    for (name, ons, offs) in tests where !stopRequested {
      status = "ECG : \(name)"
      var a: [Answer] = []
      for p in ons { let r = await send(p); a.append(r); log(r) }
      StrapLabTap.shared.start()
      try? await Task.sleep(nanoseconds: 30_000_000_000)
      let snap = StrapLabTap.shared.stop()
      var b: [Answer] = []
      for p in offs { let r = await send(p); b.append(r); log(r) }
      let ecgPackets = snap.packets.filter { $0.key == "16" || $0.key.hasSuffix("/16") || $0.key.hasSuffix("/17") }.values.reduce(0, +)
      lines.insert("\(name) : \(snap.packets.count) types de paquets, paquets ECG \(ecgPackets)", at: 0)
      runs.append(["test": name, "on": a.map(Self.dict), "off": b.map(Self.dict), "packets": snap.packets, "ecg_packets": ecgPackets])
    }
    _ = await send(Probe(number: 3, payload: [0], title: "realtime_hr_off"))
    let complete = !stopRequested
    if complete { UserDefaults.standard.set(Self.ecgRevision, forKey: StrapLabKey.ecgDone) }
    let ecgTotal = runs.reduce(0) { $0 + ($1["ecg_packets"] as? Int ?? 0) }
    save(kind: "ecg-afe", payload: ["answers": answers.map(Self.dict), "toggles": runs, "keys_found": keysFound.map(Self.dict),
                                    "ecg_packets_total": ecgTotal, "complete": complete, "auto": auto, "ecg_revision": Self.ecgRevision])
    status = "\(complete ? "Terminé" : "Interrompu (reprise automatique)") : \(answers.filter { $0.status == "ok" }.count) réponses OK sur \(answers.count), \(keysFound.count) clés, \(ecgTotal) paquets ECG"
    running = false
    refreshAutopilotStatus()
  }

  // MARK: 5. AFE writes and command sweep

  static let afeRevision = 1
  static let sweepRevision = 1
  /// 12 Dec 08:11: unknown command 15 (payload 01) made the strap drop the link and erase its
  /// Bluetooth bond with the iPhone (every reconnection then failed with "Peer removed pairing
  /// information" until the strap was forgotten in iOS and paired again). The sweep can reach
  /// commands that unpair, reset or erase: it no longer runs on its own nor from the button.
  static let sweepEnabled = false
  /// numbers seen doing damage: never sent again, whatever runs the sweep
  static let dangerous: Set<Int> = [15]
  /// command numbers of Rust/core/src/commands.rs (the APK catalogue); the sweep sends the others
  static let catalogue: Set<Int> = [1, 2, 3, 7, 10, 11, 14, 16, 19, 20, 22, 23, 25, 26, 29, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42,
    43, 44, 45, 52, 53, 63, 66, 67, 68, 69, 76, 77, 79, 80, 81, 82, 83, 84, 96, 97, 98, 105, 106, 107, 108, 115, 116, 117,
    118, 119, 120, 121, 122, 123, 124, 125, 128, 131, 132, 139, 140, 141, 142, 143, 144, 145, 151, 153, 154]

  static func present(_ a: Answer) -> Bool { a.status == "ok" || a.result.hasPrefix("FAILURE") || a.result.hasPrefix("PENDING") }

  func runAfeCampaign() {
    guard !running else { return }
    running = true
    Task { @MainActor in
      await self.afeCampaign(auto: false)
      if self.stopRequested || !Self.sweepEnabled { self.running = false } else { await self.commandSweep(auto: false) }
    }
  }

  private func opticalOn() async {
    for p in [Probe(number: 107, payload: [1, 1], title: "enable_optical_data_on"), Probe(number: 108, payload: [1, 1], title: "toggle_optical_mode_on")] { _ = await send(p) }
  }

  private func opticalOff() async {
    for p in [Probe(number: 108, payload: [1, 0], title: "toggle_optical_mode_off"), Probe(number: 107, payload: [1, 0], title: "enable_optical_data_off")] { _ = await send(p) }
  }

  /// R20 slot table, waiting up to 15 s for a fresh frame
  private func r20Table() async -> [String: [Int]]? {
    for _ in 0..<15 {
      if let t = StrapLabTap.shared.r20Config(maxAge: 2) { return t }
      try? await Task.sleep(nanoseconds: 1_000_000_000)
    }
    return nil
  }

  static func diff(_ a: [String: [Int]]?, _ b: [String: [Int]]?) -> [String] {
    guard let a, let b else { return ["no_frame"] }
    return a.keys.sorted().filter { a[$0] != b[$0] }.map { "\($0): \(a[$0] ?? []) → \(b[$0] ?? [])" }
  }

  private func afeCampaign(auto: Bool) async {
    stopRequested = false
    lines = []
    if auto { autopilot = "Campagne d'écriture du capteur optique en cours" }
    var answers: [Answer] = []
    func log(_ a: Answer) {
      answers.append(a)
      lines.insert("\(a.command) \(a.title) [\(a.payload.prefix(16))] → \(a.result)", at: 0)
      status = "\(answers.count) requêtes · \(answers.filter(Self.present).count) commandes présentes"
    }
    // step 1: is the command in the firmware at all? (incomplete payloads apply nothing)
    let setters: [(UInt8, String, UInt8)] = [(39, "set_led_drive", 40), (41, "set_tia_gain", 42), (43, "set_bias_offset", 44)]
    var presentSetters: [(UInt8, String)] = []
    for (n, t, get) in setters where !stopRequested {
      var here = false
      for f in [[], [1]] as [[UInt8]] where !stopRequested {
        var a = await send(Probe(number: n, payload: f, title: "\(t) probe"))
        if a.status == "timeout" { a = await send(Probe(number: n, payload: f, title: "\(t) probe (retry)")) }
        log(a)
        if Self.present(a) { here = true }
      }
      for f in [[], [1]] as [[UInt8]] where !stopRequested {
        let g = await send(Probe(number: get, payload: f, title: "get \(t.dropFirst(4))"))
        log(g)
        if Self.present(g) { here = true }
      }
      if here { presentSetters.append((n, t)) }
    }
    // step 2: real writes, only on a command that exists
    var effects: [[String: Any]] = []
    if !presentSetters.isEmpty, !stopRequested, !UserDefaults.standard.bool(forKey: StrapLabKey.afeBlocked) {
      _ = await send(Probe(number: 3, payload: [1], title: "realtime_hr_on"))
      await opticalOn()
      let base = await r20Table()
      for (n, t) in presentSetters where !stopRequested {
        guard let base else { break }
        // which R20 field the setter drives: 39 → drive (10 µA steps), 41 → ADC range (µA), 43 → DAC offset (10 nA)
        let field = n == 39 ? 1 : n == 41 ? 3 : 4
        for (i, key) in base.keys.sorted().enumerated() where !stopRequested {
          let v = base[key]![field]
          let lowered = n == 41 ? max(4, v / 2) : v * 9 / 10
          let forms: [(String, (Int) -> [UInt8])] = [
            ("rev,slot,u16", { [1, UInt8(i), UInt8($0 & 0xff), UInt8(($0 >> 8) & 0xff)] }),
            ("rev,slot,u8", { [1, UInt8(i), UInt8(min(255, n == 39 ? $0 * 256 / 12800 : $0))] }),
            ("slot,u16", { [UInt8(i), UInt8($0 & 0xff), UInt8(($0 >> 8) & 0xff)] }),
          ]
          for (form, build) in forms where !stopRequested {
            let same = await send(Probe(number: n, payload: build(v), title: "\(t) \(key) \(form) = \(v) (même valeur)"))
            log(same)
            guard same.status == "ok" else { continue }
            let afterSame = await r20Table()
            let set = await send(Probe(number: n, payload: build(lowered), title: "\(t) \(key) \(form) = \(lowered)"))
            log(set)
            try? await Task.sleep(nanoseconds: 20_000_000_000)
            let during = await r20Table()
            let back = await send(Probe(number: n, payload: build(v), title: "\(t) \(key) \(form) retour = \(v)"))
            log(back)
            var after = await r20Table()
            var reloaded = false
            if !Self.diff(base, after).isEmpty {
              await opticalOff()
              await opticalOn()
              after = await r20Table()
              reloaded = true
            }
            let restored = Self.diff(base, after).isEmpty
            let changed = Self.diff(base, during)
            lines.insert("\(t) \(key) \(form) : \(changed.isEmpty ? "aucun effet visible" : changed.joined(separator: ", "))\(restored ? "" : " · NON RESTAURÉ")", at: 0)
            effects.append(["command": Int(n), "slot": key, "form": form, "value": v, "lowered": lowered,
                            "same_value_effect": Self.diff(base, afterSame), "effect": changed,
                            "restored": restored, "reloaded_optical_mode": reloaded])
            if !restored {
              UserDefaults.standard.set(true, forKey: StrapLabKey.afeBlocked)
              ble?.record(level: .warn, source: "strap_lab", title: "afe.not_restored", body: "\(t) \(key) \(form)")
              stopRequested = true
            }
            break // one accepted form per slot is enough
          }
        }
      }
      await opticalOff()
      _ = await send(Probe(number: 3, payload: [0], title: "realtime_hr_off"))
    }
    let complete = !stopRequested || UserDefaults.standard.bool(forKey: StrapLabKey.afeBlocked)
    if complete { UserDefaults.standard.set(Self.afeRevision, forKey: StrapLabKey.afeDone) }
    save(kind: "afe-write", payload: ["answers": answers.map(Self.dict), "present_setters": presentSetters.map { Int($0.0) },
                                     "effects": effects, "complete": complete, "auto": auto, "afe_revision": Self.afeRevision])
    status = presentSetters.isEmpty
      ? "Écriture du capteur optique : 39/41/43 absentes du firmware (\(answers.count) requêtes)"
      : "Écriture du capteur optique : \(presentSetters.count) commandes présentes, \(effects.count) essais"
    if auto { running = false; refreshAutopilotStatus() }
  }

  /// every command number outside the catalogue, payload 01, resumable
  private func commandSweep(auto: Bool) async {
    stopRequested = false
    if auto { autopilot = "Balayage des commandes inconnues en cours" }
    let d = UserDefaults.standard
    var skip = Set(d.array(forKey: StrapLabKey.sweepSkip) as? [Int] ?? [])
    let todo = (0...255).filter { !Self.catalogue.contains($0) && !skip.contains($0) && !Self.dangerous.contains($0) }
    var start = d.integer(forKey: StrapLabKey.sweepNext)
    var answers: [Answer] = []
    for n in todo where n >= start && !stopRequested {
      // nothing unsynced on the strap: an unknown command could be one that clears its memory
      guard let ble, let synced = ble.lastHistoricalSyncCompletedAt, Date().timeIntervalSince(synced) < 30 * 60 else {
        lines.insert("Balayage en pause : synchronisation récente attendue", at: 0)
        break
      }
      d.set(n, forKey: StrapLabKey.sweepNext)
      var a = await send(Probe(number: UInt8(n), payload: [1], title: "unknown_\(n)"), timeout: 2.5)
      if a.status == "timeout" { a = await send(Probe(number: UInt8(n), payload: [1], title: "unknown_\(n) (retry)"), timeout: 2.5) }
      answers.append(a)
      if Self.present(a) { lines.insert("\(n) présente : \(a.result) \(a.body.prefix(40))", at: 0) }
      status = "Balayage : commande \(n) · \(answers.filter(Self.present).count) présentes"
      try? await Task.sleep(nanoseconds: 300_000_000)
      if ble.connectionState != "ready" {
        // the strap dropped (reboot?): never send this number again, resume once it is back
        skip.insert(n)
        d.set(Array(skip), forKey: StrapLabKey.sweepSkip)
        d.set(n + 1, forKey: StrapLabKey.sweepNext)
        ble.record(level: .warn, source: "strap_lab", title: "sweep.disconnect", body: "after command \(n)")
        lines.insert("Le bracelet s'est déconnecté après la commande \(n) : retirée du balayage", at: 0)
        stopRequested = true
      }
      start = n + 1
    }
    let complete = !todo.contains { $0 >= start } && !stopRequested
    if complete { d.set(Self.sweepRevision, forKey: StrapLabKey.sweepDone); d.set(0, forKey: StrapLabKey.sweepNext) }
    if !answers.isEmpty {
      save(kind: "sweep", payload: ["answers": answers.map(Self.dict), "present": answers.filter(Self.present).map { $0.command },
                                   "skipped_after_disconnect": Array(skip), "complete": complete, "auto": auto, "sweep_revision": Self.sweepRevision])
    }
    status = "Balayage \(complete ? "terminé" : "interrompu (reprise automatique)") : \(answers.filter(Self.present).count) commandes présentes sur \(answers.count)"
    running = false
    refreshAutopilotStatus()
  }

  // MARK: 2. R-R in motion

  private var levers: [Lever] {
    var l: [Lever] = [
      Lever(id: "control", title: "Témoin : FC en direct + IMU", level: 0, on: [], off: []),
      // the generic heart-rate profile (cmd 14) is no longer tried: it ran during 4 runs and a strength
      // session (1-5 Dec) and gave 0 R-R in motion (docs/SENSOR_TESTS.md)
      Lever(id: "r10_r11_rev", title: "R10/R11 en direct, forme 01 01 (cmd 63)", level: 1,
            on: [Probe(number: 63, payload: [1, 1], title: "send_r10_r11_on")],
            off: [Probe(number: 63, payload: [1, 0], title: "send_r10_r11_off")]),
      Lever(id: "r7", title: "Collecte R7 (cmd 16)", level: 1,
            on: [Probe(number: 16, payload: [1, 1], title: "toggle_r7_on")],
            off: [Probe(number: 16, payload: [1, 0], title: "toggle_r7_off")]),
      Lever(id: "raw_data", title: "Flux brut (cmd 81 / 82)", level: 1,
            on: [Probe(number: 81, payload: [1], title: "start_raw_data")],
            off: [Probe(number: 82, payload: [1], title: "stop_raw_data")]),
      Lever(id: "labrador", title: "ECG « Labrador » filtré (cmd 124 + 139)", level: 1,
            on: [Probe(number: 124, payload: [1, 1], title: "labrador_generation_on"), Probe(number: 139, payload: [1, 1], title: "labrador_filtered_on")],
            off: [Probe(number: 139, payload: [1, 0], title: "labrador_filtered_off"), Probe(number: 124, payload: [1, 0], title: "labrador_generation_off")]),
    ]
    // level 2: every config / flag key the reading campaign found, written to 1 then back
    if allowCriticalWrites, !UserDefaults.standard.bool(forKey: StrapLabKey.criticalBlocked) {
      for row in UserDefaults.standard.stringArray(forKey: StrapLabKey.keys) ?? [] {
        let f = row.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
        guard f.count == 4, let get = UInt8(f[0]), let payload = Self.bytes(f[2]), payload.count == 33 else { continue }
        let key = Array(payload.dropFirst())
        let original = Self.value(fromBody: Self.bytes(f[3]) ?? [], key: key)
        let set: UInt8 = get == 121 ? 119 : 120
        var flipped: [UInt8] = [1]
        if let first = original.first {
          flipped = [first == 0 ? 1 : 0]
          flipped.append(contentsOf: original.dropFirst())
        }
        let restore: [UInt8] = original.isEmpty ? [0] : original
        l.append(Lever(id: "write.\(f[1])", title: "Écriture \(f[1]) = \(Data(flipped).hexString) (cmd \(set))", level: 2,
                       on: [Probe(number: set, payload: [1] + key + flipped, title: "set \(f[1])")],
                       off: [Probe(number: set, payload: [1] + key + restore, title: "restore \(f[1])"),
                             Probe(number: get, payload: payload, title: "verify \(f[1])")],
                       key: key, original: original))
      }
    }
    return l
  }

  /// value part of a keyed answer: after the echoed key when the firmware echoes it
  static func value(fromBody body: [UInt8], key: [UInt8]) -> [UInt8] {
    if body.count > 32, Array(body.prefix(32)) == key { return Array(body.dropFirst(32)) }
    if body.count > 33, Array(body.dropFirst().prefix(32)) == key { return Array(body.dropFirst(33)) }
    return body
  }

  nonisolated static func bytes(_ hex: String) -> [UInt8]? {
    guard hex.count % 2 == 0 else { return nil }
    var out: [UInt8] = []
    var i = hex.startIndex
    while i < hex.endIndex {
      let j = hex.index(i, offsetBy: 2)
      guard let b = UInt8(hex[i..<j], radix: 16) else { return nil }
      out.append(b)
      i = j
    }
    return out
  }

  func runMotionLab() {
    guard !running else { return }
    running = true
    stopRequested = false
    lines = []
    Task { @MainActor in
      var results: [[String: Any]] = []
      let base = [Probe(number: 3, payload: [1], title: "realtime_hr_on"), Probe(number: 106, payload: [1, 1], title: "imu_on")]
      for p in base { _ = await send(p) }
      var list = levers
      if let control = list.first { list.append(control) } // control again at the end: drift check
      for (i, lever) in list.enumerated() where !stopRequested {
        status = "Expérience \(i + 1)/\(list.count) : \(lever.title)"
        results.append(await experiment(lever, stillSeconds: 15, movingSeconds: 40, prompted: true))
        try? await Task.sleep(nanoseconds: 2_000_000_000)
      }
      // full stop set, in the order that stops everything (docs/SENSORS.md §1), then the generic profile
      for p in GooseBLEClient.SensorStreamCommandKind.stopPhysiologyCapture {
        _ = await send(Probe(number: p.commandNumber, payload: p.payload, title: p.name))
      }
      _ = await send(Probe(number: 14, payload: [0], title: "toggle_generic_hr_profile_off"))
      save(kind: "rr-motion", payload: ["experiments": results, "critical_writes": allowCriticalWrites])
      status = "Terminé : \(results.count) expériences, flux arrêtés"
      prompt = nil
      running = false
    }
  }

  /// One lever: on, an optional still window, a movement window, off (and, for a config write, the
  /// original value written back and read again).
  private func experiment(_ lever: Lever, stillSeconds: Int, movingSeconds: Int, prompted: Bool) async -> [String: Any] {
    var on: [Answer] = []
    for p in lever.on { on.append(await send(p)) }
    var still = StrapLabTap.Snapshot()
    if stillSeconds > 0 {
      if prompted { prompt = "Reste immobile" }
      await countdownWindow(seconds: stillSeconds)
      still = StrapLabTap.shared.stop()
    }
    if prompted { prompt = "Balance les bras ou marche sur place" }
    await countdownWindow(seconds: movingSeconds)
    let moving = StrapLabTap.shared.stop()
    prompt = nil
    var off: [Answer] = []
    for p in lever.off { off.append(await send(p)) }
    let rrStill = still.rr.values.reduce(0, +), rrMove = moving.rr.values.reduce(0, +)
    var restored = true
    if let original = lever.original {
      let back = off.last.flatMap { $0.status == "ok" ? Self.bytes($0.body) : nil }.map { Self.value(fromBody: $0, key: lever.key) }
      restored = back == original
      if !restored {
        // second attempt, then say so and write no other key: a reboot (cmd 29) brings the firmware defaults back
        for p in lever.off { off.append(await send(p)) }
        let again = off.last.flatMap { $0.status == "ok" ? Self.bytes($0.body) : nil }.map { Self.value(fromBody: $0, key: lever.key) }
        restored = again == original
        if !restored {
          UserDefaults.standard.set(true, forKey: StrapLabKey.criticalBlocked)
          lines.insert("ATTENTION : \(lever.title) non restauré, valeur lue \(again.map { Data($0).hexString } ?? "—")", at: 0)
          ble?.record(level: .warn, source: "strap_lab", title: "write.not_restored", body: lever.title)
        }
      }
    }
    let valid = moving.imuFrames >= movingSeconds * 2 / 3 && moving.movingFrames >= movingSeconds / 2
    lines.insert("\(lever.title) : R-R immobile \(rrStill) / \(stillSeconds) s, en mouvement \(rrMove) / \(movingSeconds) s (\(moving.movingFrames) s de mouvement)\(on.contains { $0.status != "ok" } ? " · commande refusée" : "")", at: 0)
    return [
      "lever": lever.id, "title": lever.title, "level": lever.level,
      "at": ISO8601DateFormatter().string(from: Date()),
      "on": on.map(Self.dict), "off": off.map(Self.dict), "restored": restored,
      "still": Self.dict(still), "moving": Self.dict(moving),
      "rr_moving": rrMove, "moving_s": moving.movingFrames, "valid": valid,
    ]
  }

  // MARK: 3. Autopilot: nothing to press (Marwan, 7 Dec)
  //
  // - Reading campaign: once per lab revision, by day, when the strap is ready, idle and not syncing.
  // - R-R in motion: one lever per minute of real movement. During a recorded activity the HR stream
  //   is already on; otherwise a 12-s IMU probe every 15 min (by day) looks for movement first.
  //   Three valid windows (≥ 30 s of measured movement) per lever, control included.
  // - Conclusion: a lever giving ≥ 15 R-R per minute of movement and ≥ 3× the control is adopted:
  //   it is switched on with every movement HR capture (activities, walks) and off with it.

  /// bump to run the campaign and the R-R lab again on the next build
  static let labRevision = 1
  static let windowSeconds = 60
  static let windowsPerLever = 3

  private func autopilotTick() {
    guard !running, let ble, ble.connectionState == "ready", !ble.isHistoricalSyncing else { return }
    let hour = Calendar.current.component(.hour, from: Date())
    let daytime = (8..<22).contains(hour)
    if UserDefaults.standard.integer(forKey: StrapLabKey.readDone) < Self.labRevision {
      guard daytime, !activityActive(), !captureActive() else { return }
      running = true
      Task { @MainActor in await self.readCampaign(auto: true) }
      return
    }
    if UserDefaults.standard.integer(forKey: StrapLabKey.ecgDone) < Self.ecgRevision {
      guard daytime, !activityActive(), !captureActive() else { return }
      running = true
      Task { @MainActor in await self.ecgCampaign(auto: true) }
      return
    }
    if UserDefaults.standard.integer(forKey: StrapLabKey.afeDone) < Self.afeRevision {
      guard daytime, !activityActive(), !captureActive() else { return }
      running = true
      Task { @MainActor in await self.afeCampaign(auto: true) }
      return
    }
    if Self.sweepEnabled, UserDefaults.standard.integer(forKey: StrapLabKey.sweepDone) < Self.sweepRevision,
       let synced = ble.lastHistoricalSyncCompletedAt, Date().timeIntervalSince(synced) < 20 * 60 {
      guard daytime, !activityActive(), !captureActive() else { return }
      running = true
      Task { @MainActor in await self.commandSweep(auto: true) }
      return
    }
    guard nextLever() != nil else { return }
    if activityActive() {
      guard Date().timeIntervalSince(lastWindowEnd) > 30 else { return }
      running = true
      Task { @MainActor in await self.motionWindow(ownsStreams: false) }
    } else if daytime, !captureActive(), Date().timeIntervalSince(lastProbe) > 15 * 60 {
      lastProbe = Date()
      running = true
      Task { @MainActor in await self.motionWindow(ownsStreams: true) }
    }
  }

  /// `ownsStreams`: nothing else streams, so the lab switches HR on, checks that the arm moves (12 s),
  /// and switches HR off at the end.
  private func motionWindow(ownsStreams: Bool) async {
    stopRequested = false
    let needsIMU = !captureActive() // a full physiology capture already streams the IMU
    if ownsStreams { _ = await send(Probe(number: 3, payload: [1], title: "realtime_hr_on")) }
    if needsIMU { _ = await send(Probe(number: 106, payload: [1, 1], title: "imu_on")) }
    var moving = true
    if ownsStreams {
      StrapLabTap.shared.start()
      try? await Task.sleep(nanoseconds: 12_000_000_000)
      let probe = StrapLabTap.shared.stop()
      moving = probe.imuFrames >= 6 && Double(probe.movingFrames) >= 0.6 * Double(probe.imuFrames)
    }
    if moving, !stopRequested, let lever = nextLever() {
      autopilot = "Mesure R-R en mouvement : \(lever.title)"
      var r = await experiment(lever, stillSeconds: 0, movingSeconds: Self.windowSeconds, prompted: false)
      r["during_activity"] = !ownsStreams
      windows.append(r)
      saveWindows()
      if nextLever() == nil { conclude() }
    }
    if needsIMU { _ = await send(Probe(number: 106, payload: [1, 0], title: "imu_off")) }
    if ownsStreams { _ = await send(Probe(number: 3, payload: [0], title: "realtime_hr_off")) }
    lastWindowEnd = Date()
    running = false
    refreshAutopilotStatus()
  }

  private func validCounts() -> [String: Int] {
    var c: [String: Int] = [:]
    for w in windows where (w["valid"] as? Bool) == true {
      if let id = w["lever"] as? String { c[id, default: 0] += 1 }
    }
    return c
  }

  /// the lever with the fewest valid windows; reversible commands before config writes
  private func nextLever() -> Lever? {
    let counts = validCounts()
    let left = levers.filter { counts[$0.id, default: 0] < Self.windowsPerLever }
    let tier = left.map { $0.level == 2 ? 2 : 1 }.min()
    return left.filter { ($0.level == 2 ? 2 : 1) == tier }.min { counts[$0.id, default: 0] < counts[$1.id, default: 0] }
  }

  /// R-R per minute of measured movement, valid windows only
  private func rate(_ id: String) -> Double {
    var rr = 0, secs = 0
    for w in windows where (w["valid"] as? Bool) == true && (w["lever"] as? String) == id {
      rr += w["rr_moving"] as? Int ?? 0
      secs += w["moving_s"] as? Int ?? 0
    }
    return secs > 0 ? Double(rr) * 60 / Double(secs) : 0
  }

  private func conclude() {
    let control = rate("control")
    var best: (lever: Lever, rate: Double)?
    var rows: [[String: Any]] = []
    for lever in levers {
      let r = rate(lever.id)
      rows.append(["lever": lever.id, "title": lever.title, "rr_per_moving_min": (r * 10).rounded() / 10])
      if lever.id != "control", r >= 15, r >= 3 * control + 1, r > (best?.rate ?? 0) { best = (lever, r) }
    }
    let d = UserDefaults.standard
    if let best {
      func encode(_ probes: [Probe]) -> [String] { probes.map { "\($0.number)|\(Data($0.payload).hexString)|\($0.title)" } }
      d.set(best.lever.title, forKey: StrapLabKey.promoted)
      d.set(encode(best.lever.on), forKey: StrapLabKey.promotedOn)
      d.set(encode(best.lever.off), forKey: StrapLabKey.promotedOff)
      ble?.record(source: "strap_lab", title: "lever.adopted", body: "\(best.lever.id) \(Int(best.rate)) R-R/min vs control \(Int(control))")
    }
    save(kind: "rr-motion-summary", payload: ["levers": rows, "control_rr_per_moving_min": control, "adopted": best.map { $0.lever.id as Any } ?? NSNull(), "lab_revision": Self.labRevision])
  }

  /// the adopted lever, switched on and off with every movement HR capture (GooseBLEClient)
  nonisolated static func adoptedCommands(on: Bool) -> [GooseBLEClient.SensorStreamCommandKind] {
    (UserDefaults.standard.stringArray(forKey: on ? StrapLabKey.promotedOn : StrapLabKey.promotedOff) ?? []).compactMap { row in
      let f = row.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
      guard f.count == 3, let n = UInt8(f[0]), let p = bytes(f[1]) else { return nil }
      return GooseBLEClient.SensorStreamCommandKind(commandNumber: n, payload: p, name: f[2])
    }
  }

  private var windowsURL: URL? {
    FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?.appendingPathComponent("strap_lab/rr-motion-auto.json")
  }

  private func loadWindows() -> [[String: Any]] {
    guard let url = windowsURL, let data = try? Data(contentsOf: url),
          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          (obj["lab_revision"] as? Int) == Self.labRevision else { return [] }
    return obj["windows"] as? [[String: Any]] ?? []
  }

  private func saveWindows() {
    guard let url = windowsURL else { return }
    let obj: [String: Any] = ["schema": "strap_lab.v1", "kind": "rr-motion-auto", "lab_revision": Self.labRevision, "windows": windows]
    guard JSONSerialization.isValidJSONObject(obj),
          let data = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys]) else { return }
    try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    try? data.write(to: url, options: .atomic)
    mirror(data, name: url.lastPathComponent)
  }

  /// Same file in whoop-lab/strap_lab, so every result lands in the one data folder without the Mac.
  private func mirror(_ data: Data, name: String) {
    DispatchQueue.global(qos: .utility).async { WhoopLabAutoExport.outboxWrite(data, "strap_lab/\(name)") }
    guard let folder = export?.resolveFolder() else { return }
    let dir = folder.appendingPathComponent("strap_lab", isDirectory: true)
    DispatchQueue.global(qos: .utility).async {
      guard folder.startAccessingSecurityScopedResource() else { return }
      defer { folder.stopAccessingSecurityScopedResource() }
      try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
      try? WhoopLabAutoExport.coordinatedWrite(data, to: dir.appendingPathComponent(name))
    }
  }

  private func refreshAutopilotStatus() {
    let d = UserDefaults.standard
    let read = d.integer(forKey: StrapLabKey.readDone) >= Self.labRevision
      ? "lecture faite (\((d.stringArray(forKey: StrapLabKey.keys) ?? []).count) clés)"
      : "lecture en attente du bracelet"
    let counts = validCounts()
    let need = levers.count * Self.windowsPerLever
    let done = levers.reduce(0) { $0 + min(counts[$1.id, default: 0], Self.windowsPerLever) }
    let adopted = d.string(forKey: StrapLabKey.promoted).map { "levier adopté : \($0)" } ?? (done >= need ? "aucun levier ne donne de R-R en mouvement" : "R-R en mouvement : \(done)/\(need) mesures")
    let ecg = d.integer(forKey: StrapLabKey.ecgDone) >= Self.ecgRevision ? "campagne ECG faite" : "campagne ECG en attente du bracelet"
    let afe = d.integer(forKey: StrapLabKey.afeDone) >= Self.afeRevision ? "écriture optique testée" : "écriture optique en attente"
    let sweep = !Self.sweepEnabled ? "balayage arrêté (commande 15 a effacé l'appairage)" : d.integer(forKey: StrapLabKey.sweepDone) >= Self.sweepRevision ? "balayage fait" : "balayage \(d.integer(forKey: StrapLabKey.sweepNext))/255"
    autopilot = "\(read) · \(ecg) · \(afe) · \(sweep) · \(adopted)"
  }

  private func countdownWindow(seconds: Int) async {
    StrapLabTap.shared.start()
    for s in stride(from: seconds, to: 0, by: -1) {
      if stopRequested { break }
      countdown = s
      try? await Task.sleep(nanoseconds: 1_000_000_000)
    }
    countdown = 0
  }

  // MARK: output

  static func dict(_ a: Answer) -> [String: Any] {
    ["command": a.command, "title": a.title, "payload": a.payload, "status": a.status, "result": a.result, "body": a.body, "ascii": a.ascii, "ms": a.ms]
  }

  static func dict(_ s: StrapLabTap.Snapshot) -> [String: Any] {
    ["packets": s.packets, "rr": s.rr, "imu_frames": s.imuFrames, "moving_frames": s.movingFrames, "motion_mean_g": s.motionMeanG]
  }

  private func save(kind: String, payload: [String: Any]) {
    var p = payload
    p["schema"] = "strap_lab.v1"
    p["kind"] = kind
    p["generated_at"] = ISO8601DateFormatter().string(from: Date())
    p["firmware_note"] = "WHOOP 5.0, firmware as connected"
    guard let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?.appendingPathComponent("strap_lab"),
          JSONSerialization.isValidJSONObject(p),
          let data = try? JSONSerialization.data(withJSONObject: p, options: [.prettyPrinted, .sortedKeys]) else { return }
    let f = DateFormatter()
    f.dateFormat = "yyyyMMdd-HHmmss"
    let url = dir.appendingPathComponent("\(kind)-\(f.string(from: Date())).json")
    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    if (try? data.write(to: url, options: .atomic)) != nil {
      lastFile = url
      mirror(data, name: url.lastPathComponent)
      ble?.record(source: "strap_lab", title: "saved", body: url.path)
    }
  }
}

// MARK: - Screen

struct FormeStrapLabView: View {
  @ObservedObject var lab: StrapLabController

  var body: some View {
    FormeScroll {
      DetailHeader(title: "Labo bracelet")
      SectionTitle(title: "Pilote automatique", subtitle: "Rien à faire : la lecture se lance quand le bracelet est connecté, les mesures R-R se font pendant tes séances et tes marches, le levier qui marche est adopté tout seul.")
      FrostCard(radius: 32, padding: 18, spacing: 8) {
        Text(lab.autopilot).font(Forme.sans(14, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
      }
      .padding(.top, 12)
      SectionTitle(title: "Manuel : campagne de lecture", subtitle: "Toutes les commandes de lecture jamais essayées, puis les clés de configuration et les drapeaux. Ne modifie rien. Environ 5 min, bracelet connecté.")
        .padding(.top, 20)
      FrostCard(radius: 32, padding: 18, spacing: 10) {
        button("Lancer la campagne de lecture", icon: "magnifyingglass") { lab.runReadCampaign() }
      }
      .padding(.top, 12)
      SectionTitle(title: "Manuel : ECG et capteur optique", subtitle: "Lit les réglages du capteur optique sous toutes les formes, cherche les clés ECG, puis allume chaque commande ECG 30 s et compte les paquets reçus. Environ 10 min, bracelet connecté.")
        .padding(.top, 20)
      FrostCard(radius: 32, padding: 18, spacing: 10) {
        button("Lancer la campagne ECG", icon: "waveform.path.ecg") { lab.runEcgCampaign() }
      }
      .padding(.top, 12)
      SectionTitle(title: "Manuel : écriture optique et commandes inconnues", subtitle: "Vérifie si le firmware accepte les réglages LED, gain et décalage, les essaie un par un avec retour à la valeur d'origine, puis essaie chaque numéro de commande absent du catalogue. Environ 15 min, juste après une synchronisation.")
        .padding(.top, 20)
      FrostCard(radius: 32, padding: 18, spacing: 10) {
        button("Lancer l'écriture et le balayage", icon: "cpu") { lab.runAfeCampaign() }
      }
      .padding(.top, 12)
      SectionTitle(title: "R-R en mouvement", subtitle: "Chaque levier est allumé, puis 15 s immobile et 40 s en bougeant les bras ; les R-R reçus sont comptés, puis le levier est éteint. Environ 1 min par expérience.")
        .padding(.top, 20)
      FrostCard(radius: 32, padding: 18, spacing: 10) {
        Toggle(isOn: $lab.allowCriticalWrites) {
          VStack(alignment: .leading, spacing: 2) {
            Text("Écritures critiques").font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
            Text("Modifie une à une les clés trouvées par la campagne de lecture, puis réécrit la valeur d'origine et la relit.")
              .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
          }
        }
        .disabled(lab.running)
        button("Lancer le labo R-R en mouvement", icon: "figure.walk") { lab.runMotionLab() }
      }
      .padding(.top, 12)
      if lab.running || !lab.status.isEmpty {
        FrostCard(radius: 32, padding: 18, spacing: 8) {
          if let prompt = lab.prompt {
            Text(prompt).font(Forme.sans(22, .bold, relativeTo: .title2)).foregroundStyle(Forme.ink)
            Text("\(lab.countdown) s").font(Forme.sans(34, .extrabold, relativeTo: .largeTitle)).foregroundStyle(Forme.ink).monospacedDigit()
          }
          Text(lab.status).font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.ink2)
          if lab.running {
            Button("Arrêter") { lab.cancel() }.font(Forme.sans(14, .semibold, relativeTo: .subheadline))
          }
          if let url = lab.lastFile, !lab.running {
            ShareLink(item: url) {
              Label("Partager le résultat", systemImage: "square.and.arrow.up").font(Forme.sans(14, .semibold, relativeTo: .subheadline))
            }
          }
          ForEach(Array(lab.lines.prefix(40).enumerated()), id: \.offset) { _, line in
            Text(line).font(.system(size: 11, design: .monospaced)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
          }
        }
        .padding(.top, 20)
      }
    }
    .formeScreen()
  }

  private func button(_ title: String, icon: String, action: @escaping () -> Void) -> some View {
    Button(action: action) {
      HStack(spacing: 10) {
        Image(systemName: icon).font(.system(size: 15, weight: .semibold))
        Text(title).font(Forme.sans(15, .bold, relativeTo: .subheadline))
        Spacer()
      }
      .foregroundStyle(Forme.ink)
      .padding(14)
      .background(Forme.sunken, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
    }
    .buttonStyle(FormePressStyle())
    .disabled(lab.running)
    .opacity(lab.running ? 0.5 : 1)
  }
}
