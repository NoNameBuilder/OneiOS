#!/bin/bash
# scripts/image/sapd-stage.sh — stage the storefront-signing service (sapd) from LOCAL materials
#     only (the built out/sapd kit: `oneios-tool build guest sapd --ios --inject`, via the
#     scripts/sapd/build.sh launcher; nothing is downloaded here, nothing of Apple's is committed).
#     A thin wrapper over `oneios-tool image sapd-patch` (tools/oneios-tool/crates/oneios-sapd);
#     the positional SET it forwards is parsed but unused — staging goes to --seed-tree/--overlay/
#     --addon/--os-root. A bare run only verifies the materials.
#
# The honest what-this-is (docs/sapd.md): sapd is the Rust port of ipatool's SAP engine that
# makes the App Store / Weather chain's X-Apple-ActionSignature by running Apple's x86-64 CoreFP
# in the Unicorn emulator — storefront/catalog/Today/Weather browse WITHOUT an Apple ID, on the
# phone's own Wi-Fi. In repo image builds it is ON by default (`oneios-tool build image`, opt out
# with --no-sapd); with the patch off the image is byte-for-byte unchanged. It signs, but it does
# NOT decrypt content or bypass purchase: Apple's servers still decide what the signature may buy.
#
#   scripts/image/sapd-stage.sh [SET] [--sapd-dir DIR] [--seed-tree D] [--overlay O]
#                                [--os-root R] [--procs "a b c"] [--store-conf "K=V;K=V"] [--no-launchd]
#                                [--addon D] [--merge DS] [--service-manager] [--no-service-manager] [--disable-sapd]
#   (options as `oneios-tool image sapd-patch`, which see; --opt=value forms are rejected)
# Exits: 0 ok (a bare run verifies only); 1 no local materials or a failure; 2 a wrong command line
# (also --help).
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
die() { echo "sapd-stage: $*" >&2; exit 1; }

. "$ROOT/scripts/lib/oneios-tool.sh"
oneios_tool "$ROOT" || die "no oneios-tool"

args=()
if [ -d "$ROOT/out/sapd" ]; then
  have_dir=0
  for a in "$@"; do [ "$a" = "--sapd-dir" ] && have_dir=1; done
  [ "$have_dir" = 0 ] && args+=(--sapd-dir "$ROOT/out/sapd")
fi
[ $# -gt 0 ] && args+=("$@")
"$ONEIOS_TOOL" image sapd-patch "${args[@]}" || exit $?
echo "sapd-stage: staged.  On the next boot: oneios-init starts sapd — see docs/sapd.md for the evidence lines."