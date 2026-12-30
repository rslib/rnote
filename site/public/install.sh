#!/bin/sh
# Installs rnote on a Mac or a Linux PC, with no sudo.
#
#   curl -fsSL https://rslib.github.io/rnote/install.sh | sh
#   curl -fsSL https://rslib.github.io/rnote/install.sh | sh -s -- --nightly
#
# RNOTE_APPS is the folder for rnote.app on a Mac, in place of /Applications.
set -eu

releases=https://github.com/rslib/rnote/releases

fail() {
  echo "rnote was not installed. $1" >&2
  exit 1
}

usage() {
  echo "usage: install.sh [--nightly]"
  echo "  --nightly  the newest code in place of the last stable version"
}

get() {
  # Some versions of curl end with no error after a 404 when --retry is there.
  curl -fsSL --retry 3 --proto '=https' -o "$2" "$1" && [ -s "$2" ]
}

sum_of() {
  if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}

# A program that starts here has all the libraries that it needs.
try() {
  said=$("$1" --version 2>&1) || fail "It does not start on this system:
$said"
}

is_open() {
  pgrep -u "$(id -u)" -f "^$1( |\$)" > /dev/null
}

install_mac() {
  apps=${RNOTE_APPS:-/Applications}
  [ -w "$apps" ] || apps=$HOME/Applications
  app=$apps/rnote.app
  ! is_open "$app/Contents/MacOS/rnote" || fail "Quit rnote first, then run this again."

  mkdir "$work/disk"
  hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/disk" "$1"
  mounted=$work/disk
  codesign --verify --deep --strict "$mounted/rnote.app" || fail "The app in the package is damaged."
  try "$mounted/rnote.app/Contents/MacOS/rnote"
  mkdir -p "$apps"
  # The copy is complete before the old app goes away.
  rm -rf "$app.new"
  cp -R "$mounted/rnote.app" "$app.new"
  rm -rf "$app"
  mv "$app.new" "$app"

  mkdir -p "$bin"
  for program in rnote rnote-mcp; do
    if [ -e "$bin/$program" ] && [ ! -L "$bin/$program" ]; then
      echo "$bin/$program is a program of yours, so it stays as it is."
    else
      ln -sfn "$app/Contents/MacOS/$program" "$bin/$program"
    fi
  done
  echo "Installed $said in $app"
}

install_linux() {
  ! is_open "$bin/rnote" || fail "Quit rnote first, then run this again."
  mkdir "$work/tree"
  tar -C "$work/tree" --strip-components=1 -xzf "$1"
  try "$work/tree/bin/rnote"
  (cd "$work/tree" && find . -type f) > "$work/files"
  while read -r file; do
    to=$HOME/.local/${file#./}
    mkdir -p "$(dirname "$to")"
    # A move, so a program that still runs keeps its old file.
    cp "$work/tree/$file" "$to.new"
    mv -f "$to.new" "$to"
  done < "$work/files"
  echo "Installed $said in $bin"
}

main() {
  from=$releases/latest/download
  for word in "$@"; do
    case $word in
      --nightly) from=$releases/download/nightly ;;
      -h | --help) usage; exit ;;
      *) usage >&2; exit 2 ;;
    esac
  done

  case $(uname -s)-$(uname -m) in
    Darwin-arm64) end=-macos-arm64.dmg ;;
    Linux-x86_64) end=-linux-x86_64.tar.gz ;;
    Linux-aarch64 | Linux-arm64) end=-linux-aarch64.tar.gz ;;
    *) fail "There is no package for $(uname -s) on $(uname -m). To build it, see https://github.com/rslib/rnote#build-from-source" ;;
  esac

  bin=$HOME/.local/bin
  mounted=
  work=$(mktemp -d)
  trap '[ -z "$mounted" ] || hdiutil detach -quiet -force "$mounted"; rm -rf "$work"' EXIT
  trap 'exit 1' INT TERM HUP

  if ! get "$from/SHA256SUMS" "$work/sums" 2> "$work/error"; then
    case $from in
      */nightly) fail "GitHub did not give the list of files: $(cat "$work/error")" ;;
      *) fail "There is no stable version yet, or GitHub does not answer. Add --nightly to get the newest code." ;;
    esac
  fi
  name=$(awk -v end="$end" 'substr($2, length($2) - length(end) + 1) == end { print $2; exit }' "$work/sums")
  want=$(awk -v name="$name" '$2 == name { print $1; exit }' "$work/sums")
  [ -n "$name" ] || fail "The release has no file for this computer."

  echo "Getting $name"
  get "$from/$name" "$work/package" || fail "The download stopped."
  [ "$(sum_of "$work/package")" = "$want" ] || fail "The file is not the one that was published. Try again."

  case $end in
    *.dmg) install_mac "$work/package" ;;
    *) install_linux "$work/package" ;;
  esac

  case :$PATH: in
    *:"$bin":*) echo "Start it with: rnote ~/Notes" ;;
    *)
      echo "Start it with: $bin/rnote ~/Notes"
      echo "To type only rnote, add this line to ~/.profile, or to ~/.zprofile on a Mac:"
      # shellcheck disable=SC2016
      echo '  export PATH="$HOME/.local/bin:$PATH"'
      ;;
  esac
}

# The last line, so a download that stops in the middle runs nothing.
main "$@"
