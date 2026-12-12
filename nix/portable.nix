{ lib, stdenv, runCommand, fetchurl, patchelf, squashfsTools, glibc, libbpf, elfutils, zlib, zstd
, llvmPackages, linuxHeaders, tohru, version ? tohru.version }:
let
  # The host's ld.so.cache is how the bundled loader finds the host's GPU drivers, PAM and its modules.
  glibcHostCache = glibc.overrideAttrs (old: {
    patches = builtins.filter (patch: baseNameOf (toString patch) != "dont-use-system-ld-so-cache.patch") old.patches;
  });
  loader = baseNameOf stdenv.cc.bintools.dynamicLinker;
  arch = stdenv.hostPlatform.uname.processor;
  bpfArch = if stdenv.hostPlatform.isx86_64 then "x86" else "arm64";
  source = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [ ../bin ../shell ../share ../docs ../LICENSE ];
  };
  runtime = tohru.runtime.unwrapped;
  inherit (tohru) desktop;

  binfmtHandler = stdenv.mkDerivation {
    pname = "tohru-origin-binfmt";
    inherit version;
    src = lib.fileset.toSource { root = ./binfmt; fileset = ./binfmt; };
    nativeBuildInputs = [ llvmPackages.clang-unwrapped ];
    buildInputs = [ libbpf elfutils zlib zstd ];
    buildPhase = ''
      runHook preBuild
      clang -O2 -g -target bpf -D__TARGET_ARCH_${bpfArch} \
        -I${libbpf}/include -I${linuxHeaders}/include -c tohru-origin.bpf.c -o tohru-origin.bpf.o
      llvm-strip -g tohru-origin.bpf.o 2>/dev/null || true
      $CC -O2 -Wall -Werror tohru-origin-load.c -lbpf -lelf -lz -o tohru-origin-load
      runHook postBuild
    '';
    installPhase = ''
      install -Dm644 tohru-origin.bpf.o $out/share/tohru-origin/tohru-origin.bpf.o
      install -Dm755 tohru-origin-load $out/bin/tohru-origin-load
    '';
  };

  # One relocatable tree. ELF commands sit in libexec/ with RUNPATH $ORIGIN/../lib and
  # the bundled loader named by an $ORIGIN-relative PT_INTERP.
  tree = stdenv.mkDerivation {
    pname = "tohru-portable-tree";
    inherit version;
    src = source;
    nativeBuildInputs = [ patchelf ];
    dontPatchShebangs = true;
    dontStrip = true;
    dontPatchELF = true;
    dontFixup = true;
    buildPhase = ''
      runHook preBuild
      root=$out/tohru
      mkdir -p $root/bin $root/libexec $root/lib $root/licenses/pleamar
      for script in bin/*; do
        name=''${script#bin/}
        [[ -L $script ]] && continue
        case $name in tohru-native|tohru-dev|tohru-voice-qwen3-worker) continue ;; esac
        install -m755 "$script" $root/bin/$name
      done
      install -m755 ${runtime}/bin/.pleamar-wrapped $root/libexec/pleamar
      for program in ${desktop}/bin/*; do
        install -m755 "$program" $root/libexec/''${program##*/}
      done
      install -m755 ${binfmtHandler}/bin/tohru-origin-load $root/libexec/tohru-origin-load
      install -m755 ${patchelf}/bin/patchelf $root/libexec/patchelf
      cp -r shell share docs $root/
      cp LICENSE $root/LICENSE
      printf '%s\n' ${lib.escapeShellArg version} > $root/VERSION
      cp ${runtime}/share/licenses/pleamar-tohru/* $root/licenses/pleamar/

      # Bundle every library the commands need, except the host's own: glibc comes from the
      # ld.so.cache-reading build, and PAM must be the host's so its modules and config match.
      host_only='^(libpam\.so|libpam_misc\.so|libGL|libEGL|libGLX|libvulkan\.so|ld-linux|libc\.so|libm\.so|libpthread\.so|libdl\.so|librt\.so|libresolv\.so|libutil\.so|libmvec\.so)'
      is_elf() { [[ $(head -c 4 "$1" | tail -c 3) == ELF ]]; }
      declare -A seen=()
      queue=($root/libexec/*)
      while ((''${#queue[@]})); do
        object=''${queue[0]}; queue=("''${queue[@]:1}")
        is_elf "$object" || continue
        rpath=$(patchelf --print-rpath "$object" 2>/dev/null || true)
        for needed in $(patchelf --print-needed "$object"); do
          [[ $needed =~ $host_only || -n ''${seen[$needed]:-} ]] && continue
          seen[$needed]=1
          found=
          for dir in ''${rpath//:/ } ${lib.makeLibraryPath [ stdenv.cc.cc.lib ]}; do
            [[ -e $dir/$needed ]] && { found=$dir/$needed; break; }
          done
          [[ -n $found ]] || { echo "cannot find $needed for $object" >&2; exit 1; }
          install -m644 "$(readlink -f "$found")" $root/lib/$needed
          queue+=("$found")
        done
      done
      for library in ${glibcHostCache}/lib/*.so*; do
        name=''${library##*/}
        case $name in libc.so|libm.so|libpthread.so|*.a) continue ;; esac
        [[ -e $root/lib/$name ]] || install -m644 "$(readlink -f "$library")" $root/lib/$name
      done
      chmod 755 $root/lib/${loader}
      printf '%s\n' ${glibcHostCache.version} > $root/lib/glibc-version
      for library in $root/lib/*; do
        [[ $library == */${loader} ]] && continue
        [[ $library == */glibc-version ]] && continue
        is_elf "$library" || { rm "$library"; continue; }
        chmod u+w "$library"
        patchelf --set-rpath '$ORIGIN' "$library"
      done
      for program in $root/libexec/*; do
        is_elf "$program" || { echo "$program is not an ELF executable" >&2; exit 1; }
        chmod u+w "$program"
        patchelf --set-rpath '$ORIGIN/../lib' --set-interpreter '$ORIGIN/../lib/${loader}' "$program"
      done
      runHook postBuild
    '';
    installPhase = "true";
    passthru = { inherit glibcHostCache binfmtHandler loader; };
  };

  runtimeFile = {
    x86_64 = fetchurl {
      url = "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64";
      hash = "sha256-L8qLRDySUQ8Ug6iD9gBhrQm0a5eLJjHIB82HOkfsJg0=";
    };
    aarch64 = fetchurl {
      url = "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-aarch64";
      hash = "sha256-AMvfz5F8xsD/bTNH1Z4Moff0Wm3xpCig1tinhmTYdEQ=";
    };
  }.${arch};
in {
  inherit tree binfmtHandler glibcHostCache;

  # The BPF binfmt route: bin/ holds the ELF commands themselves, which need the
  # tohru_origin handler registered (binfmt/install.sh) or a one-off relocate.
  binfmtTarball = runCommand "tohru-${arch}-linux-origin.tar.gz" { } ''
    stage=$(mktemp -d)
    cp -r ${tree}/tohru $stage/
    chmod -R u+w $stage/tohru
    root=$stage/tohru
    for program in $root/libexec/*; do
      name=''${program##*/}
      case $name in tohru-origin-load|patchelf) continue ;; esac
      mv "$program" $root/bin/$name
    done
    mkdir -p $root/binfmt
    install -m644 ${binfmtHandler}/share/tohru-origin/tohru-origin.bpf.o $root/binfmt/
    install -m755 ${./binfmt/install.sh} $root/binfmt/install.sh
    install -m755 ${./binfmt/relocate.sh} $root/relocate
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@1 -C $stage -czf $out tohru
  '';

  appimage = runCommand "Tohru-${arch}.AppImage" { nativeBuildInputs = [ squashfsTools ]; } ''
    stage=$(mktemp -d)
    cp -r ${tree}/tohru $stage/AppDir
    chmod -R u+w $stage/AppDir
    root=$stage/AppDir
    rm $root/libexec/tohru-origin-load $root/libexec/patchelf
    bash ${./appimage/make-launchers.sh} $root ${loader}
    install -m755 ${./appimage/AppRun} $root/AppRun
    install -m644 ${./appimage/tohru.desktop} $root/tohru.desktop
    install -m644 ${../shell/brand/mascot.png} $root/tohru.png
    ln -s tohru.png $root/.DirIcon
    mksquashfs $root $stage/root.squashfs -root-owned -noappend -comp zstd -quiet
    cat ${runtimeFile} $stage/root.squashfs > $out
    chmod 755 $out
  '';
}
