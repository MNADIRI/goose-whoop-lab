#!/bin/zsh
# Renews the 7-day signature of mn health (free Apple developer account), so iOS never shows
# "n'est plus disponible". Reinstalls over the app: its data is kept, the app is never deleted.
#
# Rebuilding alone does not renew anything: Xcode reuses the cached profile until it expires. A
# renewal sets the cached profiles of the app aside so Xcode asks Apple for new ones (7 days from
# now), and puts them back if that fails.
#
# Run every minute by launchd (Scripts/com.marwannadiri.goose.renew.plist):
# - each time the iPhone is plugged in over USB, renews once, unless the profile is less than
#   MIN_AGE_H hours old (a renewal would add nothing); a failure (iPhone locked, Apple ID signed
#   out in Xcode) is retried every RETRY_MIN minutes while it stays plugged in;
# - unplugged, renews over Wi-Fi when less than RENEW_DAYS days are left and the iPhone is reachable.
# `--force` renews now.
#
# Also, so that nothing is left to do by hand (Marwan, 7 Dec 2026):
# - every UPDATE_MIN minutes, new commits on the checked-out branch are built in a separate worktree
#   ($STATE/src) and installed (USB or Wi-Fi); the checkout follows only once the build succeeded
#   and when it has no local change, so a broken commit never blocks renewals. `--deploy` does it now.
# - every RESULTS_MIN minutes, the strap lab results of the app (Documents/strap_lab) are copied to
#   .lab-results/ in the repo (git-ignored), with the last build log when a build failed.
#
# Needs: Xcode signed in to the Apple ID (Xcode › Réglages › Comptes), the iPhone unlocked at
# least once since boot. Log: ~/Library/Logs/goose-renew.log
set -u
REPO="${0:A:h:h}"
UDID="${GOOSE_DEVICE_UDID:-00008120-0014184A1E6BC01E}"          # xcodebuild / xctrace id
CORE_ID="${GOOSE_COREDEVICE_ID:-71048865-C5F2-5069-ADBF-80B691E67D5F}" # devicectl id
RENEW_DAYS="${RENEW_DAYS:-3}"
MIN_AGE_H="${MIN_AGE_H:-24}"
RETRY_MIN="${RETRY_MIN:-15}"
UPDATE_MIN="${UPDATE_MIN:-10}"
RESULTS_MIN="${RESULTS_MIN:-30}"
BUNDLE_ID="com.marwannadiri.goose"
STATE="$HOME/Library/Caches/goose-renew"
DD="$STATE/DerivedData"
APP="$DD/Build/Products/Debug-iphoneos/GooseSwift.app"
PROFILES="$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"
LOG="$HOME/Library/Logs/goose-renew.log"
BUILD_LOG="$HOME/Library/Logs/goose-renew-build.log"   # last build only
SRC="$STATE/src"                # worktree where new commits are built first
RESULTS="$REPO/.lab-results"
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$HOME/.cargo/bin:/usr/local/bin:/opt/homebrew/bin:$PATH"
mkdir -p "$STATE"

log() { print -r -- "$(date '+%Y-%m-%d %H:%M:%S') $*" >> "$LOG"; }
# the same message at most every 3 h (a retry every few minutes must not flood the screen)
notify() {
  local k="$STATE/notified-$(print -rn -- "$1" | md5)"
  [[ -f "$k" ]] && (( $(date +%s) - $(cat "$k") < 10800 )) && return
  date +%s > "$k"
  osascript -e "display notification \"$1\" with title \"mn health\"" >/dev/null 2>&1
}
now() { date +%s }
stamp() { [[ -f "$STATE/$1" ]] && cat "$STATE/$1" || print 0 }
set_stamp() { print -- "${2:-$(now)}" > "$STATE/$1" }

# a date of the profile of the last build, in epoch seconds (0 when there is none)
profile_date() {
  local v
  v=$(security cms -D -i "$APP/embedded.mobileprovision" 2>/dev/null | plutil -extract "$1" raw -o - - 2>/dev/null) || { print 0; return }
  date -j -u -f "%Y-%m-%dT%H:%M:%SZ" "$v" +%s 2>/dev/null || print 0
}

usb_plugged() { ioreg -p IOUSB -l -w0 2>/dev/null | grep -q "\"USB Serial Number\" = \"${UDID//-/}\"" }

