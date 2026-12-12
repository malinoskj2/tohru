{ pkgs, tohru, hyprland, plugin }:

let
  inherit (pkgs) lib;

  tree = pkgs.symlinkJoin {
    name = "tohru-session-tree";
    paths = [ tohru tohru.runtime ];
  };

  tests = lib.fileset.toSource {
    root = ../../tests;
    fileset = lib.fileset.unions [ ../../tests/distro ../../tests/bar/virtual-pointer.xml ];
  };

  pointer = pkgs.stdenv.mkDerivation {
    name = "tohru-test-pointer";
    src = tests;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    buildInputs = [ pkgs.wayland ];
    buildPhase = ''
      wayland-scanner client-header bar/virtual-pointer.xml virtual-pointer.h
      wayland-scanner private-code bar/virtual-pointer.xml virtual-pointer.c
      $CC -std=c11 -O1 -I. -o pointer distro/pointer.c virtual-pointer.c -lwayland-client
    '';
    installPhase = "install -Dm755 pointer $out/bin/tohru-test-pointer";
  };

  out = "/tmp/session";
  hyprctl = lib.getExe' hyprland "hyprctl";

  runner = pkgs.writeShellScript "tohru-hyprland-session" ''
    mkdir -p ${out}
    status=0
    {
      ${hyprctl} plugin load ${plugin}/lib/libtohru-hyprland.so
      ${hyprctl} plugin list
      ${hyprctl} desktop-effects-capabilities
    } > ${out}/plugin.log 2>&1
    ${hyprctl} plugin list | grep -q "Plugin desktop-effects" || status=1
    ${hyprctl} version > ${out}/hyprland-version.txt 2>&1
    ${tests}/distro/session.sh ${out} --tree ${tree} --attach Virtual-1 \
      --pointer ${pointer}/bin/tohru-test-pointer --stay 20 > ${out}/session.out 2>&1 || status=1
    ${hyprctl} plugin list | grep -q "Plugin desktop-effects" || status=1
    echo "$status" > ${out}/status
  '';

  config = pkgs.writeText "tohru-test-hyprland.lua" ''
    hl.config({ misc = { disable_hyprland_logo = true, disable_splash_rendering = true, force_default_wallpaper = 0 } })
    hl.monitor({ output = "Virtual-1", mode = "1280x720@60", position = "0x0", scale = 1 })
    hl.on("hyprland.start", function()
      hl.exec_cmd("${runner}")
    end)
  '';
in
pkgs.testers.runNixOSTest {
  name = "tohru-hyprland-session";

  nodes.machine = {
    virtualisation = {
      memorySize = 4096;
      cores = 4;
      qemu.options = [ "-vga none" "-device virtio-gpu-pci,xres=1280,yres=720" ];
    };

    hardware.graphics.enable = true;
    # Hyprland's llvmpipe renderer can't import Pleamar's own dmabuf frames.
    environment.variables.PLEAMAR_SWAPCHAIN = "1";
    environment.systemPackages = with pkgs; [
      hyprland grim wf-recorder wtype jq dbus libnotify wayland-utils gawk diffutils procps
    ];
    fonts.packages = [ pkgs.dejavu_fonts pkgs.noto-fonts ];
    documentation.enable = false;

    users.users.alice.isNormalUser = true;
    services.getty.autologinUser = "alice";
    programs.bash.loginShellInit = ''
      if [ "$(tty)" = /dev/tty1 ]; then
        exec ${lib.getExe hyprland} -c ${config} > /tmp/hyprland.out 2>&1
      fi
    '';
  };

  # The run is recorded whether or not it passes; $out/session/status gates it, so CI keeps the evidence of a failure.
  testScript = ''
    machine.wait_for_unit("multi-user.target")
    try:
        machine.wait_for_file("${out}/status", timeout=1200)
    finally:
        machine.screenshot("end")
        print(machine.execute("cat ${out}/summary.txt ${out}/plugin.log; tail -n 40 ${out}/session.out")[1])
        print(machine.execute("tail -n 60 /tmp/hyprland.out; grep -hv aquamarine /run/user/*/hypr/*/hyprland.log | tail -n 60")[1])
        machine.copy_from_machine("${out}", "")
  '';
}
