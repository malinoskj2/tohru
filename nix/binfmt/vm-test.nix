{ pkgs, binfmtTarball }:

let
  inherit (pkgs) lib;

  # The host's PAM as a distribution installs it: found through /etc/ld.so.cache, not through Nix.
  pam = pkgs.runCommand "fhs-pam" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    mkdir -p $out/lib
    queue=(${pkgs.linux-pam}/lib/libpam.so.0 ${pkgs.linux-pam}/lib/libpam_misc.so.0)
    while ((''${#queue[@]})); do
      library=''${queue[0]}; queue=("''${queue[@]:1}")
      [[ -e $out/lib/''${library##*/} ]] && continue
      cp -L "$library" $out/lib/
      for needed in $(patchelf --print-needed "$library"); do
        case $needed in libc.so*|ld-linux*) continue ;; esac
        for dir in $(patchelf --print-rpath "$library" | tr : ' '); do
          [[ -e $dir/$needed ]] && { queue+=("$dir/$needed"); break; }
        done
      done
    done
  '';

  tree = "/home/user/tohru";
  install = "${tree}/binfmt/install.sh";
  # NixOS keeps /etc/systemd/system in the store; system.control is a writable unit directory systemd also reads at boot.
  env = "TOHRU_ORIGIN_UNIT_DIR=/etc/systemd/system.control";
in
pkgs.testers.runNixOSTest {
  name = "tohru-binfmt";

  nodes.machine = {
    boot.kernelPackages = pkgs.linuxPackages_7_3;
    virtualisation.memorySize = 1536;
    documentation.enable = false;
    # As on other distributions: systemd-binfmt registers /etc/binfmt.d at boot, flushing what was there.
    systemd.additionalUpstreamSystemUnits = [
      "proc-sys-fs-binfmt_misc.automount"
      "proc-sys-fs-binfmt_misc.mount"
      "systemd-binfmt.service"
    ];
    system.activationScripts.fhsLdCache = ''
      echo ${pam}/lib > /etc/ld.so.conf
      ${pkgs.glibc.bin}/bin/ldconfig -C /etc/ld.so.cache -f /etc/ld.so.conf
    '';
    environment.systemPackages = [ pkgs.bash pkgs.bpftools pkgs.jq ];
  };

  testScript = ''
    def runs(path="${tree}/bin/tohru-portability"):
        machine.succeed(f"'{path}' --help >/dev/null")

    def refused(path="${tree}/bin/tohru-portability"):
        machine.fail(f"'{path}' --help >/dev/null 2>&1")

    machine.wait_for_unit("multi-user.target")
    machine.succeed("uname -r | grep -q '^7\\.3'")
    # NixOS gives units it does not declare no coreutils on PATH; a distribution's default PATH has them.
    machine.succeed(
        "mkdir -p /etc/systemd/system.control/tohru-origin-binfmt.service.d && "
        "printf '[Service]\\nEnvironment=PATH=/run/current-system/sw/bin\\n' "
        "> /etc/systemd/system.control/tohru-origin-binfmt.service.d/path.conf"
    )
    machine.succeed("mkdir -p /home/user && tar -xzf ${binfmtTarball} -C /home/user")

    with subtest("not runnable before the handler is installed"):
        refused()

    with subtest("install registers the entry and the boot files"):
        machine.succeed("${env} sh ${install}")
        machine.succeed("sh ${install} status")
        machine.succeed("grep -qx ':tohru-origin:B::::tohru_origin:' /etc/binfmt.d/tohru-origin.conf")
        machine.succeed("test -L /etc/systemd/system.control/sysinit.target.wants/tohru-origin-binfmt.service")
        runs()
        machine.succeed("bash ${tree}/bin/tohru --version")
        machine.succeed("{ bash ${tree}/bin/tohru doctor --json > /tmp/doctor.json || true; }; jq -e .checks /tmp/doctor.json >/dev/null")
        machine.succeed("${tree}/bin/pleamar --check ${tree}/shell/bar.plm")

    with subtest("symlinks, moved trees and setuid copies"):
        machine.succeed("ln -s ${tree}/bin/tohru-portability /home/user/linked")
        runs("/home/user/linked")
        machine.succeed("mv ${tree} '/home/user/moved tree'")
        runs("/home/user/moved tree/bin/tohru-portability")
        machine.succeed("mv '/home/user/moved tree' ${tree}")
        machine.succeed("cp ${tree}/bin/tohru-portability /tmp/suid && chmod 4755 /tmp/suid")
        refused("/tmp/suid")

    with subtest("systemd-binfmt flushes every entry and registers it again"):
        machine.succeed("echo -1 > /proc/sys/fs/binfmt_misc/status")
        refused()
        machine.succeed("systemctl restart systemd-binfmt.service")
        machine.succeed("sh ${install} status")
        runs()

    with subtest("restarting the unit registers the entry again"):
        machine.succeed("echo -1 > /proc/sys/fs/binfmt_misc/tohru-origin")
        refused()
        machine.succeed("systemctl restart tohru-origin-binfmt.service")
        runs()

    with subtest("start reloads the program instead of reusing the pin"):
        link = "bpftool -j prog show | jq -ce '[.[] | select(.type == \"struct_ops\") | .id] | select(length > 0)'"
        before = machine.succeed(link).strip()
        machine.succeed("${env} sh /usr/local/lib/tohru-origin/tohru-origin-binfmt start")
        after = machine.succeed(link).strip()
        assert before != after, f"programs {before} were reused"
        runs()

    with subtest("registered again after a reboot"):
        machine.shutdown()
        machine.start()
        machine.wait_for_unit("multi-user.target")
        machine.succeed("systemctl is-active tohru-origin-binfmt.service")
        machine.succeed("sh ${install} status")
        runs()

    with subtest("stop, relocate and undo"):
        machine.succeed("sh ${install} stop")
        refused()
        machine.succeed("sh ${tree}/relocate")
        runs()
        machine.succeed("${tree}/bin/pleamar --check ${tree}/shell/bar.plm")
        machine.succeed("sh ${tree}/relocate --undo")
        refused()

    with subtest("uninstall removes the boot files"):
        machine.succeed("${env} sh ${install} uninstall")
        machine.fail("test -e /etc/binfmt.d/tohru-origin.conf")
        machine.fail("test -e /etc/systemd/system.control/tohru-origin-binfmt.service")
        machine.fail("test -e /usr/local/lib/tohru-origin")
        machine.fail("test -e /proc/sys/fs/binfmt_misc/tohru-origin")
  '';
}
