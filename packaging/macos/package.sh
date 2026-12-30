#!/bin/bash
# package.sh <folder with the programs> <out folder> <name>: makes <name>.dmg with rnote.app.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=$1 out=$2 name=$3
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../../Cargo.toml" | head -1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app=$work/dmg/rnote.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$work/rnote.iconset" "$out"
for program in rnote rnote-engine rnote-mcp rnote-pages; do
  cp "$bin/$program" "$app/Contents/MacOS/"
  strip -S -x "$app/Contents/MacOS/$program"
done
macos=$(vtool -show-build "$app/Contents/MacOS/rnote" | awk '$1 == "minos" { print $2; exit }')
sed -e "s/@VERSION@/$version/" -e "s/@NUMBER@/$(date -u +%Y%m%d)/" -e "s/@MACOS@/$macos/" \
  "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

for size in 16 32 128 256 512; do
  sips -z $size $size "$here/../icon.png" --out "$work/rnote.iconset/icon_${size}x$size.png" > /dev/null
  sips -z $((size * 2)) $((size * 2)) "$here/../icon.png" \
    --out "$work/rnote.iconset/icon_${size}x$size@2x.png" > /dev/null
done
iconutil -c icns "$work/rnote.iconset" -o "$app/Contents/Resources/rnote.icns"

# A Mac with Apple silicon runs only signed programs. This signature has no name in it.
for program in rnote-engine rnote-mcp rnote-pages; do
  codesign --force --sign - "$app/Contents/MacOS/$program"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

ln -s /Applications "$work/dmg/Applications"
hdiutil create -quiet -ov -volname rnote -srcfolder "$work/dmg" -format ULMO "$out/$name.dmg"
