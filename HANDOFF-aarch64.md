# Handoff: aarch64-linux support

Branch: `claude/bold-clarke-qe5hap`. Delete this file once the branch lands.

## What changed

- `flake.nix` exports `packages`, `apps` and `checks` for `aarch64-linux` as
  well as `x86_64-linux`.
- `nix/voice-native.nix` picks upstream's prebuilt sherpa-onnx 2.0.3 static
  libraries by host system. The aarch64 archive
  (`sherpa-onnx-v2.0.3-linux-aarch64-static-lib.tar.bz2`) has the same `lib/`
  layout as the x64 one, and its hash is recorded there. Its `meta.platforms`
  is now both systems.
- `nix/tests/compositors.nix` loads the Lavapipe ICD named for the host CPU
  (`lvp_icd.aarch64.json` on arm) instead of hard-coding x86_64.
- `docs/nix.md` describes the outputs as `<system>`.

Nothing else in the tree is architecture-specific: no `target_arch` or
intrinsics in `runtime/`, `voice/` or `desktop/`, and the Hyprland plugin's
Makefile has no `-march` flags. The x86_64-only release tarball
(`docs/manual-install.md`, `docs/standalone.md`) is unchanged.

## What is verified

- Every aarch64 output evaluates: `tohru`, `pleamar-runtime`,
  `tohru-voice-native`, `tohru-hyprland`, the apps, and the four checks
  (`compositor-sway`, `compositor-weston`, `greeter-hyprland`, `greeter-sway`).
- The aarch64 `sherpa-onnx-native-static` derivation built (fetch, hash and
  unpack), in a cross-build from x86_64.

## What is not verified

Nothing of Tohru's own was compiled for aarch64. The cross-build was stopped
while it was still building dependencies from source (onnxruntime, boost,
GTK, ffmpeg and about 600 others), because cache.nixos.org has no
cross-compiled outputs. Still open:

1. Pleamar (`pleamar-tohru`), `tohru-voice-native` (links the aarch64
   sherpa/onnxruntime static libs) and `tohru-desktop` compiling for aarch64.
2. `tohru-hyprland` against Hyprland 0.57.2 on aarch64.
3. Anything running: the bar, the voice service, the VM checks.

## How to finish

### Option A: native on `mac-vm` (fast, and the real test)

Dependencies come from the binary cache, so only Tohru's packages compile.

```sh
nix build -L github:malinoskj2/tohru/claude/bold-clarke-qe5hap#packages.aarch64-linux.tohru
nix build -L github:malinoskj2/tohru/claude/bold-clarke-qe5hap#packages.aarch64-linux.tohru-hyprland
nix build -L github:malinoskj2/tohru/claude/bold-clarke-qe5hap#checks.aarch64-linux.compositor-sway
```

The VM checks need KVM inside the VMware guest (nested virtualisation);
skip them if `/dev/kvm` is missing.

### Option B: cross-compile on `home`

`home` has no `boot.binfmt.emulatedSystems`, so it can't build aarch64
natively, but it can cross-compile. This proves compilation only, not that
anything runs. From a checkout of this branch:

```sh
nix build -L --keep-going --no-link --impure --expr '
  let
    f = builtins.getFlake ("git+file://" + toString ./.);
    p = (import f.inputs.nixpkgs { system = "x86_64-linux"; }).pkgsCross.aarch64-multiplatform;
    t = p.callPackage ./nix/default.nix { };
  in [ t.runtime.unwrapped t.nativeVoice t.desktop ]'
```

Expect a long first run (onnxruntime and boost dominate). Go's
`loadinternal: cannot find runtime/cgo` and boost's b2 `No best alternative`
lines are harmless.

Option C: add `boot.binfmt.emulatedSystems = [ "aarch64-linux" ];` to `home`
and build the flake outputs directly. Cached dependencies are fetched, and
only Tohru's packages build under QEMU (slow for Rust, but no
cross-compilation quirks). That is a host change in the `nix` repo, so it
goes through Tohru's normal land/switch.

## Running it on `mac-vm` afterwards

The `nix` repo needs no flake change:
`users/jesse/hyprland-desktop/tohru.nix` already takes
`inputs.tohru.packages.${system}.default or null`, so `mac-vm` gets the shell
once the `tohru` input points at a revision with this change. Update its
comment ("only built and tested for x86_64-linux") and `CLAUDE.md`'s `mac-vm`
line at the same time, and check the parts of `tohru.nix` that assume
`home`: the voice settings (CUDA cache, the qwen3-tts Python), which are
x86_64/NVIDIA-only.

A VMware Fusion guest has no Vulkan driver, so Pleamar's wgpu renderer will
fall back to Mesa Lavapipe (software Vulkan), which the compositor checks
already exercise. Expect it to work but cost CPU. If Hyprland's renderer
can't import Pleamar's dmabuf frames there, try `PLEAMAR_SWAPCHAIN=1`, as
the greeter checks do.
