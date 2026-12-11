#!/bin/bash
# scripts/image/corefp-stage.sh — the CoreFP/FairPlay patch of an ALREADY-BUILT image set, from LOCAL
#     materials only (nothing is downloaded here; the APK-extracted libCoreFP.so set lives in inputs/ or
#     out/, both git-ignored, and the repo never carries Apple binaries). A thin wrapper over the one place
#     the patch lives: `oneios-tool image fairplay-patch` (tools/oneios-tool/crates/oneios-corefp/src/patch.rs).
#     The make-image flow calls that patch in-process; this script is the standalone entry point.
#
# The honest what-this-is (docs/userland.md "App Store and FairPlay"): the kernel-side FairPlayIOKit bridge
# (series 0118, oneios-tool kernel gen fairplay — the service that makes fairplayd's IOKit channel complete
# instead of hanging) is built into a kernel with the fairplay archive; patch --kernel copies that kernel
# beside the set (kernel-out), it is not inserted into the set. The staged lib set — Apple Music Android's
# libCoreFP.so, an ARM64 Android ELF importing only bionic libc, which iOS's dyld cannot load (Mach-O) and
# which contains no FairPlay key code — is the audit artifact of the selector mapping the staged boot logs.
# In repo image builds the patch is ON by default (--no-fairplay opts out); running this script standalone
# patches the set you name. It is not a release payload by itself.
#
#   scripts/image/corefp-stage.sh [SET] [--set SET] [--libs DIR] [--kernel KC] [--kernel-out DIR]
#                                 [--seed-tree DATA] [--overlay O]
#   (options as `oneios-tool image fairplay-patch`, which see; there is no --src)
# Exits: 0 patched and verified; 1 no local inputs or a verification failure; 2 a wrong command line.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
die() { echo "corefp-stage: $*" >&2; exit 1; }

. "$ROOT/scripts/lib/oneios-tool.sh"
oneios_tool "$ROOT" || die "no oneios-tool"

# a default source only when inputs/corefp exists as a directory (never a download; its contents are
# verified by the patch, and an empty dir fails there)
args=()
if [ -d "$ROOT/inputs/corefp" ]; then
  have_libs=0
  for a in "$@"; do [ "$a" = "--libs" ] && have_libs=1; done
  [ "$have_libs" = 0 ] && args+=(--libs "$ROOT/inputs/corefp")
fi
[ $# -gt 0 ] && args+=("$@")
"$ONEIOS_TOOL" image fairplay-patch "${args[@]}" || exit $?
echo "corefp-stage: staged.  On the phone after the next staged boot: oneios-tool corefp boot LOG"