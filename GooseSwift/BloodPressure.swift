import SwiftUI

/// Blood-pressure trend from the night pulse wave (Rust/core/src/blood_pressure.rs): a relative
/// index vs the previous nights, in mmHg once three cuff readings are paired with measured nights.
@MainActor
final class BloodPressureStore: ObservableObject {
  static let shared = BloodPressureStore()

  @Published private(set) var trend: [String: Any] = [:]
  private let queue = DispatchQueue(label: "blood_pressure", qos: .utility)

  func refresh() {
    let args: [String: Any] = ["database_path": HealthDataStore.defaultDatabasePath()]
    queue.async { [weak self] in
      let r = try? GooseRustBridge().request(method: "bp.trend", args: args)
      Task { @MainActor in
        if let r { self?.trend = r }
      }
    }
  }

  /// one session of 1 to 3 readings: the Rust side keeps the mean of the last two of three (ESH)
  func add(at date: Date, readings: [CuffReading]) {
    let args: [String: Any] = [
      "database_path": HealthDataStore.defaultDatabasePath(),
      "ts": Int(date.timeIntervalSince1970),
      "local_date": WhoopLabAutoExport.dayKey(date),
      "readings": readings.map { r -> [String: Any] in
        var x: [String: Any] = ["sys": r.sys, "dia": r.dia]
        if let p = r.pulse { x["pulse"] = p }
        return x
      },
    ]
    call("bp.add_cuff", args)
  }

  func delete(_ id: Int) {
    call("bp.delete_cuff", ["database_path": HealthDataStore.defaultDatabasePath(), "id": id])
  }

  private func call(_ method: String, _ args: [String: Any]) {
    queue.async { [weak self] in
      _ = try? GooseRustBridge().request(method: method, args: args)
      Task { @MainActor in self?.refresh() }
    }
  }
}

struct CuffReading {
  var sys: Double
  var dia: Double
  var pulse: Double?
}

struct FormeBloodPressureCard: View {
  @ObservedObject var store: BloodPressureStore
  let dayKey: String
  @State private var adding = false

