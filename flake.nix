{
  description = "Tohru native Pleamar shell and reusable Home Manager module";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/4fe25e12eb9f4c744966dd3de5a05246cf098601";

  # Keep the optional plugin on E's reviewed Hyprland 0.57.2 package set.
  inputs.hyprland-nixpkgs.url = "github:NixOS/nixpkgs/2786a2a72088ecf32aea5b3ec52099e6a7cff78f";

  # nix/crane.nix loads this revision from flake.lock, so the modules build without the flake too.
  inputs.crane.url = "github:ipetkov/crane/v0.24.0";

  outputs = { self, nixpkgs, hyprland-nixpkgs, crane }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      eachSystem = nixpkgs.lib.genAttrs systems;
    in {
      packages = eachSystem (system:
        let
          pkgs = import nixpkgs { inherit system; };
          tohru = pkgs.callPackage ./nix/default.nix { };
          portable = pkgs.callPackage ./nix/portable.nix { tohru = tohru.override { withVoice = false; }; };
        in {
          default = tohru;
          inherit tohru;
          pleamar-runtime = tohru.runtime;
          component-shots-tools = pkgs.callPackage ./nix/component-shots.nix { };
          # The desktop's Hyprland, with Aquamarine binding no newer protocol than the parent compositor offers, so it nests in any sway.
          component-shots-hyprland = (import hyprland-nixpkgs { inherit system; }).hyprland.override (old: {
            aquamarine = old.aquamarine.overrideAttrs (aquamarine: {
              patches = (aquamarine.patches or [ ]) ++ [ ./nix/component-shots-aquamarine.patch ];
            });
          });
          tohru-voice-native = pkgs.callPackage ./nix/voice-native.nix { };
          tohru-appimage = portable.appimage;
          tohru-binfmt-tarball = portable.binfmtTarball;
          tohru-binfmt-handler = portable.binfmtHandler;
          tohru-youtube-extension = pkgs.callPackage ./nix/youtube-extension.nix { };
          tohru-youtube-native = pkgs.callPackage ./nix/youtube-native.nix { desktop = tohru.desktop; };
        } // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
          # Boots the pinned Linux 7.3 with systemd and runs the binfmt tarball with the host's PAM found through ld.so.cache.
          tohru-binfmt-vm-test = import ./nix/binfmt/vm-test.nix { inherit pkgs; binfmtTarball = portable.binfmtTarball; };
          # Hyprland 0.57.2 with the plugin loaded on a virtio-gpu render node; $out/session holds the recording and status.
          tohru-hyprland-session = import ./nix/tests/hyprland-session.nix {
            inherit pkgs;
            tohru = tohru.override { withVoice = false; };
            hyprland = (import hyprland-nixpkgs { inherit system; }).hyprland;
            plugin = (import hyprland-nixpkgs { inherit system; }).callPackage ./hyprland/package.nix { };
          };
        } // nixpkgs.lib.optionalAttrs (builtins.pathExists ./hyprland/package.nix) {
          # This package must use the exact reviewed candidate compositor headers.
          tohru-hyprland = (import hyprland-nixpkgs { inherit system; }).callPackage ./hyprland/package.nix { };
        });
      apps = eachSystem (system: {
        default = self.apps.${system}.shell;
        shell = {
          type = "app";
          program = "${self.packages.${system}.tohru}/bin/tohru-run";
        };
        tohru = {
          type = "app";
          program = "${self.packages.${system}.tohru}/bin/tohru";
        };
      });
      # Hyprland plugins only load into the compositor they were built against.
      overlays.default = final: _prev: {
        tohru-hyprland = final.callPackage ./hyprland/package.nix { };
      };
      homeManagerModules = {
        tohru = import ./nix/home-manager.nix;
        default = self.homeManagerModules.tohru;
      };
      checks = eachSystem (system:
        let
          pkgs = import nixpkgs { inherit system; };
        in import ./nix/tests/compositors.nix {
          inherit pkgs;
          tohru = self.packages.${system}.tohru;
        } // import ./nix/tests/greeter.nix {
          inherit pkgs;
          tohru = self.packages.${system}.tohru;
          hyprlandPackage = (import hyprland-nixpkgs { inherit system; }).hyprland;
        });
      nixosModules = {
        tohru-greeter = import ./nix/nixos.nix;
        default = self.nixosModules.tohru-greeter;
      };
    };
}
