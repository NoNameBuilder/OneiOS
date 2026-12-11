# tools/sapd

The App Store's storefront-signing service, in Rust (OneiOS's port of ipatool v2.7.0's SAP engine;
docs/sapd.md). When staged and enabled it listens on `127.0.0.1:8099` and signs the App Store / Weather chain's
requests so the catalog can be browsed without an Apple ID (a staged service is enabled by default — `--patch-sapd` is ON by default in the repo image; `--disable-sapd` is the explicit opt-out). The guest-side FairPlay companion, `fairplay_serve.c`, lives in this directory too.

Build and everything else: `docs/sapd.md`, `oneios-tool build guest sapd`, `scripts/sapd/host-test.sh`.
The legacy `scripts/sapd/build.sh` entry point only dispatches to the Rust build.

Subcommands: `sapd serve` (the HTTP service, default), `sapd assets fetch DIR`, `sapd --help`/`-h` (verify and reuse a complete
cache of the four pinned Apple files, downloading only when it is absent or invalid).

**Boundary (docs/sapd.md): it signs, it does not decrypt or bypass.** Apple's servers decide what a
signature may buy; content/install/streaming stay server-gated.

The four Apple files (CoreFP, CommerceKit, CommerceCore, CoreFP.icxs) and the Unicorn build output are
**Apple's / GPL code and are never committed** — they live in git-ignored `out/` (plus the
`$HOME/.cache` fallback and cargo intermediates under `target/`).
Everything tracked in this directory is source and docs (the scripts live in `scripts/sapd/`).

Credit: the engine is a clean Rust re-implementation of `github.com/majd/ipatool/v2@v2.7.0`
`internal/sap` (MIT); the iOS patch in `patches/` is ipatool's; the inject libraries it pairs with
(`inject_mescal.m`, `inject_store.c`) are `oosexgang/hakios-xnu-kernel`'s (MIT for its own work) and are
built from a pinned hakios commit by `oneios-tool build guest sapd --component inject` (docs/references.md).