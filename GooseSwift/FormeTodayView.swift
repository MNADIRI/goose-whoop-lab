import Combine
import SwiftUI

/// Level 1 · glance: recovery, effort, sleep, the day's advice and health signals; then the body
/// last night, the day so far and the week.
struct FormeTodayView: View {
  private var model: GooseAppModel { GooseAppModel.current }
  @EnvironmentObject private var router: AppRouter
  @ObservedObject var labResults: WhoopLabResultsStore
  @ObservedObject var sport: SportController
  @AppStorage(OnboardingStorage.firstName) private var firstName = ""
  @State private var selectedKey: String?

  private var notices: some View { TodayNotices(labResults: labResults) }

  var body: some View {
    FormeScroll {
      FormeTodayHeader(ble: model.ble)
      notices
      if let day = FormeDay(raw: labResults.raw, key: selectedKey) {
        greeting(day)
        dayStrip(day)
        if day.isToday { sessionBanner(day).padding(.top, 24) }
        if day.warningLevel == "alert" || day.warningLevel == "watch" { signalsRow(day).padding(.top, 12) }
        recoveryHero(day).padding(.top, 24)
        HStack(spacing: 12) {
          effortCard(day)
          sleepCard(day)
        }
        .padding(.top, 12)
        bodySection(day)
      } else {
        greeting(nil)
        emptyState.padding(.top, 32)
      }
    }
    .refreshable {
      labResults.refresh(force: true)
      sport.refresh()
    }
    .formeScreen()
    .onAppear {
      labResults.refreshIfOlder(than: 120)
      model.smartWake.refreshPlan()
      model.recordUIAction("page.opened", detail: "Aujourd'hui")
    }
  }

  // MARK: header

