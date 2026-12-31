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

echo "$3" > latest.json
sha256sum rnote-* latest.json > SHA256SUMS
build=$(jq -r '"\(.date) (\(.commit))"' latest.json)
notes="Built from trunk, with the newest code. It can have faults that a stable release has not.
Commit: $GITHUB_SHA"

# A run that was stopped can leave a draft, which has no tag.
drafts=$(releases ".[] | select(.isDraft and (.tagName == \"$next\" or (.tagName | test(\"$is_night\")))) | .tagName")
for tag in $drafts; do gh release delete "$tag" --yes; done

# The same commit again, with `force`.
published=$(releases '.[] | select(.isDraft | not) | .tagName')
if grep -qx "$label" <<< "$published"; then gh release delete "$label" --cleanup-tag --yes; fi
gh release create "$label" --prerelease --target "$GITHUB_SHA" --title "nightly $build" --notes "$notes" \
  rnote-* latest.json SHA256SUMS

# install.sh and rnote read the release `nightly`. A new one has the right date, and it is all
# there before the old one goes, so the link is away only for a moment.
gh release create "$next" --draft --prerelease --target "$GITHUB_SHA" --title "nightly (newest): $build" \
  --notes "$notes
The same files as [$label](https://github.com/$GH_REPO/releases/tag/$label). This link always has the newest nightly." \
  rnote-* latest.json SHA256SUMS
if grep -qx nightly <<< "$published"; then gh release delete nightly --cleanup-tag --yes; fi
publish=(gh release edit "$next" --tag nightly --target "$GITHUB_SHA" --draft=false)
"${publish[@]}" || { sleep 10; "${publish[@]}"; }

old=$(releases "[.[] | select((.isDraft | not) and (.tagName | test(\"$is_night\")))]
  | sort_by(.publishedAt) | reverse | .[$keep:][].tagName")
for tag in $old; do gh release delete "$tag" --cleanup-tag --yes; done
