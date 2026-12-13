import SwiftUI
import UIKit

// MARK: - Data (analysis.training, Rust/core/src/training_plan.rs)

struct TrainingStep: Identifiable {
  let id: Int
  let label: String
  let minutes: Double
  let reps: Int
  let paceLo: Double?
  let paceHi: Double?
  let hrLo: Double?
  let hrHi: Double?

  var paceText: String? { TF.paceRange(paceLo, paceHi) }
  var hrText: String? {
    guard let lo = hrLo else { return nil }
    return hrHi.map { "\(Int(lo))–\(Int($0)) bpm" } ?? "> \(Int(lo)) bpm"
  }
}

struct TrainingSession: Identifiable {
  let id: String
  let kind: String
  let title: String
  let summary: String
  let prescription: Data?
  let purpose: String
  let minutes: Double
  let km: Double?
  let intensity: String
  let key: Bool
  let run: Bool
  let steps: [TrainingStep]

  init(_ j: J, index: Int = 0) {
    prescription = (j.v as? [String: Any]).flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .sortedKeys) }
    kind = j["kind"].s ?? "rest"
    title = j["title"].s ?? "Séance"
    id = "\(index)-\(kind)-\(title)"
    summary = j["summary"].s ?? ""
    purpose = j["purpose"].s ?? ""
    minutes = j["minutes"].d ?? 0
    km = j["km_est"].d
    intensity = j["intensity"].s ?? ""
    key = j["key"].b ?? false
    run = j["run"].b ?? false
    steps = j["steps"].arr.enumerated().map { i, s in
      TrainingStep(id: i, label: s["label"].s ?? "", minutes: s["minutes"].d ?? 0, reps: s["reps"].i ?? 1,
                   paceLo: s["pace_lo"].d, paceHi: s["pace_hi"].d, hrLo: s["hr_lo"].d, hrHi: s["hr_hi"].d)
    }
  }

  var icon: String {
    switch kind {
    case "rest": return "bed.double"
    case "strength": return "dumbbell"
    case "race": return "flag.checkered"
    case "test": return "stopwatch"
    case "long": return "map"
    case "intervals", "threshold", "race_pace", "fartlek", "hills": return "bolt"
    default: return "figure.run"
    }
  }

  var sportKind: SportKind? { run ? .course : (kind == "strength" ? .musculation : nil) }
}

struct TrainingDay: Identifiable {
  let id: String
  let date: Date
  let label: String
  let status: String
  let isToday: Bool
  let sessions: [TrainingSession]
  let actual: J
  let trimp: Double?
  let movedFrom: String?
  /// on-call duty of the day: kind, label, hours
  let duty: J
  let movedTo: String?
  let caughtUpFrom: String?
  /// key session of a past day: "met" (specific work recorded), "not_met", "unknown" (no measures)
  let keyQuality: String?

  init(_ j: J) {
    id = j["date"].s ?? UUID().uuidString
    date = labDate(id) ?? Date()
    label = j["label"].s ?? FF.day(labDate(id) ?? Date(), "EEE")
    status = j["status"].s ?? "planned"
    isToday = j["is_today"].b ?? false
    sessions = j["sessions"].arr.enumerated().map { TrainingSession($0.element, index: $0.offset) }
    actual = j["actual"]
    trimp = j["trimp"].d
    movedFrom = j["moved_from"].s
    duty = j["duty"]
    movedTo = j["moved_to"].s
    caughtUpFrom = j["caught_up_from"].s
    keyQuality = j["key_quality"].s
  }

  /// what changed the day's plan, shown on its first session
  var planNote: String? {
    if let f = movedFrom { return "Déplacée de \(f)" }
    if let f = caughtUpFrom { return "Rattrapage de \(f)" }
    if let t = movedTo { return "Séance clé reportée à \(t)" }
    return nil
  }

  /// at work all day: no session possible
  var blockedByDuty: Bool { ["weekend_day", "astreinte"].contains(duty["kind"].s ?? "") }

  var main: TrainingSession? { sessions.first { $0.run } ?? sessions.first }
  var done: Bool { status == "done" || status == "extra" }
}

struct TrainingDimension: Identifiable {
  let id: String
  let label: String
  let status: Int
  let observed: Bool
  let reasons: [String]
}

struct TrainingPlan {
  let j: J
  init?(_ raw: [String: Any]) {
    let t = J(raw)["training"]
    guard t["available"].b == true else { return nil }
    j = t
  }
  var today: J { j["today"] }
  var todaySessions: [TrainingSession] { today["sessions"].arr.enumerated().map { TrainingSession($0.element, index: $0.offset) } }
  var level: String { today["level"].s ?? "unknown" }
  var weeks: [J] { j["weeks"].arr }
  var daysLeft: Int? { j["goal"]["days_left"].i }
  var hasCheckin: Bool { today["checkin"].exists }
  var calibrated: Bool { j["fitness"]["calibrated"].b ?? false }
  var dimensions: [TrainingDimension] {
    today["dimensions"].arr.map { TrainingDimension(id: $0["id"].s ?? "", label: $0["label"].s ?? "", status: $0["status"].i ?? 0, observed: $0["observed"].b ?? false, reasons: $0["reasons"].arr.compactMap(\.s)) }
  }
  /// Threshold heart rate used to draw the intensity profile.
  var lthr: Double { j["fitness"]["threshold_hr"].d ?? 165 }
}

/// First letter upper case only ("VFC de la nuit", not "Vfc De La Nuit").
func cap1(_ s: String) -> String { s.prefix(1).uppercased() + s.dropFirst() }

enum TF {
  static func pace(_ s: Double?) -> String {
    guard let s, s.isFinite, s > 0 else { return "—" }
    let t = Int(s.rounded())
    return "\(t / 60)'\(String(format: "%02d", t % 60))\""
  }
  static func time(_ s: Double?) -> String {
    guard let s, s.isFinite, s > 0 else { return "—" }
    let t = Int(s.rounded())
    return t >= 3600 ? "\(t / 3600):\(String(format: "%02d", t / 60 % 60)):\(String(format: "%02d", t % 60))" : "\(t / 60):\(String(format: "%02d", t % 60))"
  }
  static func paceRange(_ a: Double?, _ b: Double?) -> String? {
    guard let a, let b else { return nil }
    return "\(pace(a))–\(pace(b))/km"
  }
  static func levelWord(_ level: String) -> String {
    switch level {
    case "done": return "Faite"
    case "go": return "Feu vert"
    case "kept": return "Maintenue"
    case "modulated": return "Ajustée"
    case "boosted": return "Renforcée"
    case "easy": return "Endurance"
    case "rest": return "Repos"
    default: return "Au programme"
    }
  }
  static func statusWord(_ s: String) -> String {
    switch s {
    case "done", "extra": return "Faite"
    case "partial": return "Partielle"
    case "missed": return "Manquée"
    case "replaced": return "Autre sport"
    case "rest_done": return "Repos"
    case "today": return "Aujourd'hui"
    case "before_plan": return "Avant le plan"
    default: return "Prévue"
    }
  }
}

/// Settings and morning check-in go to the Rust store; the analysis is then recomputed.
@MainActor
enum TrainingBridge {
  static func call(_ method: String, _ args: [String: Any], done: @escaping @MainActor () -> Void) {
    var a = args
    a["database_path"] = HealthDataStore.defaultDatabasePath()
    let payload = a
    DispatchQueue.global(qos: .userInitiated).async {
      _ = try? GooseRustBridge().request(method: method, args: payload)
      Task { @MainActor in done() }
    }
  }
}

/// Running history prepared from the user's own Strava archive (lab/strava/calibrate.py), dropped in
/// Documents as strava_history.json: stored in the plan settings once, then the file is removed.
@MainActor
enum TrainingHistoryImport {
  static func run(done: @escaping @MainActor () -> Void) {
    guard let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else { return }
    let url = dir.appendingPathComponent("strava_history.json")
    guard let data = try? Data(contentsOf: url), let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
    TrainingBridge.call("training.settings", ["changes": ["history": obj]]) {
      try? FileManager.default.removeItem(at: url)
      done()
    }
  }
}

