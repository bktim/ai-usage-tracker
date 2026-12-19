#!/bin/sh
# Signs a built "AI Usage.app" and optionally zips and notarizes it. Runs no Cargo and no other
# third-party code, so it is the only place Apple signing material is needed (see
# scripts/check-release-isolation.py).
#
#   scripts/sign-macos.sh [--zip] <path/to/AI Usage.app>
#
#   --zip  also write "AI-Usage-<version>-macos.zip" next to the app
#
# With APPLE_SIGNING_IDENTITY ("Developer ID Application: …" in the keychain), a Developer
# ID signature with the hardened runtime, ready for notarization. Without it, an ad-hoc
# signature: required on Apple Silicon, but Gatekeeper blocks the first launch of a
# downloaded copy (see the README for how to allow it). With --zip, APPLE_SIGNING_IDENTITY,
# APPLE_API_KEY_PATH, APPLE_API_KEY_ID and APPLE_API_ISSUER, the zip is notarized and stapled.
set -eu

zip=0 app=
for arg in "$@"; do
  case "$arg" in
    --zip) zip=1 ;;
    -*) echo "unknown option: $arg" >&2; exit 2 ;;
    *) app="$arg" ;;
  esac
done
if [ -z "$app" ] || [ ! -d "$app" ]; then
  echo "usage: $0 [--zip] <path/to/AI Usage.app>" >&2
  exit 2
fi

version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$app"
  codesign --verify --strict --verbose=2 "$app"
else
  codesign --force --sign - "$app"
fi
echo "Signed $app ($version)"

if [ "$zip" = 1 ]; then
  out="$(dirname "$app")/AI-Usage-$version-macos.zip"
  rm -f "$out"
  ditto -c -k --keepParent "$app" "$out"
  if [ -n "${APPLE_SIGNING_IDENTITY:-}" ] && [ -n "${APPLE_API_KEY_PATH:-}" ]; then
    xcrun notarytool submit "$out" --wait \
      --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER"
    xcrun stapler staple "$app"
    rm -f "$out"
    ditto -c -k --keepParent "$app" "$out"
    spctl --assess --type execute --verbose "$app"
  fi
  echo "Wrote $out"
fi
