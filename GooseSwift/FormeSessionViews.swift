import SwiftUI

// MARK: - Session detail

/// Level 3 · one session (course, musculation, tennis, autre): effort, pulse with sets / exchanges
/// shaded, zones, exercises and repetitions (strength), detection with one-tap confirmation.
struct FormeSessionView: View {
  let sessionID: String
  @ObservedObject var sport: SportController
  @Environment(\.dismiss) private var dismiss
  @State private var newExerciseFor: [SportSegment]?
  @State private var newExercise = ""
  @State private var confirmDelete = false

  private var session: SportSession? { sport.sessions.first { $0.id == sessionID } }

  var body: some View {
    FormeScroll {
      DetailHeader(title: "Séance", chip: session.map { FF.day($0.start, "EEE d").capitalized })
      if let s = session {
        let kind = SportKind.of(s.type)
        let m = s.metrics
        hero(s, kind).padding(.top, 24)
        if s.status == "ended", kind != .sauna, let end = s.end {
          RPECard(session: s, end: end, sport: sport).padding(.top, 12)
        }
        if kind == .course {
          runSections(s, m)
        } else {
          pulse(s, kind)
        }
        if kind == .musculation { exercises(s) }
        if kind == .tennis { tennis(s) }
        if kind == .sauna { sauna(s) }
        if m["hr"]["zones_min"].arr.count == 5 {
          SectionTitle(title: "Zones cardiaques", subtitle: "D'après ta FC seuil (\(FF.num(m["hr"]["lthr"].d)) bpm), comme le plan")
          ZonesCard(hr: m["hr"]).padding(.top, 12)
        } else if kind != .musculation {
          zones(s)
        }
        if m["physio"].exists, kind != .sauna {
          SectionTitle(title: "Physiologie", subtitle: "Ce que la séance dit de ton cœur et de ta récupération")
          PhysioCard(m: m, running: kind == .course, response: hrResponse(s)).padding(.top, 12)
        }
        // a session you started yourself has a known type: no "detection" to confirm
        if !s.source.contains("manual") { detection(s, kind) }
        TechDetails(subtitle: "Modèle, capteurs et comptage", rows: tech(s)).padding(.top, 32)
        Button(role: .destructive) { confirmDelete = true } label: {
          Label("Supprimer la séance", systemImage: "trash").font(Forme.sans(15, .semibold, relativeTo: .subheadline))
            .frame(maxWidth: .infinity, minHeight: 52)
            .foregroundStyle(Forme.strainInk)
            .background(Forme.strainBg, in: Capsule())
        }
        .buttonStyle(.plain)
        .padding(.top, 24)
      } else {
        FrostCard { Text("Séance introuvable").font(Forme.sans(17, .semibold)).foregroundStyle(Forme.ink) }.padding(.top, 24)
      }
    }
    .formeScreen()
    .onAppear { sport.refresh() }
    .confirmationDialog("Supprimer cette séance ?", isPresented: $confirmDelete, titleVisibility: .visible) {
      Button("Supprimer", role: .destructive) { sport.delete(sessionID); dismiss() }
      Button("Annuler", role: .cancel) {}
    } message: { Text("Elle disparaît de l'historique et du jeu de données. Cette action est définitive.") }
    .alert("Nouvel exercice", isPresented: Binding(get: { newExerciseFor != nil }, set: { if !$0 { newExerciseFor = nil } })) {
      TextField("Nom", text: $newExercise)
      Button("Enregistrer") {
        let name = newExercise.trimmingCharacters(in: .whitespaces)
        if !name.isEmpty { for seg in newExerciseFor ?? [] { sport.annotate("segment", seg.id, "exercise", name) } }
        newExercise = ""; newExerciseFor = nil
      }
      Button("Annuler", role: .cancel) { newExerciseFor = nil }
    }
  }

  // MARK: hero

  private func strain(_ s: SportSession) -> Double? {
    guard s.hrSeries.count >= 3, let rest = s.restHR, let mx = s.maxHR, mx > rest else { return nil }
    var trimp = 0.0
    for p in s.hrSeries {
      let pct = p.1 / mx
      let w: Double = pct >= 0.9 ? 5 : (pct >= 0.8 ? 4 : (pct >= 0.7 ? 3 : (pct >= 0.6 ? 2 : (pct >= 0.5 ? 1 : 0))))
      trimp += w
    }
    return 100 * (1 - exp(-trimp / 250))
  }

  private func statusWord(_ s: SportSession) -> String {
    if s.isValidated { return s.source.contains("manual") ? "Lancée" : "Validée" }
    return s.labelStatus == "pending" ? "À vérifier" : "Détectée"
  }

