{ lib, runCommand, patchelf, writeText, writeScript, closureInfo, qemu_test, cpio, gzip, glibc, busybox, bash, coreutils
, linux-pam, linux_7_3, binfmtTarball }:
let
  kernel = linux_7_3;
  # A non-Nix host in miniature: FHS /usr/lib with PAM, an /etc/ld.so.cache, and nothing in /nix
  # that the tarball may use.
  init = writeScript "init" ''
    #!${busybox}/bin/sh
    export PATH=${lib.makeBinPath [ busybox ]}
    mount -t proc proc /proc
    mount -t sysfs sys /sys
    mount -t devtmpfs dev /dev
    mount -t tmpfs tmp /tmp
    mkdir -p /usr/local/lib /home/user
    echo "kernel $(uname -r)"
    tar -xzf /tohru.tar.gz -C /home/user
    tree=/home/user/tohru
    check() { if "$@"; then echo "PASS: $*"; else echo "FAIL($?): $*"; failed=1; fi; }
    failed=

    check sh -c "! $tree/bin/tohru-portability --help >/dev/null 2>&1"
    check sh $tree/binfmt/install.sh --no-boot
    check sh $tree/binfmt/install.sh status
    check $tree/bin/tohru-portability --help
    check ${bash}/bin/bash $tree/bin/tohru --version
    check sh -c "${bash}/bin/bash $tree/bin/tohru doctor --json > /tmp/doctor.json; [ -s /tmp/doctor.json ]"
    check $tree/bin/pleamar --check $tree/shell/bar.plm
    ln -s $tree/bin/tohru-portability /home/user/linked
    check /home/user/linked --help
    mv /home/user/tohru "/home/user/moved tree"
    check "/home/user/moved tree/bin/tohru-portability" --help
    mv "/home/user/moved tree" /home/user/tohru
    cp $tree/bin/tohru-portability /tmp/suid && chmod 4755 /tmp/suid
    check sh -c "! /tmp/suid --help >/dev/null 2>&1"
    check sh $tree/binfmt/install.sh stop
    check sh -c "! $tree/bin/tohru-portability --help >/dev/null 2>&1"
    check sh $tree/relocate
    check $tree/bin/tohru-portability --help
    check $tree/bin/pleamar --check $tree/shell/bar.plm
    check sh $tree/relocate --undo
    check sh -c "! $tree/bin/tohru-portability --help >/dev/null 2>&1"

    if [ -z "$failed" ]; then echo TOHRU-BINFMT-VM-OK; else echo TOHRU-BINFMT-VM-FAILED; fi
    poweroff -f
  '';
  closure = closureInfo { rootPaths = [ init busybox bash coreutils ]; };
  ldconf = writeText "ld.so.conf" "/usr/lib\n";
in runCommand "tohru-binfmt-vm-test" { nativeBuildInputs = [ qemu_test cpio gzip glibc.bin coreutils patchelf ]; } ''
  root=$(mktemp -d)
  mkdir -p $root/{proc,sys,dev,tmp,etc,usr/lib,usr/bin,bin,nix/store}
  for path in $(cat ${closure}/store-paths); do cp -a $path $root/nix/store/; done
  cp ${init} $root/init
  ln -s ${busybox}/bin/sh $root/bin/sh
  ln -s ${coreutils}/bin/env $root/usr/bin/env
  # The host's PAM and its dependencies, as a distribution installs them.
  queue=(${linux-pam}/lib/libpam.so.0 ${linux-pam}/lib/libpam_misc.so.0)
  while ((''${#queue[@]})); do
    library=''${queue[0]}; queue=("''${queue[@]:1}")
    [[ -e $root/usr/lib/''${library##*/} ]] && continue
    cp -L "$library" $root/usr/lib/
    for needed in $(patchelf --print-needed "$library"); do
      case $needed in libc.so*|ld-linux*) continue ;; esac
      for dir in $(patchelf --print-rpath "$library" | tr : ' '); do
        [[ -e $dir/$needed ]] && { queue+=("$dir/$needed"); break; }
      done
    done
  done
  cp -L ${glibc}/lib/libc.so.6 ${glibc}/lib/ld-linux-x86-64.so.2 $root/usr/lib/
  cp ${ldconf} $root/etc/ld.so.conf
  ldconfig -r $root -f /etc/ld.so.conf -C /etc/ld.so.cache
  printf 'root:x:0:0::/root:/bin/sh\n' > $root/etc/passwd
  cp ${binfmtTarball} $root/tohru.tar.gz
  (cd $root && find . | cpio -o -H newc --quiet | gzip -1) > initrd.gz
  timeout 1500 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 1536 -smp 2 -nographic -no-reboot \
    -kernel ${kernel}/bzImage -initrd initrd.gz \
    -append "console=ttyS0 panic=-1 rdinit=/init loglevel=3" | tee console.log
  mkdir -p $out
  cp console.log $out/
  grep -q TOHRU-BINFMT-VM-OK console.log
''
