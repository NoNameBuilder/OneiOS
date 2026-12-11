#!/bin/bash
# Run a long job in tmux so it survives the session: scripts/bg.sh NAME COMMAND...
# scripts/bg.sh -s NAME shows its state (exits 0 for a named job; bare -s fails under set -u); the log is $ROOT/logs/NAME.log,
# the exit code $ROOT/logs/NAME.exit ('?' if the pane died before writing it).
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p "$ROOT/logs"
if [ "${1:-}" = -s ]; then
  n=$2
  if tmux has-session -t "oneios-$n" 2>/dev/null; then echo "$n: running"; else echo "$n: exit $(cat "$ROOT/logs/$n.exit" 2>/dev/null || echo '?')"; fi
  tail -5 "$ROOT/logs/$n.log" 2>/dev/null || true
  exit 0
fi
n=$1; shift
rm -f "$ROOT/logs/$n.exit"
# tmux starts the job from its server's environment, not from this shell's (a stale server value can leak
# through when the caller's var is unset): HOSTED_OUT (work tree), HOSTED_PATCH (kernel/hosted-dev.sh's patch
# file) and HOSTED_SERIES (hosted_build's series-file override) are passed on explicitly when set here.
vars=()
for v in HOSTED_OUT HOSTED_PATCH HOSTED_SERIES; do [ -z "${!v+x}" ] || vars+=("$v=${!v}"); done
[ ${#vars[@]} -eq 0 ] || set -- env "${vars[@]}" "$@"
cmd=$(printf '%q ' "$@")
tmux new-session -d -s "oneios-$n" -c "$ROOT" "bash -c '$cmd > logs/$n.log 2>&1; echo \$? > logs/$n.exit'"
echo "started $n: logs/$n.log"
