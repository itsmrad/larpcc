#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  echo 'LarpCC bundling requires macOS.' >&2
  exit 1
fi
# SwiftPM records the deployment target as the SDK version, which makes macOS
# draw the app in its compatibility style. Record the real SDK instead.
if ! sdk_version="$(xcrun --show-sdk-version)" || [[ -z "$sdk_version" ]]; then
  echo 'Could not determine the macOS SDK version.' >&2
  exit 1
fi
swift build -c release --product LarpCC \
  -Xlinker -platform_version -Xlinker macos -Xlinker 14.0 -Xlinker "$sdk_version"
bin_dir="$(swift build -c release --show-bin-path)"
# The app ships its own larp, built from this same tree, and uses only that one.
repo="$(cd ../.. && pwd)"
cargo build --release --locked --bin larp --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target"
larp="$repo/target/release/larp"
version_json="$("$larp" --version --json)"
# Keys may come in any order; match each one on its own.
version_pattern='"data":[{]"version":"([0-9A-Za-z.+-]+)"[}]'
if [[ "$version_json" != *'"command":"version"'* || "$version_json" != *'"ok":true'* ||
      ! "$version_json" =~ $version_pattern ]]; then
  echo 'Could not read the larp version.' >&2
  exit 1
fi
larp_version="${BASH_REMATCH[1]}"
# Only create/replace the executable and metadata inside this package's output.
app='dist/LarpCC.app'
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers"
# The app refuses a built-in larp in a folder that group or others can write.
chmod 0755 "$app" "$app/Contents" "$app/Contents/MacOS" "$app/Contents/Helpers"
# Replace rather than overwrite, so a running copy keeps its own signed file.
rm -f "$app/Contents/MacOS/LarpCC" "$app/Contents/Helpers/larp"
cp "$bin_dir/LarpCC" "$app/Contents/MacOS/LarpCC"
install -m 0755 "$larp" "$app/Contents/Helpers/larp"
# Apple silicon only runs signed code: give the copied helper a fresh ad-hoc signature, then
# verify it, so macOS never stops larp on launch.
codesign --force --sign - "$app/Contents/Helpers/larp"
codesign --verify --strict "$app/Contents/Helpers/larp"
# SwiftPM Bundle.module resolves its bundle from Bundle.main.bundleURL.
find "$bin_dir" -maxdepth 1 -name '*.bundle' -exec cp -R {} "$app/" \;
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.larpcc.settings</string>
<key>CFBundleName</key><string>LarpCC</string>
<key>CFBundleDisplayName</key><string>LarpCC</string>
<key>CFBundleExecutable</key><string>LarpCC</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
# The app's version handshake: the built-in larp must report exactly this version.
plutil -insert LarpCCLarpVersion -string "$larp_version" "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
echo "Unsigned app: $(pwd)/$app"
