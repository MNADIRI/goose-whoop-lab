import CoreLocation
import MapKit
import SwiftUI
import UIKit

final class ActivityLocationTracker: NSObject, ObservableObject, CLLocationManagerDelegate {
  @Published private(set) var authorizationStatus: CLAuthorizationStatus = .notDetermined
  @Published private(set) var locations: [CLLocation] = []
  @Published private(set) var routePointCount = 0
  @Published private(set) var distanceMeters: CLLocationDistance = 0
  @Published private(set) var currentPaceSecondsPerKilometer: TimeInterval?
  @Published private(set) var elevationMeters: CLLocationDistance = 0
  @Published private(set) var elevationGainMeters: CLLocationDistance = 0
  @Published private(set) var gpsStatus = "GPS en veille"

  private let manager = CLLocationManager()
  private static let maximumPublishedRoutePoints = 360
  private var lastAcceptedLocation: CLLocation?
  private var recentLocations: [CLLocation] = []
  private var wantsUpdates = false
  /// every accepted fix since the last drain: stored by the sport engine (`sport_gps`), never truncated
  private var pending: [CLLocation] = []

  var isActive: Bool { wantsUpdates }

  /// Fixes since the last call as [ts, lat, lon, alt, h_acc, v_acc, speed] (-1 = unknown).
  func drainPoints() -> [[Double]] {
    defer { pending.removeAll() }
    return pending.map { [$0.timestamp.timeIntervalSince1970, $0.coordinate.latitude, $0.coordinate.longitude, $0.altitude, $0.horizontalAccuracy, $0.verticalAccuracy, $0.speed] }
  }

  /// Points the engine could not store (database busy) go back in front.
  func requeue(_ rows: [[Double]]) {
    let back = rows.compactMap { r -> CLLocation? in
      guard r.count == 7 else { return nil }
      return CLLocation(coordinate: CLLocationCoordinate2D(latitude: r[1], longitude: r[2]), altitude: r[3], horizontalAccuracy: r[4], verticalAccuracy: r[5], course: -1, speed: r[6], timestamp: Date(timeIntervalSince1970: r[0]))
    }
    pending.insert(contentsOf: back, at: 0)
  }

  override init() {
    super.init()
    manager.delegate = self
    manager.desiredAccuracy = kCLLocationAccuracyBest
    manager.distanceFilter = 5
    manager.activityType = .fitness
    manager.allowsBackgroundLocationUpdates = true
    manager.pausesLocationUpdatesAutomatically = false
    manager.showsBackgroundLocationIndicator = true
    authorizationStatus = manager.authorizationStatus
  }

  func start(reset: Bool) {
    wantsUpdates = true
    if reset {
      resetRoute()
    }
    gpsStatus = "Démarrage du GPS"

    switch manager.authorizationStatus {
    case .notDetermined:
      manager.requestAlwaysAuthorization()
    case .authorizedAlways, .authorizedWhenInUse:
      manager.startUpdatingLocation()
      gpsStatus = "Recherche du GPS"
    case .denied, .restricted:
      gpsStatus = "Autorise la localisation"
    @unknown default:
      gpsStatus = "Localisation indisponible"
    }
    authorizationStatus = manager.authorizationStatus
  }

  func startIfAuthorized(reset: Bool) {
    if reset {
      resetRoute()
    }
    authorizationStatus = manager.authorizationStatus
    switch manager.authorizationStatus {
    case .authorizedAlways, .authorizedWhenInUse:
      wantsUpdates = true
      manager.startUpdatingLocation()
      gpsStatus = "Recherche du GPS"
    case .notDetermined:
      wantsUpdates = false
      gpsStatus = "GPS en veille"
    case .denied, .restricted:
      wantsUpdates = false
      gpsStatus = "Autorise la localisation"
    @unknown default:
      wantsUpdates = false
      gpsStatus = "Localisation indisponible"
    }
  }