  private func hero(_ s: SportSession, _ kind: SportKind) -> some View {
    let st = strain(s)
    return AuraCard(family: .effort, radius: 44, padding: 24, height: 300) {
      HStack {
        Text(kind == .course ? (s.indoor ? "Course sur tapis" : "Course à pied") : kind.title).font(Forme.sans(20, .regular, relativeTo: .title3)).tracking(-0.2)
        Spacer()
        VeilPill(text: statusWord(s), ink: Forme.Family.effort.pillInk)
      }
      if kind == .sauna {
        // in a sauna the time spent in the heat is what matters: it takes the effort's place
        let d = saunaDuration(s.durationMin)
        DotNumber(value: d?.value, size: 80, unit: d?.unit, unitSize: 26).padding(.top, 20)
          .accessibilityLabel("Durée \(FF.dur(s.durationMin))")
        Text("\(FF.clock(s.start)) – \(FF.clock(s.end))\(st.map { " · effort \(FF.num($0)) %" } ?? "")")
          .font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.hex(0x1c2426)).padding(.top, 12)
      } else if kind == .course, let km = runKm(s) {
        DotNumber(value: FF.num(km, 2), size: 76, unit: "km", unitSize: 26).padding(.top, 20)
        Text("\(FF.clock(s.start)) – \(FF.clock(s.end)) · \(FF.dur(s.durationMin))").font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.hex(0x1c2426)).padding(.top, 12)
      } else {
        DotNumber(value: st.map { FF.num($0) }, size: 80, unit: st == nil ? nil : "%", unitSize: 26).padding(.top, 20)
        Text("\(FF.clock(s.start)) – \(FF.clock(s.end)) · \(FF.dur(s.durationMin))").font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.hex(0x1c2426)).padding(.top, 12)
      }
      Spacer(minLength: 12)
      VeilPanel {
        HStack(spacing: 8) {
          switch kind {
          case .course:
            let g = s.metrics["gps"]
            MiniStat(label: "Allure", value: pace(g["pace_s_km"].d ?? s.gpsPaceSPerKm), unit: "/km", labelColor: Forme.onBright2)
            MiniStat(label: "Pouls moyen", value: FF.num(s.metrics["hr"]["mean"].d ?? s.hrMean), unit: "bpm", labelColor: Forme.onBright2)
            MiniStat(label: "Effort", value: FF.num(s.metrics["hr"]["effort_pct"].d ?? st), unit: "%", labelColor: Forme.onBright2)
          case .musculation:
            let g = s.exerciseGroups
            let sets = g.reduce(0) { $0 + $1.sets.count }
            MiniStat(label: "Séries", value: "\(sets)", labelColor: Forme.onBright2)
            MiniStat(label: "Répétitions", value: "\(g.reduce(0) { $0 + $1.sets.reduce(0) { $0 + ($1.reps ?? 0) } })", labelColor: Forme.onBright2)
            MiniStat(label: "Repos médian", value: medianRest(s).map { FF.num($0) } ?? "—", unit: "s", labelColor: Forme.onBright2)
          case .tennis:
            MiniStat(label: "Frappes", value: "\(s.strokes ?? 0)", labelColor: Forme.onBright2)
            MiniStat(label: "Échanges", value: "\(s.segments.filter { $0.kind == "exchange" }.count)", labelColor: Forme.onBright2)
            MiniStat(label: "Pouls moyen", value: FF.num(s.hrMean), unit: "bpm", labelColor: Forme.onBright2)
          case .sauna:
            MiniStat(label: "Peau max", value: FF.num(s.skinMaxC, 1), unit: "°C", labelColor: Forme.onBright2)
            MiniStat(label: "Bracelet max", value: FF.num(s.outerMaxC, 1), unit: "°C", labelColor: Forme.onBright2)
            MiniStat(label: "Pouls max", value: FF.num(s.hrMax), unit: "bpm", labelColor: Forme.onBright2)
          case .autre:
            MiniStat(label: "Pouls moyen", value: FF.num(s.hrMean), unit: "bpm", labelColor: Forme.onBright2)
            MiniStat(label: "Pouls max", value: FF.num(s.hrMax), unit: "bpm", labelColor: Forme.onBright2)
            MiniStat(label: "Durée", value: FF.dur(s.durationMin), labelColor: Forme.onBright2)
          }
        }
      }
    }
  }

  /// "14" min, or "1:05" h past an hour
  private func saunaDuration(_ m: Double?) -> (value: String, unit: String)? {
    guard let m, m.isFinite, m > 0 else { return nil }
    let t = Int(m.rounded())
    return t >= 60 ? ("\(t / 60):\(String(format: "%02d", t % 60))", "h") : ("\(t)", "min")
  }

  /// Distance: GPS (plus the estimated start when the GPS came late), else the summary.
  private func runKm(_ s: SportSession) -> Double? {
    let g = s.metrics["gps"]
    return (g["distance_est_m"].d ?? g["distance_m"].d ?? s.gpsDistanceM).map { $0 / 1000 }
  }

  private func pace(_ v: Double?) -> String {
    guard let v, v.isFinite, v > 0 else { return "—" }
    return "\(Int(v) / 60)′\(String(format: "%02d", Int(v) % 60))″"
  }

  private func medianRest(_ s: SportSession) -> Double? {
    let sets = s.segments.filter { $0.kind == "set" && $0.labelStatus != "rejected" }.sorted { $0.start < $1.start }
    let r = zip(sets, sets.dropFirst()).map { $1.start.timeIntervalSince($0.end) }.sorted()
    return r.isEmpty ? nil : r[r.count / 2]
  }

  // MARK: run

  /// How this run followed the planned session (training plan, recent weeks only).
  private func hrResponse(_ s: SportSession) -> J? {
    let r = J(GooseAppModel.current.labResults.raw)["training"]["hr_response"][s.id]
    return r.exists ? r : nil
  }

  private func execution(_ s: SportSession) -> J? {
    let e = J(GooseAppModel.current.labResults.raw)["training"]["executions"][s.id]
    return e.exists ? e : nil
  }

  @ViewBuilder private func runSections(_ s: SportSession, _ m: J) -> some View {
    if !s.indoor, s.status == "ended", s.treadmillCheck == "suspect", s.indoorAnswer == nil {
      TreadmillQuestionCard(session: s, sport: sport).padding(.top, 12)
    }
    if s.indoor {
      SectionTitle(title: "Course sur tapis", subtitle: "Distance et allure de la machine")
      TreadmillCard(session: s, sport: sport).padding(.top, 12)
    }
    if m["route"].arr.count >= 4 {
      SectionTitle(title: "Parcours", subtitle: "Couleur selon l'allure")
      RunRouteCard(route: m["route"].arr).padding(.top, 12)
    }
    if let e = execution(s) {
      SectionTitle(title: "Par rapport au plan", subtitle: e["linked"].b == true ? "Bloc principal de la séance démarrée depuis le plan" : "Bloc principal de la course prévue ce jour-là")
      ExecutionCard(e: e).padding(.top, 12)
    }
    if m["series"]["t"].arr.count >= 3 {
      SectionTitle(title: "Courbes", subtitle: "Allure, pouls, altitude et cadence toutes les 15 s")
      RunChartCard(series: m["series"]).padding(.top, 12)
    } else {
      pulse(s, .course)
    }
    if !m["splits"].arr.isEmpty {
      SectionTitle(title: "Tours", subtitle: "Par kilomètre · le plus rapide en rouge")
      RunSplitsCard(splits: m["splits"].arr).padding(.top, 12)
    }
    if !m["best"].dict.isEmpty {
      SectionTitle(title: "Meilleurs passages", subtitle: "Dans cette séance")
      BestEffortsRow(best: m["best"].dict).padding(.top, 12)
    }
    if m["gps"]["available"].b == true || m["cadence"]["mean_spm"].exists {
      SectionTitle(title: "Chiffres", subtitle: s.indoor ? "Capteurs du bracelet" : "GPS du téléphone et capteurs du bracelet")
      RunNumbersCard(m: m).padding(.top, 12)
    }
    // a run the GPS really followed is never asked; an unclear one keeps the discreet card
    if !s.indoor, s.status == "ended", s.treadmillCheck == "unknown" || s.treadmillCheck == nil, s.indoorAnswer == nil {
      SectionTitle(title: "Sur tapis ?", subtitle: "Les chiffres de la machine remplacent le GPS")
      TreadmillCard(session: s, sport: sport).padding(.top, 12)
    }
  }

  // MARK: pulse

  @ViewBuilder private func pulse(_ s: SportSession, _ kind: SportKind) -> some View {
    SectionTitle(title: "Pouls", subtitle: kind == .musculation ? "Les séries sont grisées" : (kind == .tennis ? "Les échanges sont grisés" : "Pendant la séance"))
    FrostCard(radius: 36, padding: 20, spacing: 12) {
      if s.hrSeries.count >= 2 {
        HRChart(points: s.hrSeries, bands: s.segments.filter { $0.kind == "set" || $0.kind == "exchange" }.map { ($0.start, $0.end) })
          .frame(height: 130)
          .accessibilityLabel("Pouls de la séance, moyenne \(FF.num(s.hrMean)), maximum \(FF.num(s.hrMax))")
        HStack {
          Text(FF.clock(s.hrSeries.first?.0)); Spacer(); Text(FF.clock(s.hrSeries.last?.0))
        }
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
      } else {
        Text("Pas encore de pouls pour cette séance.").font(Forme.sans(15, .regular)).foregroundStyle(Forme.ink2)
      }
      HStack(spacing: 8) {
        MiniStat(label: "Moyen", value: FF.num(s.hrMean), unit: "bpm")
        MiniStat(label: "Max", value: FF.num(s.hrMax), unit: "bpm")
        MiniStat(label: "Mouvements 100 Hz", value: FF.num(s.imuMinutes), unit: "min")
      }
    }
    .padding(.top, 12)
  }

  // MARK: zones

  @ViewBuilder private func zones(_ s: SportSession) -> some View {
    if let mx = s.maxHR, s.hrSeries.count >= 2 {
      let bounds = [0.5, 0.6, 0.7, 0.8, 0.9, 10]
      let mins = (0..<5).map { z in Double(s.hrSeries.filter { $0.1 / mx >= bounds[z] && $0.1 / mx < bounds[z + 1] }.count) }
      let top = max(mins.max() ?? 1, 1)
      let colors = [Forme.hex(0xcfe0f7), Forme.hex(0x9cc3f5), Forme.hex(0xf3a6ae), Forme.hex(0xe0606b), Forme.strainDeep]
      SectionTitle(title: "Zones cardiaques", subtitle: "En % de ta fréquence cardiaque max (\(FF.num(mx)) bpm)")
      FrostCard(radius: 36, padding: 20, spacing: 12) {
        ForEach(0..<5, id: \.self) { i in
          HStack(spacing: 12) {
            Text("Zone \(i + 1)").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink).frame(width: 60, alignment: .leading)
            Track(fraction: mins[i] / top, fill: colors[i], height: 10)
            Text(FF.dur(mins[i])).font(Forme.sans(13, .semibold, relativeTo: .footnote)).monospacedDigit().foregroundStyle(Forme.ink).frame(width: 60, alignment: .trailing)
          }
          .accessibilityElement(children: .combine)
        }
      }
      .padding(.top, 12)
    }
  }

  @ViewBuilder private func tennis(_ s: SportSession) -> some View {
    let ex = s.segments.filter { $0.kind == "exchange" }
    SectionTitle(title: "Frappes", subtitle: "Gestes isolés détectés au poignet")
    HStack(spacing: 12) {
      MetricTile(label: "Frappes", value: "\(s.strokes ?? 0)", note: "Sur toute la séance")
      MetricTile(label: "Par échange", value: ex.isEmpty ? "—" : FF.num(Double(ex.compactMap(\.repsPred).reduce(0, +)) / Double(ex.count), 1), note: "\(ex.count) échanges")
    }
    .padding(.top, 12)
  }

  // MARK: sauna

  @ViewBuilder private func sauna(_ s: SportSession) -> some View {
    SectionTitle(title: "Chaleur", subtitle: "Température de la peau sous le bracelet")
    FrostCard(radius: 36, padding: 20, spacing: 12) {
      if s.skinSeries.count >= 2 {
        HRChart(points: s.skinSeries)
          .frame(height: 110)
          .accessibilityLabel("Température de la peau, maximum \(FF.num(s.skinMaxC, 1)) degrés")
        HStack {
          Text(FF.clock(s.skinSeries.first?.0)); Spacer(); Text(FF.clock(s.skinSeries.last?.0))
        }
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
      }
      HStack(spacing: 8) {
        MiniStat(label: "Peau ≥ 38 °C", value: s.skinAbove38Min.map { "\($0)" } ?? "—", unit: "min")
        MiniStat(label: "Pouls à l'entrée", value: FF.num(s.hrStart), unit: "bpm")
        MiniStat(label: "Pouls max", value: FF.num(s.hrMax), unit: "bpm")
      }
    }
    .padding(.top, 12)
  }

  // MARK: exercises (strength)

  @ViewBuilder private func exercises(_ s: SportSession) -> some View {
    let groups = s.exerciseGroups
    SectionTitle(title: "Exercices", subtitle: "Un nom suivi de « ? » attend ta confirmation")
    if groups.isEmpty {
      FrostCard { Text((s.imuMinutes ?? 0) > 0 ? "Aucune série répétitive trouvée." : "Pas de capteurs 100 Hz sur cette séance.").font(Forme.sans(15, .regular)).foregroundStyle(Forme.ink2) }.padding(.top, 12)
    }
    ForEach(Array(groups.enumerated()), id: \.element.key) { gi, g in
      let guessed = g.sets.allSatisfy { $0.exerciseLabel == nil }
      FrostCard(radius: 36, padding: 20, spacing: 12) {
        HStack(alignment: .center, spacing: 8) {
          Menu {
            if let name = g.name, guessed {
              Button("Oui, \(name)", systemImage: "checkmark") { for set in g.sets { sport.annotate("segment", set.id, "exercise", name) } }
              Divider()
            }
            ForEach(sport.exercises.filter { $0 != g.name }, id: \.self) { e in
              Button(e) { for set in g.sets { sport.annotate("segment", set.id, "exercise", e) } }
            }
            Button("Nouvel exercice…") { newExerciseFor = g.sets }
          } label: {
            HStack(spacing: 4) {
              Text(g.name.map { guessed ? "\($0) ?" : $0 } ?? "Exercice \(gi + 1) ?").font(Forme.sans(18, .semibold, relativeTo: .headline))
              Image(systemName: "chevron.up.chevron.down").font(.system(size: 11, weight: .semibold))
            }
            .foregroundStyle(guessed ? Forme.strainInk : Forme.ink)
          }
          Spacer()
          if guessed, let name = g.name {
            Button { for set in g.sets { sport.annotate("segment", set.id, "exercise", name) } } label: {
              Text("Valider").font(Forme.sans(13, .semibold)).foregroundStyle(Forme.canvas).padding(.horizontal, 14).frame(minHeight: 36).background(Forme.ink, in: Capsule())
            }
            .buttonStyle(.plain)
          } else if !guessed {
            FormePill(text: "Validé")
          }
        }
        Text("\(g.sets.count) × " + g.sets.map { "\($0.reps ?? 0)" }.joined(separator: " / ") + " rép.")
          .font(Forme.sans(13, .semibold, relativeTo: .footnote)).monospacedDigit().foregroundStyle(Forme.muted)
        VStack(spacing: 0) {
          ForEach(Array(g.sets.enumerated()), id: \.element.id) { i, seg in
            if i > 0 { FormeDivider() }
            FormeSetRow(index: i + 1, seg: seg, sport: sport)
          }
        }
      }
      .padding(.top, 12)
    }
  }

  // MARK: detection

  @ViewBuilder private func detection(_ s: SportSession, _ kind: SportKind) -> some View {
    SectionTitle(title: "Détection", subtitle: "Type reconnu par l'app, à confirmer d'un geste")
    FrostCard(radius: 36, padding: 20, spacing: 12) {
      ForEach(SportKind.allCases) { k in
        HStack(spacing: 12) {
          Text(k.title).font(Forme.sans(14, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink).frame(width: 100, alignment: .leading)
          Track(fraction: s.probs[k.rawValue] ?? 0, fill: k == kind ? Forme.strain : Forme.dotOff, height: 8)
          Text("\(Int(((s.probs[k.rawValue] ?? 0) * 100).rounded())) %").font(Forme.sans(12, .semibold, relativeTo: .caption)).monospacedDigit().foregroundStyle(Forme.muted).frame(width: 40, alignment: .trailing)
        }
        .accessibilityElement(children: .combine)
      }
      HStack(spacing: 10) {
        Button { sport.annotate("session", s.id, "confirm") } label: {
          Text(s.isValidated ? "Validée" : "Oui, \(kind.title.lowercased())").font(Forme.sans(15, .semibold))
            .foregroundStyle(Forme.canvas).frame(maxWidth: .infinity, minHeight: 48).background(s.isValidated ? Forme.green : Forme.ink, in: Capsule())
        }
        .buttonStyle(.plain)
        .disabled(s.isValidated)
        Menu {
          ForEach(SportKind.allCases.filter { $0 != kind }) { k in Button(k.title) { sport.annotate("session", s.id, "type", k.rawValue) } }
          Button("Pas une séance") { sport.annotate("session", s.id, "reject") }
        } label: {
          Text("Corriger le type").font(Forme.sans(15, .semibold)).foregroundStyle(Forme.ink).frame(maxWidth: .infinity, minHeight: 48).background(Forme.sunken, in: Capsule())
        }
      }
      .padding(.top, 4)
    }
    .padding(.top, 12)
  }

  private func tech(_ s: SportSession) -> [(String, String, String)] {
    [
      ("Modèle", "Version qui a classé la séance", s.modelVersion ?? "—"),
      ("Confiance", "Probabilité du type retenu", s.confidence.map { "\(Int(($0 * 100).rounded())) %" } ?? "—"),
      ("Origine", "Détection automatique ou départ manuel", s.source.contains("manual") ? "Manuelle" : "Automatique"),
      ("Mouvements 100 Hz", "Minutes d'accéléromètre et gyroscope reçues", s.imuMinutes.map { "\(FF.num($0, 1)) min" } ?? "—"),
      ("Pouls de repos · max", "Référence des zones", "\(FF.num(s.restHR)) · \(FF.num(s.maxHR)) bpm"),
      ("Séries détectées", "Mouvements répétitifs nommés", "\(s.sets ?? 0)"),
    ]
  }
}

