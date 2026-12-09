import BackgroundTasks
import Foundation
import UIKit

/// Keeps the local database small (Rust/core/src/db_maintenance.rs): bounded purges of the capture
/// layer through the day, and the one-time full VACUUM (and later ones if needed) in a background
/// processing task that iOS runs while the phone charges. Every run is short (20-50k rows) so the
/// app never holds the CPU long enough to be killed in the background.
@MainActor
final class DatabaseMaintenance {
  static let shared = DatabaseMaintenance()
  static let taskID = "com.marwannadiri.goose.db-maintenance"

  private weak var ble: GooseBLEClient?
  private weak var sport: SportController?
  private weak var smartWake: SmartWakeController?
  private let queue = DispatchQueue(label: "db-maintenance", qos: .utility)
  private var running = false
  private var timer: Timer?
  private(set) var last: [String: Any] = [:]

  /// Registered before the app finishes launching (GooseSwiftApp.init).
  nonisolated static func register() {
    BGTaskScheduler.shared.register(forTaskWithIdentifier: taskID, using: nil) { task in
      guard let task = task as? BGProcessingTask else { return }
      Task { @MainActor in DatabaseMaintenance.shared.runProcessingTask(task) }
    }
  }

  private weak var export: WhoopLabAutoExport?
  private var lastReport = Date.distantPast

  func attach(ble: GooseBLEClient, sport: SportController, smartWake: SmartWakeController, export: WhoopLabAutoExport? = nil) {
    self.ble = ble
    self.export = export
    self.sport = sport
    self.smartWake = smartWake
    schedule(after: 60)
    scheduleProcessingTask()
  }

  private var inBackground: Bool { UIApplication.shared.applicationState == .background }

  private func schedule(after seconds: TimeInterval) {
    timer?.invalidate()
    timer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
      Task { @MainActor in self?.runLight() }
    }
    timer?.tolerance = seconds * 0.2
  }

  /// one bounded purge (+ incremental page return), then the next one: soon while a backlog
  /// remains, every 10-20 min otherwise
  private func runLight() {
    guard !running else { return schedule(after: 60) }
    running = true
    let background = inBackground
    var args: [String: Any] = [
      "database_path": HealthDataStore.defaultDatabasePath(),
      "max_rows": background ? 4_000 : 10_000,
      "vacuum": "incremental",
    ]
    // raw bytes wait for whoop-lab/raw (a week at most); archived days leave after 35 days
    if let raw = export?.rawExportedRowID { args["raw_exported_rowid"] = raw }
    if let through = export?.archivedThrough { args["archived_through"] = through }
    queue.async { [weak self] in
      let started = Date()
      let r = try? GooseRustBridge().request(method: "db.maintain", args: args)
      let seconds = Date().timeIntervalSince(started)
      Task { @MainActor in
        guard let self else { return }
        self.running = false
        if let r { self.last = r }
        let backlog = r?["backlog"] as? Bool ?? false
        self.ble?.record(source: "db.maintenance", title: "light", body: String(format: "%.1f s ", seconds) + "\(r?["deleted"] ?? "failed") file=\(r?["file_bytes"] ?? "?") free=\(r?["free_bytes"] ?? "?")")
        if r?["full_vacuum_due"] as? Bool == true { self.scheduleProcessingTask() }
        if Date().timeIntervalSince(self.lastReport) > 6 * 3600 {
          self.lastReport = Date()
          StorageReport.write(database: r ?? [:], export: self.export?.exportSummary ?? [:], to: self.export?.resolveFolder(), log: self.ble)
        }
        self.schedule(after: backlog ? (self.inBackground ? 180 : 30) : (self.inBackground ? 1200 : 600))
      }
    }
  }

  private func scheduleProcessingTask() {
    let request = BGProcessingTaskRequest(identifier: Self.taskID)
    request.requiresExternalPower = true
    request.requiresNetworkConnectivity = false
    request.earliestBeginDate = Date().addingTimeInterval(15 * 60)
    try? BGTaskScheduler.shared.submit(request)
  }

  /// While charging: the whole backlog, then a full VACUUM (the database is rewritten without its
  /// free pages and switched to incremental mode). History syncs wait meanwhile; nothing runs while
  /// a sport session or a Smart Wake night owns the live streams.
  private func runProcessingTask(_ task: BGProcessingTask) {
    scheduleProcessingTask()
    let busy = (sport?.state ?? "idle") != "idle" || smartWake?.session != nil
    guard !busy else { task.setTaskCompleted(success: true); return }
    var cancelled = false
    task.expirationHandler = { cancelled = true }
    ble?.syncHoldUntil = Date().addingTimeInterval(10 * 60)
    let path = HealthDataStore.defaultDatabasePath()
    queue.async { [weak self] in
      var r: [String: Any]?
      for _ in 0..<400 where !cancelled {
        r = try? GooseRustBridge().request(method: "db.maintain", args: ["database_path": path, "max_rows": 100_000, "vacuum": "none"])
        if r?["backlog"] as? Bool != true { break }
      }
      if !cancelled, r?["full_vacuum_due"] as? Bool == true {
        r = try? GooseRustBridge().request(method: "db.maintain", args: ["database_path": path, "max_rows": 100_000, "vacuum": "full"])
      }
      Task { @MainActor in
        self?.ble?.syncHoldUntil = nil
        if let r { self?.last = r }
        self?.ble?.record(source: "db.maintenance", title: "processing_task", body: "vacuum=\(r?["vacuum"] ?? "-") file=\(r?["file_bytes"] ?? "?") cancelled=\(cancelled)")
        task.setTaskCompleted(success: !cancelled)
      }
    }
  }
}