  func stop() {
    wantsUpdates = false
    manager.stopUpdatingLocation()
    gpsStatus = routePointCount == 0 ? "GPS en veille" : "GPS en pause"
  }

  func resetRoute() {
    locations = []
    routePointCount = 0
    recentLocations = []
    lastAcceptedLocation = nil
    distanceMeters = 0
    currentPaceSecondsPerKilometer = nil
    elevationMeters = 0
    elevationGainMeters = 0
  }

  func routeSegments(for activity: ActivityKind) -> [ActivityRouteSegment] {
    guard locations.count > 1 else {
      return []
    }

    var segments: [ActivityRouteSegment] = []
    for index in 1..<locations.count {
      let start = locations[index - 1]
      let end = locations[index]
      let distance = end.distance(from: start)
      let seconds = max(end.timestamp.timeIntervalSince(start.timestamp), 0)
      let secondsPerKilometer = distance > 1 && seconds > 0 ? seconds / (distance / 1000) : nil
      let zone = secondsPerKilometer.map { PaceZone.zone(secondsPerKilometer: $0, activity: activity) } ?? .unknown
      segments.append(ActivityRouteSegment(id: index, start: start.coordinate, end: end.coordinate, zone: zone))
    }
    return segments
  }

  func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
    authorizationStatus = manager.authorizationStatus
    guard wantsUpdates else {
      return
    }
    switch manager.authorizationStatus {
    case .authorizedAlways, .authorizedWhenInUse:
      manager.startUpdatingLocation()
      gpsStatus = "Recherche du GPS"
    case .denied, .restricted:
      manager.stopUpdatingLocation()
      gpsStatus = "Autorise la localisation"
    case .notDetermined:
      gpsStatus = "Autorisation en attente"
    @unknown default:
      gpsStatus = "Localisation indisponible"
    }
  }

  func locationManager(_ manager: CLLocationManager, didUpdateLocations newLocations: [CLLocation]) {
    for location in newLocations where location.horizontalAccuracy >= 0 && location.horizontalAccuracy <= 80 {
      append(location)
    }
  }

  func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
    gpsStatus = "GPS indisponible"
  }

  private func append(_ location: CLLocation) {
    if let lastAcceptedLocation {
      let segmentDistance = location.distance(from: lastAcceptedLocation)
      if segmentDistance >= 1 {
        distanceMeters += segmentDistance
      }
      if lastAcceptedLocation.verticalAccuracy >= 0,
         location.verticalAccuracy >= 0,
         lastAcceptedLocation.verticalAccuracy <= 50,
         location.verticalAccuracy <= 50 {
        elevationGainMeters += max(0, location.altitude - lastAcceptedLocation.altitude)
      }
    }

    lastAcceptedLocation = location
    pending.append(location)
    routePointCount += 1
    locations.append(location)
    if locations.count > Self.maximumPublishedRoutePoints {
      locations.removeFirst(locations.count - Self.maximumPublishedRoutePoints)
    }
    recentLocations.append(location)
    if recentLocations.count > 8 {
      recentLocations.removeFirst(recentLocations.count - 8)
    }
    currentPaceSecondsPerKilometer = recentPace()
    if location.verticalAccuracy >= 0 && location.verticalAccuracy <= 80 {
      elevationMeters = location.altitude
    }
    gpsStatus = "GPS ± \(Int(location.horizontalAccuracy)) m"
  }

  private func recentPace() -> TimeInterval? {
    guard let first = recentLocations.first, let last = recentLocations.last, recentLocations.count > 1 else {
      return nil
    }
    let seconds = last.timestamp.timeIntervalSince(first.timestamp)
    guard seconds > 0 else {
      return nil
    }
    var distance: CLLocationDistance = 0
    for index in 1..<recentLocations.count {
      distance += recentLocations[index].distance(from: recentLocations[index - 1])
    }
    guard distance > 5 else {
      return nil
    }
    return seconds / (distance / 1000)
  }
}