/// One strength set: reps − / +, validation, concentric / eccentric / pause.
struct FormeSetRow: View {
  let index: Int
  let seg: SportSegment
  @ObservedObject var sport: SportController
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack(spacing: 12) {
        VStack(alignment: .leading, spacing: 1) {
          Text("Série \(index)").font(Forme.sans(14, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
          Text("\(FF.clock(seg.start)) · \(Int(seg.end.timeIntervalSince(seg.start))) s").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        }
        Spacer()
        Button { sport.annotate("segment", seg.id, "reps", "\(max(0, (seg.reps ?? 0) - 1))") } label: {
          Image(systemName: "minus").font(.system(size: 14, weight: .bold)).frame(width: 36, height: 36).background(Forme.sunken, in: Circle())
        }
        .buttonStyle(.plain).accessibilityLabel("Une répétition de moins")
        Text("\(seg.reps ?? 0)").font(Forme.sans(22, .semibold, relativeTo: .title3)).monospacedDigit().frame(minWidth: 34)
        Button { sport.annotate("segment", seg.id, "reps", "\((seg.reps ?? 0) + 1)") } label: {
          Image(systemName: "plus").font(.system(size: 14, weight: .bold)).frame(width: 36, height: 36).background(Forme.sunken, in: Circle())
        }
        .buttonStyle(.plain).accessibilityLabel("Une répétition de plus")
        Button { sport.annotate("segment", seg.id, seg.isValidated ? "reject" : "confirm") } label: {
          Image(systemName: seg.isValidated ? "checkmark.circle.fill" : "checkmark.circle").font(.system(size: 26, weight: .regular))
            .foregroundStyle(seg.isValidated ? Forme.green : Forme.muted).frame(width: 44, height: 44)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(seg.isValidated ? "Série validée, toucher pour l'écarter" : "Valider la série")
      }
      .foregroundStyle(Forme.ink)
      if let up = seg.upS, let down = seg.downS {
        let concUp = seg.concentric == "up"
        let c = concUp ? up : down, e = concUp ? down : up, h = seg.holdS ?? 0
        HStack(spacing: 8) {
          SegmentBar(parts: [(c, Forme.strain), (e, Forme.hex(0xf3a6ae)), (max(h, 0.05), Forme.dotOff)], height: 6)
          Menu {
            Button("Concentrique en montée") { sport.annotate("segment", seg.id, "concentric", "up") }
            Button("Concentrique en descente") { sport.annotate("segment", seg.id, "concentric", "down") }
          } label: {
            Text("\(FF.num(c, 1)) · \(FF.num(e, 1)) · \(FF.num(h, 1)) s").font(Forme.sans(12, .medium, relativeTo: .caption)).monospacedDigit().foregroundStyle(Forme.muted)
          }
        }
        .accessibilityLabel("Concentrique \(FF.num(c, 1)) s, excentrique \(FF.num(e, 1)) s, pause \(FF.num(h, 1)) s")
      }
    }
    .padding(.vertical, 12)
  }
}

/// Pulse line with shaded bands (sets / exchanges).
struct HRChart: View {
  let points: [(Date, Double)]
  var bands: [(Date, Date)] = []
  var body: some View {
    GeometryReader { g in
      let w = g.size.width, h = g.size.height
      let t0 = points.first?.0.timeIntervalSince1970 ?? 0
      let t1 = max(points.last?.0.timeIntervalSince1970 ?? 1, t0 + 1)
      let lo = (points.map(\.1).min() ?? 50) - 5, hi = (points.map(\.1).max() ?? 150) + 5
      let x: (Date) -> CGFloat = { CGFloat(($0.timeIntervalSince1970 - t0) / (t1 - t0)) * w }
      let y: (Double) -> CGFloat = { h - CGFloat(($0 - lo) / max(hi - lo, 1)) * h }
      ZStack(alignment: .topLeading) {
        ForEach(Array(bands.enumerated()), id: \.offset) { _, b in
          RoundedRectangle(cornerRadius: 6).fill(Forme.sunken).frame(width: max(3, x(b.1) - x(b.0)), height: h).offset(x: x(b.0))
        }
        Path { p in
          for (i, pt) in points.enumerated() {
            let c = CGPoint(x: x(pt.0), y: y(pt.1))
            if i == 0 { p.move(to: c) } else { p.addLine(to: c) }
          }
        }
        .stroke(Forme.strain, style: StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round))
        if let peak = points.max(by: { $0.1 < $1.1 }) {
          Circle().fill(Forme.strain).frame(width: 9, height: 9).overlay(Circle().stroke(.white, lineWidth: 2)).position(x: x(peak.0), y: y(peak.1))
        }
      }
    }
  }
}

