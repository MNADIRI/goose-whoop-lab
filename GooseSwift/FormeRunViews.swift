import MapKit
import SwiftUI

// Session detail blocks fed by summary.metrics (Rust/core/src/sport/metrics.rs): the route, one chart
// with a metric picker, 1 km splits, the numbers of the run, zones from the threshold heart rate,
// physiology and how the run followed the planned session.

// MARK: - Route

struct RunRouteCard: View {
  let route: [J]
  @State private var full = false

  private struct Run: Identifiable {
    let id: Int
    let coords: [CLLocationCoordinate2D]
    let color: Color
  }

  /// Consecutive points of the same pace third make one coloured polyline (fast red, steady blue, easy green).
  private var runs: [Run] {
    let paces = route.compactMap { $0[2].d }.sorted()
    guard paces.count >= 3 else {
      return [Run(id: 0, coords: route.compactMap(coord), color: Forme.strain)]
    }
    let (q1, q2) = (paces[paces.count / 3], paces[2 * paces.count / 3])
    let color: (Double?) -> Color = { p in
      guard let p else { return Forme.muted }
      return p <= q1 ? Forme.strain : (p <= q2 ? Forme.blue : Forme.green)
    }
    var out: [Run] = []
    var cur: [CLLocationCoordinate2D] = []
    var curColor: Color?
    for pt in route {
      guard let c = coord(pt) else { continue }
      let col = color(pt[2].d)
      if let cc = curColor, cc != col {
        cur.append(c)
        out.append(Run(id: out.count, coords: cur, color: cc))
        cur = [c]
      } else {
        cur.append(c)
      }
      curColor = col
    }
    if cur.count > 1, let cc = curColor { out.append(Run(id: out.count, coords: cur, color: cc)) }
    return out
  }

  private func coord(_ p: J) -> CLLocationCoordinate2D? {
    guard let la = p[0].d, let lo = p[1].d else { return nil }
    return CLLocationCoordinate2D(latitude: la, longitude: lo)
  }

  private func map(interactive: Bool) -> some View {
    let all = route.compactMap(coord)
    return Map(initialPosition: .automatic, interactionModes: interactive ? [.pan, .zoom] : []) {
      ForEach(runs) { r in
        MapPolyline(coordinates: r.coords).stroke(r.color, style: StrokeStyle(lineWidth: 4.5, lineCap: .round, lineJoin: .round))
      }
      if let a = all.first { Annotation("Départ", coordinate: a) { Circle().fill(Forme.green).frame(width: 12, height: 12).overlay(Circle().stroke(.white, lineWidth: 2)) } }
      if let b = all.last { Annotation("Arrivée", coordinate: b) { Circle().fill(Forme.ink).frame(width: 12, height: 12).overlay(Circle().stroke(.white, lineWidth: 2)) } }
    }
    .mapStyle(.standard(elevation: .flat, pointsOfInterest: .excludingAll))
  }

  var body: some View {
    FrostCard(radius: 36, padding: 8, spacing: 8) {
      // fixed in the page (the page scrolls); a tap opens it full screen to pan and zoom
      map(interactive: false)
        .frame(height: 250)
        .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
        .overlay(alignment: .topTrailing) {
          Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(Forme.ink)
            .frame(width: 34, height: 34).glass(Circle()).padding(10)
        }
        .contentShape(Rectangle())
        .onTapGesture { full = true }
        .accessibilityAddTraits(.isButton)
        .accessibilityHint("Ouvre la carte en plein écran")
      HStack(spacing: 14) {
        legend(Forme.strain, "Plus rapide")
        legend(Forme.blue, "Régulier")
        legend(Forme.green, "Plus lent")
      }
      .padding(.horizontal, 12).padding(.bottom, 6)
    }
    .accessibilityLabel("Carte du parcours")
    .fullScreenCover(isPresented: $full) {
      map(interactive: true)
        .ignoresSafeArea()
        .overlay(alignment: .topTrailing) {
          Button { full = false } label: {
            Image(systemName: "xmark").font(.system(size: 16, weight: .semibold)).foregroundStyle(Forme.ink).frame(width: 44, height: 44).glass(Circle())
          }
          .buttonStyle(.plain).padding(16)
          .accessibilityLabel("Fermer la carte")
        }
    }
  }

