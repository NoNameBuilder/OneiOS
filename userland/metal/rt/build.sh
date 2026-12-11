#!/bin/bash
# Compatibility launcher for oneios-tool build guest metal-rt. Source patching,
# fixtures, host tools/tests and the iOS static bridge are implemented in Rust.
# M2V_RT_WORK forwards --work; JOBS bounds parallelism (read by the Rust builder;
# a top-level --jobs cannot be passed through this launcher). `ios` requires OUT.a
# (the static library's path); extra arguments are refused (exit 2), not forwarded,
# and a missing action or OUT.a is a usage error (exit 2).
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
. "$ROOT/scripts/lib/oneios-tool.sh"
oneios_tool "$ROOT"
action=${1:-}
[ -n "$action" ] || { echo "usage: userland/metal/rt/build.sh source|check|test|ios OUT.a" >&2; exit 2; }
args=(build guest metal-rt "$action")
[ -z "${M2V_RT_WORK:-}" ] || args+=(--work "$M2V_RT_WORK")
case "$action" in
  source|check|test)
    [ "$#" -eq 1 ] || { echo "usage: userland/metal/rt/build.sh source|check|test|ios OUT.a" >&2; exit 2; } ;;
  ios)
    [ "$#" -eq 2 ] || { echo "usage: userland/metal/rt/build.sh ios OUT.a" >&2; exit 2; }
    args+=(--out "$2") ;;
  *) echo "usage: userland/metal/rt/build.sh source|check|test|ios OUT.a" >&2; exit 2 ;;
esac
exec "$ONEIOS_TOOL" "${args[@]}"