reachable() {
  local s
  s=$(xcrun devicectl list devices 2>/dev/null | grep "$CORE_ID" | grep -oE "available|connected[^ ]*( \(no DDI\))?|unavailable" | head -1)
  [[ -n "$s" && "$s" != unavailable ]]
}

# cached profiles of the app and its extension, set aside so Xcode fetches new ones
set_profiles_aside() {
  local dir="$STATE/old-profiles/$(date +%Y%m%d-%H%M%S)" f n
  mkdir -p "$dir"
  for f in "$PROFILES"/*.mobileprovision(N); do
    n=$(security cms -D -i "$f" 2>/dev/null | plutil -extract Name raw -o - - 2>/dev/null)
    [[ "$n" == *com.marwannadiri.goose* ]] && mv "$f" "$dir/"
  done
  print -r -- "$dir"
}
restore_profiles() { local f; for f in "$1"/*.mobileprovision(N); do [[ -e "$PROFILES/${f:t}" ]] || mv "$f" "$PROFILES/"; done }

renew() {
  log "renewing ($1)"
  local aside; aside=$(set_profiles_aside)
  if ! xcodebuild -project "$REPO/GooseSwift.xcodeproj" -scheme GooseSwift -destination "id=$UDID" \
       -derivedDataPath "$DD" -allowProvisioningUpdates -allowProvisioningDeviceRegistration build > "$BUILD_LOG" 2>&1; then
    restore_profiles "$aside"
    if grep -q "No Accounts" "$BUILD_LOG"; then
      log "build failed: Xcode is signed out of the Apple ID"
      notify "Renouvellement impossible : reconnecte ton identifiant Apple dans Xcode › Réglages › Comptes."
    else
      log "build failed (see $BUILD_LOG)"
      notify "Renouvellement de l'app impossible (voir ~/Library/Logs/goose-renew-build.log)."
    fi
    return 1
  fi
  # expired profiles set aside earlier are of no use; keep the last month's
  find "$STATE/old-profiles" -mindepth 1 -maxdepth 1 -type d -mtime +30 -exec rm -rf {} + 2>/dev/null
  if ! xcrun devicectl device install app --device "$CORE_ID" "$APP" >> "$LOG" 2>&1; then
    log "install failed (iPhone locked?)"
    notify "Installation impossible : déverrouille l'iPhone, je réessaie dans $RETRY_MIN min."
    return 1
  fi
  xcrun devicectl device process launch --device "$CORE_ID" com.marwannadiri.goose >> "$LOG" 2>&1 || true
  local exp=$(profile_date ExpirationDate)
  log "renewed until $(date -r $exp '+%Y-%m-%d %H:%M')"
  notify "App renouvelée jusqu'au $(date -r $exp '+%d/%m à %H:%M')."
  return 0
}

# new commits on the checked-out branch: build them aside, install, then move the checkout
maybe_update() {
  [[ "${1:-}" == now ]] || (( $(now) - $(stamp last_fetch) >= UPDATE_MIN * 60 )) || return 0
  set_stamp last_fetch
  local branch target
  branch=$(git -C "$REPO" symbolic-ref --short -q HEAD) || return 0
  git -C "$REPO" fetch -q origin "$branch" >> "$LOG" 2>&1 || { log "update: fetch of $branch failed"; return 0 }
  target=$(git -C "$REPO" rev-parse FETCH_HEAD)
  [[ "$(stamp deployed_commit)" == "$target" ]] && return 0
  [[ "${1:-}" != now && "$(stamp failed_commit)" == "$target" ]] && return 0  # broken: wait for the next commit
  usb_plugged || reachable || return 0
  if [[ -e "$SRC/.git" ]]; then
    git -C "$SRC" checkout -q --detach "$target" >> "$LOG" 2>&1 || { log "update: checkout failed"; return 0 }
  else
    git -C "$REPO" worktree prune >> "$LOG" 2>&1
    git -C "$REPO" worktree add -q --detach "$SRC" "$target" >> "$LOG" 2>&1 || { log "update: worktree failed"; return 0 }
  fi
  log "update: building $branch ${target:0:7}"
  if ! xcodebuild -project "$SRC/GooseSwift.xcodeproj" -scheme GooseSwift -destination "id=$UDID" \
       -derivedDataPath "$DD" -allowProvisioningUpdates -allowProvisioningDeviceRegistration build > "$BUILD_LOG" 2>&1; then
    log "update: build of ${target:0:7} failed (see $BUILD_LOG)"
    set_stamp failed_commit "$target"
    mkdir -p "$RESULTS"
    { print -r -- "commit $target"; grep -E "error:|BUILD FAILED" "$BUILD_LOG" | head -200 } > "$RESULTS/build-failed.log"
    notify "Nouvelle version de mn health : la compilation a échoué, l'app actuelle est gardée."
    return 0
  fi
  rm -f "$RESULTS/build-failed.log"
  if ! xcrun devicectl device install app --device "$CORE_ID" "$APP" >> "$LOG" 2>&1; then
    log "update: install failed (iPhone locked?), retried in $UPDATE_MIN min"
    return 0
  fi
  xcrun devicectl device process launch --device "$CORE_ID" "$BUNDLE_ID" >> "$LOG" 2>&1 || true
  set_stamp deployed_commit "$target"
  if [[ -z "$(git -C "$REPO" status --porcelain --untracked-files=no)" ]]; then
    git -C "$REPO" merge -q --ff-only "$target" >> "$LOG" 2>&1 || log "update: checkout not fast-forwarded"
  else
    log "update: checkout has local changes, left as is"
  fi
  log "update: ${target:0:7} installed"
  notify "Nouvelle version de mn health installée."
}

# the strap lab files of the app, copied next to the repo
maybe_pull_results() {
  (( $(now) - $(stamp last_results) >= RESULTS_MIN * 60 )) || return 0
  set_stamp last_results
  usb_plugged || reachable || return 0
  mkdir -p "$RESULTS"
  xcrun devicectl device copy from --device "$CORE_ID" --domain-type appDataContainer \
    --domain-identifier "$BUNDLE_ID" --source Documents/strap_lab --destination "$RESULTS" > "$STATE/results.log" 2>&1 \
    && log "lab results copied to $RESULTS" || log "lab results: copy failed (see $STATE/results.log)"
}

if [[ "${1:-}" == "--deploy" ]]; then
  maybe_update now
  set_stamp last_results 0; maybe_pull_results
  exit 0
fi
maybe_update
maybe_pull_results

created=$(profile_date CreationDate)
expires=$(profile_date ExpirationDate)
age_h=$(( ($(now) - created) / 3600 ))
left_h=$(( (expires - $(now)) / 3600 ))

if [[ "${1:-}" == "--force" ]]; then
  renew "forced, ${left_h} h left" && set_stamp handled
  exit $?
fi

if usb_plugged; then
  # once per plug-in; a failed attempt is retried every RETRY_MIN minutes while plugged
  [[ "$(stamp plugged)" == 1 && "$(stamp handled)" == 1 ]] && exit 0
  if [[ "$(stamp plugged)" != 1 ]]; then
    set_stamp plugged 1; set_stamp handled 0
    log "iPhone plugged in (profile ${age_h} h old, ${left_h} h left)"
  fi
  if (( created > 0 && age_h < MIN_AGE_H )); then
    log "profile renewed less than ${MIN_AGE_H} h ago: nothing to do"
    set_stamp handled 1; exit 0
  fi
  (( $(now) - $(stamp last_try) < RETRY_MIN * 60 )) && exit 0
  set_stamp last_try
  renew "plugged in, ${left_h} h left" && set_stamp handled 1
  exit 0
fi

[[ "$(stamp plugged)" == 1 ]] && { set_stamp plugged 0; log "iPhone unplugged"; }

# unplugged: over Wi-Fi when the expiry gets close, at most every RETRY_MIN minutes
(( created > 0 && left_h >= RENEW_DAYS * 24 )) && exit 0
(( $(now) - $(stamp last_try) < RETRY_MIN * 60 )) && exit 0
set_stamp last_try
if ! reachable; then
  log "due (${left_h} h left) but the iPhone is not reachable"
  (( left_h <= 24 )) && notify "Signature bientôt expirée : branche l'iPhone au Mac pour la renouveler."
  exit 0
fi
renew "${left_h} h left, over Wi-Fi"