  private func legend(_ c: Color, _ t: String) -> some View {
    HStack(spacing: 5) {
      Capsule().fill(c).frame(width: 14, height: 5)
      Text(t).font(Forme.sans(11, .semibold, relativeTo: .caption2)).foregroundStyle(Forme.muted)
    }
  }
}

// MARK: - Chart with a metric picker

struct RunChartCard: View {
  let series: J
  var showsPace = true
  @State private var metric = "pace"

  private struct Choice { let id: String; let title: String; let unit: String; let color: Color; let invert: Bool }
  private var choices: [Choice] {
    var c: [Choice] = []
    if showsPace, series["pace"].arr.contains(where: { $0.d != nil }) { c.append(Choice(id: "pace", title: "Allure", unit: "/km", color: Forme.strain, invert: true)) }
    c.append(Choice(id: "hr", title: "FC", unit: "bpm", color: Forme.strainDeep, invert: false))
    if series["alt"].arr.contains(where: { $0.d != nil }) { c.append(Choice(id: "alt", title: "Altitude", unit: "m", color: Forme.blue, invert: false)) }
    if series["cad"].arr.contains(where: { $0.d != nil }) { c.append(Choice(id: "cad", title: "Cadence", unit: "pas/min", color: Forme.green, invert: false)) }
    return c
  }