// MARK: - Start an activity

/// The red button's sheet: one tap starts a sport session (the same engine as automatic detection,
/// so it lands in Sport). Running also starts the phone's GPS.
struct FormeStartSheet: View {
  @ObservedObject var sport: SportController
  @ObservedObject var tracker: ActivityLocationTracker
  let onStarted: () -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 16) {
      Text("Démarrer une activité").font(Forme.sans(24, .regular, relativeTo: .title2)).foregroundStyle(Forme.ink)
      Text("Pouls et mouvements du bracelet, GPS du téléphone pour la course.").font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.muted)
        .fixedSize(horizontal: false, vertical: true)
      LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
        ForEach(SportKind.allCases) { k in
          Button {
            sport.startManual(k)
            if k == .course { tracker.start(reset: true) }
            UIImpactFeedbackGenerator(style: .medium).impactOccurred()
            onStarted()
          } label: {
            VStack(alignment: .leading, spacing: 10) {
              Image(systemName: k.icon).font(.system(size: 24, weight: .semibold)).foregroundStyle(Forme.strainInk)
                .frame(width: 48, height: 48).background(Forme.strainBg, in: Circle())
              Text(k == .course ? "Course à pied" : k.title).font(Forme.sans(16, .semibold, relativeTo: .headline)).foregroundStyle(Forme.ink)
            }
            .padding(16)
            .frame(maxWidth: .infinity, minHeight: 112, alignment: .leading)
            .background(Forme.inset, in: RoundedRectangle(cornerRadius: 28, style: .continuous))
          }
          .buttonStyle(FormePressStyle())
        }
      }
      Toggle(isOn: $sport.enabled) {
        VStack(alignment: .leading, spacing: 1) {
          Text("Détection automatique").font(Forme.sans(15, .semibold)).foregroundStyle(Forme.ink)
          Text("Course, tennis, musculation reconnus seuls. 3 vibrations au départ ; tape 3 fois le bracelet dans les 10 min pour annuler.").font(Forme.sans(12, .medium)).foregroundStyle(Forme.muted)
        }
      }
      .tint(Forme.ink)
      Spacer(minLength: 0)
    }
    .padding(24)
    .background(FormeGround())
  }
}

