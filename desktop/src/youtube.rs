//! Local playback state shared by Firefox's native host and the Quick snapshot.

mod captions;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Instant;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{assistant, paths};

const STATE_FILE: &str = "youtube-now.json";
const FRAME_BYTES: usize = 4096;
const FRESH_MS: i64 = 15_000;
const MAX_POSITION_MS: u64 = 31 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Deserialize, Serialize)]
struct Playback {
    id: String,
    title: String,
    channel: String,
    position_ms: u64,
    paused: bool,
    #[serde(default = "normal_rate")]
    rate_milli: u16,
}

fn normal_rate() -> u16 {
    1000
}

impl Playback {
    fn valid(&self) -> bool {
        valid_id(&self.id)
            && !self.title.trim().is_empty()
            && self.title.len() <= 1024
            && self.channel.len() <= 512
            && self.position_ms <= MAX_POSITION_MS
            && self.rate_milli <= 16_000
    }
}

#[derive(Deserialize)]
struct Message {
    video: Option<Playback>,
}

#[derive(Deserialize, Serialize)]
struct State {
    observed_ms: i64,
    video: Playback,
}

fn valid_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn utf8_tail(text: &str, max_bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(max_bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn open_observation(path: &Path) -> io::Result<File> {
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
}

fn read_json<T: DeserializeOwned>(path: &Path, limit: usize) -> io::Result<T> {
    let file = open_observation(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid YouTube file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized YouTube file",
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn state_directory() -> Result<PathBuf, paths::SessionError> {
    Ok(paths::runtime_dir()?.join("tohru"))
}

fn cache_directory() -> PathBuf {
    paths::xdg_absolute(paths::Xdg::Cache).join("tohru/youtube-captions")
}

pub(crate) fn snapshot(now: i64) -> Option<Value> {
    snapshot_at(
        &state_directory().ok()?.join(STATE_FILE),
        &cache_directory(),
        now,
    )
}

pub(crate) fn quick_answer(question: &str, now: i64) -> Option<String> {
    let question = question
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_ascii_lowercase();
    let ask_title = match question.as_str() {
        "what am i watching"
        | "what video am i watching"
        | "what youtube video am i watching"
        | "what is the title of this video"
        | "what's the title of this video" => true,
        "what did they just say in the video"
        | "what did they just say in this video"
        | "what did they just say on youtube"
        | "what are the latest captions" => false,
        _ => return None,
    };
    let video = snapshot(now)?;
    if ask_title {
        let title = video["title"]
            .as_str()?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let channel = video["channel"]
            .as_str()?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        return Some(if channel.is_empty() {
            format!("You're watching {title}.")
        } else {
            format!("You're watching {title}, by {channel}.")
        });
    }
    let Some(captions) = video["captions"]["text"].as_str() else {
        return Some("The captions for this video aren't ready yet.".to_owned());
    };
    if captions.is_empty() {
        return Some("There are no captions in the last ninety seconds.".to_owned());
    }
    let tail = utf8_tail(captions, 350);
    let excerpt = if tail.len() < captions.len() {
        tail.split_once(' ').map_or(tail, |(_, excerpt)| excerpt)
    } else {
        tail
    };
    Some(format!("The latest captions say: {excerpt}"))
}

fn snapshot_at(file: &Path, cache: &Path, now: i64) -> Option<Value> {
    let State { observed_ms, video } = read_json(file, FRAME_BYTES).ok()?;
    let elapsed = now.checked_sub(observed_ms)?;
    if !(0..=FRESH_MS).contains(&elapsed) || !video.valid() {
        return None;
    }
    let position = if video.paused {
        video.position_ms
    } else {
        video.position_ms + u64::try_from(elapsed).ok()? * u64::from(video.rate_milli) / 1000
    };
    let caption_window = captions::window(cache, &video.id, position);
    Some(json!({
        "title": video.title, "channel": video.channel, "position_ms": position,
        "paused": video.paused, "captions": caption_window
    }))
}

fn read_frame(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    if input.read(&mut length[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut length[1..])?;
    let length = u32::from_ne_bytes(length) as usize;
    if !(1..=FRAME_BYTES).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Firefox message length",
        ));
    }
    let mut frame = vec![0; length];
    input.read_exact(&mut frame)?;
    Ok(Some(frame))
}

fn receive(
    input: &mut impl Read,
    file: &Path,
    mut select: impl FnMut(Option<String>),
) -> io::Result<()> {
    while let Some(frame) = read_frame(input)? {
        let Ok(message) = serde_json::from_slice::<Message>(&frame) else {
            continue;
        };
        let Some(video) = message.video else {
            clear(file)?;
            select(None);
            continue;
        };
        if !video.valid() {
            continue;
        }
        let id = video.id.clone();
        let state = State {
            observed_ms: assistant::now_ms(),
            video,
        };
        assistant::write_private(file, &serde_json::to_string(&state)?)?;
        select(Some(id));
    }
    Ok(())
}

fn clear(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Runs the stdin side of Firefox's native messaging connection.
pub fn run_host() -> anyhow::Result<()> {
    let directory = assistant::private_dir(&state_directory()?)?;
    let file = directory.join(STATE_FILE);
    // One Firefox instance owns the state per login. A second profile can retry on heartbeat.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(directory.join("youtube-native.lock"))?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    let cache = assistant::private_dir(&cache_directory())?;
    let latest = Arc::new(Mutex::new(None));
    let pending = Arc::clone(&latest);
    let (wake, work) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("youtube-captions".into())
        .spawn(move || {
            let mut schedule = captions::PrefetchSchedule::default();
            while work.recv().is_ok() {
                let Ok(current) = pending.lock().map(|latest| latest.clone()) else {
                    return;
                };
                if let Err(error) = schedule.update(current.as_deref(), Instant::now, |id| {
                    captions::prefetch(&cache, id)
                }) {
                    let _ = writeln!(io::stderr().lock(), "YouTube caption prefetch: {error}");
                }
            }
        })?;
    let result = receive(&mut io::stdin().lock(), &file, |current| {
        if let Ok(mut latest) = latest.lock() {
            *latest = current;
        }
        let _ = wake.try_send(());
    });
    let cleanup = clear(&file);
    Ok(result.and(cleanup)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(video: &Value, stream: &mut Vec<u8>) {
        let message = serde_json::to_vec(&json!({"video": video})).unwrap();
        stream.extend(u32::try_from(message.len()).unwrap().to_ne_bytes());
        stream.extend(message);
    }

    #[test]
    fn processes_playback_updates_and_forwards_each_valid_observation() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(STATE_FILE);
        let mut stream = Vec::new();
        let mut video = json!({
            "id": "abcdefghijk", "title": "A video", "channel": "A channel",
            "position_ms": 1000, "paused": false, "rate_milli": 1500
        });
        message(&video, &mut stream);
        video["position_ms"] = json!(45_000);
        message(&video, &mut stream);
        video["id"] = json!("../fakepath");
        message(&video, &mut stream);
        let mut ids = Vec::new();
        receive(&mut stream.as_slice(), &file, |id| ids.push(id)).unwrap();
        assert_eq!(
            ids,
            [
                Some("abcdefghijk".to_owned()),
                Some("abcdefghijk".to_owned())
            ]
        );
        let stored: State = read_json(&file, FRAME_BYTES).unwrap();
        assert_eq!(stored.video.position_ms, 45_000);
        let playing = snapshot_at(&file, dir.path(), stored.observed_ms + 2000).unwrap();
        assert_eq!(playing["position_ms"], 48_000);
        assert_eq!(playing["captions"]["status"], "not_ready");
        assert!(snapshot_at(&file, dir.path(), stored.observed_ms + FRESH_MS + 1).is_none());

        stream.clear();
        message(&Value::Null, &mut stream);
        receive(&mut stream.as_slice(), &file, |id| assert_eq!(id, None)).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn rejects_oversized_and_truncated_frames() {
        let length = u32::try_from(FRAME_BYTES + 1).unwrap().to_ne_bytes();
        assert_eq!(
            read_frame(&mut length.as_slice()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            read_frame(&mut [1_u8].as_slice()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
