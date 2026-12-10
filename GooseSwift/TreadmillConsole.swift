import PhotosUI
import SwiftUI
import UIKit
import Vision

// Indoor run on a treadmill: the phone does not move, so the distance and pace come from the machine.
// A photo of its console is read on the phone (Vision text recognition, nothing leaves the device),
// the figures are shown for checking, then stored with the session ("machine" annotation, Rust
// sport.rs `indoor_run`). The photo itself is not kept.

/// Figures of a treadmill console. Any two of time, distance, pace (or speed) give the third.
struct MachineStats: Equatable {
  var durationS: Double?
  var distanceM: Double?
  var paceSKm: Double?
  var kcal: Double?
  var inclinePct: Double?

  init(durationS: Double? = nil, distanceM: Double? = nil, paceSKm: Double? = nil, kcal: Double? = nil, inclinePct: Double? = nil) {
    self.durationS = durationS
    self.distanceM = distanceM
    self.paceSKm = paceSKm
    self.kcal = kcal
    self.inclinePct = inclinePct
  }

  init(_ j: J) {
    self.init(durationS: j["duration_s"].d, distanceM: j["distance_m"].d, paceSKm: j["pace_s_km"].d, kcal: j["kcal"].d, inclinePct: j["incline_pct"].d)
  }

  /// the missing one of time / distance / pace
  func completed() -> MachineStats {
    var s = self
    if s.distanceM == nil, let t = s.durationS, let p = s.paceSKm, p > 0 { s.distanceM = (t / p * 1000).rounded() }
    if s.paceSKm == nil, let t = s.durationS, let d = s.distanceM, d > 0 { s.paceSKm = (t / d * 1000).rounded() }
    if s.durationS == nil, let d = s.distanceM, let p = s.paceSKm { s.durationS = (d / 1000 * p).rounded() }
    return s
  }

  var usable: Bool {
    let c = completed()
    return (c.distanceM ?? 0) > 100 && (c.durationS ?? 0) > 60
  }

  var json: String? {
    let c = completed()
    var d: [String: Double] = [:]
    d["duration_s"] = c.durationS
    d["distance_m"] = c.distanceM
    d["pace_s_km"] = c.paceSKm
    d["kcal"] = c.kcal
    d["incline_pct"] = c.inclinePct
    guard let data = try? JSONSerialization.data(withJSONObject: d) else { return nil }
    return String(data: data, encoding: .utf8)
  }
}

// MARK: - Reading the console

enum ConsoleReader {
  private struct Line {
    let text: String
    let box: CGRect // normalized, origin bottom-left (Vision)
  }

  private enum Field: CaseIterable { case time, distance, pace, speed, kcal, incline }

  private static let labels: [Field: [String]] = [
    .time: ["time", "temps", "durée", "duree", "duration", "elapsed", "chrono", "tempo", "zeit"],
    .distance: ["distance", "dist", "km", "strecke"],
    .pace: ["pace", "allure", "rythme", "min/km", "tempo/km"],
    .speed: ["speed", "vitesse", "km/h", "kph", "geschw"],
    .kcal: ["calorie", "kcal", "cal", "énergie", "energy"],
    .incline: ["incline", "pente", "inclinaison", "grade", "steigung"],
  ]

  /// Reads the console on a photo. Returns the figures it found (to be checked by the athlete).
  static func read(_ image: UIImage) async -> MachineStats {
    guard let cg = image.cgImage else { return MachineStats() }
    let lines: [Line] = await withCheckedContinuation { cont in
      let req = VNRecognizeTextRequest { req, _ in
        let obs = (req.results as? [VNRecognizedTextObservation]) ?? []
        cont.resume(returning: obs.compactMap { o in o.topCandidates(1).first.map { Line(text: $0.string, box: o.boundingBox) } })
      }
      req.recognitionLevel = .accurate
      req.usesLanguageCorrection = false
      req.recognitionLanguages = ["fr-FR", "en-US"]
      let handler = VNImageRequestHandler(cgImage: cg, orientation: CGImagePropertyOrientation(image.imageOrientation))
      DispatchQueue.global(qos: .userInitiated).async {
        do { try handler.perform([req]) } catch { cont.resume(returning: []) }
      }
    }
    return parse(lines.map { ($0.text, $0.box) })
  }