  var body: some View {
    let cs = choices
    let sel = cs.first { $0.id == metric } ?? cs.first
    let t = series["t"].arr.compactMap(\.d)
    let raw = series[sel?.id ?? "hr"].arr.map(\.d)
    let pts: [(Double, Double)] = zip(t, raw).compactMap { a, b in b.map { (a, $0) } }
    let vals = pts.map(\.1)
    FrostCard(radius: 36, padding: 18, spacing: 12) {
      HStack(spacing: 0) {
        ForEach(cs, id: \.id) { c in
          Button { withAnimation(.snappy(duration: 0.2)) { metric = c.id } } label: {
            Text(c.title).font(Forme.sans(13, .bold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
              .frame(maxWidth: .infinity, minHeight: 34)
              .background(sel?.id == c.id ? Forme.selection : .clear, in: Capsule())
          }
          .buttonStyle(.plain)
          .accessibilityAddTraits(sel?.id == c.id ? .isSelected : [])
        }
      }
      .padding(3)
      .background(Forme.sunken.opacity(0.6), in: Capsule())
      if pts.count >= 3, let sel {
        HStack(alignment: .firstTextBaseline) {
          stat("Moy.", vals.reduce(0, +) / Double(vals.count), sel)
          Spacer()
          stat(sel.invert ? "Plus rapide" : "Max", sel.invert ? vals.min()! : vals.max()!, sel)
          Spacer()
          stat(sel.invert ? "Plus lent" : "Min", sel.invert ? vals.max()! : vals.min()!, sel)
        }
        LineSeries(points: pts, color: sel.color, invert: sel.invert).frame(height: 140)
        HStack {
          Text(FF.clock(t.first)); Spacer(); Text(FF.clock(t.last))
        }
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
      } else {
        Text("Pas assez de données pour ce graphique.").font(Forme.sans(14, .regular)).foregroundStyle(Forme.ink2)
      }
    }
  }

  private func format(_ v: Double, _ c: Choice) -> String { c.id == "pace" ? TF.pace(v) : FF.num(v) }

  private func stat(_ label: String, _ v: Double, _ c: Choice) -> some View {
    VStack(alignment: .leading, spacing: 1) {
      Text(label).font(Forme.sans(11, .semibold, relativeTo: .caption2)).foregroundStyle(Forme.muted)
      HStack(alignment: .firstTextBaseline, spacing: 3) {
        Text(format(v, c)).font(Forme.sans(17, .semibold, relativeTo: .headline)).monospacedDigit().foregroundStyle(Forme.ink)
        Text(c.unit).font(Forme.sans(11, .semibold, relativeTo: .caption2)).foregroundStyle(Forme.muted)
      }
    }
  }
}

/// Smoothed line with a soft fill; `invert` draws low values high (pace: faster = higher).
struct LineSeries: View {
  let points: [(Double, Double)]
  var color: Color = Forme.strain
  var invert = false
  var body: some View {
    GeometryReader { g in
      let w = g.size.width, h = g.size.height
      let t0 = points.first?.0 ?? 0, t1 = max(points.last?.0 ?? 1, t0 + 1)
      let vs = points.map(\.1)
      let lo = vs.min() ?? 0, hi = vs.max() ?? 1, span = max(hi - lo, 1e-6)
      let x: (Double) -> CGFloat = { CGFloat(($0 - t0) / (t1 - t0)) * w }
      let y: (Double) -> CGFloat = { v in
        let f = CGFloat((v - lo) / span)
        return 6 + (invert ? f : 1 - f) * (h - 12)
      }
      // light smoothing: centred mean of 3
      let sm: [(Double, Double)] = points.indices.map { i in
        let a = max(0, i - 1), b = min(points.count - 1, i + 1)
        return (points[i].0, points[a...b].map(\.1).reduce(0, +) / Double(b - a + 1))
      }
      ZStack {
        Path { p in
          p.move(to: CGPoint(x: x(sm[0].0), y: h))
          for pt in sm { p.addLine(to: CGPoint(x: x(pt.0), y: y(pt.1))) }
          p.addLine(to: CGPoint(x: x(sm.last!.0), y: h))
          p.closeSubpath()
        }
        .fill(LinearGradient(colors: [color.opacity(0.22), color.opacity(0)], startPoint: .top, endPoint: .bottom))
        Path { p in
          for (i, pt) in sm.enumerated() {
            let c = CGPoint(x: x(pt.0), y: y(pt.1))
            if i == 0 { p.move(to: c) } else { p.addLine(to: c) }
          }
        }
        .stroke(color, style: StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round))
      }
    }
    .accessibilityHidden(true)
  }
}

// MARK: - Splits

struct RunSplitsCard: View {
  let splits: [J]
  var body: some View {
    let paces = splits.compactMap { $0["pace"].d }
    let fastest = paces.min()
    let slowest = paces.max() ?? 1
    FrostCard(radius: 36, padding: 18, spacing: 0) {
      HStack {
        Text("Km").frame(width: 34, alignment: .leading)
        Text("Allure").frame(maxWidth: .infinity, alignment: .leading)
        Text("FC").frame(width: 40, alignment: .trailing)
        Text("Cad.").frame(width: 42, alignment: .trailing)
        Text("D+/−").frame(width: 46, alignment: .trailing)
      }
      .font(Forme.sans(11, .bold, relativeTo: .caption2)).foregroundStyle(Forme.muted).padding(.bottom, 8)
      ForEach(Array(splits.enumerated()), id: \.offset) { i, s in
        if i > 0 { FormeDivider() }
        let p = s["pace"].d ?? 0
        HStack(spacing: 6) {
          Text(FF.num(s["km"].d, (s["km"].d ?? 0).truncatingRemainder(dividingBy: 1) == 0 ? 0 : 1)).frame(width: 34, alignment: .leading)
          VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
              Text(TF.pace(p)).foregroundStyle(p == fastest ? Forme.strain : Forme.ink)
              if let g = s["gap"].d, abs(g - p) >= 4 { Text("(\(TF.pace(g)))").font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted) }
            }
            GeometryReader { gr in
              Capsule().fill(p == fastest ? Forme.strain : Forme.sunken)
                .frame(width: max(8, gr.size.width * CGFloat((fastest ?? p) / max(p, 1)) * 0.95))
            }
            .frame(height: 4)
          }
          .frame(maxWidth: .infinity, alignment: .leading)
          Text(FF.num(s["hr"].d)).frame(width: 40, alignment: .trailing)
          Text(FF.num(s["cad"].d)).frame(width: 42, alignment: .trailing)
          Text(s["dz"].d.map { FF.signed($0) } ?? "—").frame(width: 46, alignment: .trailing)
        }
        .font(Forme.sans(14, .semibold, relativeTo: .subheadline)).monospacedDigit().foregroundStyle(Forme.ink)
        .padding(.vertical, 9)
        .accessibilityElement(children: .combine)
      }
      Text("Entre parenthèses : allure ajustée à la pente (Minetti), quand elle diffère.").font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted).padding(.top, 8)
      let _ = slowest
    }
  }
}

