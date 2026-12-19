#!/bin/bash
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
source_dir="$script_dir/native"
output_root="${1:?Usage: build-helper.sh /path/to/output-directory}"
mkdir -p "$output_root"
output_root="$(cd "$output_root" && pwd)"
bundle="$output_root/Sonatry Capture.app"
build_dir="$(mktemp -d "${TMPDIR:-/tmp}/sonatry-capture.XXXXXX")"
trap 'rm -rf "$build_dir"' EXIT

architecture="$(uname -m)"
if [[ "$architecture" != "arm64" && "$architecture" != "x86_64" ]]; then
  echo "Unsupported macOS architecture: $architecture" >&2
  exit 1
fi
xcrun clang -std=c11 -O2 -mmacosx-version-min=14.2 -c "$source_dir/CaptureRing.c" -o "$build_dir/CaptureRing.o"
xcrun swiftc -O -target "$architecture-apple-macos14.2" -import-objc-header "$source_dir/CaptureRing.h" \
  "$source_dir"/*.swift "$build_dir/CaptureRing.o" -framework CoreAudio -framework AVFoundation \
  -o "$build_dir/Sonatry.Capture.MacOS"
mkdir -p "$bundle/Contents/MacOS"
cp "$source_dir/Info.plist" "$bundle/Contents/Info.plist"
cp "$build_dir/Sonatry.Capture.MacOS" "$bundle/Contents/MacOS/Sonatry.Capture.MacOS"
codesign --force --sign - --identifier com.sonatry.capture --options runtime \
  --entitlements "$source_dir/Entitlements.plist" "$bundle"
codesign --verify --strict "$bundle"
echo "$bundle/Contents/MacOS/Sonatry.Capture.MacOS"
