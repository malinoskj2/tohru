# Cross-compiles Tohru's native code for aarch64-linux on an x86_64 host and runs its unit tests
# under qemu-user, without binfmt. Only Tohru's own packages build: the cross toolchains and
# the native aarch64 libraries come from the binary cache. Tests that exec another aarch64
# program (the integration tests, Pleamar's role-install re-exec) need binfmt and are left out.
#
#   nix build -L --impure --expr 'let f = builtins.getFlake "git+file://'"$PWD"'"; in
#     (import ./nix/tests/aarch64-cross.nix { inherit (f.inputs) nixpkgs hyprland-nixpkgs; }).all'
{ nixpkgs, hyprland-nixpkgs }:
let
  x86 = import nixpkgs { system = "x86_64-linux"; };
  cross = x86.pkgsCross.aarch64-multiplatform;
  arm = import nixpkgs { system = "aarch64-linux"; };
  inherit (x86) lib;
  qemu = "${x86.qemu-user}/bin/qemu-aarch64";
  tohru = cross.callPackage ../default.nix { };

  emulated = { extra ? [ ], flags ? null, skip ? [ ] }: drv: drv.overrideAttrs (old: {
    pname = old.pname + "-qemu-tests";
    nativeBuildInputs = old.nativeBuildInputs ++ extra;
    postBuild = (old.postBuild or "") + ''
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER=${qemu}
      cargoWithProfile test ${old.passthru.cargoExtraArgs} ${if flags == null then old.passthru.cargoTestExtraArgs else lib.concatStringsSep " " flags} \
        -- ${lib.concatMapStringsSep " " (name: "--skip=${name}") skip}
    '';
  });

  hx = import hyprland-nixpkgs { system = "x86_64-linux"; };
  hcross = hx.pkgsCross.aarch64-multiplatform;
  nativePlugin = (import hyprland-nixpkgs { system = "aarch64-linux"; }).callPackage ../../hyprland/package.nix { };
  # The native aarch64 plugin's inputs supply the headers and pkg-config files the cross compiler uses.
  pluginInputs = builtins.filter lib.isDerivation (lib.unique (lib.closePropagation
    (nativePlugin.buildInputs ++ nativePlugin.propagatedBuildInputs ++ nativePlugin.nativeBuildInputs)));
  pluginOutputs = lib.concatMap (d: map (o: d.${o}) (d.outputs or [ "out" ])) pluginInputs;
  packages = "pixman-1 libdrm hyprland pangocairo libinput libudev wayland-server xkbcommon lua";
in rec {
  runtime = emulated {
    extra = [ x86.python3 x86.dbus ];
    skip = [ "tohru_shell_role_alone_installs_shell_settings" ];
  } tohru.runtime.unwrapped;
  desktop = emulated { extra = [ x86.bash x86.dbus ]; flags = [ "--lib" ]; } tohru.desktop;
  # The voice service only references these at run time, so the cached native builds serve.
  voice = emulated { extra = [ x86.python3 ]; }
    (cross.callPackage ../voice-native.nix { inherit (arm) onnxruntime pulseaudio espeak-ng; });

  hyprland = hx.stdenvNoCC.mkDerivation {
    name = "tohru-hyprland-aarch64-cross";
    src = lib.cleanSource ../../hyprland;
    nativeBuildInputs = [ hcross.stdenv.cc hx.pkg-config hx.gnumake ];
    PKG_CONFIG_PATH = lib.concatStringsSep ":" [
      (lib.makeSearchPathOutput "dev" "lib/pkgconfig" pluginOutputs)
      (lib.makeSearchPath "share/pkgconfig" pluginOutputs)
      (lib.makeSearchPath "lib/pkgconfig" pluginOutputs)
    ];
    CPPFLAGS = lib.concatMapStringsSep " " (o: "-isystem ${o}/include")
      (builtins.filter (o: builtins.pathExists "${o}/include") pluginOutputs);
    LDFLAGS = lib.concatMapStringsSep " " (o: "-L${o}/lib") pluginOutputs;
    buildPhase = ''
      make -j$NIX_BUILD_CORES CXX=aarch64-unknown-linux-gnu-g++
      # The Makefile's checks run their programs directly, so build them here for qemu.
      aarch64-unknown-linux-gnu-g++ -Itests/stubs $CPPFLAGS $(pkg-config --cflags ${packages}) -std=c++2b tests/abi.cpp -o check-abi
      aarch64-unknown-linux-gnu-g++ -std=c++2b -Wall -Wextra tests/focus-restoration.cpp -o check-focus
      aarch64-unknown-linux-gnu-g++ -std=c++2b -Wall -Wextra tests/sheet-no-focus.cpp -o check-sheet
      for check in check-abi check-focus check-sheet; do ${qemu} ./$check; done
    '';
    installPhase = "install -Dm755 libtohru-hyprland.so $out/lib/libtohru-hyprland.so";
  };

  # Every shell scene must pass the aarch64 Pleamar's --check.
  scenes = x86.runCommand "tohru-aarch64-scene-checks" { } ''
    cd ${lib.fileset.toSource { root = ../..; fileset = ../../shell; }}
    for scene in $(grep -rlE --include='*.plm' '^scene ' shell | sort); do
      ${qemu} ${runtime}/bin/.pleamar-wrapped --check "$scene"
    done
    touch $out
  '';

  all = x86.linkFarmFromDrvs "tohru-aarch64-cross" [ runtime desktop voice hyprland scenes ];
}
