use super::*;
use crate::profile::{self, ProfileConfig, Selector, config::ConfigError};
use rustix::event::{PollFd, PollFlags, poll};
use std::process::{ChildStderr, ChildStdout};

pub fn devices() -> Result<Value> {
    let bytes = crate::process::output(
        Command::new("pactl").args(["--format=json", "list", "sources"]),
        b"",
        Duration::from_secs(5),
        1024 * 1024,
    )?;
    serde_json::from_slice(&bytes).context("parse Pulse source metadata")
}

pub fn device_report(args: &crate::Args) -> Result<Value> {
    let devices = devices()?;
    let list = source_list(&devices)?;
    let configured = configured_source(args);
    let selection = select_source(list, configured.as_deref(), default_source);
    let sources: Vec<_> = list.iter().filter_map(source_name).collect();
    let (selected, aec, warning) = match selection {
        Ok(route) => (Some(route.name), route.aec, route.warning),
        Err(error) => (None, false, Some(format!("{error:#}"))),
    };
    Ok(
        json!({"event":"devices","sources":sources,"selected":selected,"aec":aec_report(aec),"warning":warning}),
    )
}

struct CaptureRoute<'a> {
    name: &'a str,
    aec: bool,
    warning: Option<String>,
}

fn source_list(devices: &Value) -> Result<&[Value]> {
    devices
        .as_array()
        .map(Vec::as_slice)
        .context("Pulse sources must be an array")
}

fn source_name(device: &Value) -> Option<&str> {
    device["name"].as_str().filter(|name| !name.is_empty())
}

fn monitor(device: &Value) -> bool {
    source_name(device).is_some_and(|name| name.ends_with(".monitor"))
        || device["monitor_source"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
        || device["properties"]["device.class"] == "monitor"
}

fn aec_report(aec: bool) -> &'static str {
    if aec {
        "module-reported (effectiveness unmeasured)"
    } else {
        "unknown"
    }
}

fn configured_source(args: &crate::Args) -> Option<String> {
    std::env::var("TOHRU_VOICE_SOURCE")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| (!args.source.is_empty()).then(|| args.source.clone()))
}

fn default_source() -> Result<String> {
    let output = crate::process::output(
        Command::new("pactl").arg("get-default-source"),
        b"",
        Duration::from_secs(5),
        65536,
    )?;
    Ok(String::from_utf8(output)?.trim().to_owned())
}

fn select_source<'a>(
    list: &'a [Value],
    configured: Option<&str>,
    default: impl FnOnce() -> Result<String>,
) -> Result<CaptureRoute<'a>> {
    let sources = || {
        list.iter()
            .filter_map(|device| Some((source_name(device)?, device)))
    };
    let named = |name: &str| sources().find(|(source, _)| *source == name);
    if let Some((name, device)) = configured.and_then(named) {
        return Ok(CaptureRoute {
            name,
            aec: echo_cancelled(device),
            warning: monitor(device)
                .then(|| format!("Voice capture is explicitly set to playback monitor {name:?}")),
        });
    }

    let mut warnings = Vec::new();
    if let Some(name) = configured {
        warnings.push(format!("Configured voice source {name:?} is unavailable"));
    }
    let aec = named("tohru-echo-cancel-source")
        .filter(|(_, device)| !monitor(device))
        .or_else(|| {
            sources().find(|(name, device)| name.contains("echo-cancel") && !monitor(device))
        });
    let selected = aec.or_else(|| match default() {
        Ok(name) => match named(&name) {
            Some(source) if !monitor(source.1) => Some(source),
            Some(_) => {
                warnings.push(format!("Refusing default playback monitor {name:?}"));
                None
            }
            None => {
                warnings.push(format!("Default voice source {name:?} is unavailable"));
                None
            }
        },
        Err(error) => {
            warnings.push(format!(
                "Could not query the default voice source: {error:#}"
            ));
            None
        }
    });
    let Some((name, device)) = selected.or_else(|| sources().find(|(_, device)| !monitor(device)))
    else {
        warnings.push("No input source available for voice capture".into());
        anyhow::bail!(warnings.join("; "));
    };
    Ok(CaptureRoute {
        name,
        aec: echo_cancelled(device),
        warning: (!warnings.is_empty()).then(|| warnings.join("; ")),
    })
}

/// A name is not evidence: PipeWire exports the factory through node properties, Pulse's
/// native module its driver.
fn echo_cancelled(device: &Value) -> bool {
    device["properties"]["factory.name"] != "support.null-audio-sink"
        && (device["driver"] == "module-echo-cancel.c"
            || device["properties"]["aec.method"] == "webrtc")
}