  var body: some View {
    let t = J(store.trend)
    let nights = t["nights"].arr
    let night = nights.last { $0["date"].s == dayKey }
    let cal = t["calibration"]
    SectionTitle(title: "Tension artérielle", subtitle: "D'après la forme de l'onde de pouls pendant le sommeil · en mmHg dès 3 mesures au brassard")
    FrostCard(radius: 36, padding: 20, spacing: 12) {
      if let night, night["index_sd"].exists {
        if night["sys_mmhg"].exists {
          HStack(alignment: .firstTextBaseline) {
            NumberUnit(value: "\(FF.num(night["sys_mmhg"]["value"].d))/\(FF.num(night["dia_mmhg"]["value"].d))", unit: "mmHg")
            Spacer()
            Text("\(FF.num(night["sys_mmhg"]["low"].d))–\(FF.num(night["sys_mmhg"]["high"].d)) / \(FF.num(night["dia_mmhg"]["low"].d))–\(FF.num(night["dia_mmhg"]["high"].d))")
              .font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.muted).monospacedDigit()
          }
        }
        HStack(alignment: .firstTextBaseline) {
          VStack(alignment: .leading, spacing: 2) {
            Text(levelText(night["level"].s)).font(Forme.sans(15, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink)
            Text("par rapport à tes nuits précédentes").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
          }
          Spacer()
          NumberUnit(value: FF.signed(night["index_sd"].d, 1), unit: "σ", size: 22)
        }
        IndexBars(values: nights.suffix(14).map { $0["index_sd"].d })
          .frame(height: 54)
          .accessibilityLabel("Indice des 14 dernières nuits")
        FormeDivider()
        FormeRow(label: "Retour de l'onde réfléchie", sub: "plus tôt quand les artères sont plus tendues", value: FF.signed(night["z"]["diastolic_delay"].d.map { -$0 }, 1) + " σ")
        FormeRow(label: "Hauteur de l'onde réfléchie", sub: "indice de réflexion", value: FF.signed(night["z"]["reflection_index"].d, 1) + " σ")
        FormeRow(label: "Courbure de la montée", sub: "rapport b/a", value: FF.signed(night["z"]["b_over_a"].d, 1) + " σ")
        if night["adjusted"].b == true {
          Text("Chaque mesure est corrigée du pouls, de la respiration et de la VFC de la nuit : il ne reste que ce qui vient des artères.")
            .font(Forme.sans(12, .regular, relativeTo: .caption)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
        }
      } else {
        Text(emptyText(t, night))
          .font(Forme.sans(14, .regular, relativeTo: .subheadline)).foregroundStyle(Forme.ink2)
      }
      longTerm(t["long_term"])
      FormeDivider()
      cuffSection(t, cal)
    }
    .padding(.top, 12)
    .onAppear { store.refresh() }
    .sheet(isPresented: $adding) {
      CuffEntrySheet { date, readings in store.add(at: date, readings: readings) }
    }
  }

  @ViewBuilder private func cuffSection(_ t: J, _ cal: J) -> some View {
    let paired = cal["paired_nights"].i ?? 0
    let needed = cal["needed"].i ?? 3
    HStack {
      VStack(alignment: .leading, spacing: 2) {
        Text("Mesures au brassard").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
        Text(cal["calibrated"].b == true
             ? "Étalonné sur \(paired) nuits · ±\(FF.num(cal["sys"]["residual_sd"].d)) mmHg"
             : "\(paired)/\(needed) mesures le matin d'une nuit mesurée")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
      }
      Spacer()
      Button { adding = true } label: { Label("Ajouter", systemImage: "plus") }
        .buttonStyle(.bordered)
    }
    ForEach(Array(t["cuff"].arr.prefix(5).enumerated()), id: \.offset) { _, c in
      HStack {
        Text(c["ts"].d.map { FF.day(Date(timeIntervalSince1970: $0), "d MMM HH:mm") } ?? "—")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
        Spacer()
        Text("\(FF.num(c["sys"].d))/\(FF.num(c["dia"].d)) mmHg" + (c["pulse"].d.map { " · \(FF.num($0)) bpm" } ?? "") + ((c["n_readings"].i ?? 1) > 1 ? " · moy. \(c["n_readings"].i ?? 1)" : ""))
          .font(Forme.sans(13, .semibold, relativeTo: .footnote)).monospacedDigit().foregroundStyle(Forme.ink)
      }
      .contextMenu {
        if let id = c["id"].i {
          Button("Supprimer cette mesure", role: .destructive) { store.delete(id) }
        }
      }
    }
  }

  private func emptyText(_ t: J, _ night: J?) -> String {
    switch night?["quality"].s {
    case "low_perfusion": return "Pouls trop faible au poignet cette nuit (bracelet desserré ou main froide) : nuit écartée."
    case "template_unstable", "few_beats": return "Onde de pouls trop irrégulière cette nuit : nuit écartée."
    default:
      return nights(t).isEmpty || (t["scored_nights"].i ?? 0) == 0
        ? "La tendance démarre après \(t["baseline_min_nights"].i ?? 7) nuits avec une onde de pouls mesurée."
        : "Pas d'onde de pouls exploitable cette nuit."
    }
  }

  private func nights(_ t: J) -> [J] { t["nights"].arr }

  /// the last 4 weeks against the 4 before: where training shows on resting BP
  @ViewBuilder private func longTerm(_ lt: J) -> some View {
    let r = lt["recent_28d"]
    let ch = lt["change"]
    if r["index_nights"].i ?? 0 >= 7, lt["previous_28d"]["index_nights"].i ?? 0 >= 7 || ch["cuff_sys"].exists || ch["resting_hr"].exists {
      FormeDivider()
      Text("Sur 4 semaines").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
      if let d = ch["index_sd"].d {
        FormeRow(label: "Indice de tension", sub: "moyenne vs les 4 semaines d'avant", value: FF.signed(d, 1) + " σ")
      }
      if let d = ch["cuff_sys"].d, let dd = ch["cuff_dia"].d {
        FormeRow(label: "Brassard", sub: "\(FF.num(r["cuff_sys"].d))/\(FF.num(r["cuff_dia"].d)) mmHg en moyenne", value: "\(FF.signed(d, 0))/\(FF.signed(dd, 0))")
      }
      if let d = ch["resting_hr"].d {
        FormeRow(label: "Pouls au repos la nuit", sub: "\(FF.num(r["resting_hr"].d)) bpm en moyenne", value: FF.signed(d, 1) + " bpm")
      }
    }
  }

  private func levelText(_ level: String?) -> String {
    switch level {
    case "higher": return "Plus haute que d'habitude"
    case "lower": return "Plus basse que d'habitude"
    default: return "Habituelle"
    }
  }
}

/// One bar per night around the zero line (positive = higher tone than usual).
private struct IndexBars: View {
  let values: [Double?]
  var body: some View {
    GeometryReader { g in
      let n = max(values.count, 1)
      let w = g.size.width / CGFloat(n)
      let mid = g.size.height / 2
      ZStack(alignment: .topLeading) {
        Rectangle().fill(Forme.hairline).frame(height: 1).offset(y: mid)
        ForEach(Array(values.enumerated()), id: \.offset) { i, v in
          if let v {
            let h = CGFloat(min(abs(v), 3) / 3) * mid
            RoundedRectangle(cornerRadius: 2)
              .fill(v >= 0 ? Forme.strainInk : Forme.posInk)
              .frame(width: max(w - 4, 2), height: max(h, 1))
              .offset(x: CGFloat(i) * w + 2, y: v >= 0 ? mid - h : mid)
          }
        }
      }
    }
  }
}

private struct CuffEntrySheet: View {
  let save: (Date, [CuffReading]) -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var date = Date()
  @State private var rows: [[String]] = [["", "", ""], ["", "", ""], ["", "", ""]]