  private func greeting(_ day: FormeDay?) -> some View {
    VStack(alignment: .leading, spacing: 6) {
      Text(FF.day(day?.date ?? Date(), "EEEE d MMMM").capitalized(with: Locale(identifier: "fr_FR")))
        .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.muted)
      (Text("Bonjour") + Text(firstName.isEmpty ? "" : ", ") + Text(firstName).font(Forme.sans(34, .bold, relativeTo: .largeTitle)))
        .font(Forme.sans(34, .light, relativeTo: .largeTitle))
        .tracking(-0.68)
        .foregroundStyle(Forme.ink)
        .lineLimit(2)
        .minimumScaleFactor(0.7)
    }
    .padding(.top, 28)
  }

  private func dayStrip(_ current: FormeDay) -> some View {
    let latestIndex = current.all.count - 1
    let lo = max(0, latestIndex - 6)
    let keys = (lo...latestIndex).compactMap { current.all[$0]["date"].s }
    return HStack(spacing: 6) {
      ForEach(keys, id: \.self) { key in
        let d = FormeDay(raw: labResults.raw, key: key)
        let selected = key == current.key
        Button {
          withAnimation(.snappy(duration: 0.25)) { selectedKey = key == keys.last ? nil : key }
        } label: {
          VStack(spacing: 4) {
            Text(FF.day(labDate(key) ?? Date(), "EEEEE").uppercased()).font(Forme.sans(11, .bold, relativeTo: .caption2)).tracking(0.66).opacity(0.85)
            Text(FF.day(labDate(key) ?? Date(), "d")).font(Forme.sans(17, .semibold, relativeTo: .headline)).monospacedDigit()
            Circle().fill(selected ? Forme.canvas : Forme.recoveryColor(d?.recoveryScore)).frame(width: 6, height: 6)
          }
          .foregroundStyle(selected ? Forme.canvas : Forme.ink)
          .frame(maxWidth: .infinity)
          .frame(height: 64)
          .background {
            RoundedRectangle(cornerRadius: 18, style: .continuous)
              .fill(selected ? AnyShapeStyle(Forme.ink) : AnyShapeStyle(Forme.surface.opacity(0.55)))
              .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(Forme.rim.opacity(selected ? 0 : 1), lineWidth: 1))
              .shadow(color: .black.opacity(selected ? 0.25 : 0), radius: 12, x: 0, y: 10)
          }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(labDayLabel(key))
        .accessibilityValue(d?.recoveryScore.map { "Récupération \(Int($0)) %" } ?? "")
        .accessibilityAddTraits(selected ? .isSelected : [])
      }
    }
    .padding(.top, 24)
  }

  /// The day's single call to action: today's session (adapted to this morning), opening Sport on
  /// it. Without a plan, the recovery advice, opening Sport as well (that is where effort is planned).
  private func sessionBanner(_ day: FormeDay) -> some View {
    let plan = TrainingPlan(labResults.raw)
    let sessions = plan?.todaySessions.filter { $0.kind != "rest" } ?? []
    let main = sessions.first { $0.run } ?? sessions.first
    let level = plan?.level ?? ""
    let family: Forme.Family = level == "go" ? .effort : (level == "rest" || (plan != nil && main == nil) ? .sleep : .calm)
    let title: String
    let sub: String
    let icon: String
    if let plan {
      icon = main?.icon ?? "bed.double"
      title = main?.title ?? "Repos aujourd'hui"
      let extra = sessions.filter { $0.id != main?.id }.map { $0.title.lowercased(with: Locale(identifier: "fr_FR")) }
      let what = [main.map { FF.dur($0.minutes) }, extra.isEmpty ? nil : extra.joined(separator: ", ")].compactMap { $0 }.joined(separator: " + ")
      sub = main == nil ? (plan.today["reason"].s ?? "Récupération : marche, mobilité, sommeil") : "\(TF.levelWord(level)) · \(what)"
    } else {
      let a = day.advice
      (icon, title, sub) = (a.icon, a.title, a.sub)
    }
    return Button { router.openSportToday() } label: {
      HStack(spacing: 14) {
        FormeDisc(systemImage: icon)
        VStack(alignment: .leading, spacing: 2) {
          Text(plan == nil ? "Conseil du jour" : "Ta séance du jour").font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.onBright2)
          Text(title).font(Forme.sans(16, .bold, relativeTo: .headline)).foregroundStyle(Forme.onBright).lineLimit(2)
          Text(sub).font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.onBright2).lineLimit(2)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        FormeDisc(systemImage: "arrow.up.right")
      }
      .padding(.vertical, 12)
      .padding(.leading, 16)
      .padding(.trailing, 14)
      .frame(minHeight: 84)
      .background(AuraField(family: family).clipShape(RoundedRectangle(cornerRadius: 34, style: .continuous)))
      .overlay(RoundedRectangle(cornerRadius: 34, style: .continuous).strokeBorder(.white.opacity(0.75), lineWidth: 1))
      .shadow(color: family.glow.opacity(0.7), radius: 18, x: 0, y: 14)
      .contentShape(RoundedRectangle(cornerRadius: 34, style: .continuous))
    }
    .buttonStyle(FormePressStyle())
    .accessibilityLabel("Séance du jour : \(title). \(sub). Ouvrir dans Sport")
  }

  // MARK: hero cards

  private func recoveryHero(_ day: FormeDay) -> some View {
    NavigationLink(value: FormeRoute.recovery(day.isToday ? nil : day.key)) {
      AuraCard(family: .recovery, radius: 44, padding: 24, height: 336) {
        HStack {
          Text("Récupération").font(Forme.sans(20, .regular, relativeTo: .title3)).tracking(-0.2)
          Spacer()
          VeilPill(text: day.recoveryWord, ink: Forme.Family.recovery.pillInk)
        }
        DotNumber(value: day.recoveryScore.map { FF.num($0) }, size: 88, unit: "%")
          .padding(.top, 22)
        Text(day.recoverySentence).font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.hex(0x1c2426))
          .frame(maxWidth: 240, alignment: .leading).padding(.top, 14).lineLimit(3)
        Spacer(minLength: 12)
        VeilPanel {
          HStack(alignment: .top, spacing: 12) {
            heroStat("Variabilité cardiaque", FF.num(day.hrv), "ms", day.hrvDelta.map { "\(FF.signed($0)) vs ta moyenne" }, (day.hrvDelta ?? 0) >= 0 ? Forme.posInk : Forme.calmInk)
            heroStat("Pouls au repos", FF.num(day.rhr), "bpm", day.rhrDelta.map { "\(FF.signed($0)) vs ta moyenne" }, (day.rhrDelta ?? 0) <= 0 ? Forme.posInk : Forme.calmInk)
          }
        }
      }
    }
    .buttonStyle(FormePressStyle())
    .accessibilityLabel("Récupération \(day.recoveryScore.map { "\(Int($0)) %" } ?? "en calibration"), \(day.recoveryWord). Voir le détail")
  }

  private func heroStat(_ label: String, _ value: String, _ unit: String, _ delta: String?, _ deltaColor: Color) -> some View {
    VStack(alignment: .leading, spacing: 2) {
      Text(label).font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.onBright2).lineLimit(1).minimumScaleFactor(0.8)
      HStack(alignment: .firstTextBaseline, spacing: 3) {
        Text(value).font(Forme.sans(20, .semibold, relativeTo: .title3)).monospacedDigit()
        Text(unit).font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.onBright2)
      }
      Text(delta ?? "Référence en cours").font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(delta == nil ? Forme.onBright2 : deltaColor).lineLimit(1).minimumScaleFactor(0.8)
    }
    .frame(maxWidth: .infinity, alignment: .leading)
  }

  private func effortCard(_ day: FormeDay) -> some View {
    NavigationLink(value: FormeRoute.effort(day.isToday ? nil : day.key)) {
      AuraCard(family: .effort, radius: 32, padding: 20, height: 240) {
        Text("Effort").font(Forme.sans(17, .regular, relativeTo: .headline))
        DotNumber(value: day.strain.map { FF.num($0) }, size: 52, unit: day.strain == nil ? nil : "%", unitSize: 18).padding(.top, 18)
        Text(day.steps.map { "\(FF.num(Double($0))) pas" } ?? "Pas encore de pas").font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.onBright2).lineLimit(1).minimumScaleFactor(0.75).padding(.top, 6)
        Track(fraction: (day.strain ?? 0) / 100, fill: Forme.hex(0xa51d29), track: .white.opacity(0.66)).padding(.top, 14)
        Spacer(minLength: 8)
        VeilPill(text: day.strainWord, ink: Forme.Family.effort.pillInk)
      }
    }
    .buttonStyle(FormePressStyle())
    .accessibilityLabel("Effort \(day.strain.map { "\(FF.num($0)) %" } ?? "en attente"), \(day.strainWord). Voir le détail")
  }

  private func sleepCard(_ day: FormeDay) -> some View {
    let score = day.sleepScore
    let st = day.stages
    return NavigationLink(value: FormeRoute.sleep(day.isToday ? nil : day.key)) {
      AuraCard(family: .sleep, radius: 32, padding: 20, height: 240) {
        Text("Sommeil").font(Forme.sans(17, .regular, relativeTo: .headline))
        DotNumber(value: score.map { FF.num($0) }, size: 52, unit: "%", unitSize: 18).padding(.top, 18)
        Text(day.hasNight ? "\(FF.dur(day.asleepMin)) dormies" : "Pas de nuit mesurée")
          .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.onBright2).lineLimit(1).minimumScaleFactor(0.75).padding(.top, 6)
        Group {
          if day.hasNight {
            SegmentBar(parts: [(st["light"] ?? 0, Forme.hex(0x9cc3f5)), (st["rem"] ?? 0, Forme.hex(0x2f6fd0)), (st["deep"] ?? 0, Forme.hex(0x1d3a73))])
          } else {
            Capsule().fill(.white.opacity(0.66))
          }
        }
        .frame(height: 8)
        .padding(.top, 14)
        Spacer(minLength: 8)
        VeilPill(text: day.sleepWord(score), ink: Forme.Family.sleep.pillInk)
      }
    }
    .buttonStyle(FormePressStyle())
    .accessibilityLabel("Sommeil \(score.map { "\(Int($0)) %" } ?? "en attente"), \(FF.dur(day.asleepMin)). Voir le détail")
  }

  /// Shown only when a health signal is off (otherwise the Indicators tab holds them).
  private func signalsRow(_ day: FormeDay) -> some View {
    NavigationLink(value: FormeRoute.indicators) {
      HStack(spacing: 12) {
        FormeDisc(systemImage: "exclamationmark.shield", fg: Forme.strainInk, bg: Forme.strainBg, shadow: false)
        VStack(alignment: .leading, spacing: 1) {
          Text("Signaux de santé : \(day.signalsTitle.lowercased(with: Locale(identifier: "fr_FR")))").font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink).lineLimit(2)
          Text(day.signalsSubtitle).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).lineLimit(2)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        Image(systemName: "chevron.right").font(.system(size: 15, weight: .semibold)).foregroundStyle(Forme.ink)
      }
      .padding(.vertical, 10)
      .padding(.leading, 10)
      .padding(.trailing, 16)
      .background(FrostCapsule())
    }
    .buttonStyle(FormePressStyle())
  }

  // MARK: sections

  /// Awake resting vitals of the day. The night values (VFC, pouls, température, respiration, SpO₂,
  /// perfusion) live in Sommeil: measured lying still, they are the comparable reference.
  @ViewBuilder private func bodySection(_ day: FormeDay) -> some View {
    SectionTitle(title: "Ton corps aujourd'hui", subtitle: "Au repos, éveillé et immobile · comparé à tes autres journées")
    if day.restAvailable {
      LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
        restTile("Pouls au repos", day.restHR, "bpm", 0, day.restReference { $0.restHR }, higherIsBetter: false)
        restTile("Variabilité cardiaque (VFC)", day.restHRV, "ms", 0, day.restReference { $0.restHRV }, higherIsBetter: true)
        restTile("Respiration", day.restResp, "/min", 1, day.restReference { $0.restResp }, higherIsBetter: nil)
        restTile("Température cutanée", day.daySkin, "°C", 1, day.restReference { $0.daySkin }, higherIsBetter: nil)
      }
      .padding(.top, 12)
      Text("Mesuré sur \(FF.num(day.restMinutes)) min de calme. SpO₂ et perfusion sont mesurées la nuit : voir Sommeil.")
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).padding(.top, 10).padding(.horizontal, 4)
    } else {
      FrostCard(radius: 32, padding: 18, spacing: 6) {
        Text("En attente de moments calmes").font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
        Text("Pouls, VFC et respiration du jour se mesurent après 15 min au calme dans la journée (assis, au bureau). Les valeurs de la nuit sont dans Sommeil.")
          .font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
      }
      .padding(.top, 12)
    }
  }

  private func restTile(_ label: String, _ v: Double?, _ unit: String, _ dec: Int, _ ref: Double?, higherIsBetter: Bool?) -> MetricTile {
    let delta = v.flatMap { x in ref.map { x - $0 } }
    let good = delta.map { d in higherIsBetter.map { $0 ? d >= 0 : d <= 0 } ?? true } ?? true
    return MetricTile(label: label, value: FF.num(v, dec), unit: unit,
                      note: v == nil ? "Pas encore mesurée" : (delta.map { "\(FF.signed($0, dec)) vs tes jours" } ?? "Référence en cours"),
                      noteColor: delta == nil || higherIsBetter == nil ? Forme.ink2 : (good ? Forme.posInk : Forme.calmInk))
  }

  /// Only on a first install with no analysis yet; while the first analysis runs nothing is shown.
  @ViewBuilder private var emptyState: some View {
    if !labResults.isRunning {
      FrostCard(radius: 36, padding: 24, spacing: 10) {
        FormeDisc(systemImage: "waveform.path.ecg", fg: Forme.ink, bg: Forme.sunken, shadow: false)
        Text("Pas encore de données").font(Forme.sans(20, .semibold, relativeTo: .title3)).foregroundStyle(Forme.ink)
        Text("Porte le bracelet et laisse la synchronisation se faire.").font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.ink2)
      }
    }
  }
}