/// On-call rota dropped in Documents as duties.json ([{date, kind}]): stored in the plan settings
/// (replacing the previous list), then the file is removed.
@MainActor
enum TrainingDutiesImport {
  static func run(done: @escaping @MainActor () -> Void) {
    guard let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else { return }
    let url = dir.appendingPathComponent("duties.json")
    guard let data = try? Data(contentsOf: url), let list = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return }
    TrainingBridge.call("training.settings", ["changes": ["duties": list]]) {
      try? FileManager.default.removeItem(at: url)
      done()
    }
  }
}

/// The on-call rota: upcoming duties, swipe to delete, add a day (a night adds its recovery day).
struct DutiesEditor: View {
  static let kinds: [(id: String, label: String)] = [
    ("weekend_day", "Garde de jour de week-end · 8 h–20 h"),
    ("astreinte", "Astreinte · 8 h–21 h"),
    ("night", "Garde de nuit · 17 h – 8 h"),
    ("recovery", "Récupération après la nuit"),
    ("half_recovery", "Demi-récupération · reprise à 14 h"),
    ("weekend_recovery", "Récupération de week-end"),
  ]
  /// days at work; the other kinds are recovery days
  static let workKinds: Set<String> = ["weekend_day", "astreinte", "night"]
  static var todayKey: String { key(Date()) }
  static func key(_ d: Date) -> String {
    let f = DateFormatter()
    f.calendar = Calendar(identifier: .gregorian)
    f.locale = Locale(identifier: "en_US_POSIX")
    f.dateFormat = "yyyy-MM-dd"
    return f.string(from: d)
  }

  @State private var items: [(date: String, kind: String)]
  @State private var newDate = Date()
  @State private var newKind = "weekend_day"
  @State private var showPast = false

  init(initial: [J]) {
    _items = State(initialValue: initial.compactMap { j in j["date"].s.flatMap { d in j["kind"].s.map { (d, $0) } } }.sorted { $0.date < $1.date })
  }

  var body: some View {
    let today = Self.todayKey
    let shown = items.filter { showPast || $0.date >= today }
    Form {
      Section {
        ForEach(shown, id: \.date) { it in
          VStack(alignment: .leading, spacing: 2) {
            Text(labDate(it.date).map { cap1(FF.day($0, "EEEE d MMMM yyyy")) } ?? it.date).font(.body)
            Text(Self.kinds.first { $0.id == it.kind }?.label ?? it.kind).font(.footnote).foregroundStyle(.secondary)
          }
        }
        .onDelete { idx in
          let dates = idx.map { shown[$0].date }
          items.removeAll { dates.contains($0.date) }
          save()
        }
        if items.contains(where: { $0.date < today }) {
          Toggle("Afficher les gardes passées", isOn: $showPast)
        }
      } header: {
        Text(shown.isEmpty ? "Aucune garde à venir" : "À venir")
      }
      Section("Ajouter") {
        DatePicker("Date", selection: $newDate, displayedComponents: .date)
        Picker("Type", selection: $newKind) {
          ForEach(Self.kinds, id: \.id) { Text($0.label).tag($0.id) }
        }
        Button("Ajouter") {
          let d = Self.key(newDate)
          items.removeAll { $0.date == d }
          items.append((d, newKind))
          // a night shift is followed by its recovery day
          if newKind == "night", let next = Calendar.current.date(byAdding: .day, value: 1, to: newDate) {
            let n = Self.key(next)
            if !items.contains(where: { $0.date == n }) { items.append((n, "recovery")) }
          }
          items.sort { $0.date < $1.date }
          save()
        }
      }
    }
    .navigationTitle("Gardes")
    .navigationBarTitleDisplayMode(.inline)
  }

  private func save() {
    let list = items.map { ["date": $0.date, "kind": $0.kind] }
    TrainingBridge.call("training.settings", ["changes": ["duties": list]]) {
      GooseAppModel.current.labResults.refresh(force: true)
    }
  }
}

// MARK: - Sport tab

/// Sport tab: one place for training. A week strip to move through days (and weeks), the selected
/// day's sessions (adapted every morning) with what was really recorded, the week's volume and load,
/// then progression (level, predictions, goal, zones). The tab bar's ▶︎ button turns into
/// "Démarrer" while today's session is on screen and starts it directly.
struct FormeSportView: View {
  private var model: GooseAppModel { GooseAppModel.current }
  @EnvironmentObject private var router: AppRouter
  @ObservedObject var labResults: WhoopLabResultsStore
  @ObservedObject var sport: SportController
  @State private var weekIndex = 1
  @State private var dayIndex: Int?
  @State private var showResult = false
  @State private var showSettings = false
  @State private var showPaces = false

  var body: some View {
    FormeScroll {
      let plan = TrainingPlan(labResults.raw)
      DetailHeader(title: "Sport", chip: plan?.daysLeft.map { "J-\($0)" }, showsBack: false)
      if let plan, plan.weeks.count == 3 {
        let week = plan.weeks[weekIndex]
        let days = week["days"].arr.map(TrainingDay.init)
        let sel = selectedIndex(days)
        weekStrip(week, days, sel).padding(.top, 20)
        if days.indices.contains(sel) {
          dayPanel(plan, days[sel])
        }
        weekSummary(plan, week, days)
        progression(plan)
        history
        settingsRow.padding(.top, 24)
        TechDetails(subtitle: "Méthode et sources scientifiques", rows: tech(plan)).padding(.top, 12)
      } else {
        FormeEmpty(status: labResults.status).padding(.top, 24)
        history
      }
    }
    .refreshable { labResults.refresh(force: true); sport.refresh() }
    .formeScreen()
    .onAppear {
      sport.refresh()
      updateStart()
      model.recordUIAction("page.opened", detail: "Sport")
    }
    .onDisappear { router.plannedStart = nil }
    .onChange(of: weekIndex) { _, _ in updateStart() }
    .onChange(of: dayIndex) { _, _ in updateStart() }
    .onChange(of: labResults.raw.count) { _, _ in updateStart() }
    .onChange(of: sport.state) { _, _ in updateStart() }
    .onChange(of: router.selectedTab) { _, t in if t == .sport { updateStart() } }
    .onChange(of: router.sportFocus) { _, _ in
      withAnimation(.snappy(duration: 0.25)) { weekIndex = 1; dayIndex = nil }
      updateStart()
    }
    .sheet(isPresented: $showResult) {
      TrainingResultSheet { changes in
        TrainingBridge.call("training.settings", ["changes": changes]) { labResults.refresh(force: true) }
        showResult = false
      }
      .presentationDetents([.medium, .large])
      .presentationDragIndicator(.visible)
    }
    .sheet(isPresented: $showSettings) {
      TrainingSettingsSheet(settings: TrainingPlan(labResults.raw)?.j["settings"] ?? J(nil)) { changes in
        TrainingBridge.call("training.settings", ["changes": changes]) { labResults.refresh(force: true) }
        showSettings = false
      }
      .presentationDetents([.large])
      .presentationDragIndicator(.visible)
    }
  }

  private func selectedIndex(_ days: [TrainingDay]) -> Int {
    if let dayIndex { return dayIndex }
    return days.firstIndex { $0.isToday } ?? 0
  }

  /// The tab bar's start button follows the day on screen: today, not done yet, a run or strength.
  private func updateStart() {
    guard let plan = TrainingPlan(labResults.raw), plan.weeks.count == 3, sport.state == "idle" || sport.state == "watch" else {
      router.plannedStart = nil
      return
    }
    let days = plan.weeks[weekIndex]["days"].arr.map(TrainingDay.init)
    let i = selectedIndex(days)
    guard days.indices.contains(i), days[i].isToday, !days[i].done,
          let s = days[i].sessions.first(where: { $0.sportKind != nil }), let k = s.sportKind else {
      router.plannedStart = nil
      return
    }
    router.plannedStart = PlannedStart(kind: k, title: s.title, prescription: s.prescription)
  }

  // MARK: week strip