  /// (text, normalized box with origin bottom-left) -> figures. Each label takes the nearest value
  /// below it or on its right; the value's shape must fit the field (mm:ss for time and pace).
  static func parse(_ raw: [(String, CGRect)]) -> MachineStats {
    let lines = raw.map { Line(text: $0.0.trimmingCharacters(in: .whitespaces), box: $0.1) }
    var used = Set<Int>()
    var found: [Field: Double] = [:]
    func field(of text: String) -> Field? {
      let t = text.lowercased()
      // the most specific first: "avg pace" before "km", "km/h" before "km"
      for f in [Field.pace, .speed, .kcal, .time, .incline, .distance] where labels[f]!.contains(where: { t.contains($0) }) {
        if f == .distance, t.contains("/h") { continue }
        return f
      }
      return nil
    }
    func value(_ text: String, for f: Field) -> Double? {
      switch f {
      case .time, .pace: return clock(text)
      case .speed, .distance, .kcal, .incline: return clock(text) == nil ? number(text) : nil
      }
    }
    // a label and its value on the same line: "TIME 20:00", "Distance 4.27 km"
    for (i, l) in lines.enumerated() {
      guard let f = field(of: l.text), found[f] == nil, let v = value(l.text, for: f) else { continue }
      found[f] = v
      used.insert(i)
    }
    // a label alone: the closest value under it (or on its right)
    for (i, l) in lines.enumerated() where !used.contains(i) {
      guard let f = field(of: l.text), found[f] == nil, value(l.text, for: f) == nil else { continue }
      var best: (Int, CGFloat)?
      for (j, c) in lines.enumerated() where j != i && !used.contains(j) && field(of: c.text) == nil {
        guard value(c.text, for: f) != nil else { continue }
        let dx = abs(c.box.midX - l.box.midX), dy = l.box.midY - c.box.midY
        let below = dy > 0 && dx < max(l.box.width, c.box.width)
        let right = abs(dy) < l.box.height && c.box.minX > l.box.midX
        guard below || right else { continue }
        let dist = hypot(dx, dy)
        if best == nil || dist < best!.1 { best = (j, dist) }
      }
      if let (j, _) = best, let v = value(lines[j].text, for: f) {
        found[f] = v
        used.insert(j)
      }
    }
    // no labels read: two clocks are the session time (the longer) and the pace (2:30-15:00 /km)
    let clocks = lines.enumerated().filter { !used.contains($0.offset) }.compactMap { clock($0.element.text) }
    if found[.time] == nil, let t = clocks.max(), t >= 300 { found[.time] = t }
    if found[.pace] == nil, let p = clocks.filter({ (150...900).contains($0) && $0 != found[.time] }).first { found[.pace] = p }

    var s = MachineStats()
    s.durationS = found[.time]
    s.paceSKm = found[.pace].flatMap { (150...900).contains($0) ? $0 : nil }
    if s.paceSKm == nil, let v = found[.speed], (5...25).contains(v) { s.paceSKm = (3600 / v).rounded() }
    if let d = found[.distance] { s.distanceM = d > 100 ? d : d * 1000 }
    s.kcal = found[.kcal].flatMap { (5...3000).contains($0) ? $0 : nil }
    s.inclinePct = found[.incline].flatMap { (0...25).contains($0) ? $0 : nil }
    return s.completed()
  }