/// Header: profile and the device pill (connection, live pulse, battery, last sync).
/// What the header shows, republished only when one of these values changes. Observing the whole
/// BLE client re-rendered the header — and laid out the whole Today scroll — on each of its many
/// per-second publications (HR timestamp and source, HRV, notification times, sync counters).
@MainActor
final class StrapHeaderState: ObservableObject {
  struct Snapshot: Equatable {
    var connectionState = "disconnected"
    var reconnectState = "idle"
    var heartRate: Int?
    var battery: Int?
    var syncing = false
    var lastSync: Date?
    /// catch-up of a long gap: share of the expected packets received (0-99)
    var catchUpPct: Int?
  }

  static let shared = StrapHeaderState()
  @Published private(set) var snapshot = Snapshot()
  private var bag = Set<AnyCancellable>()
  private weak var attached: GooseBLEClient?

  func attach(_ ble: GooseBLEClient) {
    guard attached !== ble else { return }
    attached = ble
    bag.removeAll()
    let link = Publishers.CombineLatest3(ble.$connectionState, ble.$reconnectState, ble.$liveHeartRateBPM)
    let rest = Publishers.CombineLatest3(ble.$batteryLevelPercent, ble.$isHistoricalSyncing, ble.$lastHistoricalSyncCompletedAt)
    let catchUp = Publishers.CombineLatest(ble.$historicalBacklogPackets, ble.$historicalPacketCount)
      .map { backlog, count -> Int? in backlog > 0 ? min(99, count * 100 / backlog) : nil }
    Publishers.CombineLatest3(link, rest, catchUp)
      .map { a, b, c in Snapshot(connectionState: a.0, reconnectState: a.1, heartRate: a.2, battery: b.0, syncing: b.1, lastSync: b.2, catchUpPct: c) }
      .removeDuplicates()
      .receive(on: RunLoop.main)
      .sink { [weak self] in self?.snapshot = $0 }
      .store(in: &bag)
  }
}

