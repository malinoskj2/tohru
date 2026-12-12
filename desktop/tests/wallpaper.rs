mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

const WALLPAPER: &str = env!("CARGO_BIN_EXE_tohru-wallpaper");
const OUTPUTS: &str = "interface: 'wl_output', version: 4, name: 8\n\tname: DP-1\n";

struct Desktop {
    root: TempDir,
    loaded: Arc<Mutex<Vec<Value>>>,
}

impl Desktop {
    fn new(enabled: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        for name in ["runtime", "config/tohru", "bin", "walls"] {
            std::fs::create_dir_all(root.path().join(name)).unwrap();
        }
        std::fs::set_permissions(
            root.path().join("runtime"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(root.path().join("walls/dune.mp4"), b"video").unwrap();
        std::fs::write(root.path().join("walls/notes.txt"), b"text").unwrap();
        std::fs::write(root.path().join("outputs"), OUTPUTS).unwrap();
        common::script(
            &root.path().join("bin"),
            "wayland-info",
            &format!("cat {}/outputs\n", root.path().display()),
        );
        let mpv = common::script(
            &root.path().join("bin"),
            "mpvpaper",
            &format!(
                "echo $$ > {}/pid-$3\nprintf '%s\\n' \"$@\" > {0}/spawn.tmp && mv {0}/spawn.tmp {0}/spawn-$3\ntrap 'kill $!; exit 0' TERM\nsleep 30 & wait $!\n",
                root.path().display()
            ),
        );
        common::script(
            &root.path().join("bin"),
            "ffmpeg",
            "for argument; do case \"$argument\" in *broken*) exit 1;; esac; done\n",
        );
        let still = common::script(
            &root.path().join("bin"),
            "swaybg",
            &format!(
                "[ -e {0}/still-fails ] && exit 1\nprintf '%s\\n' \"$@\" > {0}/still-args\ntrap 'kill $!; exit 0' TERM\nsleep 30 & wait $!\n",
                root.path().display()
            ),
        );
        let config = format!(
            "[wallpaper]\nenabled={enabled}\ndirectory=\"{}\"\nassignments=\"{}\"\nexecutable=\"{}\"\nstill_executable=\"{}\"\n",
            root.path().join("walls").display(),
            root.path().join("state/assignments.json").display(),
            mpv.display(),
            still.display()
        );
        std::fs::write(root.path().join("config/tohru/config.toml"), config).unwrap();
        let desktop = Self {
            root,
            loaded: Arc::new(Mutex::new(Vec::new())),
        };
        desktop.fake_mpv();
        desktop
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Plays mpv's part of each spawned mpvpaper: binds its IPC socket and answers requests.
    fn fake_mpv(&self) {
        let spawn = self.path("spawn-DP-1");
        let loaded = Arc::clone(&self.loaded);
        std::thread::spawn(move || {
            loop {
                let Ok(args) = std::fs::read_to_string(&spawn) else {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                };
                let _ = std::fs::remove_file(&spawn);
                let options = args.lines().nth(1).unwrap_or_default().to_owned();
                let socket = options
                    .split(' ')
                    .find_map(|word| word.strip_prefix("--input-ipc-server="))
                    .unwrap()
                    .to_owned();
                let listener = UnixListener::bind(&socket).unwrap();
                let file = args.lines().nth(3).unwrap_or_default().to_owned();
                let loaded = Arc::clone(&loaded);
                std::thread::spawn(move || serve_mpv(&listener, file, &loaded));
            }
        });
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(WALLPAPER);
        command
            .args(args)
            .env("PATH", common::path_with(&self.path("bin")))
            .env("XDG_RUNTIME_DIR", self.path("runtime"))
            .env("WAYLAND_DISPLAY", "private-test")
            .env("XDG_SESSION_ID", "private-test")
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("TOHRU_MANAGED_CONFIG", "");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn error(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    fn control(&self) -> PathBuf {
        common::session_dir(&self.path("runtime"), "private-test", "private-test")
            .join("wallpaper/control.sock")
    }

    fn serve(&self) -> Owner {
        let owner = Owner(
            self.command(&["serve"])
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        common::wait_for(|| Some(()).filter(|()| self.control().exists()));
        owner
    }

    fn file(&self) -> String {
        self.path("walls/dune.mp4")
            .canonicalize()
            .unwrap()
            .display()
            .to_string()
    }
}

fn serve_mpv(listener: &UnixListener, mut file: String, loaded: &Mutex<Vec<Value>>) {
    for connection in listener.incoming() {
        let Ok(mut connection) = connection else {
            return;
        };
        let mut line = String::new();
        if BufReader::new(&connection).read_line(&mut line).is_err() {
            continue;
        }
        let request: Value = serde_json::from_str(&line).unwrap();
        let command = request["command"].clone();
        let data = match command[0].as_str().unwrap() {
            "get_property" => match command[1].as_str().unwrap() {
                "path" => json!(file),
                "time-pos" => json!(1.5),
                "duration" => json!(10),
                _ => json!(false),
            },
            "loadfile" => {
                command[1].as_str().unwrap().clone_into(&mut file);
                loaded.lock().unwrap().push(command.clone());
                if file.contains("silent") {
                    continue;
                }
                Value::Null
            }
            _ => {
                loaded.lock().unwrap().push(command.clone());
                Value::Null
            }
        };
        let event = json!({"event": "property-change"});
        let reply = json!({"request_id": 1, "error": "success", "data": data});
        let _ = connection.write_all(format!("{event}\n{reply}\n").as_bytes());
    }
}

struct Owner(Child);

impl Owner {
    fn stop(mut self) -> bool {
        let pid = rustix::process::Pid::from_raw(i32::try_from(self.0.id()).unwrap()).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
        self.0.wait().unwrap().success()
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn mpvpaper_running(root: &Path) -> bool {
    mpvpaper_count(root) > 0
}

fn mpvpaper_count(root: &Path) -> usize {
    process_count(root, "mpvpaper")
}

fn process_count(root: &Path, program: &str) -> usize {
    let needle = root.join("bin").join(program).display().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|entry| {
            std::fs::read(entry.path().join("cmdline"))
                .is_ok_and(|raw| String::from_utf8_lossy(&raw).contains(&needle))
        })
        .count()
}

#[test]
fn owner_applies_persists_restores_and_stops_its_own_wallpapers() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let status = desktop.json(&["status"]);
    assert_eq!(status["owner"], "tohru");
    assert_eq!(status["discovery"], "ok");
    assert_eq!(status["playing"], json!({"DP-1": null}));

    let file = desktop.file();
    assert_eq!(
        desktop.json(&["apply", "DP-1", &file, "4"]),
        json!({"ok": true})
    );
    let loaded = desktop.loaded.lock().unwrap().clone();
    assert_eq!(
        loaded,
        [
            json!(["loadfile", file, "replace"]),
            json!(["seek", 4.0, "absolute"])
        ]
    );
    let playing = desktop.json(&["playing", "DP-1"]);
    assert_eq!(
        playing,
        json!({"path": file, "backend": "video", "pos": 1.5, "duration": 10, "paused": false})
    );
    let assignments = std::fs::read_to_string(desktop.path("state/assignments.json")).unwrap();
    assert_eq!(
        assignments,
        format!(r#"{{"assignments": {{"DP-1": "{file}"}}}}"#)
    );

    let scan = desktop.json(&["scan"]);
    let files = scan["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["kind"], "video");
    assert_eq!(scan["assignments"]["DP-1"], json!(file));
    assert_eq!(scan["monitors"][0]["name"], "DP-1");

    assert!(
        desktop
            .error(&["seek", "DP-1", "nan"])
            .contains("seconds must be finite")
    );
    assert!(
        desktop
            .error(&["apply", "HDMI-A-9", &file])
            .contains("output is not currently advertised")
    );
    let outside = desktop.path("walls/notes.txt").display().to_string();
    assert!(
        desktop
            .error(&["load", "DP-1", &outside])
            .contains("supported regular file")
    );
    assert!(
        desktop
            .error(&["pause", "DP-1", "maybe"])
            .contains("unsupported wallpaper command")
    );
    assert_eq!(desktop.json(&["pause", "DP-1", "yes"]), json!({"ok": true}));

    assert!(owner.stop());
    assert!(!desktop.control().exists());
    common::wait_for(|| Some(()).filter(|()| !mpvpaper_running(desktop.root.path())));

    let restored = desktop.serve();
    common::wait_for(|| Some(()).filter(|()| mpvpaper_running(desktop.root.path())));
    let playing = common::wait_for(|| {
        Some(desktop.json(&["status"])).filter(|status| !status["playing"]["DP-1"].is_null())
    });
    assert_eq!(playing["playing"]["DP-1"]["path"], json!(file));
    assert_eq!(desktop.json(&["stop", "DP-1"]), json!({"ok": true}));
    assert!(!mpvpaper_running(desktop.root.path()));
    let assignments = std::fs::read_to_string(desktop.path("state/assignments.json")).unwrap();
    assert_eq!(assignments, r#"{"assignments": {}}"#);
    assert!(restored.stop());
}

#[test]
fn without_an_owner_status_degrades_and_commands_explain() {
    let desktop = Desktop::new(true);
    let status = desktop.json(&["status"]);
    assert_eq!(
        status,
        json!({"playing": {}, "enabled": true, "owner": "unavailable", "discovery": "ok"})
    );
    let scan = desktop.json(&["scan"]);
    assert_eq!(scan["files"].as_array().unwrap().len(), 1);
    assert!(
        desktop
            .error(&["apply", "DP-1", &desktop.file()])
            .contains("start tohru-wallpaper.service")
    );
    assert!(desktop.error(&[]).contains("usage: tohru-wallpaper"));
}

#[test]
fn disabled_wallpaper_starts_no_owner() {
    let desktop = Desktop::new(false);
    let output = desktop.run(&["serve"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("wallpaper.enabled is false"));
    assert_eq!(desktop.json(&["status"])["owner"], "disabled");
}

#[test]
fn options_cannot_replace_the_ipc_endpoint() {
    let desktop = Desktop::new(true);
    let config = desktop.path("config/tohru/config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("options=\"--input-ipc-server=/tmp/elsewhere\"\n");
    std::fs::write(&config, text).unwrap();
    let owner = desktop.serve();
    assert!(
        desktop
            .error(&["apply", "DP-1", &desktop.file()])
            .contains("cannot override IPC")
    );
    assert!(owner.stop());
}

fn pid(desktop: &Desktop, output: &str) -> Option<i32> {
    std::fs::read_to_string(desktop.path(&format!("pid-{output}")))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn alive(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[test]
fn crashed_and_hotplugged_outputs_restart_without_touching_other_wallpapers() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let external = Command::new(desktop.path("bin/mpvpaper"))
        .args(["-o", "unused", "external", "unused"])
        .spawn()
        .unwrap();
    let external = Owner(external);
    assert_eq!(
        desktop.json(&["apply", "DP-1", &desktop.file()]),
        json!({"ok": true})
    );
    let first = pid(&desktop, "DP-1").unwrap();

    let target = rustix::process::Pid::from_raw(first).unwrap();
    rustix::process::kill_process(target, rustix::process::Signal::KILL).unwrap();
    let second =
        common::wait_for(|| pid(&desktop, "DP-1").filter(|pid| *pid != first && alive(*pid)));

    std::fs::write(desktop.path("outputs"), "").unwrap();
    common::wait_for(|| Some(()).filter(|()| !alive(second)));
    assert_eq!(desktop.json(&["status"])["playing"], json!({}));
    assert!(alive(i32::try_from(external.0.id()).unwrap()));

    std::fs::write(desktop.path("outputs"), OUTPUTS).unwrap();
    common::wait_for(|| pid(&desktop, "DP-1").filter(|pid| *pid != second && alive(*pid)));
    assert!(owner.stop());
    let external_pid = i32::try_from(external.0.id()).unwrap();
    assert!(alive(external_pid));
}

impl Desktop {
    fn second_file(&self) -> String {
        let path = self.path("walls/sea.webm");
        std::fs::write(&path, b"video").unwrap();
        path.canonicalize().unwrap().display().to_string()
    }

    fn assigned(&self) -> Value {
        let raw = std::fs::read_to_string(self.path("state/assignments.json")).unwrap();
        serde_json::from_str::<Value>(&raw).unwrap()["assignments"].clone()
    }
}

#[test]
fn apply_missing_never_overwrites_a_panel_choice_made_after_the_scan() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let chosen = desktop.file();
    let random = desktop.second_file();

    let scan = desktop.json(&["scan"]);
    assert_eq!(scan["assignments"], json!({}));
    assert_eq!(
        desktop.json(&["apply", "DP-1", &chosen]),
        json!({"ok": true})
    );
    assert_eq!(
        desktop.json(&["apply-missing", "DP-1", &random]),
        json!({"ok": true, "skipped": true})
    );

    assert_eq!(desktop.assigned(), json!({"DP-1": chosen}));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(chosen));
    assert!(
        !desktop
            .loaded
            .lock()
            .unwrap()
            .iter()
            .any(|command| command[1] == json!(random))
    );
    assert!(owner.stop());
}

#[test]
fn apply_missing_seeds_unassigned_and_unplayable_outputs() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let random = desktop.second_file();

    assert!(
        desktop
            .error(&["apply-missing", "DP-1", &random, "4"])
            .contains("apply-missing takes output and file")
    );
    assert_eq!(
        desktop.json(&["apply-missing", "DP-1", &random]),
        json!({"ok": true})
    );
    assert_eq!(desktop.assigned(), json!({"DP-1": random}));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(random));

    std::fs::remove_file(&random).unwrap();
    let file = desktop.file();
    assert_eq!(
        desktop.json(&["apply-missing", "DP-1", &file]),
        json!({"ok": true})
    );
    assert_eq!(desktop.assigned(), json!({"DP-1": file}));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(file));
    assert!(owner.stop());
}

#[test]
fn apply_missing_decides_under_the_lock_from_the_file() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let external = desktop.file();
    let random = desktop.second_file();

    std::fs::create_dir_all(desktop.path("state")).unwrap();
    let lock = std::fs::File::create(desktop.path("state/assignments.json.lock")).unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let pending = desktop
        .command(&["apply-missing", "DP-1", &random])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::write(
        desktop.path("state/assignments.json"),
        format!(r#"{{"assignments": {{"DP-1": "{external}"}}}}"#),
    )
    .unwrap();
    drop(lock);

    let output = pending.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"ok": true, "skipped": true})
    );
    assert_eq!(desktop.assigned(), json!({"DP-1": external}));
    assert!(desktop.loaded.lock().unwrap().is_empty());
    assert!(owner.stop());
}

fn wall(desktop: &Desktop, name: &str) -> String {
    let path = desktop.path("walls").join(name);
    std::fs::write(&path, b"video").unwrap();
    path.canonicalize().unwrap().display().to_string()
}

#[test]
fn a_failed_save_changes_neither_playback_nor_assignments() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let chosen = desktop.file();
    let other = desktop.second_file();
    assert_eq!(
        desktop.json(&["apply", "DP-1", &chosen]),
        json!({"ok": true})
    );
    let state = desktop.path("state");
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();

    assert!(
        desktop
            .error(&["apply", "DP-1", &other, "nan"])
            .contains("seconds must be finite")
    );
    assert!(
        desktop
            .error(&["apply", "DP-1", &other])
            .contains("Permission denied")
    );
    assert_eq!(desktop.assigned(), json!({"DP-1": chosen}));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(chosen));
    assert!(
        !desktop
            .loaded
            .lock()
            .unwrap()
            .iter()
            .any(|command| command[1] == json!(other))
    );

    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(desktop.json(&["stop", "DP-1"]), json!({"ok": true}));
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();
    assert!(
        desktop
            .error(&["apply-missing", "DP-1", &other])
            .contains("Permission denied")
    );
    assert_eq!(desktop.assigned(), json!({}));
    assert!(!mpvpaper_running(desktop.root.path()));
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(owner.stop());
}

#[test]
fn an_unacknowledged_loadfile_puts_the_committed_wallpaper_back() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let chosen = desktop.file();
    let silent = wall(&desktop, "silent.mp4");
    assert_eq!(
        desktop.json(&["apply", "DP-1", &chosen]),
        json!({"ok": true})
    );

