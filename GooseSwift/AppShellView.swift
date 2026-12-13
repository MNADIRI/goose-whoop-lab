import SwiftUI

/// Forme du jour: four tabs in a floating glass bar plus the red "start an activity" button.
/// Level 1 (glance) is Today; level 2 (context) the Sleep / Effort tabs and the detail screens;
/// level 3 (technical) the collapsible details and Indicators. Profile, device and settings (the
/// former More tab) open from the profile button; the smart wake from the Sleep screen; sport
/// sessions are the Effort screen's "Séances" (one list for detected and started activities).
struct AppShellView: View {
  private var model: GooseAppModel { GooseAppModel.current }
  @EnvironmentObject private var router: AppRouter
  @StateObject private var healthStore = HealthDataStore()
  @State private var showStart = false

  var body: some View {
    ZStack(alignment: .bottom) {
      TabView(selection: tabSelection) {
        NavigationStack(path: $router.todayPath) {
          FormeTodayView(labResults: model.labResults, sport: model.sport)
            .formeDestinations(healthStore: healthStore)
        }
        .tag(GooseAppTab.today)
        .toolbar(.hidden, for: .tabBar)

        NavigationStack(path: $router.sleepPath) {
          FormeSleepView(labResults: model.labResults, smartWake: model.smartWake, dayKey: nil, isRoot: true)
            .formeDestinations(healthStore: healthStore)
        }
        .tag(GooseAppTab.sleep)
        .toolbar(.hidden, for: .tabBar)

        NavigationStack(path: $router.effortPath) {
          FormeSportView(labResults: model.labResults, sport: model.sport)
            .formeDestinations(healthStore: healthStore)
        }
        .tag(GooseAppTab.sport)
        .toolbar(.hidden, for: .tabBar)

        NavigationStack(path: $router.healthPath) {
          FormeIndicatorsView(labResults: model.labResults, isRoot: true)
            .formeDestinations(healthStore: healthStore)
        }
        .tag(GooseAppTab.indicators)
        .toolbar(.hidden, for: .tabBar)
      }

      // content fades out under the floating bar
      EdgeVeil(edge: .bottom, extra: 44)

      PairingLostBanner(ble: model.ble)
        .frame(maxHeight: .infinity, alignment: .top)

      FormeTabBar(selection: tabSelection, sport: model.sport, planned: router.selectedTab == .sport ? router.plannedStart : nil) {
        if model.sport.state == "active" || model.sport.state == "ending" || model.sport.recoveryUntil != nil {
          router.liveSessionOpen = true
        } else if router.selectedTab == .sport, let p = router.plannedStart {
          // today's session is on screen: start it at once (GPS for a run), straight to the live view
          model.sport.startManual(p.kind, prescription: p.prescription)
          if p.kind == .course { model.activityLocationTracker.start(reset: true) }
          UIImpactFeedbackGenerator(style: .medium).impactOccurred()
          router.plannedStart = nil
          router.liveSessionOpen = true
        } else {
          showStart = true
        }
      }
      .padding(.horizontal, 16)
      .padding(.bottom, 4)
    }
    .ignoresSafeArea(.keyboard)
    .sheet(isPresented: $router.showProfile) {
      NavigationStack(path: $router.morePath) {
        MoreView(healthStore: healthStore)
          .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
              Button("OK") { router.showProfile = false }.font(Forme.sans(16, .semibold))
            }
          }
      }
      .presentationDragIndicator(.visible)
    }
    .sheet(isPresented: $showStart) {
      FormeStartSheet(sport: model.sport, tracker: model.activityLocationTracker) {
        showStart = false
        router.liveSessionOpen = true
      }
      .presentationDetents([.medium, .large])
      .presentationDragIndicator(.visible)
      .presentationCornerRadius(36)
    }
    .sheet(isPresented: $router.liveSessionOpen) {
      FormeLiveSessionView(sport: model.sport, ble: model.ble, tracker: model.activityLocationTracker)
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(36)
    }
    // keep the analysis current instead of computing it once per launch
    .onAppear {
      // back from the background: the live sheet reopens with the views if the session is still
      // running; a session that ended meanwhile is in the Sport list instead
      model.sport.endRecoveryIfDue()
      if model.sport.recoveryUntil != nil {
        router.liveSessionOpen = true // relaunched mid-measurement: the panel comes back
      } else if router.liveSessionOpen, !["active", "ending"].contains(model.sport.state) {
        router.liveSessionOpen = false
      }
      // the packet-derived inputs (15-40 s, 5 Dec) only feed the technical screens, which refresh
      // them when they open: no longer at every launch
      model.labResults.refreshIfOlder(than: 120)
      TrainingHistoryImport.run { model.labResults.refresh(force: true) }
      TrainingDutiesImport.run { model.labResults.refresh(force: true) }
    }
    .onReceive(model.ble.$lastHistoricalSyncCompletedAt.compactMap { $0 }) { _ in
      if UIApplication.shared.applicationState != .background {
        // a catch-up ends a sync every minute or two: one analysis per 90 s at most (10 Dec, four
        // runs of 24-69 s in a row made the phone crawl and iOS killed the app for CPU use)
        model.labResults.refreshIfOlder(than: 90)
      } else {
        // the analysis follows the strap all day and night (widget and screens ready at opening)
        model.labResults.refreshInBackgroundIfDue()
        if model.ble.historicalPacketCount >= GooseBLEClient.catchUpThresholdPackets {
          // hours of history at once: also as a processing task, which has no CPU limit
          WhoopLabResultsStore.scheduleBackgroundAnalysis()
        }
      }
    }
    .onReceive(NotificationCenter.default.publisher(for: UIApplication.willEnterForegroundNotification)) { _ in
      healthStore.refreshHeartRateTimeline()
      model.sport.endRecoveryIfDue()
      if model.sport.recoveryUntil != nil { router.liveSessionOpen = true }
      // usually analysed minutes ago in the background; the sync on opening triggers the next one
      model.labResults.refreshIfOlder(than: 120)
    }
  }

  private var tabSelection: Binding<GooseAppTab> {
    Binding {
      router.selectedTab
    } set: { newTab in
      if newTab == router.selectedTab {
        withAnimation(.snappy) { router.reselect(newTab) }
        return
      }
      router.selectedTab = newTab
      model.recordUIAction("tab.selected", detail: newTab.title)
    }
  }
}