  private func weekStrip(_ week: J, _ days: [TrainingDay], _ sel: Int) -> some View {
    VStack(spacing: 12) {
      HStack {
        arrow("chevron.left", enabled: weekIndex > 0) { weekIndex -= 1; dayIndex = 0 }
        Spacer()
        VStack(spacing: 1) {
          Text(weekTitle).font(Forme.sans(15, .bold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
          Text(weekSubtitle(week)).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
        Spacer()
        arrow("chevron.right", enabled: weekIndex < 2) { weekIndex += 1; dayIndex = 0 }
      }
      HStack(spacing: 6) {
        ForEach(Array(days.enumerated()), id: \.offset) { i, d in
          Button {
            withAnimation(.snappy(duration: 0.25)) { dayIndex = i }
            UISelectionFeedbackGenerator().selectionChanged()
          } label: { dayChip(d, selected: i == sel) }
          .buttonStyle(.plain)
        }
      }
    }
  }

  private func arrow(_ icon: String, enabled: Bool, _ action: @escaping () -> Void) -> some View {
    Button { withAnimation(.snappy(duration: 0.25)) { action() } } label: {
      Image(systemName: icon).font(.system(size: 15, weight: .semibold)).foregroundStyle(Forme.ink)
        .frame(width: 40, height: 40).glass(Circle())
    }
    .buttonStyle(.plain)
    .opacity(enabled ? 1 : 0.3)
    .disabled(!enabled)
    .accessibilityLabel(icon == "chevron.left" ? "Semaine précédente" : "Semaine suivante")
  }

  private var weekTitle: String {
    switch weekIndex {
    case 0: return "Semaine dernière"
    case 2: return "Semaine prochaine"
    default: return "Cette semaine"
    }
  }

  private func weekSubtitle(_ w: J) -> String {
    let start = labDate(w["start"].s ?? "").map { FF.day($0, "d MMM") } ?? ""
    return "dès le \(start) · \(w["phase_name"].s ?? "")\(w["recovery_week"].b == true ? " · allégée" : "")"
  }

  private func statusColor(_ s: String) -> Color {
    switch s {
    case "done", "extra": return Forme.green
    case "missed": return Forme.strain
    case "partial", "replaced": return Forme.blue
    default: return .clear
    }
  }

  private func dayChip(_ d: TrainingDay, selected: Bool) -> some View {
    VStack(spacing: 5) {
      Text(String(d.label.prefix(1))).font(Forme.sans(11, .bold, relativeTo: .caption2)).opacity(0.8)
      Text(FF.day(d.date, "d")).font(Forme.sans(16, .semibold, relativeTo: .headline)).monospacedDigit()
      Image(systemName: d.blockedByDuty ? "cross.case.fill" : (d.duty["kind"].s == "night" ? "moon.stars.fill" : (d.main?.icon ?? "bed.double")))
        .font(.system(size: 12, weight: .semibold))
        .foregroundStyle(selected ? Forme.canvas : (d.duty.exists ? Forme.calmInk : ((d.main?.key ?? false) ? Forme.strain : Forme.muted)))
      Circle().fill(selected && d.done ? Forme.canvas : statusColor(d.status)).frame(width: 6, height: 6)
    }
    .foregroundStyle(selected ? Forme.canvas : Forme.ink)
    .frame(maxWidth: .infinity)
    .frame(height: 86)
    .background {
      RoundedRectangle(cornerRadius: 18, style: .continuous)
        .fill(selected ? AnyShapeStyle(Forme.ink) : AnyShapeStyle(Forme.surface.opacity(0.55)))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous)
          .strokeBorder(d.isToday && !selected ? Forme.strain : Forme.rim.opacity(selected ? 0 : 1), lineWidth: d.isToday && !selected ? 1.5 : 1))
        .shadow(color: .black.opacity(selected ? 0.22 : 0), radius: 10, x: 0, y: 8)
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(FF.day(d.date, "EEEE d")) : \(d.sessions.map(\.title).joined(separator: ", ")), \(TF.statusWord(d.status))")
    .accessibilityAddTraits(selected ? .isSelected : [])
  }

  // MARK: day

  @ViewBuilder private func dayPanel(_ plan: TrainingPlan, _ d: TrainingDay) -> some View {
    let isToday = d.isToday && weekIndex == 1
    if isToday && !plan.hasCheckin && !d.done {
      TrainingCheckinCard(dateKey: d.id) { labResults.refresh(force: true) }.padding(.top, 16)
    }
    let real = d.sessions.filter { $0.kind != "rest" }
    if d.duty.exists, !d.blockedByDuty {
      Label("\(d.duty["label"].s ?? "Garde") · \(d.duty["hours"].s ?? "")", systemImage: d.duty["kind"].s == "night" ? "moon.stars.fill" : "cross.case")
        .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.calmInk)
        .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 16)
    }
    if real.isEmpty {
      restCard(d, isToday: isToday).padding(.top, 16)
    } else {
      ForEach(Array(real.enumerated()), id: \.element.id) { i, s in
        SessionCard(session: s, lthr: plan.lthr, hero: i == 0, family: i == 0 ? family(plan, d, isToday) : nil,
                    pill: i == 0 ? pill(plan, d, isToday) : nil, note: i == 0 ? d.planNote : nil)
          .padding(.top, i == 0 ? 16 : 12)
      }
    }
    if isToday && !d.done { readiness(plan).padding(.top, 12) }
    if let q = d.keyQuality, q != "met" {
      Label(q == "not_met" ? "Séance faite, mais le travail spécifique prévu n'a pas été mesuré dans la cible." : "Séance faite, intensité inconnue (pas d'allure ni de pouls enregistrés).",
            systemImage: q == "not_met" ? "exclamationmark.circle" : "questionmark.circle")
        .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.muted)
        .fixedSize(horizontal: false, vertical: true).padding(.top, 10)
    }
    doneSessions(d)
  }

  private func family(_ plan: TrainingPlan, _ d: TrainingDay, _ isToday: Bool) -> Forme.Family {
    if d.done { return .recovery }
    guard isToday else { return .calm }
    switch plan.level {
    case "go": return .effort
    case "rest": return .sleep
    default: return .calm
    }
  }

  private func pill(_ plan: TrainingPlan, _ d: TrainingDay, _ isToday: Bool) -> String {
    if d.done { return "Faite" }
    if isToday { return TF.levelWord(plan.level) }
    return TF.statusWord(d.status)
  }

  private func restCard(_ d: TrainingDay, isToday: Bool) -> some View {
    AuraCard(family: .sleep, radius: 40, padding: 22) {
      HStack {
        Text(isToday ? "Aujourd'hui" : cap1(FF.day(d.date, "EEEE d"))).font(Forme.sans(17, .regular, relativeTo: .headline))
        Spacer()
        VeilPill(text: d.done ? "Activité faite" : (d.blockedByDuty ? "Garde" : "Repos"), ink: Forme.Family.sleep.pillInk)
      }
      Text(d.blockedByDuty ? (d.duty["label"].s ?? "Garde") : "Repos").font(Forme.sans(30, .semibold, relativeTo: .largeTitle)).tracking(-0.6).padding(.top, 14)
        .fixedSize(horizontal: false, vertical: true)
      Text(d.sessions.first.map { $0.summary.isEmpty ? "Récupération : marche, mobilité, sommeil." : $0.summary } ?? "Récupération : marche, mobilité, sommeil.")
        .font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.hex(0x1c2426)).padding(.top, 4)
        .fixedSize(horizontal: false, vertical: true)
    }
  }

  /// Six physiological dimensions behind today's decision, then what was changed and why.
  @ViewBuilder private func readiness(_ plan: TrainingPlan) -> some View {
    let dims = plan.dimensions
    let changes = plan.today["changes"].arr.compactMap(\.s)
    NavigationLink(value: FormeRoute.recovery(nil)) {
      FrostCard(radius: 32, padding: 18, spacing: 12) {
        HStack(alignment: .firstTextBaseline) {
          Text("Pourquoi cette séance").font(Forme.sans(15, .bold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
          Spacer()
          if let s = plan.today["score"].d {
            Text("Récup. \(FF.num(s))").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.recoveryColor(s))
          }
          Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(Forme.muted)
        }
        let flagged = dims.filter { $0.status > 0 }
        if !flagged.isEmpty {
          LazyVGrid(columns: [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)], spacing: 8) {
            ForEach(flagged) { d in dimensionChip(d) }
          }
        }
        let fine = dims.filter { $0.observed && $0.status == 0 }.map { $0.label.lowercased(with: Locale(identifier: "fr_FR")) }
        let missing = dims.filter { !$0.observed && $0.status == 0 }.map { $0.label }.joined(separator: ", ")
        if !missing.isEmpty {
          Text("Pas encore de données · " + missing)
            .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
        if !fine.isEmpty {
          Label(cap1(fine.joined(separator: ", ")) + " · sans alerte", systemImage: "checkmark.circle")
            .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.posInk)
        }
        Text(changes.isEmpty ? (plan.today["reason"].s ?? "") : changes.joined(separator: "\n"))
          .font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.ink2)
          .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
        if let b = plan.today["boost"].s {
          Label(b, systemImage: "arrow.up.right").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.posInk)
        }
      }
    }
    .buttonStyle(FormePressStyle())
    .accessibilityLabel("Pourquoi cette séance. " + dims.map { "\($0.label) \($0.observed ? ["sans alerte", "à surveiller", "en alerte"][min($0.status, 2)] : "pas encore de données")" }.joined(separator: ", "))
  }

  private func dimensionChip(_ d: TrainingDimension) -> some View {
    let ink: Color = d.status >= 2 ? Forme.strainInk : (d.status == 1 ? Forme.calmInk : Forme.posInk)
    let bg: Color = d.status >= 2 ? Forme.strainBg : (d.status == 1 ? Forme.calmBg : Forme.posBg)
    return HStack(alignment: .top, spacing: 6) {
      Circle().fill(ink).frame(width: 7, height: 7).padding(.top, 5)
      VStack(alignment: .leading, spacing: 1) {
        Text(d.label).font(Forme.sans(12, .bold, relativeTo: .caption)).foregroundStyle(ink)
        Text(d.reasons.first.map(cap1) ?? "Normal").font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(ink.opacity(0.85))
          .lineLimit(2).fixedSize(horizontal: false, vertical: true)
      }
      Spacer(minLength: 0)
    }
    .padding(.horizontal, 10).padding(.vertical, 8)
    .frame(maxWidth: .infinity, minHeight: 52, alignment: .topLeading)
    .background(bg, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
  }

  /// What was really recorded that day (runs, strength, tennis…), the ones to review first.
  @ViewBuilder private func doneSessions(_ d: TrainingDay) -> some View {
    let list = sport.sessions.filter { Calendar.current.isDate($0.start, inSameDayAs: d.date) && $0.labelStatus != "rejected" && $0.status == "ended" }.sorted { $0.start < $1.start }
    let pending = Set(sport.reviewQueue)
    if !list.isEmpty {
      Text("Enregistré ce jour").font(Forme.sans(13, .bold, relativeTo: .footnote)).foregroundStyle(Forme.muted).padding(.top, 20).padding(.leading, 4)
      VStack(spacing: 12) {
        ForEach(list.filter { pending.contains($0.id) }) { s in FormeReviewCard(session: s, sport: sport) }
        let confirmed = list.filter { !pending.contains($0.id) }
        if !confirmed.isEmpty {
          FrostCard(radius: 32, padding: 8, spacing: 0) {
            ForEach(Array(confirmed.enumerated()), id: \.element.id) { i, s in
              if i > 0 { FormeDivider().padding(.horizontal, 12) }
              NavigationLink(value: FormeRoute.session(s.id)) { FormeSessionRow(session: s) }
                .buttonStyle(.plain)
                .contextMenu { Button("Supprimer la séance", systemImage: "trash", role: .destructive) { sport.delete(s.id) } }
            }
          }
        }
      }
      .padding(.top, 8)
    }
  }

  // MARK: week summary

  @ViewBuilder private func weekSummary(_ plan: TrainingPlan, _ week: J, _ days: [TrainingDay]) -> some View {
    let sm = week["summary"]
    let rec = plan.j["load"]["recommended"].arr.compactMap(\.d)
    let maxV = max(days.compactMap(\.trimp).max() ?? 1, 1)
    let future = weekIndex == 2
    SectionTitle(title: "La semaine", subtitle: future ? "Prévue · ajustée chaque matin selon ta forme" : "Course prévue et réalisée · charge de toutes tes activités")
    FrostCard(radius: 36, padding: 20, spacing: 16) {
      HStack(alignment: .firstTextBaseline) {
        NumberUnit(value: FF.num(future ? sm["planned_run_min"].d : sm["done_run_min"].d),
                   unit: future ? "min de course" : "/ \(FF.num(sm["planned_run_min"].d)) min de course", size: 26)
        Spacer()
        if !future, (sm["key_planned"].i ?? 0) > 0 {
          let unverified = sm["key_unverified"].i ?? 0
          Text("Clés \(sm["key_done"].i ?? 0)/\(sm["key_planned"].i ?? 0)" + (unverified > 0 ? " · \(unverified) sans mesure" : "")).font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
      }
      if !future {
        Track(fraction: (sm["done_run_min"].d ?? 0) / max(sm["planned_run_min"].d ?? 1, 1), fill: Forme.strain)
      }
      if let why = week["deload_reason"].s {
        Label("Semaine allégée plus tôt que prévu : \(why).", systemImage: "arrow.down.right")
          .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.calmInk)
          .fixedSize(horizontal: false, vertical: true)
      } else if let note = week["volume_note"].s {
        Label(note, systemImage: "equal")
          .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.muted)
          .fixedSize(horizontal: false, vertical: true)
      }
      if let pct = week["dose"]["hard_pct"].d, (week["dose"]["run_min"].d ?? 0) > 0 {
        let dose = week["dose"]
        let note = dose["applies"].b == false ? "" : (dose["over_budget"].b == true ? " · au-dessus du repère de 25 %" : " · repère 25 %")
        Text("Plan ajusté · \(FF.num(dose["hard_min"].d)) min d’effort sur \(FF.num(dose["run_min"].d)) min de course (\(FF.num(pct, 1)) %)" + note)
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
          .fixedSize(horizontal: false, vertical: true)
      }
      if sm["intensity"].exists {
        let i = sm["intensity"]
        VStack(alignment: .leading, spacing: 6) {
          SegmentBar(parts: [(i["low_pct"].d ?? 0, Forme.green), (i["mid_pct"].d ?? 0, Forme.blue), (i["high_pct"].d ?? 0, Forme.strain)])
          Text("\(FF.num(i["low_pct"].d)) % facile · \(FF.num(i["mid_pct"].d)) % modéré · \(FF.num(i["high_pct"].d)) % intense — cible ≈ 80 % facile")
            .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
      }
      if !future {
        VStack(alignment: .leading, spacing: 10) {
          HStack(alignment: .firstTextBaseline) {
            Text("Charge \(FF.num(sm["load"].d))").font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
            if rec.count == 2 { Text("habituelle \(FF.num(rec[0]))–\(FF.num(rec[1]))").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted) }
            Spacer()
            Text(trendWord(plan.j["load"]["fitness_trend"].s)).font(Forme.sans(13, .bold, relativeTo: .footnote))
              .foregroundStyle(plan.j["load"]["fitness_trend"].s == "down" ? Forme.strain : Forme.ink)
          }
          DotWeekChart(cols: days.map { .init(label: String($0.label.prefix(1)), value: $0.trimp, today: $0.isToday) }, maxValue: maxV, todayLit: Forme.strain)
        }
      }
    }
    .padding(.top, 12)
  }

  private func trendWord(_ t: String?) -> String {
    switch t {
    case "up": return "Forme en hausse"
    case "down": return "Forme en baisse"
    case "stable": return "Forme stable"
    default: return ""
    }
  }

  // MARK: progression

  @ViewBuilder private func progression(_ plan: TrainingPlan) -> some View {
    let g = plan.j["goal"]
    SectionTitle(title: "Progression", subtitle: "\(g["race"].s ?? "") · \(labDate(g["date"].s ?? "").map { FF.day($0, "d MMMM yyyy") } ?? "")")
    if plan.calibrated {
      levelCard(plan, plan.j["fitness"]).padding(.top, 12)
      predictor(plan).padding(.top, 12)
    } else {
      calibrationCard(plan).padding(.top, 12)
    }
    goalCard(plan, g).padding(.top, 12)
    pacesCard(plan).padding(.top, 12)
  }

  private func calibrationCard(_ plan: TrainingPlan) -> some View {
    let c = plan.j["calibration"]
    let runs = c["gps_runs"].i ?? 0, needed = c["runs_needed"].i ?? 2
    return FrostCard(radius: 36, padding: 20, spacing: 14) {
      HStack {
        Text("Calibration de ton niveau").font(Forme.sans(17, .bold, relativeTo: .headline)).foregroundStyle(Forme.ink)
        Spacer()
        FormePill(text: "\(min(runs, needed))/\(needed) sorties", ink: Forme.calmInk, bg: Forme.calmBg)
      }
      Text(c["how"].s ?? "").font(Forme.sans(14, .medium, relativeTo: .subheadline)).foregroundStyle(Forme.ink2).fixedSize(horizontal: false, vertical: true)
      HStack(spacing: 8) {
        MiniStat(label: "FC seuil estimée", value: FF.num(plan.j["fitness"]["threshold_hr"].d), unit: "bpm")
        MiniStat(label: "FC repos", value: FF.num(plan.j["fitness"]["rest_hr"].d), unit: "bpm")
        MiniStat(label: "FC max", value: FF.num(plan.j["fitness"]["hr_max"].d), unit: "bpm")
      }
      resultButton
    }
  }

  private var resultButton: some View {
    Button { showResult = true } label: {
      Label("Ajouter une compétition", systemImage: "flag.checkered")
        .font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
        .frame(maxWidth: .infinity).frame(height: 48).background(Forme.sunken, in: Capsule())
    }
    .buttonStyle(.plain)
  }

  private func levelCard(_ plan: TrainingPlan, _ f: J) -> some View {
    FrostCard(radius: 36, padding: 20, spacing: 14) {
      HStack {
        Text("Niveau de course").font(Forme.sans(17, .bold, relativeTo: .headline)).foregroundStyle(Forme.ink)
        Spacer()
        FormePill(text: f["provisional"].b == true ? "Provisoire" : (f["source"].s ?? ""), ink: f["provisional"].b == true ? Forme.calmInk : Forme.ink2, bg: f["provisional"].b == true ? Forme.calmBg : Forme.sunken)
      }
      if f["provisional"].b == true {
        Text("Parti de ton historique de course ; chaque sortie enregistrée l'affine (\(min(f["observations"].i ?? 0, 3))/3 pour qu'il soit établi).")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.ink2).fixedSize(horizontal: false, vertical: true)
      }
      HalfGauge(value: f["vdot"].d ?? 0, range: 20...(f["gauge_max"].d ?? 85), marker: plan.j["goal"]["required_vdot"].d)
        .frame(height: 140)
        .overlay(alignment: .bottom) { DotNumber(value: FF.num(f["vdot"].d, 1), size: 44).foregroundStyle(Forme.ink).padding(.bottom, 4) }
      Text(progressionText(f["progression"])).font(Forme.sans(12, .semibold, relativeTo: .caption))
        .foregroundStyle(f["progression"]["status"].s == "up" ? Forme.posInk : Forme.muted).frame(maxWidth: .infinity)
      HStack(spacing: 8) {
        MiniStat(label: "Allures réglées sur", value: FF.num(f["training_vdot"].d ?? f["vdot"].d, 1), unit: "VDOT")
        MiniStat(label: "Allure seuil", value: TF.pace(f["threshold_pace_s_km"].d), unit: "/km")
        MiniStat(label: "FC seuil", value: FF.num(f["threshold_hr"].d), unit: "bpm")
      }
      criticalSpeed(f["critical_speed"])
      levelHistory(f)
      resultButton
    }
  }

  /// Critical speed from the best efforts (informational: the level stays the reference).
  @ViewBuilder private func criticalSpeed(_ c: J) -> some View {
    switch c["status"].s {
    case "ok":
      VStack(alignment: .leading, spacing: 4) {
        HStack(alignment: .firstTextBaseline) {
          Text("Vitesse critique").font(Forme.sans(13, .bold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
          Spacer()
          Text("\(TF.pace(c["cs_pace_s_km"].d))/km · D′ \(FF.num(c["d_prime_m"].d)) m")
            .font(Forme.sans(13, .bold, relativeTo: .footnote)).monospacedDigit().foregroundStyle(Forme.ink)
        }
        Text("Allure tenable sans fatigue croissante, tirée de tes meilleurs passages sur 12 semaines (\(c["efforts"].arr.compactMap { $0["name"].s }.joined(separator: ", "))). L'allure objectif en représente \(FF.num(c["goal_pct"].d)) %.")
          .font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
      }
    case "submaximal":
      Text("Vitesse critique : tes meilleurs passages viennent d'efforts faciles. Elle se mesurera après des séances de seuil ou de fractionné.")
        .font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
    default:
      EmptyView()
    }
  }

  /// How the level moved: the curve of the estimate and the last sessions that moved it.
  @ViewBuilder private func levelHistory(_ f: J) -> some View {
    let trace = f["trace"].arr
    let points = trace.compactMap { $0["vdot"].d }
    let events = trace.filter { $0["kind"].s != "history" }.suffix(3).reversed()
    if points.count >= 2 {
      VStack(alignment: .leading, spacing: 6) {
        Text("Évolution de ton niveau").font(Forme.sans(13, .bold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
        Sparkline(values: points, color: Forme.strain).frame(height: 56)
      }
    }
    if !events.isEmpty {
      VStack(spacing: 0) {
        ForEach(Array(events.enumerated()), id: \.offset) { i, e in
          if i > 0 { FormeDivider() }
          HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: icon(e["kind"].s)).font(.system(size: 12, weight: .semibold)).foregroundStyle(Forme.muted).frame(width: 18)
            VStack(alignment: .leading, spacing: 1) {
              Text(cap1(e["note"].s ?? "")).font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
              Text(labDate(e["date"].s ?? "").map { FF.day($0, "EEEE d MMMM") } ?? "").font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted)
            }
            Spacer()
            if let d = e["delta"].d {
              Text("\(FF.signed(d, 1))").font(Forme.sans(13, .bold, relativeTo: .footnote)).monospacedDigit()
                .foregroundStyle(d > 0.05 ? Forme.posInk : (d < -0.05 ? Forme.strainInk : Forme.muted))
            }
          }
          .padding(.vertical, 8)
        }
      }
    }
    Text("Ton niveau se met à jour après chaque sortie : relation allure–pouls de tes 6 dernières semaines et niveau de chaque séance. Sans course, il baisse doucement.")
      .font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
  }

  private func icon(_ kind: String?) -> String {
    switch kind {
    case "relation": return "chart.xyaxis.line"
    case "race": return "flag.checkered"
    case "execution": return "scope"
    default: return "figure.run"
    }
  }

  private func progressionText(_ p: J) -> String {
    switch p["status"].s {
    case "up": return "En progression · \(FF.signed(p["ef_change_pct"].d, 1)) % d'efficacité cardiaque"
    case "down": return "En baisse · \(FF.signed(p["ef_change_pct"].d, 1)) % d'efficacité cardiaque"
    case "stable": return "Efficacité cardiaque stable"
    default: return "Tendance après \(p["needed"].i ?? 6) sorties GPS (\(p["runs"].i ?? 0) faites)"
    }
  }

  private func predictor(_ plan: TrainingPlan) -> some View {
    FrostCard(radius: 36, padding: 20, spacing: 0) {
      Text("Prédicteur de course").font(Forme.sans(17, .bold, relativeTo: .headline)).foregroundStyle(Forme.ink).padding(.bottom, 8)
      ForEach(Array(plan.j["predictions"].arr.enumerated()), id: \.offset) { i, p in
        if i > 0 { FormeDivider() }
        HStack {
          Text(p["name"].s ?? "").frame(maxWidth: .infinity, alignment: .leading)
          Text("\(TF.pace(p["pace_s_km"].d))/km").foregroundStyle(Forme.muted).frame(maxWidth: .infinity)
          Text(TF.time(p["time_s"].d)).frame(maxWidth: .infinity, alignment: .trailing)
        }
        .font(Forme.sans(15, .semibold, relativeTo: .subheadline)).monospacedDigit().foregroundStyle(Forme.ink)
        .padding(.vertical, 11)
      }
    }
  }

  /// The goal and the road to it: the level to gain, a checkpoint every 4 weeks (each one a 30-min test
  /// in the recovery week), where you stand today, and the phases.
  private func goalCard(_ plan: TrainingPlan, _ g: J) -> some View {
    let phases = plan.j["phases"].arr
    let cur = phases.first { $0["current"].b == true }
    let after = phases.drop { $0["current"].b != true }.dropFirst().compactMap { $0["name"].s }
    let colors: [Color] = [Forme.hex(0x7cc4ff), Forme.hex(0xff9aa8), Forme.hex(0xd8333f), Forme.hex(0x5fe0b0), Forme.hex(0x101618)]
    let checkpoints = g["trajectory"].arr
    // every other checkpoint (8 weeks apart) and race day; none within 3 weeks of race day
    let raceDay = labDate(checkpoints.last?["date"].s ?? "") ?? Date()
    let shown = checkpoints.enumerated().filter { i, c in
      i == checkpoints.count - 1 || (i % 2 == 0 && (labDate(c["date"].s ?? "").map { raceDay.timeIntervalSince($0) > 21 * 86_400 } ?? false))
    }.map(\.element)
    return AuraCard(family: .effort, radius: 40, padding: 22) {
      HStack(alignment: .firstTextBaseline) {
        DotNumber(value: g["target_text"].s, size: 46)
        Spacer()
        VeilPill(text: statusWord(g["feasibility"].s, g["target_text"].s ?? ""), ink: Forme.Family.effort.pillInk)
      }
      Text("\(FF.num(g["distance_km"].d)) km à \(TF.pace(g["target_pace_s_km"].d))/km · \(g["gain_needed"].d.map { "+\(FF.num($0, 1)) VDOT à gagner" } ?? "niveau à calibrer") en \(FF.num(g["weeks_left"].d, 0)) semaines")
        .font(Forme.sans(14, .medium, relativeTo: .subheadline)).foregroundStyle(Forme.hex(0x1c2426)).padding(.top, 6)
        .fixedSize(horizontal: false, vertical: true)
      if !shown.isEmpty {
        VeilPanel {
          VStack(spacing: 8) {
            HStack {
              Text("Jalon").frame(maxWidth: .infinity, alignment: .leading)
              Text("10 km").frame(width: 64, alignment: .trailing)
              Text("20 km").frame(width: 72, alignment: .trailing)
            }
            .font(Forme.sans(11, .bold, relativeTo: .caption2)).foregroundStyle(Forme.onBright2)
            ForEach(Array(shown.enumerated()), id: \.offset) { _, c in
              HStack {
                Text(labDate(c["date"].s ?? "").map { FF.day($0, "d MMM") } ?? "").frame(maxWidth: .infinity, alignment: .leading)
                Text(TF.time(c["ten_k_s"].d)).frame(width: 64, alignment: .trailing)
                Text(TF.time(c["goal_s"].d)).frame(width: 72, alignment: .trailing)
              }
              .font(Forme.sans(14, .semibold, relativeTo: .subheadline)).monospacedDigit()
              .foregroundStyle(c["past"].b == true ? Forme.onBright2 : Forme.onBright)
            }
          }
        }
        .padding(.top, 14)
        Text("Chaque sortie met ton niveau à jour : à chaque jalon, tu vois si tu es dans la trajectoire.")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.onBright2).padding(.top, 8)
          .fixedSize(horizontal: false, vertical: true)
      }
      SegmentBar(parts: phases.enumerated().map { i, p in (max(p["weeks"].d ?? 1, 1), colors[min(i, colors.count - 1)].opacity(p["current"].b == true ? 1 : 0.4)) }, height: 10)
        .padding(.top, 16)
      Text("\(cur?["name"].s ?? "") jusqu'au \(labDate(cur?["end"].s ?? "").map { FF.day($0, "d MMMM") } ?? "")").font(Forme.sans(13, .bold, relativeTo: .footnote)).padding(.top, 8)
      Text("Puis " + after.joined(separator: " → ").lowercased(with: Locale(identifier: "fr_FR"))).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.onBright2)
    }
  }

  private func statusWord(_ f: String?, _ target: String) -> String {
    switch f {
    case "ahead": return "En avance"
    case "on_track": return "Dans la trajectoire"
    case "behind": return "À rattraper"
    case "to_confirm": return "Cap sur \(target)"
    default: return "À calibrer"
    }
  }

  private func pacesCard(_ plan: TrainingPlan) -> some View {
    FrostCard(radius: 36, padding: 20, spacing: 0) {
      Button { withAnimation(.snappy(duration: 0.28)) { showPaces.toggle() } } label: {
        HStack {
          VStack(alignment: .leading, spacing: 1) {
            Text(plan.calibrated ? "Tes allures et zones cardiaques" : "Tes zones cardiaques").font(Forme.sans(15, .bold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
            Text(plan.calibrated ? "D'après ton niveau et ta FC seuil" : "Allures après calibration").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
          }
          Spacer()
          Image(systemName: "chevron.down").font(.system(size: 14, weight: .semibold)).foregroundStyle(Forme.ink)
            .frame(width: 32, height: 32).background(Forme.sunken, in: Circle()).rotationEffect(.degrees(showPaces ? 180 : 0))
        }
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      if showPaces {
        VStack(spacing: 0) {
          ForEach(Array(plan.j["zones"].arr.enumerated()), id: \.offset) { i, z in
            if i > 0 { FormeDivider() }
            let hr = z["hr_lo"].d.map { lo in "\(Int(lo))–\(Int(z["hr_hi"].d ?? lo)) bpm" }
            FormeRow(label: z["name"].s ?? "", sub: [z["note"].s, z["pace_fast"].d == nil ? nil : hr].compactMap { $0 }.joined(separator: " · "),
                     value: z["pace_fast"].d == nil ? (hr ?? "—") : "\(TF.pace(z["pace_fast"].d))–\(TF.pace(z["pace_slow"].d))")
          }
          if let v = plan.j["aerobic_threshold"]["hr"].d {
            FormeDivider()
            FormeRow(label: "Seuil aérobie mesuré", sub: "DFA-α1 sur \(plan.j["aerobic_threshold"]["runs"].i ?? 0) sorties · plafond de l'endurance", value: "\(Int(v)) bpm")
          }
        }
        .padding(.top, 8)
      }
    }
  }

  // MARK: history, settings

  @ViewBuilder private var history: some View {
    let recent = sport.sessions.filter { $0.status == "ended" && $0.labelStatus != "rejected" }.prefix(8)
    if !recent.isEmpty {
      SectionTitle(title: "Historique", subtitle: "Dernières activités · touche pour le détail")
      FrostCard(radius: 36, padding: 8, spacing: 0) {
        ForEach(Array(recent.enumerated()), id: \.element.id) { i, s in
          if i > 0 { FormeDivider().padding(.horizontal, 12) }
          NavigationLink(value: FormeRoute.session(s.id)) { FormeSessionRow(session: s, showsDay: true) }
            .buttonStyle(.plain)
            .contextMenu { Button("Supprimer la séance", systemImage: "trash", role: .destructive) { sport.delete(s.id) } }
        }
      }
      .padding(.top, 12)
    }
  }

  private var settingsRow: some View {
    Button { showSettings = true } label: {
      HStack(spacing: 14) {
        FormeDisc(systemImage: "slider.horizontal.3", fg: Forme.ink, bg: Forme.sunken, shadow: false)
        VStack(alignment: .leading, spacing: 2) {
          Text("Réglages").font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
          Text("Sorties par semaine, sortie longue, objectif, détection automatique").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        Image(systemName: "chevron.right").font(.system(size: 15, weight: .semibold)).foregroundStyle(Forme.ink).frame(width: 44, height: 44)
      }
      .padding(12)
      .background(FrostCapsule())
    }
    .buttonStyle(FormePressStyle())
  }

  private func tech(_ plan: TrainingPlan) -> [(String, String, String)] {
    let f = plan.j["fitness"]
    var rows: [(String, String, String)] = [
      ("Niveau (VDOT)", "Coût en O₂ de l'allure ÷ fraction de VO₂max tenable (Daniels)", f["vdot"].d.map { FF.num($0, 1) } ?? "en calibration"),
      ("FC seuil", f["lthr_source"].s ?? "", FF.num(f["threshold_hr"].d)),
      ("Décision du matin", "Santé, système nerveux, sommeil, muscles, charge, énergie", ""),
      ("Moteur", "Version", plan.j["version"].s ?? "—"),
    ]
    rows += plan.j["references"].arr.compactMap(\.s).map { ("Source", $0, "") }
    return rows
  }
}

// MARK: - Session card

/// A session with its full content: header, key numbers, intensity profile, every step (never cut).
struct SessionCard: View {
  let session: TrainingSession
  let lthr: Double
  var hero = false
  var family: Forme.Family?
  var pill: String?
  var note: String?

  var body: some View {
    if let family {
      AuraCard(family: family, radius: 40, padding: 22) { content(onBright: true, pillInk: family.pillInk) }
    } else {
      FrostCard(radius: 32, padding: 20, spacing: 0) { content(onBright: false, pillInk: Forme.ink2) }
    }
  }

  @ViewBuilder private func content(onBright: Bool, pillInk: Color) -> some View {
    let sub: Color = onBright ? Forme.onBright2 : Forme.muted
    HStack(alignment: .center, spacing: 10) {
      Image(systemName: session.icon).font(.system(size: 15, weight: .semibold))
        .frame(width: 34, height: 34).background(onBright ? AnyShapeStyle(Color.white.opacity(0.7)) : AnyShapeStyle(Forme.sunken), in: Circle())
      Text(session.run ? "Course" : "Renforcement").font(Forme.sans(15, .regular, relativeTo: .subheadline)).foregroundStyle(sub)
      Spacer()
      if let pill {
        if onBright { VeilPill(text: pill, ink: pillInk) } else { FormePill(text: pill, ink: pillInk, bg: Forme.sunken) }
      }
    }
    Text(session.title).font(Forme.sans(hero ? 28 : 22, .semibold, relativeTo: .title)).tracking(-0.5)
      .fixedSize(horizontal: false, vertical: true).padding(.top, 12)
    if let note { Text(note).font(Forme.sans(12, .bold, relativeTo: .caption)).foregroundStyle(Forme.strain).padding(.top, 2) }
    if session.run, !session.summary.isEmpty {
      Text(session.summary).font(Forme.sans(14, .medium, relativeTo: .subheadline)).foregroundStyle(sub)
        .fixedSize(horizontal: false, vertical: true).padding(.top, 4)
    }
    HStack(spacing: 8) {
      MiniStat(label: "Durée", value: FF.dur(session.minutes), labelColor: sub, size: 18)
      if session.run, let km = session.km { MiniStat(label: "Distance", value: "≈ \(FF.num(km, 1))", unit: "km", labelColor: sub, size: 18) }
      MiniStat(label: "Intensité", value: cap1(session.intensity), labelColor: sub, size: 18)
    }
    .padding(.top, 14)
    if session.run && !session.steps.isEmpty {
      IntensityProfile(steps: session.steps, lthr: lthr).frame(height: 44).padding(.top, 14)
    }
    VStack(alignment: .leading, spacing: 10) {
      ForEach(session.steps) { s in stepRow(s, sub: sub) }
    }
    .padding(.top, 14)
    if !session.purpose.isEmpty {
      Text(session.purpose).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(sub)
        .fixedSize(horizontal: false, vertical: true).padding(.top, 12)
    }
  }

  private func stepRow(_ s: TrainingStep, sub: Color) -> some View {
    HStack(alignment: .firstTextBaseline, spacing: 10) {
      Text(s.reps > 1 ? "\(s.reps)×" : (session.run ? FF.dur(s.minutes) : "•")).font(Forme.sans(13, .bold, relativeTo: .footnote)).monospacedDigit()
        .frame(width: session.run ? 52 : 14, alignment: .leading)
      VStack(alignment: .leading, spacing: 1) {
        Text(s.label).font(Forme.sans(14, .semibold, relativeTo: .subheadline)).fixedSize(horizontal: false, vertical: true)
        let detail = [s.paceText, s.hrText].compactMap { $0 }.joined(separator: " · ")
        if !detail.isEmpty { Text(detail).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(sub) }
      }
      Spacer(minLength: 0)
    }
  }
}

/// Bars over time: width = duration, height and colour = intensity (heart rate vs threshold).
struct IntensityProfile: View {
  let steps: [TrainingStep]
  let lthr: Double

  private var blocks: [(Double, Double)] {
    steps.flatMap { s -> [(Double, Double)] in
      let fast = s.label.contains("vite") || s.label.contains("fond") || s.label.contains("Côte") || s.label.contains("Accélération")
      let level = s.hrHi.map { min(max(($0 / lthr - 0.75) / 0.33, 0.15), 1) } ?? (fast ? 1 : 0.5)
      guard s.reps > 1 else { return [(s.minutes, level)] }
      // each repetition = work, then jog recovery
      let work = s.minutes * 0.55
      return (0..<s.reps).flatMap { _ in [(work, level), (s.minutes - work, 0.2)] }
    }
  }

  var body: some View {
    let b = blocks
    GeometryReader { g in
      let total = max(b.map(\.0).reduce(0, +), 1)
      let gap: CGFloat = 1.5
      let avail = g.size.width - gap * CGFloat(max(b.count - 1, 0))
      HStack(alignment: .bottom, spacing: gap) {
        ForEach(Array(b.enumerated()), id: \.offset) { _, x in
          RoundedRectangle(cornerRadius: 3, style: .continuous)
            .fill(x.1 >= 0.75 ? Forme.strain : (x.1 >= 0.5 ? Forme.blue : Forme.green))
            .frame(width: max(2, avail * CGFloat(x.0 / total)), height: max(6, g.size.height * CGFloat(x.1)))
        }
      }
      .frame(maxHeight: .infinity, alignment: .bottom)
    }
    .accessibilityHidden(true)
  }
}

// MARK: - Components

/// Semicircle gauge (min at the left, max at the right) with an optional goal marker.
struct HalfGauge: View {
  let value: Double
  let range: ClosedRange<Double>
  var marker: Double?
  var body: some View {
    GeometryReader { g in
      let w = g.size.width, h = g.size.height
      let r = min(w / 2, h) - 10
      let c = CGPoint(x: w / 2, y: h - 4)
      let frac = { (v: Double) in CGFloat(min(max((v - range.lowerBound) / (range.upperBound - range.lowerBound), 0), 1)) }
      ZStack {
        Path { p in p.addArc(center: c, radius: r, startAngle: .degrees(180), endAngle: .degrees(360), clockwise: false) }
          .stroke(Forme.sunken, style: StrokeStyle(lineWidth: 14, lineCap: .round))
        Path { p in p.addArc(center: c, radius: r, startAngle: .degrees(180), endAngle: .degrees(180 + 180 * Double(frac(value))), clockwise: false) }
          .stroke(LinearGradient(colors: [Forme.hex(0xff9aa8), Forme.strain], startPoint: .leading, endPoint: .trailing), style: StrokeStyle(lineWidth: 14, lineCap: .round))
        if let marker {
          let a = Double.pi * (1 + Double(frac(marker)))
          Circle().fill(Forme.ink).frame(width: 10, height: 10)
            .position(x: c.x + CGFloat(cos(a)) * r, y: c.y + CGFloat(sin(a)) * r)
        }
      }
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("Niveau \(FF.num(value, 1))")
  }
}

/// Two taps every morning (Saw 2016): energy and legs, 1-5. Feeds the recovery score and the decision.
struct TrainingCheckinCard: View {
  let dateKey: String
  let onSaved: () -> Void
  @State private var energy: Int?
  @State private var legs: Int?
  @State private var sent = false

  var body: some View {
    FrostCard(radius: 32, padding: 18, spacing: 12) {
      Text("Comment tu te sens ce matin ?").font(Forme.sans(16, .bold, relativeTo: .headline)).foregroundStyle(Forme.ink)
      scale("Énergie", ["Vidé", "Faible", "Normale", "Bonne", "Au top"], $energy)
      scale("Jambes", ["Très lourdes", "Lourdes", "Normales", "Légères", "Fraîches"], $legs)
      Button {
        sent = true
        TrainingBridge.call("training.checkin", ["date_key": dateKey, "energy": energy ?? 3, "legs": legs ?? 3]) { onSaved() }
      } label: {
        Text(sent ? "Enregistré" : "Valider").font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.canvas)
          .frame(maxWidth: .infinity).frame(height: 46).background(Forme.ink, in: Capsule())
      }
      .buttonStyle(.plain)
      .disabled(energy == nil || legs == nil || sent)
      .opacity(energy == nil || legs == nil ? 0.35 : 1)
    }
  }

  private func scale(_ title: String, _ words: [String], _ v: Binding<Int?>) -> some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack {
        Text(title).font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink2)
        Spacer()
        Text(v.wrappedValue.map { words[$0 - 1] } ?? "").font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.muted)
      }
      HStack(spacing: 6) {
        ForEach(1...5, id: \.self) { k in
          Button { withAnimation(.snappy(duration: 0.2)) { v.wrappedValue = k } } label: {
            Text("\(k)").font(Forme.sans(15, .bold, relativeTo: .subheadline))
              .foregroundStyle(v.wrappedValue == k ? Forme.canvas : Forme.ink)
              .frame(maxWidth: .infinity).frame(height: 38)
              .background(v.wrappedValue == k ? AnyShapeStyle(Forme.ink) : AnyShapeStyle(Forme.sunken), in: Capsule())
          }
          .buttonStyle(.plain)
          .accessibilityLabel("\(title) : \(words[k - 1])")
        }
      }
    }
  }
}

