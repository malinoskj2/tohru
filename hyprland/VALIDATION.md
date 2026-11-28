# Evidence and private compositor gates

## Checked in the extraction tree

- Source provenance/scope: `make check` checks SHA-256 for every copied file,
  allowing only the recorded partial-init null guard in bar teardown.
- Compilation: `nix build .#tohru-hyprland` against the exact reviewed
  Hyprland 0.57.2 dev output succeeded without compiler warnings. 0.57 has no
  legacy config, so the deprecated `addConfigKeyword` branch is gone.
- Nested Hyprland 0.57.2 (inside the sandbox's 0.56.2 on sway, captured from
  a headless output): the plugin loads, `hyprctl desktop-effects-capabilities`
  reports the 0.57.2 hash, title bars draw, focus dips shrink and restore,
  recession tilts, shades and blurs behind a matching layer and reverses when
  it closes, and a chooser sheet opens centred on its parent and folds back on
  close. Unloading removed the bars without crashing.
- `make check-abi` uses the real candidate version macros and the actual
  private ABI helper with a fake host-hash boundary; exact matching passes and
  wrong source/dependency hashes fail. Nix runs this as its package check phase.
- Focus restoration checks execute the production restoration helper across
  inward/outward, slide/shrink/combined/flash, floating/tiled, mapped/unmapped,
  changed tiled targets and foreign callback replacement, asserting restoration
  before releasing client sizing. Sheet checks execute the production override
  helper across original absent/false/true values, lower policy, repeated
  cleanup/reuse and observable external false/unset writes. These controlled
  state checks are not real compositor callback/layout/damage evidence.
- Lua example syntax passes `luac -p` (does not establish compositor semantics).
- Packaging expressions parsed with `nix-instantiate --parse`; standalone
  flake resolves offline at the recorded nixpkgs pin. Nix package derivation
  evaluates for x86_64-linux and aarch64-linux. The aarch64 library was
  cross-compiled and its make checks passed under qemu-user, but it was never loaded; there it skips the
  focus dips and chooser transitions, whose function hooks Hyprland refuses off x86_64.
  The x86_64-linux plugin-only Nix build/install/fixup passed; final package
  check-phase validation is recorded in the progress log. No compositor or
  dependency build was needed.
- The shared object has the required `pluginInit`, `pluginExit`,
  `pluginAPIVersion` exports, four selected component init functions, debug
  information/build ID. No extracted glass/panel/managed-rule component.

Development diagnostics live at absolute host paths:

- `/home/jesse/orca/workspaces/tohru/pleamar-effects/.tmp/effects/compile.log`
- `/home/jesse/orca/workspaces/tohru/pleamar-effects/.tmp/effects/compile.sh`
- `/home/jesse/orca/workspaces/tohru/pleamar-effects/.tmp/effects/build-environment.json`
- `/home/jesse/orca/workspaces/tohru/pleamar-effects/.tmp/effects/nix-build-dry-run.log`

These development paths are not standalone package runtime dependencies. The
progress log records later packaging/ABI checks and final commits. No screenshot,
recording, benchmark, live loading, Nix activation or desktop changes were made.
No claim of visual/performance acceptance follows from these static checks.

## Remaining private compositor validation

Request the coordinator's exclusive GPU test slot first. Use a private sandbox
display and D-Bus, exact candidate compositor/plugin derivations, fixed stimulus
and the same reference configuration. Verify the compositor actually presents on
the hardware adapter before recording any visual/performance conclusion. Store
all media under the active tree's `.tmp/` and report absolute host paths.

1. Start the disposable compositor without any old duplicate plugin/hooks;
   load the extracted library, check the distinct capability query, then apply
   examples/effects.lua or the resolved reference-selected configuration.
2. Focus keyboard/mouse repeatedly, including interrupted dips, new-window
   mapping, floating/fullscreen, chooser exclusions and invalid class patterns.
   Confirm render-only shrink sends no smaller client configure and returns to
   exact layout without extra settled frames. Unload during both legs of
   each focus mode, including flash alone/combined, with mapped and unmapped
   windows; inspect restored current values/goals/config and the first client
   configure after releasing shrink. Unrelated/replacement callbacks must survive.
3. Show titlebars only on configured applications; double-click toggles
   maximized state while retaining client fullscreen semantics. Verify transformed
   nested-pass drawing, hidden/grouped windows and fresh config reload.
4. Open/close/cancel/kill GTK portal choosers with and without resolvable parents,
   move either window between workspaces/outputs and destroy parent/chooser.
   Confirm parent restoration, close snapshots, damage and resize behavior.
   Exercise prior noFocus set-property absent/false/true with lower no-focus
   policy, observable external false/unset writes while hidden, normal close,
   workspace changes, parent/chooser destruction and plugin unload. Same-value
   external true writes remain unobservable in the pinned API (UPSTREAM.md).
5. Map the verified optional launcher layer on each output, rapidly toggle,
   destroy the launcher client and remove outputs. Multiple matching layers on
   one output must restore only after the last closes. Other outputs remain
   unchanged; new/moved windows follow the current output recession.
6. Exercise all eight Wayland transforms, scale and output hotplug with animated
   asymmetric client content, fullscreen windows and backdrop blur/shade. Compare
   matched captures against the reference without loading old/new hooks together.
7. Unload during active focus/sheet/recession animations, with hidden/grouped,
   closing and unmapped clients; continue interacting and reload the extracted
   plugin. Verify no residual callbacks/decorations/transformers/dangling passes
   and no crash. Deliberately mismatched build must refuse before hooks start.
8. Run the shell/launcher with plugin absent and on Sway. Optional effects
   absence must not block launcher functionality or create hard Hyprland deps.

The old j2bar `tests/hyprland/` scripts are reference recipes, not passing tests
for this package: several invoke the old bar/glass/managed-rule API and write
media outside this tree. Do not run them unchanged. Port fixture-driven checks
only after the candidate adapter and reference have been verified. Performance
requires the plan's matched trials/presentation evidence and separate accounting;
this extraction alone has none of that evidence.