enum GooseAppTab: String, CaseIterable, Identifiable {
  case today
  case sleep
  case sport
  case indicators

  var id: String { rawValue }

  var title: String {
    switch self {
    case .today: "Aujourd'hui"
    case .sleep: "Sommeil"
    case .sport: "Sport"
    case .indicators: "Indicateurs"
    }
  }

  var systemImage: String {
    switch self {
    case .today: "house"
    case .sleep: "moon"
    case .sport: "figure.run"
    case .indicators: "gauge.with.needle"
    }
  }
}

/// Floating glass tab bar + the activity button (red play; elapsed time while a session runs).
struct FormeTabBar: View {
  @Binding var selection: GooseAppTab
  @ObservedObject var sport: SportController
  /// set while today's session is on screen: the button becomes "Démarrer" and pulses
  var planned: PlannedStart?
  let onStart: () -> Void
  @State private var pulse = false

  private var running: Bool { sport.state == "active" || sport.state == "ending" }

  var body: some View {
    HStack(spacing: 12) {
      HStack(spacing: 0) {
        ForEach(GooseAppTab.allCases) { tab in
          Button {
            selection = tab
          } label: {
            VStack(spacing: 2) {
              Image(systemName: tab.systemImage)
                .font(.system(size: 18, weight: selection == tab ? .semibold : .regular))
                .symbolVariant(selection == tab ? .fill : .none)
                .frame(height: 22)
              Text(tab.title)
                .font(Forme.sans(10, selection == tab ? .bold : .semibold, relativeTo: .caption2))
                .lineLimit(1)
                .minimumScaleFactor(0.75)
            }
            .foregroundStyle(Forme.ink)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background {
              if selection == tab { Capsule().fill(Forme.selection).padding(.vertical, 0) }
            }
            .contentShape(Capsule())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(tab.title)
          .accessibilityAddTraits(selection == tab ? .isSelected : [])
        }
      }
      .padding(5)
      .frame(height: 64)
      .glass(Capsule())
      .animation(.snappy(duration: 0.25), value: selection)

      Button(action: onStart) {
        if let planned, !running {
          // today's session on screen: a wider green "Démarrer" with a breathing halo
          HStack(spacing: 8) {
            Image(systemName: planned.kind == .course ? "figure.run" : "dumbbell.fill").font(.system(size: 17, weight: .bold))
            Text("Démarrer").font(Forme.sans(15, .bold, relativeTo: .subheadline)).lineLimit(1)
          }
          .foregroundStyle(.white)
          .padding(.horizontal, 18)
          .frame(height: 64)
          .background(LinearGradient(colors: [Forme.hex(0x1f8a5c), Forme.hex(0x2fb37c)], startPoint: .topLeading, endPoint: .bottomTrailing), in: Capsule())
          .overlay(Capsule().strokeBorder(.white.opacity(0.35), lineWidth: 1))
          .background(Capsule().stroke(Forme.hex(0x2fb37c).opacity(pulse ? 0 : 0.55), lineWidth: pulse ? 14 : 2).scaleEffect(pulse ? 1.12 : 1))
          .shadow(color: Forme.hex(0x1f8a5c, 0.35), radius: 16, x: 0, y: 12)
          .onAppear {
            pulse = false
            withAnimation(.easeOut(duration: 1.6).repeatForever(autoreverses: false)) { pulse = true }
          }
          .transition(.scale(scale: 0.8).combined(with: .opacity))
        } else {
          ZStack {
            Circle().fill(Forme.strain)
            if running {
              TimelineView(.periodic(from: .now, by: 1)) { ctx in
                VStack(spacing: 0) {
                  Image(systemName: "waveform.path.ecg").font(.system(size: 15, weight: .bold))
                  Text(elapsed(at: ctx.date)).font(Forme.sans(11, .bold, relativeTo: .caption2)).monospacedDigit()
                }
              }
            } else {
              Image(systemName: "play.fill").font(.system(size: 21, weight: .bold)).offset(x: 1.5)
            }
          }
          .foregroundStyle(.white)
          .frame(width: 64, height: 64)
          .overlay(Circle().strokeBorder(.white.opacity(0.35), lineWidth: 1))
          .shadow(color: Forme.hex(0xb8262d, 0.30), radius: 16, x: 0, y: 12)
        }
      }
      .buttonStyle(.plain)
      .animation(.snappy(duration: 0.3), value: planned)
      .accessibilityLabel(running ? "Séance en cours" : (planned.map { "Démarrer \($0.title)" } ?? "Démarrer une activité"))
    }
  }

  private func elapsed(at now: Date) -> String {
    let start = (sport.current["start_ts"] as? Int).map { Date(timeIntervalSince1970: TimeInterval($0)) } ?? now
    let s = max(0, Int(now.timeIntervalSince(start)))
    return s >= 3600 ? String(format: "%d:%02d", s / 3600, s / 60 % 60) : String(format: "%d:%02d", s / 60, s % 60)
  }
}

// MARK: - Navigation

enum FormeRoute: Hashable {
  case recovery(String?)
  case sleep(String?)
  case effort(String?)
  case indicators
  case session(String)
  case smartWake
  case trends
  case methods
  case bodyComposition
  case optical
  case strapLab
}

private struct FormeDestinations: ViewModifier {
  private var model: GooseAppModel { GooseAppModel.current }
  @ObservedObject var healthStore: HealthDataStore

