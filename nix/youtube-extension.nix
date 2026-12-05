{ lib, stdenvNoCC, zip }:
stdenvNoCC.mkDerivation {
  pname = "tohru-youtube-extension";
  version = "1.0";
  src = ../integrations/firefox-youtube;
  nativeBuildInputs = [ zip ];
  installPhase = ''
    runHook preInstall
    mkdir -p "$out/share/tohru"
    zip -X "$out/share/tohru/youtube-context.xpi" manifest.json background.js youtube.js
    runHook postInstall
  '';
  meta.license = lib.licenses.mit;
}
