#!/bin/bash
# try.sh <folder of packages> <text of release.sh>: starts the programs of each package here.
set -euo pipefail
dist=$(cd "$1" && pwd)
name=$(jq -r '.version + (if .channel == "nightly" then ", nightly \(.date) (\(.commit))" else "" end)' <<< "$2")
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

fail() {
  echo "$1" >&2
  exit 1
}

# try <folder>: starts the four programs in it.
try() {
  local said
  said=$("$1/rnote" --version)
  echo "$said"
  [[ $said == "rnote $name" ]] || fail "this is not rnote $name"
  said=$("$1/rnote-mcp" --help 2>&1 || true)
  [[ $said == "usage: rnote-mcp"* ]] || fail "rnote-mcp: $said"
  "$1/rnote-pages" < /dev/null
  # This starts rnote-engine too, from the folder of rnote.
  "$1/rnote" check "$work/vault"
  # A window, on a screen that is not there on Linux.
  RNOTE_DATA_DIR=$work/data RNOTE_RUNTIME_DIR=$work/run ${screen[@]+"${screen[@]}"} \
    "$1/rnote" --smoke "$work/vault"
}

for package in "$dist"/*; do
  echo "== $package"
  case $package in
    *.dmg)
      mounted=$work/dmg
      hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mounted" "$package"
      codesign --verify --deep --strict "$mounted/rnote.app"
      try "$mounted/rnote.app/Contents/MacOS"
      ln -s "$mounted/rnote.app/Contents/MacOS/rnote" "$work/rnote"
      "$work/rnote" check "$work/vault"
      unmount
      ;;
    *.tar.gz)
      tar -C "$work" -xzf "$package"
      try "$work/$(basename "$package" .tar.gz)/bin"
      ;;
    *.AppImage)
      mkdir "$work/links"
      for program in rnote rnote-mcp rnote-pages; do
        ln -s "$package" "$work/links/$program"
      done
      export APPIMAGE_EXTRACT_AND_RUN=1
      try "$work/links"
      ;;
    *) fail "no package: $package" ;;
  esac
done
