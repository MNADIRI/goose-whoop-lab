import Foundation
import SwiftUI

struct PlannedStart: Equatable {
  let kind: SportKind
  let title: String
  let prescription: Data?
}

@MainActor
final class AppRouter: ObservableObject {
  @Published var selectedTab: GooseAppTab = .today
  @Published var todayPath = NavigationPath()
  @Published var sleepPath = NavigationPath()
  @Published var effortPath = NavigationPath()
  /// Today's planned session while it is on screen in Sport: the ▶︎ button starts it directly.
  @Published var plannedStart: PlannedStart?
  /// bumped to bring Sport back to today's session (Today's banner)
  @Published var sportFocus = 0
  /// Indicators tab: Forme routes and the technical HealthRoute pages.
  @Published var healthPath = NavigationPath()
  @Published var morePath: [MoreRoute] = []
  /// Profile, device and settings (the former "More" tab) live in a sheet.
  @Published var showProfile = false
  /// The live session sheet. Kept here, not in a view: the app tears its views down 3 s after going to
  /// the background, and the sheet must still be open when the athlete comes back during a session.
  @Published var liveSessionOpen = false

  func openHealth(_ route: HealthRoute?) {
    showProfile = false
    selectedTab = .indicators
    var p = NavigationPath()
    if let route { p.append(route) }
    healthPath = p
  }

  /// Sport tab on today's session, from anywhere.
  func openSportToday() {
    showProfile = false
    effortPath = NavigationPath()
    selectedTab = .sport
    sportFocus += 1
  }

  func openMore(_ route: MoreRoute?) {
    morePath = route.map { [$0] } ?? []
    showProfile = true
  }

  /// Tapping the selected tab again pops it to its root.
  func popToRoot(_ tab: GooseAppTab) {
    switch tab {
    case .today: todayPath = NavigationPath()
    case .sleep: sleepPath = NavigationPath()
    case .sport: effortPath = NavigationPath()
    case .indicators: healthPath = NavigationPath()
    }
  }

  func reselect(_ tab: GooseAppTab) {
    popToRoot(tab)
  }

  @discardableResult
  func handleDeepLink(_ url: URL) -> Bool {
    if url.scheme == "gooseswift", url.host == "sport" {
      selectedTab = .sport
      // the card of a finished session opens Sport (its detail is in the list)
      let open = ["active", "ending"].contains(GooseAppModel.current.sport.state)
      if url.pathComponents.dropFirst().first == "live", open { liveSessionOpen = true }
      return true
    }
    if url.scheme == "gooseswift", url.host == "more" {
      let routeName = url.pathComponents.dropFirst().first ?? ""
      if routeName.isEmpty {
        openMore(nil)
        return true
      }
      guard let route = MoreRoute(rawValue: routeName) else {
        return false
      }
      openMore(route)
      return true
    }

    guard url.scheme == "gooseswift", url.host == "health" else {
      return false
    }
    let routeName = url.pathComponents.dropFirst().first ?? ""
    if routeName.isEmpty {
      openHealth(nil)
      return true
    }
    guard let route = HealthRoute(rawValue: routeName) else {
      return false
    }
    openHealth(route)
    return true
  }
}
