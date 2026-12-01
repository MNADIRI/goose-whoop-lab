import CoreLocation
import MapKit
import SwiftUI
import UIKit

struct LiveActivityView: View {
  private var model: GooseAppModel { GooseAppModel.current }

  var body: some View {
    LiveActivityContentView(
      ble: model.ble,
      session: model.activitySession,
      locationTracker: model.activityLocationTracker
    )
    .environmentObject(model)
  }
}