enum Input {
    Command(Value),
    Frame(u64, Vec<f32>),
    CaptureEnd(u64),
    Eof,
    Error(String),
}

fn capture(
    sender: mpsc::SyncSender<Input>,
    epoch: u64,
    source: &str,
) -> Result<(OwnedChild, thread::JoinHandle<()>)> {
    let mut command = Command::new("parec");
    command.env("LC_ALL", "C");
    command.args([
        "--raw",
        "--verbose",
        "--format=s16le",
        "--rate=16000",
        "--channels=1",
        "--latency-msec=32",
        "--client-name=tohru-voice",
        "--stream-name=Wake word",
        "--property=node.dont-fallback=true",
        "--property=node.dont-reconnect=true",
        "--property=node.dont-move=true",
    ]);
    command.arg(format!("--device={source}"));
    let mut child = OwnedChild(
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("start microphone capture")?,
    );
    let stdout = child.0.stdout.take().context("capture stdout")?;
    let stderr = child.0.stderr.take().context("capture stderr")?;
    let reader = thread::spawn(move || {
        if let Err(error) = read_capture(stdout, stderr, &sender, epoch) {
            log(&format!("capture: {error:#}"));
        }
        let _ = sender.send(Input::CaptureEnd(epoch));
    });
    Ok((child, reader))
}

// Native Pulse can rescue a recording stream to a new source after unplugging.
// Read the route notification before any pending PCM and reopen through source selection.
fn read_capture(
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    sender: &mpsc::SyncSender<Input>,
    epoch: u64,
) -> Result<()> {
    let mut pcm = [0_u8; WINDOW * 2];
    let mut filled = 0;
    let mut status = [0_u8; 1024];
    let mut line_prefix = Some(0);
    loop {
        let mut fds = [
            PollFd::new(&stderr, PollFlags::IN),
            PollFd::new(&stdout, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Err(rustix::io::Errno::INTR) => continue,
            result => {
                result.context("poll capture stream")?;
            }
        }
        if !fds[0].revents().is_empty() {
            let count = stderr.read(&mut status)?;
            if count == 0 {
                return Ok(());
            }
            anyhow::ensure!(
                !stream_moved(&mut line_prefix, &status[..count]),
                "microphone stream was rerouted"
            );
            continue;
        }
        let count = stdout.read(&mut pcm[filled..])?;
        if count == 0 {
            return Ok(());
        }
        filled += count;
        if filled == pcm.len() {
            let samples = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.)
                .collect();
            if sender.send(Input::Frame(epoch, samples)).is_err() {
                return Ok(());
            }
            filled = 0;
        }
    }
}

fn stream_moved(line_prefix: &mut Option<usize>, status: &[u8]) -> bool {
    const PREFIX: &[u8] = b"Stream moved to device ";
    for &byte in status {
        *line_prefix = match (*line_prefix, byte) {
            (_, b'\r' | b'\n') => Some(0),
            (Some(n), byte) if byte == PREFIX[n] => {
                if n + 1 == PREFIX.len() {
                    return true;
                }
                Some(n + 1)
            }
            _ => None,
        };
    }
    false
}

fn locked(path: &Path) -> bool {
    use std::fs::OpenOptions;
    let Ok(file) = OpenOptions::new().read(true).open(path) else {
        return false;
    };
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockShared).is_err()
}

struct ActiveCapture {
    _child: OwnedChild,
    on_fallback: bool,
}

fn start_capture(
    configured: Option<&str>,
    voice: &mut Voice,
    sender: mpsc::SyncSender<Input>,
    epoch: u64,
) -> Result<(ActiveCapture, thread::JoinHandle<()>)> {
    let devices = devices()?;
    let route = select_source(source_list(&devices)?, configured, default_source)?;
    if let Some(warning) = &route.warning {
        log(warning);
    }
    let (child, reader) = capture(sender, epoch, route.name)?;
    voice.aec = route.aec;
    emit(json!({"event":"listening","on":true,"source":route.name,"aec":aec_report(route.aec)}));
    diagnostic("capture_start", json!({"aec":route.aec}));
    let on_fallback = configured.is_some_and(|name| name != route.name);
    Ok((
        ActiveCapture {
            _child: child,
            on_fallback,
        },
        reader,
    ))
}

struct PreferredSourceProbe {
    next: Instant,
    worker: Option<thread::JoinHandle<(u64, bool)>>,
}

