#!/bin/bash
# Host tests of runtime/, the shorter set CI runs (the host-tests job, when the plan keeps the runtime lane: the
# tracked */tests/host.sh loop, kernel/tests/host.sh separately; the whole suite with the port, link and package
# checks is runtime/host-tests.sh). No phone and no Apple files. Fail-fast under set -e: the first failing
# command stops the script with its status; there is no summary line.
#   sh tests/return-chord.sh (the switch's return-chord watcher on stand-in nodes), then the native eUICC
#     framing/cleanup fixture built with ${CC:-cc} (no modem)
#   cargo test --workspace --locked: the runtime workspace members' tests (the stub and testkernel crates are not
#     members; the check-arm64 boots below exercise them). The binder ones say "skipped" and pass when there is no
#     binderfs, no user namespace, an unopenable device, or no temp dir; drm2kgsl's GPU scenarios need
#     external/virglrenderer (or $VIRGL) and, for the non-policy ones, /dev/udmabuf
#   cargo fmt --all --check and host cargo clippy --workspace --all-targets --locked -D warnings, plus the same
#     clippy for aarch64-linux-android when the NDK clang below is executable (absent: Android clippy silently
#     skipped, no line)
#   runtime/xnuhost/check-arm64.sh smoke check: smoke is the vCPU machinery alone (no kernel image), check is the
#     five boots of the Rust test kernel, under qemu-aarch64 on a PC or natively on an arm64 host. This script runs
#     it whenever the gates below pass (unlike runtime/host-tests.sh, where it needs QEMU=1); skipped with a line
#     when the NDK clang is missing, or on a non-arm64 host without qemu-aarch64 on PATH (a $QEMU binary path this
#     gate does not see). CC, TMPDIR, HOME, PATH and check-arm64's QEMU/XNUHOST/IMAGE/WORK pass through.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
# Linux tests: on a Mac, runtime/host-tests.sh runs the suite in an arm64 Linux container.
[ "$(uname -s)" != Darwin ] || { echo "runtime: host tests are Linux tests: run runtime/host-tests.sh" >&2; exit 1; }
[ -d "$HOME/.cargo/bin" ] && PATH=$HOME/.cargo/bin:$PATH
# The NDK (runtime/ndk-cc, the build scripts, the tests that probe the NDK's headers; CI sets ANDROID_NDK_ROOT),
# exported before every part though return-chord and the eUICC fixture do not need it:
export NDK=${NDK:-${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-$HOME/Android/Sdk/ndk/28.2.13676358}}}
sh tests/return-chord.sh
# Exercise the native eUICC command framing and cleanup without a modem.
tmp_euicc=$(mktemp -d)
trap 'rm -rf "$tmp_euicc"' EXIT
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror bridges/baseband/vendor/tests/euicc_read_fixture.c -o "$tmp_euicc/euicc"
"$tmp_euicc/euicc"
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
if [ -x "$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android30-clang" ]; then
  cargo clippy --workspace --all-targets --locked --target aarch64-linux-android -- -D warnings
fi
if [ ! -x "$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android30-clang" ]; then
  echo "runtime: no NDK at $NDK: the test kernel's boots skipped"
elif [ "$(uname -m)" != aarch64 ] && ! command -v qemu-aarch64 > /dev/null; then
  echo "runtime: no qemu-aarch64: the test kernel's boots skipped"
else
  xnuhost/check-arm64.sh smoke check
fi