/// Field test or race result: calibrates the running level and the paces.
struct TrainingResultSheet: View {
  let onSave: ([String: Any]) -> Void
  @State private var kind = 1
  @State private var distance = ""
  @State private var minutes = ""
  @State private var seconds = ""
  @State private var hours = ""
  @State private var hr = ""

  private func num(_ s: String) -> Double? { Double(s.replacingOccurrences(of: ",", with: ".")) }

  var body: some View {
    NavigationStack {
      Form {
        Picker("Type", selection: $kind) {
          Text("Contre-la-montre 30 min").tag(0)
          Text("Course").tag(1)
        }
        .pickerStyle(.segmented)
        Section(kind == 0 ? "Distance parcourue en 30 min" : "Distance") {
          TextField("km (ex. 5,4)", text: $distance).keyboardType(.decimalPad)
        }
        if kind == 1 {
          Section("Temps") {
            HStack {
              TextField("h", text: $hours).keyboardType(.numberPad)
              TextField("min", text: $minutes).keyboardType(.numberPad)
              TextField("s", text: $seconds).keyboardType(.numberPad)
            }
          }
        }
        Section(kind == 0 ? "FC moyenne des 20 dernières minutes" : "FC moyenne (facultatif)") {
          TextField("bpm", text: $hr).keyboardType(.numberPad)
        }
        Section {
          Text(kind == 0 ? "Après 15 min d'échauffement, 30 min seul au maximum régulier. La FC moyenne des 20 dernières minutes devient ta FC seuil (Friel)." : "Une course récente à fond (5 km, 10 km…) recalcule ton niveau et toutes tes allures.")
            .font(.footnote).foregroundStyle(.secondary)
        }
      }
      .navigationTitle("Compétition")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .confirmationAction) {
          Button("Enregistrer") {
            guard let d = num(distance), d > 0 else { return }
            let t = kind == 0 ? 1800 : (num(hours) ?? 0) * 3600 + (num(minutes) ?? 0) * 60 + (num(seconds) ?? 0)
            guard t > 0 else { return }
            var result: [String: Any] = ["distance_km": d, "time_s": t, "date": FF.day(Date(), "yyyy-MM-dd"), "kind": kind == 0 ? "test30" : "race"]
            if let h = num(hr) { result["avg_hr"] = h }
            var changes: [String: Any] = ["result": result]
            if kind == 0, let h = num(hr) { changes["threshold_hr"] = h }
            onSave(changes)
          }
        }
      }
    }
  }
}

