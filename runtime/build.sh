#!/bin/bash
# Compatibility entry point for the Android runtime build: delegates to `oneios-tool build runtime "$@"`, after
# building or refreshing the CLI and forcing ONEIOS_ROOT. (A direct CLI call outside a checkout needs ONEIOS_ROOT.)
#   runtime/build.sh [--with-gunyah] STAGE   All into STAGE. Gunyah is included automatically when
#                                            runtime/gunyah/Cargo.toml is present; --with-gunyah/WITH_GUNYAH=1 only
#                                            makes a missing gunyah/Cargo.toml fatal.
#   runtime/build.sh display OUT             Display only (rejected with --with-gunyah)
#   runtime/build.sh gunyah [OUT]            static oneios-gunyah only (default OUT: out/gunyah)
#   runtime/build.sh --test                  host tests (in this shell only as first arg, extra args dropped; the Rust
#                                            CLI accepts it in any position before -- and returns its exit code)
#   -h/--help print the usage and exit 0; any other unknown `-*` option is the usage, exit 2. See docs/building.md 4.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
if [ "${1:-}" = --test ]; then
  exec "$ROOT/runtime/host-tests.sh"
fi
. "$ROOT/scripts/lib/oneios-tool.sh"
oneios_tool "$ROOT"
ONEIOS_ROOT=$ROOT exec "$ONEIOS_TOOL" build runtime "$@"