    let error = desktop.error(&["apply", "DP-1", &silent]);
    assert!(error.contains("did not answer"), "{error}");
    assert!(error.contains(&format!("restored to {chosen}")), "{error}");
    assert_eq!(desktop.assigned(), json!({"DP-1": chosen}));
    let playing = common::wait_for(|| {
        Some(desktop.json(&["playing", "DP-1"])).filter(|playing| !playing.is_null())
    });
    assert_eq!(playing["path"], json!(chosen));
    assert_eq!(mpvpaper_count(desktop.root.path()), 1);

    assert_eq!(desktop.json(&["stop", "DP-1"]), json!({"ok": true}));
    let error = desktop.error(&["apply-missing", "DP-1", &silent]);
    assert!(
        error.contains("DP-1 stopped, assignments unchanged"),
        "{error}"
    );
    assert_eq!(desktop.assigned(), json!({}));
    assert!(!mpvpaper_running(desktop.root.path()));
    assert_eq!(desktop.json(&["playing", "DP-1"]), Value::Null);
    assert!(owner.stop());
}

impl Desktop {
    fn still(&self, name: &str) -> String {
        let path = self.path(&format!("walls/{name}"));
        std::fs::write(&path, b"png").unwrap();
        path.canonicalize().unwrap().display().to_string()
    }