struct TrainingSettingsSheet: View {
  let settings: J
  let onSave: ([String: Any]) -> Void
  private var sport: SportController { GooseAppModel.current.sport }
  @State private var runs = 4
  @State private var strength = 2
  @State private var longDay = 7
  @State private var targetMin = 75
  @State private var autoDetect = true
  @State private var loaded = false
  @AppStorage(SportVoiceCoach.enabledKey) private var voiceOn = true
  @AppStorage(SportVoiceCoach.duckKey) private var duck = false
  @AppStorage(SportVoiceCoach.voiceKey) private var voiceID = ""
  @AppStorage(SportController.standardHRKey) private var standardHR = false
  private let voices = SportVoiceCoach.frenchVoices()

  var body: some View {
    NavigationStack {
      Form {
        Section("Course") {
          Stepper("Sorties par semaine : \(runs)", value: $runs, in: 3...6)
          Picker("Sortie longue le", selection: $longDay) {
            ForEach(1...7, id: \.self) { d in Text(["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"][d - 1]).tag(d) }
          }
        }
        Section("Renforcement") {
          Stepper("Séances par semaine : \(strength)", value: $strength, in: 0...3)
        }
        Section("Objectif · \(settings["race_name"].s ?? "")") {
          Stepper("Temps visé : \(targetMin / 60) h \(String(format: "%02d", targetMin % 60))", value: $targetMin, in: 60...200)
        }
        Section {
          NavigationLink {
            DutiesEditor(initial: settings["duties"].arr)
          } label: {
            // days at work only (weekend day shifts, on-call days, nights), not the recovery days
            let worked = settings["duties"].arr.filter { ($0["date"].s ?? "") >= DutiesEditor.todayKey && DutiesEditor.workKinds.contains($0["kind"].s ?? "") }.count
            LabeledContent("Gardes et astreintes", value: worked == 0 ? "aucune à venir" : "\(worked) à venir")
          }
        } footer: {
          Text("Pas de séance pendant les gardes de week-end et les astreintes : les séances sont déplacées sur les jours libres. Le lendemain d'une nuit, la séance suit le sommeil obtenu pendant la garde.")
        }
        Section {
          Toggle("Annonces vocales", isOn: $voiceOn)
          if voiceOn {
            Toggle("Atténuer la musique pendant les consignes", isOn: $duck)
            if voices.count > 1 {
              Picker("Voix", selection: $voiceID) {
                ForEach(voices, id: \.identifier) { v in
                  Text(v.name + (v.quality == .premium ? " · premium" : v.quality == .enhanced ? " · améliorée" : "")).tag(v.identifier)
                }
              }
            }
            Button("Écouter un exemple") { SportVoiceCoach.shared.preview() }
          }
        } header: {
          Text("Guidage pendant la séance")
        } footer: {
          Text("Changements de bloc, efforts et récupérations annoncés par-dessus ta musique, sans la couper ; un bip donne le départ des sprints. L'écran verrouillé et la Dynamic Island affichent le bloc, le temps restant et la cible. Voix premium : Réglages › Accessibilité › Contenu énoncé › Voix.")
        }
        Section {
          Toggle("Profil cardio standard pendant les séances", isOn: $standardHR)
        } footer: {
          Text("Désactivé par défaut : essayé sur 4 sorties et une séance de musculation (1er–5 déc.), il n'a donné aucun intervalle entre battements en mouvement, comme le flux habituel. Le pouls reste visible des appareils compatibles à proximité tant qu'il est activé ; coupé à la fin de la séance.")
        }
        Section {
          Toggle("Détection automatique des séances", isOn: $autoDetect)
        } footer: {
          Text("Course, tennis, musculation reconnus seuls. 3 vibrations au départ ; tape 3 fois le bracelet dans les 10 min pour annuler.")
        }
        Section {
          Text("Les allures viennent de ton niveau mesuré, jamais de l'objectif : viser trop vite à l'entraînement mène à la blessure.")
            .font(.footnote).foregroundStyle(.secondary)
        }
      }
      .navigationTitle("Réglages")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .confirmationAction) {
          Button("Enregistrer") {
            sport.enabled = autoDetect
            onSave(["runs_per_week": runs, "strength_per_week": strength, "long_run_weekday": longDay, "target_s": targetMin * 60])
          }
        }
      }
      .onAppear {
        guard !loaded else { return }
        loaded = true
        runs = settings["runs_per_week"].i ?? 4
        strength = settings["strength_per_week"].i ?? 2
        longDay = settings["long_run_weekday"].i ?? 7
        targetMin = Int((settings["target_s"].d ?? 4500) / 60)
        autoDetect = sport.enabled
        if voiceID.isEmpty, let best = voices.first { voiceID = best.identifier }
      }
    }
  }
}
