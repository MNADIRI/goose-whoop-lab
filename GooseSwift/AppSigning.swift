import Foundation

/// Expiry of the provisioning profile the app is signed with (embedded.mobileprovision). With a free
/// Apple developer account the profile lasts 7 days; after it iOS refuses to open the app ("n'est plus
/// disponible") until it is rebuilt and reinstalled from the Mac. The app cannot renew itself, but it
/// can warn before it happens. App Store / TestFlight builds carry no such file: no warning.
enum AppSigning {
  static let expiry: Date? = {
    guard let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
          let data = try? Data(contentsOf: url),
          let start = data.range(of: Data("<?xml".utf8)),
          let end = data.range(of: Data("</plist>".utf8), in: start.lowerBound..<data.endIndex),
          let plist = try? PropertyListSerialization.propertyList(from: data[start.lowerBound..<end.upperBound], format: nil) as? [String: Any]
    else { return nil }
    return plist["ExpirationDate"] as? Date
  }()

  /// Days left before iOS stops opening the app (nil without a development profile).
  static var daysLeft: Double? { expiry.map { $0.timeIntervalSinceNow / 86_400 } }

  /// Shown on the Today screen from 3 days before the expiry.
  static var warnSoon: Bool { (daysLeft ?? .infinity) < 3 }

  @MainActor static func logExpiry(_ ble: GooseBLEClient) {
    guard let expiry else { return }
    ble.record(source: "app.signing", title: "profile", body: "expires=\(expiry.formatted(date: .abbreviated, time: .shortened)) days_left=\(String(format: "%.1f", daysLeft ?? 0))")
  }
}