    fn counts(&self) -> (usize, usize) {
        (
            mpvpaper_count(self.root.path()),
            process_count(self.root.path(), "swaybg"),
        )
    }

    fn settle(&self, expected: (usize, usize)) {
        common::wait_for(|| Some(()).filter(|()| self.counts() == expected));
    }
}

#[test]
fn stills_use_the_static_drawer_and_switch_live_with_videos() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let moon = desktop.still("moon.png");
    let video = desktop.file();
    let socket = || {
        std::fs::read_dir(desktop.control().parent().unwrap())
            .unwrap()
            .flatten()
            .any(|entry| {
                entry.path().extension() == Some("sock".as_ref())
                    && entry.file_name() != "control.sock"
            })
    };

    assert_eq!(desktop.json(&["apply", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    assert_eq!(
        std::fs::read_to_string(desktop.path("still-args")).unwrap(),
        format!("-o\nDP-1\n-i\n{moon}\n-m\nfill\n")
    );
    assert!(desktop.loaded.lock().unwrap().is_empty());
    assert_eq!(
        desktop.json(&["playing", "DP-1"]),
        json!({"path": moon, "pos": 0, "duration": 0, "paused": false, "backend": "still"})
    );
    assert_eq!(desktop.json(&["pause", "DP-1", "yes"]), json!({"ok": true}));
    assert_eq!(desktop.json(&["seek", "DP-1", "3"]), json!({"ok": true}));
    assert!(!socket());

    assert_eq!(
        desktop.json(&["apply", "DP-1", &video]),
        json!({"ok": true})
    );
    desktop.settle((1, 0));
    assert!(socket());
    assert_eq!(desktop.json(&["playing", "DP-1"])["backend"], "video");

    assert_eq!(desktop.json(&["apply", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    assert!(!socket());
    assert_eq!(desktop.assigned(), json!({"DP-1": moon}));

    let sun = desktop.still("sun.jpg");
    assert_eq!(desktop.json(&["load", "DP-1", &sun]), json!({"ok": true}));
    desktop.settle((0, 1));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(sun));
    assert_eq!(desktop.assigned(), json!({"DP-1": moon}));

    assert!(owner.stop());
    desktop.settle((0, 0));
    let restored = desktop.serve();
    desktop.settle((0, 1));
    let playing = common::wait_for(|| {
        Some(desktop.json(&["status"])).filter(|status| !status["playing"]["DP-1"].is_null())
    });
    assert_eq!(playing["playing"]["DP-1"]["path"], json!(moon));
    assert_eq!(desktop.json(&["stop", "DP-1"]), json!({"ok": true}));
    desktop.settle((0, 0));
    assert!(restored.stop());
}

#[test]
fn a_still_drawer_that_dies_leaves_the_committed_video_playing() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let video = desktop.file();
    assert_eq!(
        desktop.json(&["apply", "DP-1", &video]),
        json!({"ok": true})
    );
    desktop.settle((1, 0));
    std::fs::write(desktop.path("still-fails"), b"").unwrap();
    let moon = desktop.still("moon.png");
    assert!(
        desktop
            .error(&["apply", "DP-1", &moon])
            .contains("still wallpaper drawer exited")
    );
    desktop.settle((1, 0));
    assert_eq!(desktop.assigned(), json!({"DP-1": video}));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(video));
    assert!(owner.stop());
}

fn mpvpaper_pid(desktop: &Desktop) -> i32 {
    pid(desktop, "DP-1").unwrap()
}

#[test]
fn an_image_that_does_not_decode_leaves_the_shown_still() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let moon = desktop.still("moon.png");
    assert_eq!(desktop.json(&["apply", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    let broken = desktop.still("broken.png");
    assert!(
        desktop
            .error(&["apply", "DP-1", &broken])
            .contains("does not decode")
    );
    assert!(
        desktop
            .error(&["load", "DP-1", &broken])
            .contains("does not decode")
    );
    desktop.settle((0, 1));
    assert_eq!(desktop.assigned(), json!({"DP-1": moon}));
    assert_eq!(desktop.json(&["playing", "DP-1"])["path"], json!(moon));
    assert!(owner.stop());
}

#[test]
fn a_previewed_still_parks_the_video_so_reverting_is_a_loadfile() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let video = desktop.file();
    assert_eq!(
        desktop.json(&["apply", "DP-1", &video]),
        json!({"ok": true})
    );
    desktop.settle((1, 0));
    let first = mpvpaper_pid(&desktop);
    desktop.loaded.lock().unwrap().clear();

    let moon = desktop.still("moon.png");
    assert_eq!(desktop.json(&["load", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((1, 1));
    assert_eq!(desktop.json(&["playing", "DP-1"])["backend"], "still");
    assert_eq!(
        desktop.loaded.lock().unwrap().clone(),
        [json!(["set_property", "pause", true])]
    );

    assert_eq!(
        desktop.json(&["load", "DP-1", &video, "3"]),
        json!({"ok": true})
    );
    desktop.settle((1, 0));
    assert_eq!(mpvpaper_pid(&desktop), first);
    let loaded = desktop.loaded.lock().unwrap().clone();
    assert_eq!(
        loaded[1..],
        [
            json!(["loadfile", video, "replace"]),
            json!(["seek", 3.0, "absolute"]),
            json!(["set_property", "pause", false])
        ]
    );
    assert_eq!(desktop.json(&["playing", "DP-1"])["backend"], "video");

    assert_eq!(desktop.json(&["load", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((1, 1));
    assert_eq!(desktop.json(&["apply", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    assert_eq!(desktop.assigned(), json!({"DP-1": moon}));
    assert!(owner.stop());
    desktop.settle((0, 0));
}

#[test]
fn reverting_a_video_preview_to_the_committed_still_ends_mpvpaper() {
    let desktop = Desktop::new(true);
    let owner = desktop.serve();
    let moon = desktop.still("moon.png");
    assert_eq!(desktop.json(&["apply", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    let video = desktop.file();
    assert_eq!(desktop.json(&["load", "DP-1", &video]), json!({"ok": true}));
    desktop.settle((1, 0));
    assert_eq!(desktop.json(&["load", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    assert!(owner.stop());
}

#[test]
fn stills_work_without_mpvpaper() {
    let desktop = Desktop::new(true);
    std::fs::remove_file(desktop.path("bin/mpvpaper")).unwrap();
    let owner = desktop.serve();
    let moon = desktop.still("moon.png");
    assert_eq!(desktop.json(&["apply", "DP-1", &moon]), json!({"ok": true}));
    desktop.settle((0, 1));
    assert!(
        desktop
            .error(&["apply", "DP-1", &desktop.file()])
            .contains("mpvpaper executable is missing")
    );
    desktop.settle((0, 1));
    assert_eq!(desktop.assigned(), json!({"DP-1": moon}));
    assert!(owner.stop());
}

#[test]
fn a_still_drawer_that_dies_on_an_empty_output_is_reported() {
    let desktop = Desktop::new(true);
    let moon = desktop.still("moon.png");
    std::fs::create_dir_all(desktop.path("state")).unwrap();
    std::fs::write(
        desktop.path("state/assignments.json"),
        json!({"assignments": {"DP-1": moon}}).to_string(),
    )
    .unwrap();
    std::fs::write(desktop.path("still-fails"), b"").unwrap();
    let owner = desktop.serve();
    let status = common::wait_for(|| {
        Some(desktop.json(&["status"])).filter(|status| !status["errors"]["DP-1"].is_null())
    });
    assert!(
        status["errors"]["DP-1"]
            .as_str()
            .unwrap()
            .contains("still wallpaper drawer exited")
    );
    assert!(owner.stop());
}
