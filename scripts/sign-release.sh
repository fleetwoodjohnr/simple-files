#!/bin/sh
# Signs and publishes a release that CI built, on the computer that holds the release key.
#   scripts/sign-release.sh v0.1.0             verify the draft's provenance, sign, publish
#   scripts/sign-release.sh --refresh v0.1.0   renew the 180-day release information
# Keys: $SIMPLE_FILES_RELEASE_KEYS or ~/.config/simple-files-release (active.key, active.key.pub).
# Needs: gh (signed in with write access; GH_TOKEN selects another account), node, `npm ci`.
set -eu
cd "$(dirname "$0")/.."
refresh=
[ "${1:-}" != --refresh ] || { refresh=1; shift; }
tag=${1:?usage: scripts/sign-release.sh [--refresh] vX.Y.Z}
repo=fleetwoodjohnr/simple-files
keys=${SIMPLE_FILES_RELEASE_KEYS:-$HOME/.config/simple-files-release}
[ -f "$keys/active.key" ] || { echo "no release key in $keys" >&2; exit 1; }
cmp -s "$keys/active.key.pub" src-tauri/update-keys/active.pub || { echo "the key in $keys is not the one built into the app" >&2; exit 1; }
work=$(mktemp -d "${TMPDIR:-/var/tmp}/simple-files-sign.XXXXXX")
trap 'rm -rf "$work"' EXIT
sign() { npx tauri signer sign -f "$keys/active.key" -p '' "$@" > /dev/null; }

if [ -n "$refresh" ]; then
  gh release download "$tag" --repo "$repo" --dir "$work" -p release-meta.json
  node scripts/release-manifest.mjs --refresh "$work/release-meta.json"
  sign "$work/release-meta.json"
  gh release upload "$tag" --repo "$repo" --clobber "$work/release-meta.json" "$work/release-meta.json.sig"
  echo "Renewed the release information for $tag."
  exit 0
fi

[ "$(gh release view "$tag" --repo "$repo" --json isDraft -q .isDraft)" = true ] || { echo "$tag is not a draft release" >&2; exit 1; }
gh release download "$tag" --repo "$repo" --dir "$work"
(cd "$work" && sha256sum --check --quiet SHA256SUMS)
# Every file must have been built by this repository's release workflow from this tag.
for f in "$work"/*; do
  [ "$(basename "$f")" = SHA256SUMS ] && continue
  gh attestation verify "$f" --repo "$repo" --signer-workflow "$repo/.github/workflows/release.yml" --source-ref "refs/tags/$tag" > /dev/null
done
echo "Provenance verified."
for f in "$work"/Simple-Files_*.AppImage "$work"/Simple-Files_*.deb "$work"/Simple-Files_*.rpm; do
  sign --app-version "${tag#v}" "$f"
done
node scripts/release-manifest.mjs "$work" "$tag" "$keys/active.key.pub"
sign "$work/release-meta.json"
sign "$work/SHA256SUMS"
base64 -d "$work/SHA256SUMS.sig" > "$work/SHA256SUMS.minisig"
rm "$work/SHA256SUMS.sig"
gh release upload "$tag" --repo "$repo" --clobber "$work"/*.sig "$work/SHA256SUMS" "$work/SHA256SUMS.minisig" "$work/latest.json" "$work/release-meta.json"
# The app reads releases/latest/download, so the release must be the latest one.
gh release edit "$tag" --repo "$repo" --draft=false --latest
echo "Published https://github.com/$repo/releases/tag/$tag"
