# Wallpaper popup

The existing compact tank, expanding library, thumbnails, live-preview/revert,
playback scrub and meniscus transitions are retained. `controller.luau` calls
`tohru-wallpaper`; disabled/unavailable ownership is shown as an actionable error.

The helper owns a standalone opt-in wallpaper lifecycle instead of connecting
to a separate desktop's player sockets. Videos play in mpvpaper; a still image is
drawn by `wallpaper.still_executable` (swaybg by default), which keeps one
shared-memory buffer per output and then sits idle, so no video player or GPU
decoder stays loaded for it. A still is decoded with FFmpeg first, so an image
that does not decode leaves the current wallpaper alone. A still replaces a video
once the drawer has been up for 300 ms, and a video replaces a still only once
mpvpaper reports a position in the new file. Previewing a still over a video
pauses that mpvpaper and keeps it underneath, so going back to the video is a
`loadfile`; applying the still, or going back to the committed still, ends it.
mpvpaper is needed only when a video plays, so still-only setups work without it.
`pause` and `seek` succeed without effect on a still.

Configure `[wallpaper]` in Tohru TOML and
start its generated user service; see [standalone setup](../../docs/standalone.md#wallpaper-ownership).

| Command | Behavior |
|---|---|
| `serve` | Foreground supervisor; connected outputs come from standard Wayland observations |
| `scan`, `status` | JSON output/library/assignment/playback and owner state, without implicit startup |
| `thumbs FILE...` | Existing FFmpeg 320×200 and 64×40 preview cache, one JSON line per file |
| `snapshot OUTPUT` | Current owned file/frame for the meniscus |
| `load OUTPUT FILE [SECONDS]` | Nonpersistent preview; revert restores prior file/pause/position |
| `apply OUTPUT FILE [SECONDS]` | Apply and persist the assignment under the assignments lock |
| `apply-missing OUTPUT FILE` | Under the same lock, apply and persist only if OUTPUT has no playable assignment; otherwise `{"ok": true, "skipped": true}` |
| `pause OUTPUT yes\|no`, `seek OUTPUT SECONDS` | Owned IPC playback controls |
| `stop OUTPUT` | Stop only that owned child and clear assignment, under the lock |

Default library: `~/Pictures/Wallpapers`. State:
`$XDG_STATE_HOME/tohru/wallpaper/assignments.json`. Cache:
`$XDG_CACHE_HOME/tohru/wallpaper`. Sockets are private under the session's
XDG_RUNTIME_DIR. File/directory/executable/options are normal managed/native
settings; existing assignment files can be selected explicitly. No Hyprland
monitor query, personal scripts, service names or home-directory links are used.

`tohru-wallpaper` owns process/socket policy and atomic state;
`tohru-wallpaper-media` preserves the original thumbnail/snapshot pipeline.
A wallpaper not already owned by Tohru is never killed or adopted. Every writer
takes `assignments.json.lock`, stages the new file, changes playback, then
commits; if playback or the commit fails, the output goes back to its committed
assignment (or stops when it has none) and the file is left as it was. Hotplug
polling rereads the file to start outputs that have no running mpvpaper, but
never reloads or stops one that is already running; temporary discovery failure preserves currently running
children. Shutdown terminates/reaps owned children and removes their sockets.
Tests distinguish local child/socket lifecycle from unperformed live mpvpaper
rendering and physical display checks.