  /// "20:00" -> 1200, "1:02:30" -> 3750, "04:41" -> 281
  static func clock(_ text: String) -> Double? {
    let t = text.replacingOccurrences(of: "'", with: ":").replacingOccurrences(of: "′", with: ":").replacingOccurrences(of: "″", with: "").replacingOccurrences(of: "\"", with: "")
    guard let r = t.range(of: #"\d{1,2}:\d{2}(:\d{2})?"#, options: .regularExpression) else { return nil }
    let parts = t[r].split(separator: ":").compactMap { Double($0) }
    guard parts.count >= 2, parts.last! < 60 else { return nil }
    return parts.reduce(0) { $0 * 60 + $1 }
  }

  /// "4.27", "4,27 km", "308" -> number
  static func number(_ text: String) -> Double? {
    guard let r = text.range(of: #"\d+([.,]\d+)?"#, options: .regularExpression) else { return nil }
    return Double(text[r].replacingOccurrences(of: ",", with: "."))
  }
}

private extension CGImagePropertyOrientation {
  init(_ o: UIImage.Orientation) {
    switch o {
    case .up: self = .up
    case .down: self = .down
    case .left: self = .left
    case .right: self = .right
    case .upMirrored: self = .upMirrored
    case .downMirrored: self = .downMirrored
    case .leftMirrored: self = .leftMirrored
    case .rightMirrored: self = .rightMirrored
    @unknown default: self = .up
    }
  }
}

// MARK: - Session card

/// In the detail of a run: on a treadmill, the machine's figures (or how to give them); outdoors, a
/// discreet way to say the run was on a treadmill.
struct TreadmillCard: View {
  let session: SportSession
  @ObservedObject var sport: SportController
  @State private var pick: PhotosPickerItem?
  @State private var camera = false
  @State private var reading = false
  @State private var draft: MachineStats?

  private var indoor: Bool { session.indoor }
  private var stats: MachineStats? { session.machine.map(MachineStats.init) }

  var body: some View {
    FrostCard(radius: 36, padding: 18, spacing: 12) {
      if let st = stats, st.usable {
        HStack(spacing: 8) {
          MiniStat(label: "Distance", value: FF.num((st.distanceM ?? 0) / 1000, 2), unit: "km", size: 18)
          MiniStat(label: "Allure", value: TF.pace(st.paceSKm), unit: "/km", size: 18)
          MiniStat(label: "Temps", value: TF.time(st.durationS), size: 18)
        }
        if st.kcal != nil || st.inclinePct != nil {
          HStack(spacing: 8) {
            if let k = st.kcal { MiniStat(label: "Calories tapis", value: FF.num(k), unit: "kcal", size: 18) }
            if let i = st.inclinePct { MiniStat(label: "Pente", value: FF.num(i, 1), unit: "%", size: 18) }
          }
        }
        Text(st.inclinePct.map { $0 >= 1 } == true ? "Chiffres de la machine, utilisés pour l'allure et le niveau du plan." : "Chiffres de la machine, utilisés pour l'allure et le niveau du plan (sans pente, compté comme 3 % plus facile que sur route).")
          .font(Forme.sans(12, .medium, relativeTo: .caption)).foregroundStyle(Forme.muted).fixedSize(horizontal: false, vertical: true)
        HStack(spacing: 8) {
          photoButtons
          Button("Modifier") { draft = st }.buttonStyle(.plain)
            .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.blue)
        }
      } else {
        Text(indoor ? "Aucun déplacement GPS alors que tu courais : séance sur tapis. Ajoute la photo de l'écran du tapis pour retrouver distance et allure." : "Séance faite sur tapis ? Ajoute la photo de l'écran de la machine : distance et allure remplaceront le GPS.")
          .font(Forme.sans(14, .medium, relativeTo: .subheadline)).foregroundStyle(indoor ? Forme.ink : Forme.ink2)
          .fixedSize(horizontal: false, vertical: true)
        HStack(spacing: 8) {
          photoButtons
          Button("Saisir") { draft = MachineStats() }.buttonStyle(.plain)
            .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.blue)
          // an automatic call can be wrong: the athlete's "dehors" puts the GPS back
          if indoor, session.indoorAnswer != "tapis" {
            Button("C'était dehors") { sport.annotate("session", session.id, "indoor", "dehors") }.buttonStyle(.plain)
              .font(Forme.sans(13, .semibold, relativeTo: .footnote)).foregroundStyle(Forme.muted)
          }
        }
      }
      if reading {
        HStack(spacing: 8) { ProgressView(); Text("Lecture de l'écran…").font(Forme.sans(13, .medium)).foregroundStyle(Forme.muted) }
      }
    }
    .onChange(of: pick) { _, item in
      guard let item else { return }
      reading = true
      Task {
        let image = (try? await item.loadTransferable(type: Data.self)).flatMap(UIImage.init(data:))
        await read(image)
        pick = nil
      }
    }
    .sheet(isPresented: $camera) {
      CameraPicker { image in
        camera = false
        guard let image else { return }
        reading = true
        Task { await read(image) }
      }
      .ignoresSafeArea()
    }
    .sheet(item: Binding(get: { draft.map(DraftBox.init) }, set: { if $0 == nil { draft = nil } })) { box in
      MachineStatsSheet(initial: box.stats) { saved in
        if let json = saved.json { sport.annotate("session", session.id, "machine", json) }
        draft = nil
      }
      .presentationDetents([.medium, .large])
    }
  }

