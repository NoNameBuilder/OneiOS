#!/bin/bash
# Compatibility launcher for oneios-tool build guest sapd. The Unicorn, signer,
# verified-asset and optional-injection pipeline is implemented in Rust (external
# unzip/cmake/ninja/patch/tar/ldid still run). This launcher forwards only
# --out/--host/--no-host/--ios/--inject and JOBS=N; the full flag surface
# (--component/--no-assets/--unicorn-*/--hakios-inject-commit, top-level --jobs)
# is `oneios-tool build guest sapd --help` direct. A bare run builds host+assets
# only (out/sapd default): the signer needs --ios, the inject library --inject.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
. "$ROOT/scripts/lib/oneios-tool.sh"
oneios_tool "$ROOT"
args=(build guest sapd)
while [ $# -gt 0 ]; do
  case "$1" in
    --out) args+=(--out "$2"); shift 2 ;;
    --host|--no-host|--ios|--inject) args+=("$1"); shift ;;
    JOBS=*) export JOBS=${1#JOBS=}; shift ;;
    --help|-h) exec "$ONEIOS_TOOL" build guest sapd --help ;;
    *) echo "sapd-build: unknown option $1 (use oneios-tool build guest sapd --help)" >&2; exit 2 ;;
  esac
done
exec "$ONEIOS_TOOL" "${args[@]}"