impl PreferredSourceProbe {
    fn returned(
        &mut self,
        preferred: Option<&str>,
        epoch: u64,
        check: impl FnOnce(&str) -> bool + Send + 'static,
    ) -> bool {
        if let Some(worker) = self.worker.take_if(|worker| worker.is_finished())
            && worker
                .join()
                .is_ok_and(|(id, available)| id == epoch && available)
            && preferred.is_some()
        {
            return true;
        }
        if let Some(name) = preferred
            && self.worker.is_none()
            && Instant::now() >= self.next
        {
            let name = name.to_owned();
            self.worker = Some(thread::spawn(move || (epoch, check(&name))));
            self.next = Instant::now() + Duration::from_secs(2);
        }
        false
    }
}

fn source_available(name: &str) -> bool {
    devices().is_ok_and(|devices| {
        source_list(&devices)
            .is_ok_and(|list| list.iter().any(|device| source_name(device) == Some(name)))
    })
}

const TOOLS: [&str; 4] = ["parec", "pacat", "pactl", "espeak-ng"];

/// The low profile's precision and, when the high profile is enabled, its selector; bad
/// settings keep the low profile only, with a visible warning.
fn profiles(args: &crate::Args, warnings: &mut Vec<String>) -> (LowPrecision, Selector) {
    let parsed = if args.profiles.is_empty() {
        Ok(ProfileConfig::default())
    } else {
        serde_json::from_str(&args.profiles)
            .map_err(|_| ConfigError::NotObject)
            .and_then(|raw| profile::config::parse(&raw))
    };
    match parsed {
        Ok(config) if args.replay.is_some() => (config.low_precision, Selector::low()),
        Ok(config) => (
            config.low_precision,
            Selector::start(config, args.high_worker.clone()),
        ),
        Err(error) => {
            warnings.push(format!(
                "voice profiles: {error}; using the low-VRAM profile only"
            ));
            log(&format!(
                "voice profile: invalid settings ({error}); using the low-VRAM profile only"
            ));
            (LowPrecision::Int8, Selector::low())
        }
    }
}

pub fn run(args: &crate::Args, mut check: crate::ModelCheck) -> Result<()> {
    if args.replay.is_none()
        && let Some(tool) = TOOLS.iter().find(|tool| !crate::process::installed(tool))
    {
        anyhow::bail!("{tool} is not installed");
    }
    acoustic::initialize()?;
    let (precision, selector) = profiles(args, &mut check.warnings);
    let acoustics = match Acoustics::load(args, precision, &mut check) {
        Ok(acoustics) => acoustics,
        Err(error) => {
            selector.shutdown();
            return Err(error);
        }
    };
    let (speaker, worker) = Control::spawn(
        args.settings(),
        args.assets.clone(),
        selector.profiles.clone(),
    );
    let mut voice = Voice::new(
        acoustics,
        Box::new(speaker.clone()),
        selector.profiles.clone(),
        args.tts_load_on_conversation,
    );
    let warning: Vec<String> = check
        .warnings
        .into_iter()
        .chain(Some(speaker.warning()).filter(|w| !w.is_empty()))
        .collect();
    emit(
        json!({"event":"ready","turn":voice.turn.is_some(),"warning":warning.join("; "),"dragon":args.dragon_art.clone().unwrap_or_else(||args.assets.parent().unwrap_or(&args.assets).join("dragon"))}),
    );
    let result = listen(args, &mut voice, &speaker);
    speaker.shutdown();
    let joined = worker
        .join()
        .map_err(|_| anyhow::anyhow!("speaker worker panicked"));
    selector.shutdown();
    result.and(joined)
}