/// Two quiet notices under the header: the analysis catching up hours of new strap data (instead of
/// a screen that looks frozen on an old day), and the app's signature running out.
private struct TodayNotices: View {
  @ObservedObject var labResults: WhoopLabResultsStore

  var body: some View {
    VStack(spacing: 8) {
      if labResults.isCatchingUp {
        row(icon: nil, text: "Mise à jour de tes données" + (labResults.dataThrough.map { " depuis le \(FF.day($0, "d MMM"))" } ?? "") + "…")
      }
      if AppSigning.warnSoon, let expiry = AppSigning.expiry {
        row(icon: "clock.badge.exclamationmark", text: expiry > Date()
            ? "L'app expire \(FF.day(expiry, "EEEE d MMM")) à \(FF.clock(expiry)) : branche l'iPhone au Mac pour la renouveler."
            : "Signature de l'app expirée : branche l'iPhone au Mac pour la renouveler.")
      }
    }
    .padding(.top, 8)
  }

  private func row(icon: String?, text: String) -> some View {
    HStack(spacing: 10) {
      if let icon { Image(systemName: icon).font(.system(size: 14, weight: .semibold)) } else { ProgressView().controlSize(.small) }
      Text(text).font(Forme.sans(13, .medium, relativeTo: .footnote)).fixedSize(horizontal: false, vertical: true)
      Spacer(minLength: 0)
    }
    .foregroundStyle(Forme.ink2)
    .padding(.horizontal, 16).padding(.vertical, 10)
    .frame(maxWidth: .infinity, alignment: .leading)
    .glass(RoundedRectangle(cornerRadius: 20, style: .continuous))
  }
}

