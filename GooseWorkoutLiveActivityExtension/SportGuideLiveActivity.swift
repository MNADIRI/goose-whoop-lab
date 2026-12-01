import ActivityKit
import SwiftUI
import WidgetKit

// Live Activity of a Sport session: phase and repetition, time left, instruction and measure, then
// what comes next. Read at a glance while moving: large tabular clock, colour always doubled by a
// label and a symbol, at most one main measure and two secondary values.

private enum SG {
  static func sans(_ size: CGFloat, _ weight: String = "SemiBold") -> Font { .custom("Manrope-\(weight)", size: size) }
  static func hex(_ v: UInt32) -> Color {
    Color(red: Double((v >> 16) & 0xff) / 255, green: Double((v >> 8) & 0xff) / 255, blue: Double(v & 0xff) / 255)
  }
  static let background = hex(0x101618)
  static let text = Color.white
  static let muted = hex(0x95a0a1)
  static let work = hex(0xff6b74)
  static let recovery = hex(0xa9c8ff)
  static let easy = hex(0x8fdcb6)
  static let warn = hex(0xffd27a)

  static func tint(_ kind: String) -> Color {
    switch kind {
    case "work": work
    case "recovery": recovery
    case "warmup", "cooldown", "steady", "block": easy
    default: text
    }
  }

  static func icon(_ kind: String, sport: String) -> String {
    switch kind {
    case "work": "bolt.fill"
    case "recovery": "wind"
    case "warmup": "flame"
    case "cooldown": "leaf.fill"
    case "done", "ended": "checkmark.circle.fill"
    default:
      switch sport {
      case "course": "figure.run"
      case "tennis": "figure.tennis"
      case "musculation": "dumbbell.fill"
      case "sauna": "flame.fill"
      default: "figure.mixed.cardio"
      }
    }
  }

  /// (label, symbol, colour) of a verdict: never a colour alone
  static func verdict(_ s: String?) -> (String, String, Color)? {
    switch s {
    case "in": ("Dans la cible", "checkmark", easy)
    case "fast": ("Rapide", "hare.fill", warn)
    case "slow": ("Lent", "tortoise.fill", warn)
    case "high": ("Au-dessus", "arrow.up", warn)
    case "low": ("Sous la cible", "arrow.down", warn)
    default: nil
    }
  }
}

private extension SportGuideAttributes.ContentState {
  var phaseLine: String {
    if let rep, let reps, reps > 1 { return "\(phase) · \(rep)/\(reps)" }
    return phase
  }
}

/// Time left in the phase, the session clock otherwise, a frozen duration once ended.
private struct GuideClock: View {
  let state: SportGuideAttributes.ContentState
  let stale: Bool

  var body: some View {
    if let total = state.finalSeconds {
      Text(Self.format(total))
    } else if !stale, let a = state.phaseStart, let b = state.phaseEnd, b > Date() {
      Text(timerInterval: a...b, countsDown: true)
    } else {
      Text(state.sessionStart, style: .timer)
    }
  }

  static func format(_ s: TimeInterval) -> String {
    let t = max(Int(s.rounded()), 0)
    return t >= 3600 ? String(format: "%d:%02d:%02d", t / 3600, t % 3600 / 60, t % 60) : String(format: "%d:%02d", t / 60, t % 60)
  }
}

private struct GuideLockScreen: View {
  let context: ActivityViewContext<SportGuideAttributes>

