{ lib, callPackage, bash, dbus, craneLib ? callPackage ./crane.nix { } }:
let
  common = {
    pname = "tohru-desktop";
    version = "0.1.0";
    # Build in the crate's directory; its siblings stay reachable as ../ for tests and installation.
    postUnpack = ''
      cd $sourceRoot/desktop
      sourceRoot=.
    '';
    cargoVendorDir = craneLib.vendorCargoDeps { cargoLock = ../desktop/Cargo.lock; };
    nativeCheckInputs = [ bash dbus ];
  };
  cargoExtraArgs = "--locked";
  cargoTestExtraArgs = "";
  cargoArtifacts = craneLib.buildDepsOnly (common // {
    # crane's dummy source keeps only a top-level Cargo.lock.
    dummySrc = craneLib.mkDummySrc {
      src = lib.fileset.toSource { root = ../.; fileset = ../desktop/Cargo.toml; };
      extraDummyScript = "cp ${../desktop/Cargo.lock} $out/desktop/Cargo.lock";
    };
  });
in
craneLib.buildPackage (common // {
  inherit cargoArtifacts cargoExtraArgs cargoTestExtraArgs;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../desktop/Cargo.toml ../desktop/Cargo.lock ../desktop/src ../desktop/tests
      ../bin/tohru-lock ../bin/tohru-session-action ../bin/tohru-native
      ../share ../LICENSE
    ];
  };
  postPatch = ''
    patchShebangs --build ../bin/tohru-lock ../bin/tohru-native
  '';
  passthru = { inherit cargoArtifacts cargoExtraArgs cargoTestExtraArgs; };
  meta = {
    description = "Tohru's desktop helpers, assistant and Discord broker";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
})
