#!/bin/zsh
# Renews the 7-day signature of mn health before it expires (free Apple developer account), so iOS
# never shows "n'est plus disponible". Rebuilds and reinstalls over the app: its data is kept.
#
# Runs from launchd every few hours (Scripts/com.marwannadiri.goose.renew.plist). It does nothing
# unless the profile has less than RENEW_DAYS left AND the iPhone is reachable (USB, or Wi-Fi after
# one pairing). Renewing before the expiry also avoids approving the developer again on the iPhone.
#
# Needs: Xcode signed in to the Apple ID (Xcode › Réglages › Comptes), the iPhone unlocked at
# least once since boot. Log: ~/Library/Logs/goose-renew.log
set -u
REPO="${0:A:h:h}"
UDID="${GOOSE_DEVICE_UDID:-00008120-0014184A1E6BC01E}"          # xcodebuild / xctrace id
CORE_ID="${GOOSE_COREDEVICE_ID:-71048865-C5F2-5069-ADBF-80B691E67D5F}" # devicectl id
RENEW_DAYS="${RENEW_DAYS:-3}"
DD="$HOME/Library/Caches/goose-renew/DerivedData"
APP="$DD/Build/Products/Debug-iphoneos/GooseSwift.app"
LOG="$HOME/Library/Logs/goose-renew.log"
BUILD_LOG="$HOME/Library/Logs/goose-renew-build.log"   # last build only
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$HOME/.cargo/bin:/usr/local/bin:/opt/homebrew/bin:$PATH"

log() { print -r -- "$(date '+%Y-%m-%d %H:%M:%S') $*" >> "$LOG"; }
notify() { osascript -e "display notification \"$1\" with title \"mn health\"" >/dev/null 2>&1 }

# days left on the profile of the last build (none yet = renew)
days_left() {
  [[ -f "$APP/embedded.mobileprovision" ]] || { print -- -1; return }
  local exp
  exp=$(security cms -D -i "$APP/embedded.mobileprovision" 2>/dev/null | plutil -extract ExpirationDate raw -o - - 2>/dev/null) || { print -- -1; return }
  local e=$(date -j -u -f "%Y-%m-%dT%H:%M:%SZ" "$exp" +%s 2>/dev/null) || { print -- -1; return }
  print -- $(( (e - $(date +%s)) / 86400 ))
}

left=$(days_left)
if (( left >= RENEW_DAYS )) && [[ "${1:-}" != "--force" ]]; then
  log "ok: $left day(s) left, nothing to do"
  exit 0
fi

state=$(xcrun devicectl list devices 2>/dev/null | grep "$CORE_ID" | grep -oE "available|connected[^ ]*( \(no DDI\))?|unavailable" | head -1)
if [[ -z "$state" || "$state" == unavailable ]]; then
  log "due ($left day(s) left) but the iPhone is not reachable ($state)"
  (( left <= 1 )) && notify "Signature bientôt expirée : branche l'iPhone au Mac pour la renouveler."
  exit 0
fi

log "renewing ($left day(s) left, iPhone $state)"
if ! xcodebuild -project "$REPO/GooseSwift.xcodeproj" -scheme GooseSwift -destination "id=$UDID" \
     -derivedDataPath "$DD" -allowProvisioningUpdates -allowProvisioningDeviceRegistration build > "$BUILD_LOG" 2>&1; then
  if grep -q "No Accounts" "$BUILD_LOG"; then
    notify "Renouvellement impossible : reconnecte ton identifiant Apple dans Xcode › Réglages › Comptes."
  else
    notify "Renouvellement de l'app impossible (voir ~/Library/Logs/goose-renew-build.log)."
  fi
  log "build failed"
  exit 1
fi
if ! xcrun devicectl device install app --device "$CORE_ID" "$APP" >> "$LOG" 2>&1; then
  log "install failed"; notify "Installation impossible : déverrouille l'iPhone, je réessaie plus tard."; exit 1
fi
xcrun devicectl device process launch --device "$CORE_ID" com.marwannadiri.goose >> "$LOG" 2>&1 || true
log "renewed: $(days_left) day(s) left"
notify "App renouvelée pour 7 jours."