struct FormeTodayHeader: View {
  @EnvironmentObject private var router: AppRouter
  @ObservedObject private var state = StrapHeaderState.shared
  private var s: StrapHeaderState.Snapshot { state.snapshot }

  init(ble: GooseBLEClient) {
    StrapHeaderState.shared.attach(ble)
  }

  private var connected: Bool { ["ready", "connected"].contains(s.connectionState.lowercased()) }

  var body: some View {
    HStack {
      Button { router.openMore(nil) } label: {
        Image(systemName: "person").font(.system(size: 17, weight: .semibold)).foregroundStyle(Forme.ink)
          .frame(width: 44, height: 44).glass(Circle())
      }
      .buttonStyle(.plain)
      .accessibilityLabel("Profil et réglages")
      Spacer()
      Button { router.openMore(.device) } label: {
        HStack(spacing: 10) {
          Circle().fill(connected ? Forme.green : Forme.strain).frame(width: 8, height: 8)
            .background(Circle().fill((connected ? Forme.green : Forme.strain).opacity(0.18)).frame(width: 14, height: 14))
          if let hr = s.heartRate {
            Label { Text("\(hr)").monospacedDigit() } icon: { Image(systemName: "heart").font(.system(size: 13, weight: .semibold)) }
              .labelStyle(TightLabel())
          }
          if let b = s.battery {
            Label { Text("\(b) %").monospacedDigit() } icon: { Image(systemName: batteryIcon(b)).font(.system(size: 13, weight: .semibold)) }
              .labelStyle(TightLabel())
          }
          Text(syncText)
        }
        .font(Forme.sans(13, .semibold, relativeTo: .footnote))
        .foregroundStyle(Forme.ink)
        .padding(.horizontal, 14)
        .frame(height: 44)
        .glass(Capsule())
      }
      .buttonStyle(.plain)
      .accessibilityLabel(accessibility)
    }
    .frame(height: 44)
  }

