#!/bin/bash
# make_app.sh EXECUTABLE FOLDER: makes FOLDER/anydiff.app with the executable in it.
# Runs on macOS. The signature is not one of a developer, it only closes the bundle.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
version=$(tr -d '\r' < "$here/../../Cargo.toml" | sed -n 's/^version = "\(.*\)"$/\1/p' | head -n 1)
app=$2/anydiff.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
tr -d '\r' < "$here/Info.plist" | sed "s/@VERSION@/$version/" > "$app/Contents/Info.plist"
cp "$here/anydiff.icns" "$app/Contents/Resources/"
cp "$1" "$app/Contents/MacOS/anydiff"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
