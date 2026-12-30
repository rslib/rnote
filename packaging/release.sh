#!/bin/bash
# release.sh <stable|nightly>: says what a package of this commit is. rnote_client::release reads it.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
printf '{"channel":"%s","version":"%s","commit":"%s","date":"%s","time":%s}\n' "$1" "$version" \
  "$(git rev-parse --short=7 HEAD)" \
  "$(TZ=UTC git log -1 --format=%cd --date=format-local:%F)" "$(git log -1 --format=%ct)"
