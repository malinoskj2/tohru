{ lib, stdenvNoCC, runCommand, writeText, fetchurl, remarshal, pkg-config, makeWrapper, callPackage
, fontconfig, wayland, jq, socat, ffmpeg-headless, findutils, gnugrep, curl, libxkbcommon, linux-pam, libffi, vulkan-loader, libglvnd, python3, dbus
, libnotify, grim, util-linux, systemd, procps, coreutils, wayland-utils, swayidle, mpvpaper, swaybg, wl-clipboard, xdg-terminal-exec
  # Without the voice service nothing for speech is installed; the setting then has nothing to start.
, withVoice ? true
, craneLib ? callPackage ./crane.nix { } }:
let
  pin = builtins.fromJSON (builtins.readFile ../runtime/pleamar/pin.json);
  # Keep documentation/flake/test changes from rebuilding the full runtime.
  foundationSource = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [ ../runtime/Cargo.toml ../runtime/Cargo.lock
      (lib.fileset.fileFilter (file: file.hasExt "rs") ../runtime/src) ../runtime/tests
      ../runtime/pleamar/bindings ../runtime/pleamar/tests/role-install.rs ../LICENSE ];
  };
  source = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [ ../bin ../shell ../share ../docs ../LICENSE ];
  };
  pleamarArchive = fetchurl { url = pin.archive; hash = pin.hash; };
  pleamarPatches = map (name: ../runtime/pleamar/patches + "/${name}")
    (builtins.filter (lib.hasSuffix ".patch") (builtins.attrNames (builtins.readDir ../runtime/pleamar/patches)));
  # The patches' Cargo.toml sections, read during evaluation, so a patch that changes only code keeps the dependency build.
  manifestSections = text: (builtins.foldl' (acc: line:
    let keep = if lib.hasPrefix "--- " line then lib.hasPrefix "--- a/Cargo.toml" line
      else if lib.hasPrefix "diff " line then false else acc.keep;
    in { inherit keep; lines = acc.lines ++ lib.optional keep line; })
    { keep = false; lines = [ ]; } (lib.splitString "\n" text)).lines;
  manifestPatch = writeText "pleamar-manifest.patch" (lib.concatMapStrings (line: line + "\n")
    (lib.concatMap (patch: manifestSections (builtins.readFile patch))
      (builtins.filter (patch: lib.hasInfix "--- a/Cargo.toml" (builtins.readFile patch)) pleamarPatches)));
  # Patched manifests, lock file and an empty stand-in for every upstream Rust file and every target
  # the patched manifests declare: what crane's dependency build needs, and nothing else.
  pleamarDependencySource = runCommand "pleamar-tohru-dependency-source" { nativeBuildInputs = [ remarshal jq ]; } ''
    mkdir upstream
    tar -xzf ${pleamarArchive} --strip-components=1 -C upstream
    cd upstream
    patch -p1 --no-backup-if-mismatch < ${manifestPatch}
    mkdir -p $out/foundation/src
    cp Cargo.toml $out/
    find . -name '*.rs' -printf '%P\n' | while read -r file; do
      mkdir -p "$out/$(dirname "$file")"
      echo 'fn main() {}' > "$out/$file"
    done
    : > $out/src/lib.rs
    cp ${../runtime/pleamar/Cargo.lock} $out/Cargo.lock
    cp ${../runtime/Cargo.toml} $out/foundation/Cargo.toml
    touch $out/foundation/src/lib.rs
    for crate in $out $out/foundation; do
      toml2json "$crate/Cargo.toml" | jq -r '
        .package.name as $package
        | ((.lib // {}) | .path // "src/lib.rs"),
          (.bin // [] | .[] | .path // (if .name == $package then "src/main.rs" else "src/bin/\(.name).rs" end)),
          (.test // [] | .[] | .path // "tests/\(.name).rs"),
          (.bench // [] | .[] | .path // "benches/\(.name).rs"),
          (.example // [] | .[] | .path // "examples/\(.name).rs")' |
        while read -r target; do
          if test ! -e "$crate/$target"; then
            mkdir -p "$(dirname "$crate/$target")"
            echo 'fn main() {}' > "$crate/$target"
          fi
        done
    done
  '';
  pleamarCommon = {
    pname = "pleamar-tohru";
    version = pin.version;
    cargoVendorDir = craneLib.vendorCargoDeps { cargoLock = ../runtime/pleamar/Cargo.lock; };
    nativeBuildInputs = [ pkg-config ];
    # Shared with the dependency build: dbus's pkg-config path is part of the dependencies' fingerprints.
    nativeCheckInputs = [ python3 dbus ];
    buildInputs = [ fontconfig wayland libxkbcommon linux-pam libffi ];
  };
  pleamarArtifacts = craneLib.buildDepsOnly (pleamarCommon // { dummySrc = pleamarDependencySource; });
  cargoExtraArgs = "--locked";
  # Owned native boundaries only; includes the isolated role-install regression.
  # Upstream's broader tests can require desktop services and remain separate.
  cargoTestExtraArgs = "--lib tohru_";
  runtimeUnwrapped = craneLib.buildPackage (pleamarCommon // {
    inherit cargoExtraArgs cargoTestExtraArgs;
    cargoArtifacts = pleamarArtifacts;
    src = pleamarArchive;
    patches = pleamarPatches;
    postPatch = ''
      mkdir foundation
      cp ${foundationSource}/runtime/Cargo.toml ${foundationSource}/runtime/Cargo.lock foundation/
      cp -r ${foundationSource}/runtime/src ${foundationSource}/runtime/tests foundation/
      for binding in settings info; do
        cp ${foundationSource}/runtime/pleamar/bindings/''${binding}_luau.rs src/tohru_$binding.rs
      done
      cp ${foundationSource}/runtime/pleamar/bindings/lock.rs src/tohru_lock.rs
      cp ${foundationSource}/runtime/pleamar/bindings/greeter.rs src/tohru_greeter.rs
      mkdir -p tests/runtime
      cp ${foundationSource}/runtime/pleamar/tests/role-install.rs tests/runtime/
      cp ${../runtime/pleamar/Cargo.lock} Cargo.lock
    '';
    nativeBuildInputs = pleamarCommon.nativeBuildInputs ++ [ makeWrapper ];
    postInstall = ''
      mkdir -p $out/share/licenses/pleamar-tohru
      cp LICENSE THIRD-PARTY.md $out/share/licenses/pleamar-tohru/
      cp ${foundationSource}/LICENSE $out/share/licenses/pleamar-tohru/TOHRU-LICENSE
    '';
    postFixup = ''
      wrapProgram $out/bin/pleamar --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ vulkan-loader libglvnd wayland ]}
    '';
    passthru = { inherit cargoExtraArgs cargoTestExtraArgs; cargoArtifacts = pleamarArtifacts; };
    meta = { license = [ lib.licenses.bsd3 lib.licenses.mit ]; platforms = lib.platforms.linux; };
  });
  runtime = callPackage ./runtime-wrapper.nix { runtime = runtimeUnwrapped; };
  nativeVoice = callPackage ./voice-native.nix { };
  desktop = callPackage ./desktop.nix { };
in stdenvNoCC.mkDerivation {
  pname = "tohru-shell";
  version = lib.fileContents ../VERSION;
  src = source;
  nativeBuildInputs = [ makeWrapper ];
  dontBuild = true;
  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin $out/share/tohru
    install -m755 ${desktop}/bin/* $out/bin/
    cp -r shell $out/share/tohru/
    cp -r share/tohru/. $out/share/tohru/
    cp -r docs $out/share/tohru/
    cp bin/tohru-wallpaper-media $out/bin/
    cp LICENSE $out/share/tohru/LICENSE
    cp bin/tohru bin/tohru-run bin/tohru-settings-run bin/tohru-session-run \
      bin/tohru-launcher-run bin/tohru-notifications-run bin/tohru-lock bin/tohru-greeter bin/tohru-media-art bin/tohru-polkit-run bin/tohru-dev $out/bin/
    wrapProgram $out/bin/tohru --set TOHRU_RUNTIME ${runtime}/bin/pleamar --set TOHRU_VERSION "${lib.fileContents ../VERSION}" --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}"
    wrapProgram $out/bin/tohru-assistant --prefix PATH : ${lib.makeBinPath [ libnotify ]}
    wrapProgram $out/bin/tohru-run \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_SCENE $out/share/tohru/shell/bar.plm
    wrapProgram $out/bin/tohru-settings-run \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_SETTINGS_SCENE $out/share/tohru/shell/settings/settings.plm
    wrapProgram $out/bin/tohru-session-run \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_SESSION_SCENE $out/share/tohru/shell/session/menu.plm
    wrapProgram $out/bin/tohru-launcher-run \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_LAUNCHER_SCENE $out/share/tohru/shell/launcher/entry.plm
    wrapProgram $out/bin/tohru-notifications-run \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_NOTIFICATIONS_SCENE $out/share/tohru/shell/notifications/notifications.plm
    wrapProgram $out/bin/tohru-lock \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_LOCK_SCENE $out/share/tohru/shell/lock/lock.plm \
      --set TOHRU_LOCK_PLAIN_SCENE $out/share/tohru/shell/lock/plain.plm \
      --prefix PATH : ${lib.makeBinPath [ util-linux systemd procps coreutils ]}
    wrapProgram $out/bin/tohru-greeter \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_GREETER_SCENE $out/share/tohru/shell/greeter/greeter.plm \
      --set TOHRU_GREETER_PLAIN_SCENE $out/share/tohru/shell/greeter/plain.plm \
      --prefix PATH : ${lib.makeBinPath [ systemd coreutils ]}
    # Generic output discovery uses wayland-info; Hyprland IPC remains optional.
    wrapProgram $out/bin/tohru-wallpaper \
      --prefix PATH : ${lib.makeBinPath [ wayland-utils mpvpaper swaybg jq socat ffmpeg-headless util-linux coreutils findutils gnugrep ]}
    wrapProgram $out/bin/tohru-media-art \
      --prefix PATH : ${lib.makeBinPath [ curl coreutils ]}
    wrapProgram $out/bin/tohru-screens --prefix PATH : ${lib.makeBinPath [ grim wayland-utils systemd ]}
    wrapProgram $out/bin/tohru-shortcuts --prefix PATH : "$out/bin:${lib.makeBinPath [ systemd coreutils ]}"
    ${lib.optionalString withVoice ''
      makeWrapper ${nativeVoice}/bin/tohru-voice-native $out/bin/tohru-voice \
        --add-flags "--dragon-art $out/share/tohru/shell/assistant/dragon"
    ''}
    wrapProgram $out/bin/tohru-polkit-run \
      --prefix PATH : "$out/bin:${lib.makeBinPath [ fontconfig util-linux systemd coreutils procps wayland-utils swayidle mpvpaper wl-clipboard xdg-terminal-exec ]}" \
      --set TOHRU_RUNTIME ${runtime}/bin/pleamar \
      --set TOHRU_POLKIT_SCENE $out/share/tohru/shell/polkit/polkit.plm
    for program in tohru-idle tohru-session-action tohru-afk-idle; do
      wrapProgram $out/bin/$program --set TOHRU_RUNTIME ${runtime}/bin/pleamar --prefix PATH : "$out/bin:${lib.makeBinPath [ util-linux systemd coreutils procps wayland-utils swayidle ]}"
    done
    runHook postInstall
  '';
  passthru = { inherit runtime nativeVoice desktop withVoice; };
  meta = { license = lib.licenses.mit; platforms = lib.platforms.linux; mainProgram = "tohru-run"; };
}