// MARK: - Numbers, zones, physiology, records, plan

struct RunNumbersCard: View {
  let m: J
  var body: some View {
    let g = m["gps"], c = m["cadence"]
    FrostCard(radius: 36, padding: 18, spacing: 16) {
      // only what was measured: no empty tile
      let items: [(String, String, String)] = [
        ("En mouvement", (g["moving_s"].d ?? 0) > 0 ? FF.dur((g["moving_s"].d ?? 0) / 60) : nil, ""),
        ("Allure ajustée", g["gap_s_km"].d.map { TF.pace($0) }, "/km"),
        ("Vitesse max", g["max_speed_kmh"].d.map { FF.num($0, 1) }, "km/h"),
        ("Dénivelé +", g["elev_gain_m"].d.map { FF.num($0) }, "m"),
        ("Dénivelé −", g["elev_loss_m"].d.map { FF.num($0) }, "m"),
        ("Altitude", g["alt_min"].d.map { "\(FF.num($0))–\(FF.num(g["alt_max"].d))" }, "m"),
        ("Cadence", c["mean_spm"].d.map { FF.num($0) }, "pas/min"),
        ("Foulée", c["stride_m"].d.map { FF.num($0, 2) }, "m"),
        ("Pas", c["steps"].d.flatMap { $0 > 0 ? FF.num($0) : nil }, ""),
      ].compactMap { l, v, u in v.map { (l, $0, u) } }
      LazyVGrid(columns: [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)], alignment: .leading, spacing: 16) {
        ForEach(Array(items.enumerated()), id: \.offset) { _, it in MiniStat(label: it.0, value: it.1, unit: it.2, size: 18) }
      }
      if let cov = g["coverage_pct"].d, cov < 95, g["distance_est_m"].d != nil {
        Label("GPS actif sur \(FF.num(cov)) % de la séance : le début est estimé avec tes pas et ta foulée.", systemImage: "location.slash")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
      }
    }
  }
}

struct ZonesCard: View {
  let hr: J
  var body: some View {
    let mins = hr["zones_min"].arr.compactMap(\.d)
    let b = hr["zone_bounds"].arr.compactMap(\.d)
    let top = max(mins.max() ?? 1, 1)
    let names = ["Récupération", "Endurance", "Tempo", "Seuil", "VO₂max"]
    let colors = [Forme.hex(0xcfe0f7), Forme.hex(0x9cc3f5), Forme.hex(0xf3a6ae), Forme.hex(0xe0606b), Forme.strainDeep]
    FrostCard(radius: 36, padding: 18, spacing: 12) {
      ForEach(0..<min(5, mins.count), id: \.self) { i in
        HStack(spacing: 10) {
          VStack(alignment: .leading, spacing: 0) {
            Text(names[i]).font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
            Text(range(i, b)).font(Forme.sans(11, .medium, relativeTo: .caption2)).foregroundStyle(Forme.muted)
          }
          .frame(width: 104, alignment: .leading)
          Track(fraction: mins[i] / top, fill: colors[i], height: 10)
          Text(FF.dur(mins[i])).font(Forme.sans(13, .semibold, relativeTo: .footnote)).monospacedDigit().foregroundStyle(Forme.ink).frame(width: 54, alignment: .trailing)
        }
        .accessibilityElement(children: .combine)
      }
    }
  }

  private func range(_ i: Int, _ b: [Double]) -> String {
    guard b.count == 4 else { return "" }
    switch i {
    case 0: return "< \(FF.num(b[0])) bpm"
    case 4: return "≥ \(FF.num(b[3])) bpm"
    default: return "\(FF.num(b[i - 1]))–\(FF.num(b[i] - 1)) bpm"
    }
  }
}

