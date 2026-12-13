import SwiftUI

/// Level 2 · Recovery: score ring, what makes it (z-score per component and its weight), fatigue,
/// morning HRV, trend 7/30/90 days, technical details.
struct FormeRecoveryView: View {
  @ObservedObject var labResults: WhoopLabResultsStore
  let dayKey: String?
  @State private var period = 30

  var body: some View {
    FormeScroll {
      if let day = FormeDay(raw: labResults.raw, key: dayKey) {
        DetailHeader(title: "Récupération", chip: nightChip(day))
        hero(day).padding(.top, 24)
        components(day)
        HStack(spacing: 12) {
          MetricTile(label: "Fatigue", value: FF.num(day.fatigue), unit: "/100", note: day.fatigue.map { $0 < 40 ? "Basse · VFC et charge sur 7 j" : ($0 < 65 ? "Modérée · VFC et charge sur 7 j" : "Élevée · lève le pied") } ?? day.fatiguePending, noteColor: (day.fatigue ?? 0) < 40 ? Forme.posInk : Forme.muted)
          MetricTile(label: "VFC au réveil", value: FF.num(day.morningHRV), unit: "ms", note: "\(day.night["morning_hrv"]["window_min"].i ?? 10) dernières min de sommeil")
        }
        .padding(.top, 12)
        trend(day)
        TechDetails(subtitle: "Variabilité cardiaque, pouls et référence", rows: tech(day)).padding(.top, 32)
      } else {
        DetailHeader(title: "Récupération")
        FormeEmpty(status: labResults.status).padding(.top, 24)
      }
    }
    .formeScreen()
  }

