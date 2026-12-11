{ buildEnv, dbus, ffmpeg-headless, foot, grim, imagemagick, makeWrapper, pulseaudio, python3, runCommand, sway, swaybg
, gobject-introspection, glib }:

let
  python = python3.withPackages (ps: [ ps.pygobject3 ]);
  # The polkit stand-in imports Gio and GLib through introspection.
  stand-in-python = runCommand "component-shots-python" { nativeBuildInputs = [ makeWrapper ]; } ''
    makeWrapper ${python}/bin/python3 $out/bin/python3 \
      --prefix GI_TYPELIB_PATH : ${glib.out}/lib/girepository-1.0:${gobject-introspection}/lib/girepository-1.0
  '';
in
buildEnv {
  name = "tohru-component-shots-tools";
  paths = [ dbus ffmpeg-headless foot grim imagemagick pulseaudio stand-in-python sway swaybg ];
  pathsToLink = [ "/bin" ];
}
