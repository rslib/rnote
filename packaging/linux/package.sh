#!/bin/bash
# package.sh <folder with the programs> <out folder> <name>: makes <name>.tar.gz and <name>.AppImage.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$here/../..
bin=$1 name=$3
mkdir -p "$2"
out=$(cd "$2" && pwd)
id=io.github.rslib.rnote
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

arch=$(uname -m)
tool=1.9.1 runtime=20251108
case $arch in
  x86_64)
    tool_sum=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
    runtime_sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
    ;;
  aarch64)
    tool_sum=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
    runtime_sum=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
    ;;
  *) echo "no AppImage tool for $arch" >&2; exit 1 ;;
esac

# The same tree for both: bin and share, as in /usr or ~/.local.
tree=$work/$name
mkdir -p "$tree/bin" "$tree/share/applications" "$tree/share/icons/hicolor/scalable/apps" \
  "$tree/share/icons/hicolor/512x512/apps" "$tree/share/licenses/rnote"
for program in rnote rnote-engine rnote-mcp rnote-pages; do
  install -m 755 "$bin/$program" "$tree/bin/"
  strip --strip-debug "$tree/bin/$program"
done
install -m 644 "$here/$id.desktop" "$tree/share/applications/"
install -m 644 "$root/packaging/icon.svg" "$tree/share/icons/hicolor/scalable/apps/$id.svg"
install -m 644 "$root/packaging/icon-512.png" "$tree/share/icons/hicolor/512x512/apps/$id.png"
install -m 644 "$root/LICENSE" "$tree/share/licenses/rnote/"
tar -C "$work" -czf "$out/$name.tar.gz" "$name"

app=$work/rnote.AppDir
mkdir "$app"
cp -r "$tree" "$app/usr"
install -m 755 "$here/AppRun" "$app/AppRun"
cp "$here/$id.desktop" "$app/"
cp "$root/packaging/icon-512.png" "$app/$id.png"
ln -s "$id.png" "$app/.DirIcon"

# Not each desktop has these. The rest is on all of them, and must match the system.
mkdir -p "$app/usr/lib"
for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
  cp -L "$(ldd "$bin/rnote" | awk -v lib="$lib" '$1 == lib { print $3 }')" "$app/usr/lib/$lib"
  patchelf --set-rpath '$ORIGIN' "$app/usr/lib/$lib"
done
patchelf --set-rpath '$ORIGIN/../lib' "$app/usr/bin/rnote"

fetch() {
  curl -fsSL --retry 3 -o "$work/$1" "$2"
  echo "$3  $work/$1" | sha256sum --check --quiet
}
releases=https://github.com/AppImage
fetch tool "$releases/appimagetool/releases/download/$tool/appimagetool-$arch.AppImage" "$tool_sum"
fetch runtime "$releases/type2-runtime/releases/download/$runtime/runtime-$arch" "$runtime_sum"
chmod +x "$work/tool"
# A machine that builds has no FUSE, so the tool unpacks itself.
ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$work/tool" --no-appstream \
  --runtime-file "$work/runtime" "$app" "$out/$name.AppImage"
