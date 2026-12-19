#!/bin/sh
# Builds "AI Usage.app", a menu-bar-only app that runs `aiu --tray`.
#
#   scripts/bundle-macos.sh [--universal] [--zip] [--unsigned] [install-dir]
#
#   --universal  build for Apple Silicon and Intel (needs both rustup targets)
#   --zip        also write "AI-Usage-<version>-macos.zip" next to the app
#   --unsigned   stop before signing (the release workflow signs in a separate job)
#   install-dir  where to put the app (default: target/release), e.g. /Applications
set -eu
cd "$(dirname "$0")/.."

universal=0 zip=0 unsigned=0 dest=target/release
for arg in "$@"; do
  case "$arg" in
    --universal) universal=1 ;;
    --zip) zip=1 ;;
    --unsigned) unsigned=1 ;;
    -*) echo "unknown option: $arg" >&2; exit 2 ;;
    *) dest="$arg" ;;
  esac
done

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

# Cargo runs third-party build scripts: never hand them Apple signing material. Signing and
# notarization happen afterwards in scripts/sign-macos.sh, which runs no Cargo.
without_apple_env() {
  env -u APPLE_CERTIFICATE_P12 -u APPLE_CERTIFICATE_PASSWORD -u APPLE_SIGNING_IDENTITY \
    -u APPLE_API_KEY_P8 -u APPLE_API_KEY_PATH -u APPLE_API_KEY_ID -u APPLE_API_ISSUER "$@"
}

# Match LSMinimumSystemVersion below, including any C code built by dependencies.
export MACOSX_DEPLOYMENT_TARGET=11.0

if [ "$universal" = 1 ]; then
  without_apple_env cargo build --release --locked --target aarch64-apple-darwin
  without_apple_env cargo build --release --locked --target x86_64-apple-darwin
  bin=target/aiu-universal
  lipo -create -output "$bin" \
    target/aarch64-apple-darwin/release/aiu target/x86_64-apple-darwin/release/aiu
else
  without_apple_env cargo build --release --locked
  bin=target/release/aiu
fi

app="$dest/AI Usage.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# The binary itself is the app's executable. Started as "AI Usage" with no arguments it
# runs the menu-bar app and loads PATH and API keys from your login shell (any shell, with
# a time limit); errors go to ~/Library/Logs/aiu.log. `aiu` next to it is the same binary
# for the command line (Homebrew links it) and for LaunchAgents written by older versions.
cp "$bin" "$app/Contents/MacOS/AI Usage"
ln -s "AI Usage" "$app/Contents/MacOS/aiu"
cp assets/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
# aiu's own licenses, and those of every crate compiled into it.
cp LICENSE-MIT LICENSE-APACHE "$app/Contents/Resources/"
if [ "$universal" = 1 ]; then
  targets="aarch64-apple-darwin x86_64-apple-darwin"
else
  targets=$(rustc -vV | sed -n 's/^host: //p')
fi
# shellcheck disable=SC2086 # one argument per target
without_apple_env python3 -I scripts/third-party-licenses.py $targets > "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>AI Usage</string>
  <key>CFBundleDisplayName</key><string>AI Usage</string>
  <key>CFBundleIdentifier</key><string>dev.aiu.tray</string>
  <key>CFBundleExecutable</key><string>AI Usage</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHumanReadableCopyright</key><string>MIT OR Apache-2.0</string>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"

echo "Built $app ($version)"
if [ "$unsigned" = 1 ]; then
  exit 0
fi
if [ "$zip" = 1 ]; then
  exec scripts/sign-macos.sh --zip "$app"
fi
exec scripts/sign-macos.sh "$app"