// MARK: - Live session

struct FormeLiveSessionView: View {
  @ObservedObject var sport: SportController
  @ObservedObject var ble: GooseBLEClient
  @ObservedObject var tracker: ActivityLocationTracker
  @Environment(\.dismiss) private var dismiss
  @State private var confirmCancel = false
  /// after « Terminer »: 3 minutes standing still (the recovery HRV reads end+60…180 s), the only moment the strap sends its R-R intervals
  /// after a run (heart-rate recovery, recovery HRV and breathing)
  private var recoveryUntil: Date? { sport.recoveryUntil }

  private var kind: SportKind { SportKind.of(sport.current["label_type"] as? String ?? sport.current["guess"] as? String) }
  private var start: Date { (sport.current["start_ts"] as? Int).map { Date(timeIntervalSince1970: TimeInterval($0)) } ?? Date() }
  private var running: Bool { sport.state == "active" || sport.state == "ending" }

  @State private var aboveTargetSince: Date?
  @State private var previousTarget: String?
  @State private var previousSample: Date?

  private func freshHR(_ now: Date) -> Int? {
    guard running || recoveryUntil != nil, ble.connectionState == "ready", let at = ble.liveHeartRateUpdatedAt,
          (0...10).contains(now.timeIntervalSince(at)) else { return nil }
    return ble.liveHeartRateBPM
  }