  func body(content: Content) -> some View {
    content
      .toolbar(.hidden, for: .tabBar)
      .navigationDestination(for: FormeRoute.self) { route in
        destination(route).toolbar(.hidden, for: .tabBar)
      }
      .navigationDestination(for: HealthRoute.self) { route in
        HealthRouteContentView(route: route, store: healthStore).toolbar(.hidden, for: .tabBar)
      }
  }

  @ViewBuilder private func destination(_ route: FormeRoute) -> some View {
        switch route {
        case .recovery(let k): FormeRecoveryView(labResults: model.labResults, dayKey: k)
        case .sleep(let k): FormeSleepView(labResults: model.labResults, smartWake: model.smartWake, dayKey: k, isRoot: false)
        case .effort(let k): FormeEffortView(labResults: model.labResults, sport: model.sport, dayKey: k, isRoot: false)
        case .indicators: FormeIndicatorsView(labResults: model.labResults, isRoot: false)
        case .session(let id): FormeSessionView(sessionID: id, sport: model.sport)
        case .smartWake: AlarmView(controller: model.smartWake, ble: model.ble)
        case .trends: FormeTrendsView(labResults: model.labResults)
        case .methods: FormeMethodsView()
        case .bodyComposition: FormeBodyCompView(store: .shared)
        case .optical: FormeOpticalView(labResults: model.labResults)
        case .strapLab: FormeStrapLabView(lab: StrapLabController.shared)
        }
  }
}

extension View {
  func formeDestinations(healthStore: HealthDataStore) -> some View { modifier(FormeDestinations(healthStore: healthStore)) }
}

/// The strap erased its Bluetooth bond with the iPhone (12 Dec, strap lab command 15): nothing the
/// app can do alone, iOS keeps the old keys until the strap is forgotten there.
struct PairingLostBanner: View {
  @ObservedObject var ble: GooseBLEClient

  var body: some View {
    if ble.pairingLost {
      FrostCard(radius: 24, padding: 16, spacing: 8) {
        Text("Le bracelet a oublié l'iPhone").font(Forme.sans(16, .semibold, relativeTo: .headline)).foregroundStyle(Forme.ink)
        Text("Réglages → Bluetooth → ⓘ à côté de WHOOP → « Oublier cet appareil », puis reviens ici : iOS proposera de l'appairer à nouveau.")
          .font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.ink2).fixedSize(horizontal: false, vertical: true)
        Button("Ouvrir les Réglages") {
          if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
        }
        .font(Forme.sans(14, .semibold)).foregroundStyle(Forme.blue).buttonStyle(.plain)
      }
      .padding(.horizontal, 16)
      .padding(.top, 8)
      .transition(.move(edge: .top).combined(with: .opacity))
    }
  }
}
