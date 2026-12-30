#!/bin/bash
# try.sh <folder of packages> <text of the version>: starts the programs of each package here.
set -euo pipefail
dist=$(cd "$1" && pwd) stamp=$2
work=$(mktemp -d)
mounted=
# The programs in it can take a moment to end.
unmount() {
  [ -z "$mounted" ] || hdiutil detach -quiet "$mounted" || { sleep 3; hdiutil detach -quiet -force "$mounted"; }
  mounted=
}
trap 'unmount; rm -rf "$work"' EXIT
mkdir -p "$work/vault/.rnote"
echo '# A' > "$work/vault/A.md"
screen=()
[ "$(uname)" = Darwin ] || screen=(xvfb-run -a)
cat > "$work/vault/.rnote/config.ts" << 'END'
import { config } from "rnote";
export default config(function* () {});
END

try() {
  local said
  said=$("$@" --version)
  echo "$said"
  [[ $said == *"$stamp"* ]]
  # This starts rnote-engine too, from the folder of rnote.
  "$@" check "$work/vault"
  # A window, on a screen that is not there on Linux.
  RNOTE_DATA_DIR=$work/data RNOTE_RUNTIME_DIR=$work/run ${screen[@]+"${screen[@]}"} \
    "$@" --smoke "$work/vault"
}

for package in "$dist"/*; do
  echo "== $package"
  case $package in
    *.dmg)
      mounted=$work/dmg
      hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mounted" "$package"
      codesign --verify --deep --strict "$mounted/rnote.app"
      try "$mounted/rnote.app/Contents/MacOS/rnote"
      ln -s "$mounted/rnote.app/Contents/MacOS/rnote" "$work/rnote"
      "$work/rnote" check "$work/vault"
      unmount
      ;;
    *.tar.gz)
      tar -C "$work" -xzf "$package"
      try "$work/$(basename "$package" .tar.gz)/bin/rnote"
      ;;
    *.AppImage)
      export APPIMAGE_EXTRACT_AND_RUN=1
      try "$package"
      ln -s "$package" "$work/rnote-mcp"
      said=$("$work/rnote-mcp" --help 2>&1 || true)
      [[ $said == "usage: rnote-mcp"* ]]
      ;;
  esac
done
