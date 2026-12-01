import ActivityKit
import Foundation

/// Live Activity of a Sport session (lock screen and Dynamic Island), shared by the app and the widget
/// extension. Separate from the historical `WorkoutLiveActivityAttributes`. Fields added later must be
/// optional so a card started by an older build still decodes after an update.
struct SportGuideAttributes: ActivityAttributes {
  struct ContentState: Codable, Hashable {
    /// "warmup", "steady", "work", "recovery", "cooldown", "block" (planned phases), "free" (no plan),
    /// "done" (plan finished, still recording), "ended" (session stopped: frozen summary)
    var kind: String
    /// "Allure objectif", "Trot", "Course à pied", "Plan terminé", "Séance terminée"
    var phase: String
    var rep: Int?
    var reps: Int?
    /// countdown of the phase when both are set; the card falls back to the session clock otherwise
    var phaseStart: Date?
    var phaseEnd: Date?
    var sessionStart: Date
    /// frozen duration once the session has ended
    var finalSeconds: TimeInterval?
    /// prescribed target of the phase: "4'15\"–4'25\"/km", "150–160 bpm"
    var target: String?
    /// the main measure: "Allure" 4'18" /km, "Pouls" 156 bpm, "Distance" 5,02 km
    var metricLabel: String?
    var metricValue: String?
    var metricUnit: String?
    /// "in", "fast", "slow" (pace) or "low", "high" (heart rate); nil while stabilising or without a
    /// comparable target
    var metricStatus: String?
    /// at most two short context values: "5,02 km", "156 bpm"
    var secondary: [String]?
    /// what comes next: "Trot · 2 min"
    var next: String?
    /// sensor problem shown instead of a stale value: "GPS indisponible", "Bracelet déconnecté"
    var sensor: String?
  }

  var sessionID: String
  /// SportKind raw value
  var sport: String
  var title: String
  var systemImage: String
}
