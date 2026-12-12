# The crane library at the revision flake.lock pins, also for callers that import these files without the flake.
{ callPackage }:
let
  locked = (builtins.fromJSON (builtins.readFile ../flake.lock)).nodes.crane.locked;
  source = builtins.fetchTarball {
    url = "https://github.com/${locked.owner}/${locked.repo}/archive/${locked.rev}.tar.gz";
    sha256 = locked.narHash;
  };
in
callPackage "${source}/lib" { }
