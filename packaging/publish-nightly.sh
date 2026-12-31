#!/bin/bash
# publish-nightly.sh <folder with the packages> <label> <text of release.sh>
# Makes the release of this night, puts the same files in the release `nightly` and keeps the last 7 nights.
# It needs GH_TOKEN, GH_REPO and GITHUB_SHA.
set -euo pipefail
cd "$1"
label=$2
keep=7
next=nightly-next
is_night='^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9a-f]{7,40}$'
[[ $label =~ $is_night ]] || { echo "$label is not the label of a nightly." >&2; exit 1; }

releases() {
  gh release list --limit 1000 --json tagName,isDraft,publishedAt --jq "$1"
}

again() {
  local try
  for try in 1 2 3; do
    "$@" && return
    sleep $((try * 5))
  done
  "$@"
}

set_tag() {
  gh api -X PATCH "repos/$GH_REPO/git/refs/tags/$1" -f sha="$GITHUB_SHA" -F force=true --silent 2> /dev/null ||
    gh api -X POST "repos/$GH_REPO/git/refs" -f ref="refs/tags/$1" -f sha="$GITHUB_SHA" --silent
}

# publish <tag> <title> <notes>: a new release has the right date. All its files are up before an
# old one with this tag goes, so the link is away only for a moment.
publish() {
  gh release create "$next" --draft --prerelease --title "$2" --notes "$3" rnote-* latest.json SHA256SUMS
  # A list that fails must stop the script here, so this is not in the `if` or with `local`.
  local published
  published=$(again releases '.[] | select(.isDraft | not) | .tagName')
  if grep -qx "$1" <<< "$published"; then gh release delete "$1" --yes; fi
  # The tag moves after the delete. The plan of the next night compares it, and must not see it on the old release.
  again set_tag "$1"
  again gh release edit "$next" --tag "$1" --draft=false
}

echo "$3" > latest.json
sha256sum rnote-* latest.json > SHA256SUMS
build=$(jq -r '"\(.date) (\(.commit))"' latest.json)
notes="Built from trunk, with the newest code. It can have faults that a stable release has not.
Commit: $GITHUB_SHA"

# A run that was stopped can leave a draft, which has no tag.
drafts=$(releases ".[] | select(.isDraft and .tagName == \"$next\") | .tagName")
for tag in $drafts; do gh release delete "$tag" --yes; done

publish "$label" "nightly $build" "$notes"
# install.sh and rnote read this one.
publish nightly "nightly (newest): $build" "$notes
The same files as [$label](https://github.com/$GH_REPO/releases/tag/$label). This link always has the newest nightly."

old=$(releases "[.[] | select((.isDraft | not) and (.tagName | test(\"$is_night\")))]
  | sort_by(.publishedAt) | reverse | .[$keep:][].tagName")
for tag in $old; do gh release delete "$tag" --cleanup-tag --yes; done
