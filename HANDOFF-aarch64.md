> Maintainer to-do list, not user documentation. For what runs where today, see
> [docs/install.md](docs/install.md).

# aarch64: what is left

Delete this file once these are done.

Everything of Tohru's own cross-compiles for aarch64-linux, and its unit tests,
the Hyprland plugin's checks and every scene's `pleamar --check` pass under
qemu-user (`nix/tests/aarch64-cross.nix`, see `docs/nix.md`). Nothing has run
on ARM hardware.

1. Run it on `mac-vm`: `nix build .#packages.aarch64-linux.tohru` natively, the
   bar under Lavapipe (try `PLEAMAR_SWAPCHAIN=1` if Hyprland can't import its
   dmabufs), the voice service on the low profile, and
   `checks.aarch64-linux.compositor-sway` if the guest has `/dev/kvm`.
2. Load `tohru-hyprland` in aarch64 Hyprland and check that
   `hyprctl desktop-effects-capabilities` lists `title-bars` and `recession`.
3. The tests that exec another aarch64 program (the desktop integration tests
   and Pleamar's role-install test) need binfmt or real hardware.
4. The new `ubuntu-24.04-arm` CI and release jobs have never run.
5. In the `nix` repo, when `mac-vm` takes this revision: update `tohru.nix`'s
   "only built and tested for x86_64-linux" comment and `CLAUDE.md`'s `mac-vm`
   line, keep the voice high profile (CUDA, qwen3-tts Python) to `home`, and
   leave `plugin:hyprfocus`/`plugin:hyprsheet` out of `mac-vm`'s Hyprland config.