struct PhysioCard: View {
  let m: J
  var running = true
  /// heart rate vs the usual heart rate at the same speed (training.hr_response[id])
  var response: J? = nil
  var body: some View {
    let p = m["physio"]
    var rows: [(String, String, String)] = []
    if running, let r = response, let d = r["delta_bpm"].d {
      rows.append(("Pouls à allure égale", "Écart à ton pouls habituel aux mêmes allures (\(r["ref_runs"].i ?? 0) sorties des 6 semaines précédentes, \(FF.num(r["matched_min"].d)) min comparées) · au-dessus de +5 : fatigue, chaleur ou déshydratation", "\(FF.signed(d, 0)) bpm"))
    }
    if running, let e = p["ef"].d { rows.append(("Efficacité cardiaque", "Mètres par minute pour un battement · monte quand tu progresses", FF.num(e, 2))) }
    if let d = p["decoupling_pct"].d { rows.append(("Découplage cardiaque", "Variation du rapport vitesse/pouls entre les deux moitiés · interprétable surtout à effort et terrain réguliers", "\(FF.num(d, 1)) %")) }
    if let v = p["vdot_est"].d { rows.append(("Niveau de la séance", "VDOT équivalent : allure ajustée ÷ part de ta réserve cardiaque", FF.num(v, 1))) }
    if let a = p["hrr60"].d { rows.append(("Récupération cardiaque", "Baisse du pouls 1 min · 2 min après l'arrêt", "−\(FF.num(a)) · −\(FF.num(p["hrr120"].d)) bpm")) }
    if let r = p["rmssd_recovery"].d {
      let from = (p["rmssd_recovery_from_s"].d ?? 60) / 60
      rows.append(("VFC de récupération", "RMSSD sur 2 min, dès \(FF.num(from, from == from.rounded() ? 0 : 1)) min après l'arrêt : le bracelet n'envoie les intervalles qu'au poignet immobile", "\(FF.num(r)) ms"))
    }
    if running, p["dfa"]["reliable"].b == true, let v = p["dfa"]["vt1_hr"].d {
      let vt2 = p["dfa"]["vt2_hr"].d.map { " · 2e seuil \(FF.num($0)) bpm" } ?? ""
      rows.append(("Seuil aérobie (DFA-α1)", "Pouls où la corrélation des battements (α1) passe sous 0,75, sur \(p["dfa"]["windows_valid"].i ?? 0) fenêtres de 2 min\(vt2) · au-dessous, c'est de l'endurance", "\(FF.num(v)) bpm"))
    } else if running, let a = p["dfa"]["alpha1_mean"].d, (p["dfa"]["windows_valid"].i ?? 0) >= 3 {
      rows.append(("DFA-α1 moyen", "Corrélation des battements sur \(p["dfa"]["windows_valid"].i ?? 0) fenêtres de 2 min · au-dessus de 0,75 : sous le seuil aérobie", FF.num(a, 2)))
    }
    if let r = p["resp_rpm"].d { rows.append(("Respiration", "Estimée par l'arythmie respiratoire du cœur (\(p["resp_windows"].i ?? 0) fenêtres calmes)", "\(FF.num(r)) /min")) }
    if let r = p["resp_recovery_rpm"].d { rows.append(("Respiration de récupération", "Pendant les 2 min immobiles après l'arrêt", "\(FF.num(r)) /min")) }
    if let c = p["rr_coverage_pct"].d {
      let post = p["rr_coverage_recovery_pct"].d.map { " · récupération \(FF.num($0)) %" } ?? ""
      rows.append(("Battements avec leur intervalle", "Part des battements transmis avec leur intervalle R-R pendant l'effort\(post) : le bracelet les retient quand tu bouges", "\(FF.num(c)) %"))
    }
    if let s = p["skin_start"].d { rows.append(("Température cutanée", "Début → maximum de la séance", "\(FF.num(s, 1)) → \(FF.num(p["skin_max"].d, 1)) °C")) }
    if let t = m["hr"]["trimp"].d { rows.append(("Charge (TRIMP)", "Minutes pondérées par l'intensité cardiaque · effort \(FF.num(m["hr"]["effort_pct"].d)) %", FF.num(t))) }
    return FrostCard(radius: 36, padding: 20, spacing: 0) {
      ForEach(Array(rows.enumerated()), id: \.offset) { i, r in
        if i > 0 { FormeDivider() }
        FormeRow(label: r.0, sub: r.1, value: r.2)
      }
    }
  }
}

