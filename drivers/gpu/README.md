# GPU

Not owned by the bridges agent (`docs/gpu.md`: Owner: fable-gpu). The kernel side is built by
`oneios-tool kernel gen gpu` into the hosted GPU archive (`kernel/patches/oneios-hosted/gpu/`):
UniXNU-droidvm's virtio-gpu 3D transport (`DroidVMVirtioGpu.cpp` unchanged; the 3D half
`DroidVMVirtioGpu3D.cpp` staged, behind the local `oneios_gpu3d_start` wrapper and the `vgpu-3d` boot
arg) and NativeAdreno's user client with Droid-VM's edits to Publish/Memory (the accelerator class is
staged likewise; `context_type 2` selects the AMDGPU/Radeon path when `oneios-gpu-amd=1`). The host
side is the 3D half of booter's `runtime/xnuhost/src/virtio_gpu.rs` with Droid-VM's patched
virglrenderer `drm2kgsl` on `/dev/kgsl-3d0` (fallbacks: KGSL-SVM, and the amdgpu renderer where the
guest plug-in carries `OneiOSRadeonMetal`; `docs/references.md` section 1, `docs/hardware.md` section 2).
