# Metal guest build

The OneiOS-owned Metal orchestration is in `oneios-tool build guest metal`; the pinned Mesa and
metal2vulkan build systems remain external implementation details. The default bridge (direct tool) is
**metal2vulkan-rt**. Legacy `624bab3` is available only through the existing explicit `--no-metal-rt`
fallback and is never selected silently by the tool. (The standalone `userland/metal/build.sh` launcher
defaults the other way: legacy `624bab3`, target `24A446`, `out/userland*` — see its header.)

```sh
oneios-tool build guest metal                         # stage, Turnip + RT bridge, plugin, checks, addon
oneios-tool build guest metal --component stage
oneios-tool build guest metal --component turnip,plugin
oneios-tool build guest metal --component finish,addon
oneios-tool build guest metal-rt check                # host m2v-rt-check + abi_smoke
oneios-tool build guest metal-rt test                 # explicit RT unit tests
oneios-tool build guest metal-rt ios --out OUT.a      # arm64e static bridge
```

`--build 24A446|24B156|20F66` (default 24B156; plain `--build 20F66` fails, because the default runtime is rt
and `rt` + 20F66 is rejected — pass `--no-metal-rt` for legacy `624bab3` there), `--out DIR` (default
`out/guest-<build>`, with a `-legacy` suffix under `--no-metal-rt`), `--work DIR` (default `out/metal-rt`, or
`out/metal` for legacy), and `--external DIR` (default `external/`) select the target and paths.
`JOBS=N` or top-level `--jobs N` bounds the work. When both Turnip and Plugin are wanted under rt, they compile
independently and split the same budget (`jobs=1` runs them sequentially, and a single side gets the full budget);
camera-style object/fixture parallelism uses the same control. A normal component
build does **not** run test suites.

The staged source keeps the existing patch-list checksums and resets a work tree when a patch or its list
changes. Turnip records the xcrun SDK/tool paths and the build-turnip script's SHA-256, so a path or script change causes a fresh Meson setup. The
finish step verifies both Mach-O files against the guest stubs (SDK stubs only when guest stubs are
unavailable) and writes `NativeAdrenoMetal.build.json` and `NativeAdrenoMetal.runtime`; the NGPUADD2 addon with CDHashes is the separate `addon` component, not finish. Target marker mismatches are errors (the metal `addon` component alone checks only that); runtime marker mismatches are errors when All/Finish runs or `build guest addon` assembles.

`build guest all` uses this RT path and also requires camera, the compat shim dylibs, the complete sapd kit, and the local
FairPlay/CoreFP materials unless `--no-camera`, `--no-compat`, `--no-sapd`, or `--no-fairplay` is explicit. Kernel and
image FairPlay wiring remain in their own build commands. `scripts/release/release.sh` continues to control
publication policy; this module never publishes a legacy addon.

The old `userland/metal/build.sh` and `userland/metal/rt/build.sh` entry points are compatibility
launchers only; they contain no build orchestration. See `rt/README.md` for the RT patches, runtime
capabilities, host evidence, and phone-boot evidence.