  var body: some View {
    let st = context.state
    let stale = context.isStale && st.kind != "ended"
    let tint = SG.tint(st.kind)
    VStack(alignment: .leading, spacing: 8) {
      HStack(alignment: .firstTextBaseline, spacing: 8) {
        Label {
          Text(stale ? "Mise à jour en attente" : st.phaseLine.uppercased())
            .font(SG.sans(14, "Bold")).tracking(0.6).lineLimit(1).minimumScaleFactor(0.7)
        } icon: {
          Image(systemName: SG.icon(st.kind, sport: context.attributes.sport)).font(.system(size: 13, weight: .bold))
        }
        .foregroundStyle(stale ? SG.muted : tint)
        Spacer(minLength: 6)
        GuideClock(state: st, stale: stale)
          .font(SG.sans(36, "Bold")).monospacedDigit()
          .foregroundStyle(SG.text)
          .lineLimit(1).minimumScaleFactor(0.6)
          .frame(maxWidth: 140, alignment: .trailing)
      }
      if !stale {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
          if let label = st.metricLabel {
            Text(label).font(SG.sans(13, "SemiBold")).foregroundStyle(SG.muted)
            Text(st.metricValue ?? "—").font(SG.sans(20, "Bold")).monospacedDigit().foregroundStyle(SG.text)
            if let unit = st.metricUnit, st.metricValue != nil { Text(unit).font(SG.sans(12, "SemiBold")).foregroundStyle(SG.muted) }
          }
          Spacer(minLength: 4)
          if let v = SG.verdict(st.metricStatus) {
            Label(v.0, systemImage: v.1).font(SG.sans(12, "Bold")).foregroundStyle(v.2).lineLimit(1)
          } else if let target = st.target {
            Text("Cible \(target)").font(SG.sans(12, "SemiBold")).foregroundStyle(SG.muted).lineLimit(1).minimumScaleFactor(0.8)
          }
        }
        if SG.verdict(st.metricStatus) != nil, let target = st.target {
          Text("Cible \(target)").font(SG.sans(12, "SemiBold")).foregroundStyle(SG.muted).lineLimit(1)
        }
      }
      HStack(spacing: 8) {
        if let sensor = st.sensor, st.kind != "ended" {
          Label(sensor, systemImage: "exclamationmark.triangle.fill").foregroundStyle(SG.warn)
        } else if let next = st.next, !stale {
          Text("À suivre · \(next)").foregroundStyle(SG.muted)
        } else {
          Text(context.attributes.title).foregroundStyle(SG.muted)
        }
        Spacer(minLength: 4)
        if let sec = st.secondary, !sec.isEmpty {
          Text(sec.joined(separator: " · ")).monospacedDigit().foregroundStyle(SG.text.opacity(0.85))
        }
      }
      .font(SG.sans(12, "SemiBold")).lineLimit(1)
    }
    .padding(.horizontal, 16)
    .padding(.vertical, 14)
    .accessibilityElement(children: .combine)
    .accessibilityLabel(accessibility(st, stale: stale))
  }

  private func accessibility(_ st: SportGuideAttributes.ContentState, stale: Bool) -> String {
    var parts = [stale ? "Mise à jour en attente" : st.phaseLine]
    if let t = st.target { parts.append("cible \(t)") }
    if let l = st.metricLabel, let v = st.metricValue { parts.append("\(l) \(v) \(st.metricUnit ?? "")") }
    if let v = SG.verdict(st.metricStatus) { parts.append(v.0) }
    if let n = st.next { parts.append("à suivre \(n)") }
    return parts.joined(separator: ", ")
  }
}

struct SportGuideLiveActivityWidget: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: SportGuideAttributes.self) { context in
      GuideLockScreen(context: context)
        .activityBackgroundTint(SG.background)
        .activitySystemActionForegroundColor(.white)
        .widgetURL(URL(string: "gooseswift://sport/live"))
    } dynamicIsland: { context in
      let st = context.state
      let stale = context.isStale && st.kind != "ended"
      return DynamicIsland {
        DynamicIslandExpandedRegion(.leading) {
          Label {
            Text(stale ? "En attente" : st.phaseLine).font(SG.sans(14, "Bold")).lineLimit(1).minimumScaleFactor(0.7)
          } icon: {
            Image(systemName: SG.icon(st.kind, sport: context.attributes.sport))
          }
          .foregroundStyle(SG.tint(st.kind))
          .padding(.leading, 4)
        }
        DynamicIslandExpandedRegion(.trailing) {
          GuideClock(state: st, stale: stale)
            .font(SG.sans(22, "Bold")).monospacedDigit().foregroundStyle(SG.text)
            .frame(maxWidth: 96, alignment: .trailing)
            .padding(.trailing, 4)
        }
        DynamicIslandExpandedRegion(.bottom) {
          VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
              if let label = st.metricLabel, !stale {
                Text(label).foregroundStyle(SG.muted)
                Text([st.metricValue ?? "—", st.metricValue == nil ? nil : st.metricUnit].compactMap { $0 }.joined(separator: " "))
                  .monospacedDigit().foregroundStyle(SG.text)
              }
              Spacer(minLength: 4)
              if let v = SG.verdict(st.metricStatus), !stale {
                Label(v.0, systemImage: v.1).foregroundStyle(v.2)
              } else if let t = st.target, !stale {
                Text("Cible \(t)").foregroundStyle(SG.muted)
              }
            }
            .font(SG.sans(14, "Bold"))
            if let sensor = st.sensor, st.kind != "ended" {
              Label(sensor, systemImage: "exclamationmark.triangle.fill").font(SG.sans(12, "SemiBold")).foregroundStyle(SG.warn)
            } else if let next = st.next, !stale {
              Text("À suivre · \(next)").font(SG.sans(12, "SemiBold")).foregroundStyle(SG.muted)
            }
          }
          .lineLimit(1)
          .padding(.horizontal, 4)
        }
      } compactLeading: {
        Image(systemName: SG.icon(st.kind, sport: context.attributes.sport)).foregroundStyle(SG.tint(st.kind))
      } compactTrailing: {
        GuideClock(state: st, stale: stale)
          .font(SG.sans(14, "Bold")).monospacedDigit().foregroundStyle(SG.text)
          .frame(maxWidth: 58)
      } minimal: {
        Image(systemName: SG.icon(st.kind, sport: context.attributes.sport)).foregroundStyle(SG.tint(st.kind))
          .accessibilityLabel(st.phaseLine)
      }
      .widgetURL(URL(string: "gooseswift://sport/live"))
    }
  }
}