  private func hero(_ day: FormeDay) -> some View {
    FrostCard(radius: 44, padding: 24, spacing: 16) {
      HStack(spacing: 8) {
        FormePill(text: day.recoveryWord, ink: day.recoveryZone == .low ? Forme.muted : Forme.posInk, bg: day.recoveryZone == .low ? Forme.sunken : Forme.posBg)
        FormePill(text: referenceText(day), ink: Forme.ink2, bg: Forme.sunken)
      }
      .frame(maxWidth: .infinity)
      ScoreRing(value: day.recoveryScore, color: Forme.recoveryColor(day.recoveryScore), caption: day.recoveryScore == nil ? "en calibration" : "sur 100")
        .frame(width: 220, height: 220)
        .frame(maxWidth: .infinity)
      Text(day.recoverySentence).font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.ink2)
        .multilineTextAlignment(.center).frame(maxWidth: 300).frame(maxWidth: .infinity)
    }
  }

  private func referenceText(_ day: FormeDay) -> String {
    guard let n = day.baselineNights else { return "Référence en cours" }
    return day.baselineStatus == "calibrating" ? "Référence · \(n) nuit\(n > 1 ? "s" : "")" : "Référence · \(n) nuits"
  }

  @ViewBuilder private func components(_ day: FormeDay) -> some View {
    let comps = day.indices["recovery"]["components"].dict
    let rec = day.indices["recovery"]
    let ck = rec["checkin"]
    let feeling = [ck["energy"].i.map { "énergie \($0)/5" }, ck["legs"].i.map { "jambes \($0)/5" }]
      .compactMap { $0 }.joined(separator: " · ")
    let order: [(String, String, String)] = [
      ("hrv_night", "VFC (variabilité cardiaque) de la nuit", day.hrv.map { "\(FF.num($0)) ms" } ?? "—"),
      ("hrv_7d", "VFC moyenne sur 7 nuits", day.indices["fatigue"]["ln_rmssd_7d"].d.map { "\(FF.num(exp($0))) ms" } ?? "—"),
      ("resting_hr", "Pouls au repos", day.rhr.map { "\(FF.num($0)) bpm" } ?? "—"),
      ("sleep_duration", "Durée de sommeil", day.asleepMin.map { "\(FF.dur($0)) dormies" } ?? "—"),
      ("sleep_quality", "Qualité du sommeil", day.night["sleep_score"]["quality_score"].d.map { "\(FF.num($0))/100" } ?? "—"),
      ("sleep_debt", "Dette de sommeil sur 7 nuits", rec["sleep_debt_7d_h"].d.map { "\(FF.num($0, 1)) h" } ?? "—"),
      ("residual_load", "Charge des 48 dernières heures", rec["load_48h"].d.map { "TRIMP \(FF.num($0))" } ?? "—"),
      ("subjective", "Ressenti du matin", feeling.isEmpty ? "Non renseigné" : feeling),
      ("respiration", "Respiration", day.resp.map { "\(FF.num($0, 1)) /min" } ?? "—"),
      ("skin_temp", "Température cutanée", day.skinDelta.map { "\(FF.signed($0, 1)) °C" } ?? "—"),
      ("hr_recovery", "Récupération cardiaque après effort", "—"),
      ("vascular", "Onde de pouls expérimentale", (comps["vascular"]?["weight"].d ?? 0) > 0 ? "incluse" : "hors score"),
    ]
    SectionTitle(title: "Ce qui fait ton score", subtitle: "Écart à ta référence et poids de chaque signal")
    FrostCard(radius: 36, padding: 20, spacing: 0) {
      ForEach(Array(order.enumerated()), id: \.offset) { i, o in
        if i > 0 { FormeDivider() }
        let c = comps[o.0]
        ZBarRow(label: o.1, value: o.2, weight: c?["effective_weight"].d ?? c?["weight"].d ?? 0, z: c?["z"].d)
      }
      ForEach(Array(rec["caps"].arr.enumerated()), id: \.offset) { _, cap in
        Label("Plafonné à \(FF.num(cap["cap"].d)) : \(cap["reason"].s ?? "")", systemImage: "exclamationmark.shield")
          .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.strainInk).padding(.top, 10)
      }
      if let coverage = rec["confidence"].d {
        Text("Signaux présents · \(FF.num(coverage * 100)) % du poids prévu. VFC sur \(rec["hrv_nights_7d"].i ?? 0)/7 nuits, sommeil sur \(rec["sleep_nights_7d"].i ?? 0)/7.")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).padding(.top, 8)
      }
      Text("À gauche du trait : moins bon que d'habitude. À droite : meilleur. Les poids des signaux absents sont répartis sur les autres." + (rec["personal_weights"].b == true ? " Les poids personnalisés ont mieux suivi ton ressenti sur 10 matins réservés à la comparaison." : ""))
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).padding(.top, 8)
    }
    .padding(.top, 12)
  }

  @ViewBuilder private func trend(_ day: FormeDay) -> some View {
    let days = day.past(period)
    let values = days.compactMap(\.recoveryScore)
    HStack(alignment: .bottom) {
      SectionTitle(title: "Tendance", subtitle: "Récupération")
      PeriodPicker(period: $period)
    }
    FrostCard(radius: 36, padding: 20, spacing: 12) {
      if values.count >= 2 {
        HStack(alignment: .firstTextBaseline) {
          Text(trendText(values)).font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.ink2)
          Spacer()
          Text("Moy. \(FF.num(values.reduce(0, +) / Double(values.count)))").font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.ink)
        }
        Sparkline(values: values, color: Forme.green, lo: 30, hi: 100).frame(height: 100)
          .accessibilityLabel("Récupération sur \(period) jours")
        HStack {
          Text(days.first.map { FF.day($0.date, "d MMM") } ?? "")
          Spacer()
          Text("Aujourd'hui")
        }
        .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted)
      } else {
        Text("La courbe apparaît après deux nuits avec un score.").font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.ink2)
      }
    }
    .padding(.top, 12)
  }

  private func trendText(_ v: [Double]) -> String {
    let d = (v.last ?? 0) - (v.first ?? 0)
    if abs(d) < 3 { return "Stable" }
    return d > 0 ? "En hausse de \(Int(d)) points" : "En baisse de \(Int(-d)) points"
  }

  private func tech(_ day: FormeDay) -> [(String, String, String)] {
    let n = day.night
    return [
      ("RMSSD nuit entière", "Moyenne quadratique des différences successives entre battements", n["hrv_night"]["rmssd_ms"].d.map { "\(FF.num($0)) ms" } ?? "—"),
      ("RMSSD dernier tiers de nuit", "Moins sensible au début de nuit", n["hrv_last_third"]["rmssd_ms"].d.map { "\(FF.num($0)) ms" } ?? "—"),
      ("ln RMSSD", "Logarithme utilisé pour les z-scores", FF.num(n["hrv_night"]["ln_rmssd"].d, 2)),
      ("SDNN", "Écart-type des intervalles entre battements", n["hrv_night"]["sdnn_ms"].d.map { "\(FF.num($0)) ms" } ?? "—"),
      ("pNN50", "Battements successifs écartés de plus de 50 ms", n["hrv_night"]["pnn50_pct"].d.map { "\(FF.num($0)) %" } ?? "—"),
      ("Artefacts écartés", "Contrôle qualité des intervalles R-R", n["hrv_qc"]["artifact_pct"].d.map { "\(FF.num($0, 1)) %" } ?? "—"),
      ("Pouls au repos du bracelet", "10e centile pendant le sommeil", n["firmware_resting_hr"]["p10_bpm"].d.map { "\(FF.num($0)) bpm" } ?? "—"),
      ("Pouls moyen de la nuit", "Pendant le sommeil", n["mean_sleep_hr_bpm"].d.map { "\(FF.num($0)) bpm" } ?? "—"),
      ("z VFC · z pouls au repos", "Écart à ta référence, en écarts-types", "\(FF.signed(n["baselines"]["hrv_rmssd"]["z"].d, 1)) · \(FF.signed(n["baselines"]["resting_hr"]["z"].d, 1))"),
      ("Référence", "Moyenne lissée de tes nuits", day.baselineStatus == "calibrating" ? "En calibration" : "Fiable"),
    ]
  }
}