  @ObservedObject private var guide = SportGuideRunner.shared

  /// The phase of the plan at `date`, from the projection shared with the Live Activity and the voice.
  private func block(at date: Date) -> (label: String, target: String?, ceiling: Double?, key: String, end: Date?, next: String?)? {
    guard running, let p = guide.projection, p.sessionID == (sport.current["id"] as? String) else { return nil }
    switch p.position(at: date) {
    case .before:
      return nil
    case .finished:
      return ("Plan terminé", nil, nil, "end", nil, nil)
    case .phase(let i):
      let ph = p.phases[i]
      let since = date.timeIntervalSince(p.phaseStart(i))
      let next = i + 1 < p.phases.count ? p.phases[i + 1].nextText : "Fin du plan"
      let ceiling = ph.isWork && ph.duration >= 180 && since >= 120 ? ph.hrHi : nil
      return (ph.label, ph.kind == "recovery" ? nil : ph.cue, ceiling, "\(p.sessionID)-\(i)", p.phaseEnd(i), next)
    }
  }

  private func observeHeartRate(_ at: Date?) {
    guard let at, let bpm = freshHR(Date()), let phase = block(at: at),
          let ceiling = phase.ceiling, Double(bpm) > ceiling else {
      aboveTargetSince = nil
      previousSample = nil
      return
    }
    if previousTarget != phase.key || previousSample.map({ !(0...10).contains(at.timeIntervalSince($0)) }) != false {
      aboveTargetSince = at
    }
    previousTarget = phase.key
    previousSample = at
  }