  private var syncText: String {
    if !connected {
      return ["connecting", "discovering"].contains(s.connectionState) || s.reconnectState.hasPrefix("retrying") ? "Connexion…" : "Déconnecté"
    }
    if s.syncing { return s.catchUpPct.map { "Rattrapage \($0) %" } ?? "Synchro…" }
    return s.lastSync.map { FF.clock($0) } ?? "Connecté"
  }

  private var accessibility: String {
    var parts = [connected ? "Bracelet connecté" : "Bracelet déconnecté"]
    if let b = s.battery { parts.append("batterie \(b) %") }
    if let s = s.lastSync { parts.append("synchronisé à \(FF.clock(s))") }
    if let hr = s.heartRate { parts.append("pouls en direct \(hr) bpm") }
    return parts.joined(separator: ", ")
  }

  private func batteryIcon(_ b: Int) -> String {
    b >= 88 ? "battery.100" : (b >= 63 ? "battery.75" : (b >= 38 ? "battery.50" : (b >= 13 ? "battery.25" : "battery.0")))
  }
}

struct TightLabel: LabelStyle {
  func makeBody(configuration: Configuration) -> some View {
    HStack(spacing: 4) { configuration.icon; configuration.title }
  }
}

/// Frosted capsule background (rows that are links).
struct FrostCapsule: View {
  @Environment(\.colorScheme) private var scheme
  var body: some View {
    Capsule()
      .fill(scheme == .dark ? AnyShapeStyle(Color.white.opacity(0.05)) : AnyShapeStyle(LinearGradient(colors: [.white.opacity(0.92), .white.opacity(0.6)], startPoint: .topLeading, endPoint: .bottomTrailing)))
      .background(.ultraThinMaterial, in: Capsule())
      .overlay(Capsule().strokeBorder(.white.opacity(scheme == .dark ? 0.1 : 0.8), lineWidth: 1))
      .shadow(color: Color(red: 40 / 255, green: 60 / 255, blue: 100 / 255).opacity(scheme == .dark ? 0.3 : 0.12), radius: 18, x: 0, y: 12)
  }
}

/// Just the coloured field of an aura card (for non-rectangular shapes).
struct AuraField: View {
  let family: Forme.Family
  var body: some View {
    GeometryReader { g in
      let w = g.size.width, h = g.size.height, o = family.orbs
      ZStack {
        family.edge
        Ellipse().fill(o[0]).frame(width: w * 0.46, height: h * 1.6).offset(x: w * 0.34, y: -h * 0.2).blur(radius: 26)
        Ellipse().fill(o[1].opacity(0.7)).frame(width: w * 0.42, height: h * 1.4).offset(x: -w * 0.05, y: h * 0.6).blur(radius: 26)
        LinearGradient(colors: [.white.opacity(0.45), .white.opacity(0)], startPoint: .topLeading, endPoint: .center)
      }
      .frame(width: w, height: h)
    }
  }
}

/// Subtle press feedback for card links.
struct FormePressStyle: ButtonStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .scaleEffect(configuration.isPressed ? 0.98 : 1)
      .animation(.snappy(duration: 0.18), value: configuration.isPressed)
  }
}