struct BestEffortsRow: View {
  let best: [String: J]
  var body: some View {
    let order = ["400 m", "1 km", "1 mile", "5 km", "10 km", "Semi"]
    let items = order.compactMap { k in best[k]?.d.map { (k, $0) } }
    ScrollView(.horizontal, showsIndicators: false) {
      HStack(spacing: 8) {
        ForEach(items, id: \.0) { k, v in
          VStack(alignment: .leading, spacing: 2) {
            Text(k).font(Forme.sans(11, .bold, relativeTo: .caption2)).foregroundStyle(Forme.muted)
            Text(TF.time(v)).font(Forme.sans(17, .semibold, relativeTo: .headline)).monospacedDigit().foregroundStyle(Forme.ink)
          }
          .padding(.horizontal, 14).padding(.vertical, 10)
          .background(Forme.surface.opacity(0.7), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
          .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(Forme.rim, lineWidth: 1))
        }
      }
    }
  }
}

/// The planned session of that day and how the run followed it (training_plan.rs `executions`).
struct ExecutionCard: View {
  let e: J
  var body: some View {
    let verdict = e["verdict"].s ?? "partial"
    let (word, ink, bg): (String, Color, Color) = {
      switch verdict {
      case "held": return ("Séance tenue", Forme.posInk, Forme.posBg)
      case "too_fast": return ("Trop rapide", Forme.strainInk, Forme.strainBg)
      case "too_slow": return ("Trop lent", Forme.calmInk, Forme.calmBg)
      default: return ("En partie tenue", Forme.ink2, Forme.sunken)
      }
    }()
    FrostCard(radius: 32, padding: 18, spacing: 12) {
      HStack {
        VStack(alignment: .leading, spacing: 1) {
          Text("Prévu : \(e["session"].s ?? "")").font(Forme.sans(15, .bold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
          Text("Cible \(e["by"].s == "pace" ? "d'allure" : "cardiaque") \(e["target"].s ?? "")").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
        Spacer()
        FormePill(text: word, ink: ink, bg: bg)
      }
      SegmentBar(parts: [(e["fast_pct"].d ?? 0, Forme.strain), (e["in_pct"].d ?? 0, Forme.green), (e["slow_pct"].d ?? 0, Forme.blue)], height: 10)
      HStack {
        Text("\(FF.num(e["in_pct"].d)) % dans la cible").foregroundStyle(Forme.posInk)
        Spacer()
        Text("\(FF.num(e["fast_pct"].d)) % trop vite · \(FF.num(e["slow_pct"].d)) % trop lent").foregroundStyle(Forme.muted)
      }
      .font(Forme.sans(12, .semibold, relativeTo: .caption))
      if (e["planned_work_min"].d ?? 0) > 0 {
        Text("Travail effectué \(FF.num(e["work_min"].d)) min sur \(FF.num(e["planned_work_min"].d)) prévues.").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.ink2)
      }
      if let hr = e["work_hr"].d {
        let band = e["hr_band"].arr.compactMap(\.d)
        let cardio = e["cardio"].s
        let (text, color): (String, Color) = switch cardio {
        case "easy": ("Facile pour le cœur : ton niveau et tes allures montent.", Forme.posInk)
        case "hard": ("Plus coûteux que prévu pour le cœur : la séance de demain en tient compte.", Forme.strainInk)
        case "expected": ("Coût cardiaque conforme à l'allure.", Forme.ink2)
        default: ("", Forme.ink2)
        }
        VStack(alignment: .leading, spacing: 2) {
          Text("Pouls des efforts \(FF.num(hr)) bpm" + (band.count == 2 ? " · attendu \(FF.num(band[0]))–\(FF.num(band[1]))" : ""))
            .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.ink)
          if !text.isEmpty {
            Text(text).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(color).fixedSize(horizontal: false, vertical: true)
          }
        }
      }
    }
  }
}
