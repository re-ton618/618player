#!/usr/bin/env bash
# One platform's part of the update manifest, for `publish` to put together
# with the others and sign (.github/actions/update-part). Run from the
# repository's root, with ARCHIVE, PREVIOUS, BASE_URL, OUT and perhaps LINK.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/previous"
gh release download --repo "$GITHUB_REPOSITORY" --pattern "$PREVIOUS" --dir "$work/previous" ||
  echo "No earlier $PREVIOUS: no patch for it this time."

args=("$(realpath "$ARCHIVE")" --key "$work/part.secret" --notes "$(realpath RELEASE_NOTES.txt)" --base-url "$BASE_URL")
if [ -n "${LINK:-}" ]; then args+=(--link "$LINK"); fi
for file in "$work"/previous/*; do
  if [ -f "$file" ]; then args+=(--previous "$file"); fi
done
mkdir -p "$OUT"
out=$(realpath "$OUT")

# nsh signs with no key but the one nsh.json names.
nsh keygen "$work/part" > /dev/null
jq --arg key "$(tr -d '[:space:]' < "$work/part.pub")" '.updater.publicKey = $key' nsh.json > "$work/nsh.json"
cd "$work"
nsh update-manifest "${args[@]}" -o "$out"
rm "$out/latest.json.sig"
