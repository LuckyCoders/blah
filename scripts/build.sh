#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release

app="$PWD/.build/Blah.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/blah "$app/Contents/MacOS/Blah"
cp Resources/Info.plist "$app/Contents/Info.plist"
cp LICENSE THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"
actool="${BLAH_XCODE_DIR:-/Applications/Xcode.app/Contents/Developer}/usr/bin/actool"
if [ ! -x "$actool" ]; then
    echo 'Icon compilation requires Xcode 27. Set BLAH_XCODE_DIR to its Contents/Developer directory.' >&2
    exit 1
fi
"$actool" Artwork/Blah.icon \
    --compile "$app/Contents/Resources" \
    --output-format human-readable-text --notices --warnings --errors \
    --output-partial-info-plist .build/icon-info.plist \
    --app-icon Blah --include-all-app-icons \
    --enable-on-demand-resources NO --development-region en \
    --target-device mac --minimum-deployment-target 27.0 --platform macosx
python3 scripts/sign.py "$app"
printf 'Built %s\n' "$app"