/// Leftovers only, never data: files in tmp older than a day (copies of interrupted atomic writes,
/// 4 × 11 MB of heart-rate-samples.json on 8 Dec) and the debug database slice after 3 days.
private func tidy(_ fm: FileManager) -> Int {
  var freed = 0
  func remove(_ url: URL, olderThan age: TimeInterval) {
    guard let v = try? url.resourceValues(forKeys: [.contentModificationDateKey, .totalFileAllocatedSizeKey]),
          let d = v.contentModificationDate, Date().timeIntervalSince(d) > age else { return }
    if (try? fm.removeItem(at: url)) != nil { freed += v.totalFileAllocatedSize ?? 0 }
  }
  for url in (try? fm.contentsOfDirectory(at: fm.temporaryDirectory, includingPropertiesForKeys: nil)) ?? [] {
    remove(url, olderThan: 86_400)
  }
  if let docs = fm.urls(for: .documentDirectory, in: .userDomainMask).first {
    remove(docs.appendingPathComponent("GooseSwift/slice.sqlite"), olderThan: 3 * 86_400)
  }
  return freed
}

/// What the app keeps on the iPhone, and how far whoop-lab has it, every 6 h: <whoop-lab>/app/storage.json (and Documents/storage.json),
/// so storage is measured on the phone itself (Marwan, 7 Dec: one data folder, storage kept small).
enum StorageReport {
  static func write(database: [String: Any], export: [String: Any], to folder: URL?, log: GooseBLEClient?) {
    DispatchQueue.global(qos: .utility).async {
      let fm = FileManager.default
      let freed = tidy(fm)
      var roots: [(String, URL)] = []
      if let u = fm.urls(for: .documentDirectory, in: .userDomainMask).first { roots.append(("Documents", u)) }
      if let u = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first { roots.append(("Library/Application Support", u)) }
      if let u = fm.urls(for: .cachesDirectory, in: .userDomainMask).first { roots.append(("Library/Caches", u)) }
      roots.append(("tmp", fm.temporaryDirectory))
      if let u = fm.containerURL(forSecurityApplicationGroupIdentifier: "group.com.marwannadiri.goose") { roots.append(("AppGroup", u)) }
      var sizes: [String: Int] = [:]   // per path, two levels below each root
      var total = 0, files = 0
      for (name, root) in roots {
        let keys: [URLResourceKey] = [.totalFileAllocatedSizeKey, .isRegularFileKey]
        guard let e = fm.enumerator(at: root, includingPropertiesForKeys: keys) else { continue }
        for case let url as URL in e {
          guard let v = try? url.resourceValues(forKeys: Set(keys)), v.isRegularFile == true else { continue }
          let n = v.totalFileAllocatedSize ?? 0
          // /var and /private/var name the same files: compare resolved paths (7 Dec report: "Support/GooseSwift")
          let base = root.resolvingSymlinksInPath().path, path = url.resolvingSymlinksInPath().path
          let rel = (path.hasPrefix(base) ? path.dropFirst(base.count) : Substring(url.lastPathComponent)).split(separator: "/").prefix(2).joined(separator: "/")
          sizes["\(name)/\(rel)", default: 0] += n
          total += n
          files += 1
        }
      }
      let top = sizes.sorted { $0.value > $1.value }.prefix(40).map { ["path": $0.key, "mb": Double($0.value / 10_485) / 100] }
      var obj: [String: Any] = [
        "schema": "storage.v1", "generated_at": ISO8601DateFormatter().string(from: Date()),
        "total_mb": Double(total / 10_485) / 100, "files": files, "largest": top, "tidied_mb": Double(freed / 10_485) / 100,
      ]
      for k in ["file_bytes", "free_bytes", "deleted", "backlog"] { if let v = database[k] { obj["database_\(k)"] = v } }
      obj["export"] = export
      guard JSONSerialization.isValidJSONObject(obj),
            let data = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys]) else { return }
      if let docs = fm.urls(for: .documentDirectory, in: .userDomainMask).first {
        try? data.write(to: docs.appendingPathComponent("storage.json"), options: .atomic)
      }
      WhoopLabAutoExport.outboxWrite(data, "app/storage.json")
      if let folder, folder.startAccessingSecurityScopedResource() {
        defer { folder.stopAccessingSecurityScopedResource() }
        let dir = folder.appendingPathComponent("app", isDirectory: true)
        try? fm.createDirectory(at: dir, withIntermediateDirectories: true)
        try? WhoopLabAutoExport.coordinatedWrite(data, to: dir.appendingPathComponent("storage.json"))
      }
      Task { @MainActor in log?.record(source: "db.maintenance", title: "storage.report", body: "total=\(total / 1_048_576) MB files=\(files)") }
    }
  }
}
