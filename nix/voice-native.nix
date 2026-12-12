{
  lib,
  stdenv,
  callPackage,
  fetchurl,
  makeWrapper,
  onnxruntime,
  pulseaudio,
  espeak-ng,
  craneLib ? callPackage ./crane.nix { },
}:
let
  # Upstream's prebuilt static libraries, per platform. Each archive has the same lib/ layout.
  sherpaArchives = {
    x86_64-linux = {
      arch = "x64";
      hash = "sha256-+SfmldKbjH6j/al+7SFSBLIQ/Vf5+vmQqTN3usCYrVc=";
    };
    aarch64-linux = {
      arch = "aarch64";
      hash = "sha256-EfmGD9TcGK85ekk+6by4jRjGuhsjX7MEHsGj72UiNks=";
    };
  };
  sherpaArchive =
    sherpaArchives.${stdenv.hostPlatform.system}
      or (throw "tohru-voice-native: no sherpa-onnx static libraries for ${stdenv.hostPlatform.system}");
  # Native implementation code only. Model files always remain user configured.
  sherpaLibraries = stdenv.mkDerivation {
    pname = "sherpa-onnx-native-static";
    version = "2.0.3";
    src = fetchurl {
      url = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.3/sherpa-onnx-v2.0.3-linux-${sherpaArchive.arch}-static-lib.tar.bz2";
      inherit (sherpaArchive) hash;
    };
    dontBuild = true;
    installPhase = ''
      mkdir -p $out/lib $out/share/licenses/sherpa-onnx
      cp lib/*.a $out/lib/
      if test -f LICENSE; then cp LICENSE $out/share/licenses/sherpa-onnx/; fi
    '';
    meta = {
      license = lib.licenses.asl20;
      platforms = builtins.attrNames sherpaArchives;
    };
  };
  common = {
    pname = "tohru-voice-native";
    version = "0.1.0";
    # Build in the crate's directory; its siblings stay reachable as ../ for tests and installation.
    postUnpack = ''
      cd $sourceRoot/voice
      sourceRoot=.
    '';
    cargoVendorDir = craneLib.vendorCargoDeps { cargoLock = ../voice/Cargo.lock; };
    SHERPA_ONNX_LIB_DIR = "${sherpaLibraries}/lib";
  };
  cargoExtraArgs = "--locked";
  cargoTestExtraArgs = "";
  cargoArtifacts = craneLib.buildDepsOnly (common // {
    # crane's dummy source keeps only a top-level Cargo.lock.
    dummySrc = craneLib.mkDummySrc {
      src = lib.fileset.toSource { root = ../.; fileset = ../voice/Cargo.toml; };
      extraDummyScript = "cp ${../voice/Cargo.lock} $out/voice/Cargo.lock";
    };
  });
in
craneLib.buildPackage (common // {
  inherit cargoArtifacts cargoExtraArgs cargoTestExtraArgs;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../voice/Cargo.toml
      ../voice/Cargo.lock
      ../voice/src
      ../voice/THIRD-PARTY.md
      ../voice/licenses
      ../shell/assistant/voice
      ../bin/tohru-voice-qwen3-worker
      ../LICENSE
    ];
  };
  nativeBuildInputs = [ makeWrapper ];
  postInstall = ''
    mkdir -p $out/share/tohru/voice
    cp ../shell/assistant/voice/{tohru-tide.bin,wake-keywords.txt,README.md} $out/share/tohru/voice/
    install -Dm644 ../bin/tohru-voice-qwen3-worker $out/libexec/tohru-voice-qwen3-worker
    mkdir -p $out/share/licenses/tohru-voice-native
    cp ../LICENSE THIRD-PARTY.md licenses/* $out/share/licenses/tohru-voice-native/
    wrapProgram $out/bin/tohru-voice-native \
      --set ORT_DYLIB_PATH ${onnxruntime}/lib/libonnxruntime.so \
      --prefix PATH : ${
        lib.makeBinPath [
          pulseaudio
          espeak-ng
        ]
      } \
      --add-flags "--assets $out/share/tohru/voice --high-worker $out/libexec/tohru-voice-qwen3-worker"
  '';
  passthru = { inherit cargoArtifacts cargoExtraArgs cargoTestExtraArgs; };
  meta = {
    description = "Tohru voice service: wake, turn taking, recognition and speech";
    license = [
      lib.licenses.mit
      lib.licenses.asl20
    ];
    platforms = builtins.attrNames sherpaArchives;
    mainProgram = "tohru-voice-native";
  };
})