fn listen(args: &crate::Args, voice: &mut Voice, speaker: &Control) -> Result<()> {
    if let Some(path) = &args.replay {
        let wave = sherpa_onnx::Wave::read(&path.to_string_lossy()).context("read replay WAV")?;
        anyhow::ensure!(
            wave.sample_rate() == 16000,
            "replay requires 16 kHz mono WAV"
        );
        for frame in wave.samples().chunks(WINDOW) {
            let mut padded = [0.; WINDOW];
            padded[..frame.len()].copy_from_slice(frame);
            voice.step(&padded)?;
        }
        for _ in 0..200 {
            voice.step(&[0.; WINDOW])?;
        }
        emit(json!({"event":"replay_done"}));
        return Ok(());
    }
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, stop.clone())?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, stop.clone())?;
    let (sender, receiver) = mpsc::sync_channel(64);
    let commands = sender.clone();
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        loop {
            match crate::protocol::read_command(&mut input) {
                Ok(Some(value)) => {
                    if commands.send(Input::Command(value)).is_err() {
                        return;
                    }
                }
                Ok(None) => {
                    let _ = commands.send(Input::Eof);
                    return;
                }
                Err(error) => {
                    let _ = commands.send(Input::Error(error.to_string()));
                    return;
                }
            }
        }
    });
    let lock_path = std::env::var_os("TOHRU_VOICE_LOCK_FILE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_RUNTIME_DIR").map(|p| PathBuf::from(p).join("tohru-lock.lock"))
        })
        .unwrap_or_default();
    let configured = configured_source(args);
    let mut capture_child: Option<ActiveCapture> = None;
    let mut preferred = PreferredSourceProbe {
        next: Instant::now(),
        worker: None,
    };
    let mut readers = Vec::new();
    let mut epoch = 0;
    let mut retry = Instant::now();
    let mut lock_check = Instant::now() - Duration::from_secs(2);
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) && !crate::protocol::closed() {
            voice.expire_interruption(Instant::now());
            voice.playback_changed();
            readers.retain(|reader: &thread::JoinHandle<()>| !reader.is_finished());
            if lock_check.elapsed() >= Duration::from_secs(2) {
                lock_check = Instant::now();
                let paused = locked(&lock_path);
                if paused != voice.paused {
                    voice.paused = paused;
                    if paused {
                        voice.cancelled = false;
                        speaker.hush();
                        capture_child.take();
                        epoch += 1;
                        voice.vad.reset();
                        voice.reset();
                        emit(json!({"event":"listening","on":false}));
                    }
                    emit(json!({"event":"paused","reason":if paused{"locked"}else{""}}));
                }
            }
            let fallback = capture_child.as_ref().filter(|capture| capture.on_fallback);
            if preferred.returned(fallback.and(configured.as_deref()), epoch, source_available) {
                voice.capture_lost();
                capture_child.take();
                epoch += 1;
                emit(json!({"event":"listening","on":false}));
                retry = Instant::now();
            }
            if capture_child.is_none() && !voice.paused && Instant::now() >= retry {
                match start_capture(configured.as_deref(), voice, sender.clone(), epoch) {
                    Ok((child, reader)) => {
                        capture_child = Some(child);
                        readers.push(reader);
                    }
                    Err(error) => {
                        emit(json!({"event":"error","message":format!("capture: {error:#}")}));
                        retry = Instant::now() + Duration::from_secs(2);
                    }
                }
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Input::Command(message)) => voice.command(message)?,
                Ok(Input::Frame(id, frame)) => {
                    if id == epoch && !voice.paused {
                        voice.step(&frame)?;
                    }
                }
                Ok(Input::CaptureEnd(id)) => {
                    if id == epoch {
                        voice.capture_lost();
                        capture_child.take();
                        epoch += 1;
                        emit(json!({"event":"listening","on":false}));
                        emit(json!({"event":"error","message":"the microphone stream ended"}));
                        retry = Instant::now() + Duration::from_secs(2);
                    }
                }
                Ok(Input::Eof) => break,
                Ok(Input::Error(error)) => {
                    emit(json!({"event":"error","message":error}));
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    })();
    capture_child.take();
    drop(receiver);
    drop(sender);
    for reader in readers {
        let _ = reader.join();
    }
    if let Some(worker) = preferred.worker.take() {
        let _ = worker.join();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_capture_uses_the_default_input_and_never_a_monitor() {
        let devices = json!([
            {"name":"headphones.monitor"},
            {"name":"renamed-monitor","monitor_source":"headphones"},
            {"name":"default-mic"}
        ]);
        let list = source_list(&devices).unwrap();
        let route = select_source(list, None, || Ok("default-mic".into())).unwrap();
        assert_eq!(route.name, "default-mic");
        assert!(route.warning.is_none());

        let route = select_source(list, None, || Ok("headphones.monitor".into())).unwrap();
        assert_eq!(route.name, "default-mic");
        assert!(
            route
                .warning
                .unwrap()
                .contains("Refusing default playback monitor")
        );
        assert!(select_source(&list[..2], None, || Ok("headphones.monitor".into())).is_err());
        assert!(select_source(&list[..2], None, || anyhow::bail!("no default")).is_err());
    }

    #[test]
    fn automatic_capture_prefers_the_installed_echo_cancel_input() {
        let devices = json!([
            {"name":"echo-cancel-sink.monitor"},
            {"name":"echo-cancel-monitor","monitor_source":"headphones"},
            {"name":"default-mic"},
            {"name":"tohru-echo-cancel-source","driver":"module-echo-cancel.c"}
        ]);
        let list = source_list(&devices).unwrap();
        let route = select_source(list, None, || panic!("AEC input is present")).unwrap();
        assert_eq!(route.name, "tohru-echo-cancel-source");
        assert!(route.aec);
        let route = select_source(list, Some("default-mic"), || {
            panic!("explicit input is present")
        })
        .unwrap();
        assert_eq!(route.name, "default-mic");
        let route = select_source(&list[..3], None, || Ok("default-mic".into())).unwrap();
        assert_eq!(route.name, "default-mic");
    }

    #[test]
    fn capture_honors_a_named_source_and_falls_back_when_it_disappears() {
        let usb =
            "alsa_input.usb-Native_Instruments_Komplete_Audio_2_000086D1-00.HiFi__Mic__source";
        let devices = json!([{"name":"other-mic"}, {"name":"headphones.monitor"}, {"name":usb}]);
        let list = source_list(&devices).unwrap();
        let route =
            select_source(list, Some(usb), || panic!("explicit source is present")).unwrap();
        assert_eq!(route.name, usb);
        assert!(route.warning.is_none());

        let route = select_source(&list[..2], Some(usb), || Ok("other-mic".into())).unwrap();
        assert_eq!(route.name, "other-mic");
        assert!(route.warning.unwrap().contains(usb));

        let route = select_source(list, Some("headphones.monitor"), || {
            panic!("explicit monitor is present")
        })
        .unwrap();
        assert_eq!(route.name, "headphones.monitor");
        assert!(
            route
                .warning
                .unwrap()
                .contains("explicitly set to playback monitor")
        );
    }

    #[test]
    fn reclaim_only_restarts_the_fallback_that_requested_the_probe() {
        fn probe(preferred: Option<&str>, available: bool) -> PreferredSourceProbe {
            let mut probe = PreferredSourceProbe {
                next: Instant::now(),
                worker: None,
            };
            assert!(!probe.returned(preferred, 1, move |name| {
                assert_eq!(name, "configured-mic");
                available
            }));
            let worker = probe.worker.as_ref().unwrap();
            let deadline = Instant::now() + Duration::from_secs(1);
            while !worker.is_finished() {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            probe
        }

        let preferred = Some("configured-mic");
        let no_probe = |_: &str| panic!("no new probe is due");
        assert!(!probe(preferred, false).returned(preferred, 1, no_probe));
        assert!(!probe(preferred, true).returned(preferred, 2, no_probe));
        assert!(!probe(preferred, true).returned(None, 1, no_probe));
        assert!(probe(preferred, true).returned(preferred, 1, no_probe));
    }

    #[test]
    fn native_pulse_route_changes_are_detected_across_reads() {
        let mut line_prefix = Some(0);
        assert!(!stream_moved(
            &mut line_prefix,
            b"Connected to device mic\nTime: 0.032\rStre"
        ));
        assert!(stream_moved(
            &mut line_prefix,
            b"am moved to device headphones.monitor"
        ));
    }

    #[test]
    fn a_route_change_discards_pcm_already_waiting_in_the_pipe() {
        let mut recorder = Command::new("sh")
            .args([
                "-c",
                "printf 'Stream moved to device headphones.monitor\\n' >&2; printf '%01024d' 0",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        assert!(recorder.wait().unwrap().success());
        let (sender, receiver) = mpsc::sync_channel(1);
        let outcome = read_capture(
            recorder.stdout.take().unwrap(),
            recorder.stderr.take().unwrap(),
            &sender,
            1,
        );
        assert!(outcome.is_err());
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn an_echo_cancel_name_is_not_verification() {
        assert!(!echo_cancelled(&json!({"name":"echo-cancel-source"})));
        assert!(echo_cancelled(&json!({"driver":"module-echo-cancel.c"})));
        assert!(echo_cancelled(
            &json!({"properties":{"aec.method":"webrtc"}})
        ));
        assert!(!echo_cancelled(
            &json!({"driver":"module-echo-cancel.c","properties":{"factory.name":"support.null-audio-sink"}})
        ));
    }

    #[test]
    fn pause_follows_the_session_lock_file() {
        let path = std::env::temp_dir().join(format!("tohru-voice-lock-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        assert!(!locked(&path));
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
        assert!(locked(&path));
        rustix::fs::flock(&file, rustix::fs::FlockOperation::Unlock).unwrap();
        assert!(!locked(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(!locked(&path), "no lock file means unlocked");
    }
}