  var body: some View {
    VStack(spacing: 0) {
      HStack {
        Text(running ? (sport.current["label_type"] == nil ? "\(kind.title) probable" : (kind == .course ? "Course à pied" : kind.title)) : "Séance terminée")
          .font(Forme.sans(20, .regular, relativeTo: .title3)).foregroundStyle(Forme.ink)
        Spacer()
        FormePill(text: sport.capturing ? "Mouvements 100 Hz" : "Historique 1 Hz", ink: Forme.strainInk, bg: Forme.strainBg)
      }
      .padding(.top, 28)
      TimelineView(.periodic(from: .now, by: 1)) { ctx in
        Text(running ? elapsed(ctx.date) : "—").font(Forme.dot(84)).monospacedDigit().foregroundStyle(Forme.ink)
          .lineLimit(1).minimumScaleFactor(0.5)
          .frame(maxWidth: .infinity)
          .padding(.top, 28)
          .accessibilityLabel("Durée \(elapsed(ctx.date))")
      }
      LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
        TimelineView(.periodic(from: .now, by: 1)) { ctx in
          let bpm = freshHR(ctx.date)
          MetricTile(label: "Pouls", value: bpm.map(String.init) ?? "—", unit: "bpm",
                     note: bpm == nil ? "En attente du bracelet" : "En direct")
        }
        switch kind {
        case .course:
          MetricTile(label: "Distance", value: FF.num(tracker.distanceMeters / 1000, 2), unit: "km", note: tracker.gpsStatus)
        case .musculation:
          MetricTile(label: "Séries · rép.", value: "\(sport.current["sets_last10"] as? Int ?? 0) · \(sport.current["reps_last10"] as? Int ?? 0)", note: "10 dernières minutes")
        case .tennis:
          MetricTile(label: "Frappes", value: "\(sport.current["strokes_last10"] as? Int ?? 0)", note: "10 dernières minutes")
        case .sauna:
          MetricTile(label: "Température", value: "—", note: "Courbe après la synchro")
        case .autre:
          MetricTile(label: "Type probable", value: SportKind.of(sport.current["guess"] as? String).title, note: (sport.current["guess_p"] as? Double).map { "\(Int($0 * 100)) %" })
        }
      }
      .padding(.top, 28)
      if kind == .course {
        HStack(spacing: 12) {
          MetricTile(label: "Allure", value: tracker.currentPaceSecondsPerKilometer.map { "\(Int($0) / 60)′\(String(format: "%02d", Int($0) % 60))″" } ?? "—", unit: "/km")
          MetricTile(label: "Dénivelé", value: "+\(FF.num(tracker.elevationGainMeters))", unit: "m")
        }
        .padding(.top, 12)
      }
      TimelineView(.periodic(from: .now, by: 1)) { ctx in
        if let phase = block(at: ctx.date) {
          let above = phase.key == previousTarget && phase.ceiling != nil && freshHR(ctx.date) != nil
            && (aboveTargetSince.flatMap { since in previousSample.map { $0.timeIntervalSince(since) >= 30 } } ?? false)
          FrostCard(radius: 28, padding: 16, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
              Text(phase.label).font(Forme.sans(16, .semibold, relativeTo: .callout)).foregroundStyle(Forme.ink)
                .fixedSize(horizontal: false, vertical: true)
              Spacer(minLength: 8)
              if let end = phase.end, end > ctx.date {
                Text(timerInterval: ctx.date...end, countsDown: true)
                  .font(Forme.sans(20, .bold, relativeTo: .title3)).monospacedDigit().foregroundStyle(Forme.ink)
                  .frame(minWidth: 64, alignment: .trailing)
              }
            }
            if let target = phase.target {
              Text("Cible " + target).font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.muted)
            }
            if let next = phase.next {
              Text("À suivre · " + next).font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
                .fixedSize(horizontal: false, vertical: true)
            }
            if above {
              Label("Pouls au-dessus de la cible depuis 30 s : relâche un peu si l’effort te paraît élevé.", systemImage: "heart.fill")
                .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.strainInk)
                .fixedSize(horizontal: false, vertical: true)
            }
          }
          .padding(.top, 12)
          .accessibilityElement(children: .combine)
        }
      }
      .onChange(of: ble.liveHeartRateUpdatedAt) { _, at in observeHeartRate(at) }
      Spacer(minLength: 24)
      if running {
        Button {
          let gps: [String: Double]? = kind == .course && tracker.distanceMeters > 0 ? [
            "distance_m": tracker.distanceMeters,
            "pace_s_per_km": tracker.distanceMeters > 0 ? Date().timeIntervalSince(start) / (tracker.distanceMeters / 1000) : 0,
            "elevation_gain_m": tracker.elevationGainMeters,
          ] : nil
          tracker.stop()
          sport.stopManual(gps: gps)
          UINotificationFeedbackGenerator().notificationOccurred(.success)
        } label: {
          Label("Terminer la séance", systemImage: "stop.fill").font(Forme.sans(17, .semibold))
            .foregroundStyle(.white).frame(maxWidth: .infinity, minHeight: 56).background(Forme.strain, in: Capsule())
        }
        .buttonStyle(.plain)
        Button("Annuler la séance") { confirmCancel = true }
          .font(Forme.sans(15, .semibold)).foregroundStyle(Forme.muted).frame(minHeight: 44).padding(.top, 6)
      } else if let until = recoveryUntil {
        TimelineView(.periodic(from: .now, by: 1)) { ctx in
          FrostCard(radius: 28, padding: 18, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
              Text("Mesure de récupération").font(Forme.sans(16, .semibold, relativeTo: .callout)).foregroundStyle(Forme.ink)
              Spacer()
              if until > ctx.date {
                Text(timerInterval: ctx.date...until, countsDown: true).font(Forme.sans(20, .bold, relativeTo: .title3)).monospacedDigit().foregroundStyle(Forme.ink)
              }
            }
            Text("Reste immobile, debout ou assis : le bracelet n'envoie les intervalles entre battements qu'au repos. Ils donnent ta récupération cardiaque, ta VFC de récupération et ta respiration.")
              .font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
            if let bpm = freshHR(ctx.date) ?? ble.liveHeartRateBPM {
              Text("Pouls \(bpm) bpm").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink2)
            }
          }
        }
        .task(id: until) {
          try? await Task.sleep(for: .seconds(max(0, until.timeIntervalSinceNow)))
          guard recoveryUntil == until else { return }
          UINotificationFeedbackGenerator().notificationOccurred(.success)
          sport.endRecoveryIfDue()
          dismiss()
        }
        Button("Passer la mesure") { sport.setRecovery(nil); dismiss() }
          .font(Forme.sans(15, .semibold)).foregroundStyle(Forme.muted).frame(minHeight: 44).padding(.top, 6)
      } else {
        Button("Fermer") { dismiss() }.font(Forme.sans(17, .semibold)).foregroundStyle(Forme.canvas).frame(maxWidth: .infinity, minHeight: 56).background(Forme.ink, in: Capsule()).buttonStyle(.plain)
      }
    }
    .padding(.horizontal, 24)
    .padding(.bottom, 16)
    .background(FormeGround())
    .confirmationDialog("Annuler cette séance ?", isPresented: $confirmCancel, titleVisibility: .visible) {
      Button("Supprimer la séance", role: .destructive) {
        if let id = sport.current["id"] as? String { sport.delete(id) }
        tracker.stop()
        dismiss()
      }
      Button("Continuer la séance", role: .cancel) {}
    } message: { Text("Elle ne sera pas enregistrée.") }
  }

  private func elapsed(_ now: Date) -> String {
    let s = max(0, Int(now.timeIntervalSince(start)))
    return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%02d:%02d", s / 60, s % 60)
  }
}