  @ViewBuilder private var photoButtons: some View {
    PhotosPicker(selection: $pick, matching: .images) {
      Label("Photo", systemImage: "photo.on.rectangle").font(Forme.sans(13, .semibold, relativeTo: .footnote))
        .padding(.horizontal, 14).frame(minHeight: 36)
        .foregroundStyle(Forme.ink).background(Forme.ink.opacity(0.07), in: Capsule())
    }
    if UIImagePickerController.isSourceTypeAvailable(.camera) {
      Button { camera = true } label: {
        Label("Appareil photo", systemImage: "camera").font(Forme.sans(13, .semibold, relativeTo: .footnote))
          .padding(.horizontal, 14).frame(minHeight: 36)
          .foregroundStyle(Forme.ink).background(Forme.ink.opacity(0.07), in: Capsule())
      }
      .buttonStyle(.plain)
    }
  }

  private func read(_ image: UIImage?) async {
    let found = image == nil ? MachineStats() : await ConsoleReader.read(image!)
    reading = false
    // what was read is always shown for checking before it is stored
    draft = found
  }

  private struct DraftBox: Identifiable {
    let id = UUID()
    let stats: MachineStats
  }
}

/// The figures read (or to type), editable; time and pace as m:ss, distance in km.
struct MachineStatsSheet: View {
  let initial: MachineStats
  let onSave: (MachineStats) -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var time = ""
  @State private var distance = ""
  @State private var pace = ""
  @State private var kcal = ""
  @State private var incline = ""

  private var current: MachineStats {
    MachineStats(durationS: ConsoleReader.clock(time), distanceM: ConsoleReader.number(distance).map { $0 > 100 ? $0 : $0 * 1000 },
                 paceSKm: ConsoleReader.clock(pace), kcal: ConsoleReader.number(kcal), inclinePct: ConsoleReader.number(incline)).completed()
  }

  var body: some View {
    NavigationStack {
      Form {
        Section {
          LabeledContent("Temps") { TextField("20:00", text: $time).keyboardType(.numbersAndPunctuation).multilineTextAlignment(.trailing) }
          LabeledContent("Distance (km)") { TextField("4,27", text: $distance).keyboardType(.decimalPad).multilineTextAlignment(.trailing) }
          LabeledContent("Allure moyenne (/km)") { TextField("4:41", text: $pace).keyboardType(.numbersAndPunctuation).multilineTextAlignment(.trailing) }
        } footer: {
          Text("Deux des trois suffisent : le troisième est calculé.")
        }
        Section {
          LabeledContent("Calories") { TextField("—", text: $kcal).keyboardType(.numberPad).multilineTextAlignment(.trailing) }
          LabeledContent("Pente (%)") { TextField("0", text: $incline).keyboardType(.decimalPad).multilineTextAlignment(.trailing) }
        }
        if current.usable {
          Section("Résultat") {
            Text("\(FF.num((current.distanceM ?? 0) / 1000, 2)) km en \(TF.time(current.durationS)) · \(TF.pace(current.paceSKm))/km")
          }
        }
      }
      .navigationTitle("Écran du tapis")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { Button("Annuler") { dismiss() } }
        ToolbarItem(placement: .confirmationAction) {
          Button("Enregistrer") { onSave(current); dismiss() }.disabled(!current.usable)
        }
      }
    }
    .onAppear {
      let s = initial
      time = s.durationS.map(Self.clockText) ?? ""
      distance = s.distanceM.map { FF.num($0 / 1000, 2) } ?? ""
      pace = s.paceSKm.map(Self.clockText) ?? ""
      kcal = s.kcal.map { FF.num($0) } ?? ""
      incline = s.inclinePct.map { FF.num($0, 1) } ?? ""
    }
  }

  static func clockText(_ s: Double) -> String {
    let t = Int(s.rounded())
    return t >= 3600 ? String(format: "%d:%02d:%02d", t / 3600, t % 3600 / 60, t % 60) : String(format: "%d:%02d", t / 60, t % 60)
  }
}

/// The camera, for a photo of the console right after the run.
struct CameraPicker: UIViewControllerRepresentable {
  let onImage: (UIImage?) -> Void

  func makeUIViewController(context: Context) -> UIImagePickerController {
    let c = UIImagePickerController()
    c.sourceType = .camera
    c.delegate = context.coordinator
    return c
  }

  func updateUIViewController(_ c: UIImagePickerController, context: Context) {}
  func makeCoordinator() -> Coordinator { Coordinator(onImage) }

  final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
    let onImage: (UIImage?) -> Void
    init(_ f: @escaping (UIImage?) -> Void) { onImage = f }
    func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
      onImage(info[.originalImage] as? UIImage)
    }
    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { onImage(nil) }
  }
}
