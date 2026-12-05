{ lib, runCommand, makeWrapper, desktop, coreutils, nodejs, yt-dlp }:
runCommand "tohru-youtube-native" {
  nativeBuildInputs = [ makeWrapper ];
  meta.mainProgram = "tohru-youtube-native";
} ''
  mkdir -p "$out/bin"
  makeWrapper ${desktop}/bin/tohru-youtube-native "$out/bin/tohru-youtube-native" \
    --prefix PATH : ${lib.makeBinPath [ coreutils nodejs yt-dlp ]}
''