// MARK: - Perceived effort

/// Effort ressenti 0-10. 10 Dec: the card was the label of a system Menu, which restyles and clips
/// a custom label (tinted text, truncated lines, no full width); the 11 values are now plain
/// buttons in the card, a second tap on the chosen value clears it.
struct RPECard: View {
  let session: SportSession
  let end: Date
  @ObservedObject var sport: SportController

  var body: some View {
    FrostCard(radius: 28, padding: 16, spacing: 10) {
      VStack(alignment: .leading, spacing: 3) {
        Text(session.rpe.map { "Effort ressenti · \($0)/10" } ?? "Noter l’effort ressenti")
          .font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
        Group {
          if let rpe = session.rpe {
            let minutes = max(0, end.timeIntervalSince(session.start) / 60)
            Text("Charge perçue \(FF.num(Double(rpe) * minutes)) · note × \(FF.num(minutes)) min")
          } else {
            Text("0 repos · 5 difficile · 10 maximal · ajuste le plan du lendemain")
          }
        }
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        .fixedSize(horizontal: false, vertical: true)
      }
      .frame(maxWidth: .infinity, alignment: .leading)
      HStack(spacing: 4) {
        ForEach(0...10, id: \.self) { value in
          let on = session.rpe == value
          Button {
            UISelectionFeedbackGenerator().selectionChanged()
            if on { sport.annotate("session", session.id, "rpe") } else { sport.annotate("session", session.id, "rpe", String(value)) }
          } label: {
            Text("\(value)")
              .font(Forme.sans(14, on ? .bold : .semibold, relativeTo: .footnote)).monospacedDigit()
              .foregroundStyle(on ? Forme.canvas : Forme.ink)
              .frame(maxWidth: .infinity, minHeight: 34)
              .background(on ? Forme.ink : Forme.sunken, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
          }
          .buttonStyle(.plain)
          .accessibilityLabel("\(value) sur 10")
          .accessibilityAddTraits(on ? .isSelected : [])
        }
      }
    }
  }
}

// MARK: - Treadmill question

/// Asked at once when the GPS barely moved while the cadence and the heart rate said running
/// (sport.rs treadmill_check "suspect", 10 Dec).
struct TreadmillQuestionCard: View {
  let session: SportSession
  @ObservedObject var sport: SportController

  var body: some View {
    FrostCard(radius: 28, padding: 18, spacing: 10) {
      Text("Course sur tapis ?").font(Forme.sans(17, .semibold, relativeTo: .headline)).foregroundStyle(Forme.ink)
      Text(detail).font(Forme.sans(13, .medium, relativeTo: .footnote)).foregroundStyle(Forme.ink2).fixedSize(horizontal: false, vertical: true)
      HStack(spacing: 8) {
        Button { sport.annotate("session", session.id, "indoor", "tapis") } label: {
          Text("Oui, sur tapis").font(Forme.sans(15, .semibold)).foregroundStyle(Forme.canvas)
            .frame(maxWidth: .infinity, minHeight: 44).background(Forme.ink, in: Capsule())
        }
        Button { sport.annotate("session", session.id, "indoor", "dehors") } label: {
          Text("Non, dehors").font(Forme.sans(15, .semibold)).foregroundStyle(Forme.ink)
            .frame(maxWidth: .infinity, minHeight: 44).background(Forme.sunken, in: Capsule())
        }
      }
      .buttonStyle(.plain)
    }
  }

  private var detail: String {
    let m = session.metrics
    var parts: [String] = []
    if let d = m["gps"]["distance_m"].d { parts.append("le GPS n'a avancé que de \(FF.num(d)) m") }
    if let c = m["cadence"]["mean_spm"].d ?? session.cadence { parts.append("cadence \(FF.num(c)) pas/min") }
    if let h = m["hr"]["mean"].d ?? session.hrMean { parts.append("pouls moyen \(FF.num(h)) bpm") }
    let facts = parts.isEmpty ? "" : " (" + parts.joined(separator: ", ") + ")"
    return "Tu courais presque sur place\(facts). Sur tapis, la distance et l'allure viennent de la machine ; ajoute ensuite la photo de son écran."
  }
}
