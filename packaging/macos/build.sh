#!/usr/bin/env bash
# Build a macOS .app bundle. Run on macOS with the Xcode command line tools installed:
#   packaging/macos/build.sh
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
version=$(grep -m1 '^version' "$root/Cargo.toml" | cut -d'"' -f2)
cd "$root"

cargo build --release --locked

app="$root/packaging/macos/dist/CellCraft.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

cp target/release/cellcraft "$app/Contents/MacOS/CellCraft"
sed "s/__VERSION__/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"

# Optional icon: drop a 1024x1024 PNG at assets/AppIcon.png and it is converted to .icns here.
if [[ -f assets/AppIcon.png ]]; then
  iconset="$root/packaging/macos/dist/CellCraft.iconset"
  rm -rf "$iconset"
  mkdir -p "$iconset"
  for size in 16 32 128 256 512; do
    sips -z $size $size assets/AppIcon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z $double $double assets/AppIcon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$iconset" -o "$app/Contents/Resources/CellCraft.icns"
  rm -rf "$iconset"
fi

# Ad-hoc signature so the bundle launches locally; replace with your Developer ID for release.
codesign --force --deep --sign - "$app" >/dev/null 2>&1 || \
  echo "warning: ad-hoc codesign failed; the bundle may need signing before it runs" >&2

echo "wrote $app"
