#!/bin/bash
# Work on the hosted machine layer in place, without a full rebuild per change.
#   kernel/hosted-dev.sh base     after a full kernel/build-hosted.sh: record the tree without $PATCH (default
#                                 0001 only — the other series patches stay in `base`; repeatable, index-only)
#   kernel/hosted-dev.sh build    incremental build of the work tree as edited -> out/kernel/current-hosted[-NAME]/xnu.macho
#                                 (lead/unset tree unless HOSTED_OUT names one; device/archives/defconfig rerun anyway)
#   kernel/hosted-dev.sh patch    write kernel/patches/oneios-hosted/<$PATCH> from the work tree (and, when the
#                                 patch is in the build record, tell the build the tree already has it)
# The work tree is out/kernel-hosted[-NAME]/unixnu/oneios/<profile>/oneios_hosted/tree/.cache/xnu-work. There is
# no forced series-reproduces-tree check: a full kernel/build-hosted.sh reuses the edited tree while its signature
# matches the record, and only restarts/reapplies on a signature mismatch (or a missing tree).
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# HOSTED_OUT=NAME selects the work tree of `HOSTED_OUT=NAME kernel/build-hosted.sh` (not `build kernel --out`);
# HOSTED_PATCH=FILE (a name in
# kernel/patches/oneios-hosted, default 0001-hosted-machine-layer.patch) is the patch that `base` leaves out and
# `patch` writes. HOSTED_SERIES is not read here: `build` inherits it (series-file override) while `base`/`patch`
# ignore it, so "add its name to `series`" means the effective series file. A new patch: build with it absent,
# `base`, edit, `patch`, add its name to `series`.
# ONEIOS_OS_PROFILE names the OS profile of the tree (default ios-27.2.1-24B156, as kernel/build-hosted.sh).
# ONEIOS_CRYPTO passes through `build` (default source; switching to original appends its patch to the
# effective series, which changes the signature -> tree restart).
[ "${HOSTED_OUT:-}" != lead ] || HOSTED_OUT=
WORK=$ROOT/out/kernel-hosted${HOSTED_OUT:+-$HOSTED_OUT}/unixnu/oneios/${ONEIOS_OS_PROFILE:-ios-27.2.1-24B156}/oneios_hosted
TREE=$WORK/tree/.cache/xnu-work
PATCH=$ROOT/kernel/patches/oneios-hosted/${HOSTED_PATCH:-0001-hosted-machine-layer.patch}
[ -d "$TREE/.git" ] || { echo "hosted-dev: no work tree; run kernel/build-hosted.sh first" >&2; exit 1; }
tree_now() { ( cd "$TREE" && export GIT_INDEX_FILE=$TREE/.git/hosted-index && git read-tree HEAD && git add -A . >/dev/null 2>&1 && git write-tree ); }
case "${1:-}" in
base)
  now=$(tree_now)
  ( cd "$TREE" && export GIT_INDEX_FILE=$TREE/.git/hosted-index && git read-tree "$now" && { [ ! -e "$PATCH" ] || git apply --cached -R "$PATCH"; } &&
    git update-ref refs/hosted/base "$(git commit-tree "$(git write-tree)" -m base </dev/null)" )
  echo "hosted-dev: base recorded" ;;
patch)
  git -C "$TREE" rev-parse -q --verify refs/hosted/base >/dev/null || { echo "hosted-dev: no base; run 'hosted-dev.sh base' after a full build" >&2; exit 1; }
  now=$(tree_now)
  git -C "$TREE" diff-tree -p --no-renames refs/hosted/base "$now" > "$PATCH.new"
  mv "$PATCH.new" "$PATCH"
  # The build compares each patch's hash with its record and starts the tree over when one differs
  # (`oneios-tool json set` keeps the record's layout: Python's json.dumps indent 2, as the build writes it).
  . "$ROOT/scripts/lib/oneios-tool.sh"
  oneios_tool "$ROOT"
  . "$ROOT/kernel/lib/host.sh"
  # A new patch (not in series yet) is in no record: nothing to set, as before.
  if "$ONEIOS_TOOL" json get "$WORK/xnu-inputs.json" "patches[path=$PATCH].path" > /dev/null 2>&1; then
    "$ONEIOS_TOOL" json set "$WORK/xnu-inputs.json" "patches[path=$PATCH].sha256" "\"$(sha256 "$PATCH")\""
  fi
  echo "hosted-dev: $PATCH ($(grep -c '^diff --git' "$PATCH") files, $(wc -l < "$PATCH") lines)" ;;
build)
  HOSTED_OUT=${HOSTED_OUT:-lead} exec "$ROOT/kernel/build-hosted.sh" ;;
*) sed -n 2,8p "$0"; exit 2 ;;
esac