/// Ring with a dot-matrix score in the middle.
struct ScoreRing: View {
  let value: Double?
  var color: Color = Forme.green
  var caption: String = "sur 100"
  var body: some View {
    ZStack {
      Circle().stroke(Forme.sunken, lineWidth: 14).padding(7)
      Circle().trim(from: 0, to: CGFloat((value ?? 0) / 100))
        .stroke(color, style: StrokeStyle(lineWidth: 14, lineCap: .round))
        .rotationEffect(.degrees(-90))
        .padding(7)
      VStack(spacing: 6) {
        DotNumber(value: value.map { FF.num($0) }, size: 64).foregroundStyle(Forme.ink)
        Text(caption).font(Forme.sans(12, .semibold, relativeTo: .caption)).foregroundStyle(Forme.muted)
      }
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(value.map { "\(Int($0)) sur 100" } ?? "Score en calibration")
  }
}

/// A component row: label, value, weight, centred z-bar (−2…+2 σ).
struct ZBarRow: View {
  let label: String
  let value: String
  let weight: Double
  let z: Double?
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack(alignment: .firstTextBaseline, spacing: 8) {
        Text(label).font(Forme.sans(14, .semibold, relativeTo: .subheadline)).foregroundStyle(Forme.ink).frame(maxWidth: .infinity, alignment: .leading)
        Text(value).font(Forme.sans(15, .semibold, relativeTo: .subheadline)).monospacedDigit().foregroundStyle(Forme.ink).lineLimit(1)
      }
      HStack(spacing: 10) {
        Text("×\(FF.num(weight, 2))").font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).frame(width: 44, alignment: .leading)
        GeometryReader { g in
          let w = g.size.width
          let zz = max(-2, min(2, z ?? 0))
          let half = CGFloat(abs(zz) / 2) * w / 2
          ZStack(alignment: .leading) {
            Capsule().fill(Forme.sunken)
            Capsule().fill(zz > 0.05 ? Forme.green : (zz < -0.05 ? Forme.muted : Forme.dotOff))
              .frame(width: max(half, 4))
              .offset(x: zz >= 0 ? w / 2 : w / 2 - half)
              .opacity(z == nil ? 0 : 1)
            Rectangle().fill(Forme.hex(0xaab3bb)).frame(width: 2, height: 16).offset(x: w / 2 - 1)
          }
        }
        .frame(height: 10)
        Text(z.map { "\(FF.signed($0, 1)) σ" } ?? "—").font(Forme.sans(12, .semibold, relativeTo: .caption)).monospacedDigit()
          .foregroundStyle((z ?? 0) > 0.05 ? Forme.posInk : Forme.muted).frame(width: 64, alignment: .trailing)
      }
    }
    .padding(.vertical, 14)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(label), \(value), écart \(z.map { FF.num($0, 1) } ?? "inconnu") écart-type, poids \(FF.num(weight, 2))")
  }
}

struct FormeEmpty: View {
  let status: String
  var body: some View {
    FrostCard(radius: 36, padding: 24, spacing: 8) {
      Text("Pas encore de données").font(Forme.sans(20, .semibold, relativeTo: .title3)).foregroundStyle(Forme.ink)
      Text("Porte le bracelet et laisse la synchronisation se faire.").font(Forme.sans(15, .regular, relativeTo: .body)).foregroundStyle(Forme.ink2)
    }
  }
}
