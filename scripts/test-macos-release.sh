#!/bin/bash
set -euo pipefail

dmg="${1:?Specify a DMG}"
version="${2:?Specify the version without v}"
mount="$(mktemp -d "${TMPDIR:-/tmp}/lan-file-share.XXXXXX")"
hdiutil verify "$dmg"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$dmg"
trap 'hdiutil detach "$mount"; if [[ -d "$mount" ]]; then rmdir "$mount"; fi' EXIT

app="$mount/LAN File Share.app"
bin="$app/Contents/MacOS"
codesign --verify --deep --strict --verbose=2 "$app"
lipo "$bin/Launcher" -verify_arch x86_64 arm64
lipo "$bin/lan-file-share" -verify_arch x86_64 arm64
test "$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")" = "${version%%-*}"
test -f "$mount/LICENSE"
test -f "$mount/README.txt"
test "$(readlink "$mount/Applications")" = /Applications
bash "$(dirname "$0")/test-unix-release.sh" "$bin/lan-file-share" "$version"

# Only open the menu bar app on a disposable hosted Mac, never on a developer's desktop.
if [[ "${3:-}" == --test-launcher && "${GITHUB_ACTIONS:-}" == true ]]; then
  port=28766
  url="http://127.0.0.1:$port/manage"
  PORT="$port" "$bin/Launcher" &
  pid=$!
  curl --noproxy '*' -fsS --retry 12 --retry-connrefused --retry-delay 1 --max-time 5 "$url" -o /dev/null
  test -f "$HOME/Library/Application Support/lan-file-share/data/state.db"
  # Ask the app to quit normally, so the delegate also shuts down the Rust service.
  xcrun swift -e 'import AppKit
    guard let pid = Int32(CommandLine.arguments.last!),
          NSRunningApplication(processIdentifier: pid)?.terminate() == true else { exit(1) }' "$pid"
  for _ in {1..30}; do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 0.5
  done
  if kill -0 "$pid" 2>/dev/null; then echo "Launcher failed to quit" >&2; exit 1; fi
  wait "$pid"
  if curl --noproxy '*' -fs --max-time 3 "$url" -o /dev/null; then
    echo "The service was still listening after quitting the app" >&2
    exit 1
  fi
  echo "Menu bar app started and stopped the service."
fi