  private func num(_ s: String) -> Double? { Double(s.replacingOccurrences(of: ",", with: ".")) }
  /// filled rows, in order; nil when a filled row is out of range
  private var readings: [CuffReading]? {
    var out: [CuffReading] = []
    for r in rows where !(r[0].isEmpty && r[1].isEmpty) {
      guard let s = num(r[0]), let d = num(r[1]), (60...260).contains(s), (30...160).contains(d), d < s else { return nil }
      out.append(CuffReading(sys: s, dia: d, pulse: num(r[2])))
    }
    return out
  }

  var body: some View {
    NavigationStack {
      Form {
        Section {
          DatePicker("Date", selection: $date, in: ...Date())
        }
        ForEach(0..<3, id: \.self) { i in
          Section(i == 0 ? "1re mesure" : "\(i + 1)e mesure") {
            TextField("Systolique (mmHg)", text: $rows[i][0]).keyboardType(.numberPad)
            TextField("Diastolique (mmHg)", text: $rows[i][1]).keyboardType(.numberPad)
            TextField("Pouls (bpm, facultatif)", text: $rows[i][2]).keyboardType(.numberPad)
          }
        }
        Section {
        } footer: {
          Text("Le matin, avant café et effort, assis depuis 5 min, bras posé à hauteur du cœur. Trois mesures à 1 min d'écart : la première est écartée, les deux suivantes sont moyennées. La mesure est associée à la nuit qui précède.")
        }
      }
      .navigationTitle("Mesure au brassard")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { Button("Annuler") { dismiss() } }
        ToolbarItem(placement: .confirmationAction) {
          Button("Enregistrer") {
            if let r = readings, !r.isEmpty { save(date, r) }
            dismiss()
          }
          .disabled((readings ?? []).isEmpty)
        }
      }
    }
    .presentationDetents([.large])
  }
}
