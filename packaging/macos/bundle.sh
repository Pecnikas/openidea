#!/bin/bash
# Usage: packaging/macos/bundle.sh [--dmg]   (VERSION=x.y.z overrides the ide-gpui crate version)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
dist="$root/dist"
bin="${CARGO_TARGET_DIR:-$root/target}/release/openidea-gpui"
[ -x "$bin" ] || { echo "missing $bin; run: cargo build --release -p ide-gpui" >&2; exit 1; }

# ide-gpui has its own version in its Cargo.toml
version="${VERSION:-$(awk '/^version *=/{gsub(/[" ]/,"",$3);print $3;exit}' "$root/crates/ide-gpui/Cargo.toml")}"
[ -n "$version" ] || { echo "cannot read version from $root/crates/ide-gpui/Cargo.toml" >&2; exit 1; }

app="$dist/OpenIDEA GPUI.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/openidea-gpui"
cp "$here/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
for f in LICENSE NOTICE THIRD_PARTY_LICENSES.md; do cp "$root/$f" "$app/Contents/Resources/$f"; done
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
echo "built $app ($version)"

if [ "${1:-}" = "--dmg" ]; then
  dmg="$dist/OpenIDEA-GPUI-$version-macos-$(uname -m).dmg"
  stage="$(mktemp -d)"
  trap 'rm -rf "$stage"' EXIT
  cp -R "$app" "$stage/"
  for f in LICENSE NOTICE THIRD_PARTY_LICENSES.md; do cp "$root/$f" "$stage/$f"; done
  ln -s /Applications "$stage/Applications"
  rm -f "$dmg"
  hdiutil create -volname "OpenIDEA GPUI" -srcfolder "$stage" -format UDZO -ov "$dmg" >/dev/null
  (cd "$dist" && shasum -a 256 "$(basename "$dmg")" > "$(basename "$dmg").sha256")
  echo "built $dmg"
fi
