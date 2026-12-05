use std::collections::BTreeMap;
use std::fs::{self, FileTimes};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{open_observation, read_json, utf8_tail, valid_id};
use crate::assistant::write_private;

const CACHE_ENTRIES: usize = 64;
const CACHE_BYTES: usize = 512 * 1024;
const METADATA_BYTES: usize = 4 * 1024 * 1024;
const DOWNLOAD_BYTES: usize = 4 * 1024 * 1024;
const WINDOW_MS: u64 = 90_000;
const WINDOW_BYTES: usize = 1200;
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(45),
];

pub(super) enum PrefetchOutcome {
    Ready,
    Missing,
}

#[derive(Default)]
pub(super) struct PrefetchSchedule {
    selection: String,
    retry: usize,
    next_attempt: Option<Instant>,
}

impl PrefetchSchedule {
    pub(super) fn update(
        &mut self,
        current: Option<&str>,
        clock: impl Fn() -> Instant,
        fetch: impl FnOnce(&str) -> anyhow::Result<PrefetchOutcome>,
    ) -> anyhow::Result<()> {
        let Some(id) = current else {
            *self = Self::default();
            return Ok(());
        };
        let now = clock();
        if id != self.selection {
            id.clone_into(&mut self.selection);
            self.retry = 0;
            self.next_attempt = Some(now);
        }
        if self.next_attempt.is_none_or(|due| now < due) {
            return Ok(());
        }
        let result = fetch(id);
        // The next heartbeat after this deadline can retry. Measure from fetch completion.
        self.next_attempt = if matches!(result, Ok(PrefetchOutcome::Ready)) {
            None
        } else {
            RETRY_DELAYS.get(self.retry).map(|delay| clock() + *delay)
        };
        self.retry += 1;
        result.map(|_| ())
    }
}

#[derive(Deserialize)]
struct Tracks {
    manual: Option<BTreeMap<String, Vec<Format>>>,
    automatic: Option<BTreeMap<String, Vec<Format>>>,
    language: Option<String>,
}

#[derive(Deserialize)]
struct Format {
    ext: String,
    url: String,
}

#[derive(Deserialize)]
struct TimedText {
    events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    t_start_ms: u64,
    #[serde(default)]
    d_duration_ms: u64,
    #[serde(default)]
    segs: Vec<Segment>,
}

#[derive(Deserialize)]
struct Segment {
    utf8: String,
}

#[derive(Deserialize, Serialize)]
struct Cue {
    start: u64,
    end: u64,
    text: String,
}

fn entry(cache: &Path, id: &str) -> PathBuf {
    cache.join(format!("{id}.json"))
}

fn read_limited(reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "caption source exceeded its size limit",
        ));
    }
    Ok(bytes)
}

fn track_metadata(id: &str) -> anyhow::Result<Tracks> {
    let mut child = Command::new("timeout")
        .args(["--kill-after=2s", "25s", "yt-dlp", "--ignore-config", "--no-cache-dir",
            "--no-playlist", "--skip-download", "--ignore-no-formats-error",
            "--socket-timeout", "7", "--retries", "0", "--extractor-retries", "0",
            "--no-js-runtimes", "--js-runtimes", "node", "--print",
            r#"{"manual":%(subtitles|{})j,"automatic":%(automatic_captions|{})j,"language":%(language|null)j}"#,
        ])
        .arg(format!("https://www.youtube.com/watch?v={id}"))
        .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn()?;
    let output = read_limited(
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing yt-dlp stdout"))?,
        METADATA_BYTES,
    );
    anyhow::ensure!(
        child.wait()?.success(),
        "yt-dlp could not list caption tracks"
    );
    Ok(serde_json::from_slice(&output?)?)
}

fn choose<'a>(
    tracks: &'a BTreeMap<String, Vec<Format>>,
    language: Option<&str>,
) -> Option<&'a str> {
    let original = language.map(|tag| format!("{tag}-orig"));
    tracks
        .iter()
        .filter(|(tag, _)| tag.as_str() != "live_chat")
        .filter_map(|(tag, formats)| {
            let format = formats.iter().find(|format| {
                format.ext == "json3"
                    && format
                        .url
                        .starts_with("https://www.youtube.com/api/timedtext?")
            })?;
            let rank = match tag.as_str() {
                tag if Some(tag) == original.as_deref() => 0,
                tag if Some(tag) == language => 1,
                tag if tag == "en" || tag.starts_with("en-") => 2,
                _ => 3,
            };
            Some((rank, format.url.as_str()))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, url)| url)
}

fn download(url: &str) -> Option<Vec<Cue>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let response = agent.get(url).call().ok()?;
    let bytes = read_limited(response.into_body().into_reader(), DOWNLOAD_BYTES).ok()?;
    let timed: TimedText = serde_json::from_slice(&bytes).ok()?;
    let mut cues: Vec<_> = timed
        .events
        .into_iter()
        .filter_map(|event| {
            let text = event
                .segs
                .into_iter()
                .map(|seg| seg.utf8)
                .collect::<String>();
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then(|| Cue {
                start: event.t_start_ms,
                end: event.t_start_ms.saturating_add(event.d_duration_ms),
                text,
            })
        })
        .collect();
    cues.sort_by_key(|cue| cue.start);
    (!cues.is_empty()).then_some(cues)
}

fn prune(cache: &Path) -> io::Result<()> {
    let mut files: Vec<_> = fs::read_dir(cache)?
        .flatten()
        .filter_map(|item| {
            let path = item.path();
            if path.extension()?.to_str()? != "json" || !valid_id(path.file_stem()?.to_str()?) {
                return None;
            }
            let metadata = item.metadata().ok()?;
            metadata.is_file().then(|| (metadata.modified().ok(), path))
        })
        .collect();
    files.sort_unstable();
    let excess = files.len().saturating_sub(CACHE_ENTRIES);
    for (_, path) in files.into_iter().take(excess) {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn read_cues(file: &Path) -> io::Result<Vec<Cue>> {
    let cues: Vec<Cue> = read_json(file, CACHE_BYTES)?;
    if cues.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty caption cache entry",
        ));
    }
    Ok(cues)
}

pub(super) fn prefetch(cache: &Path, id: &str) -> anyhow::Result<PrefetchOutcome> {
    let file = entry(cache, id);
    if read_cues(&file).is_ok() {
        open_observation(&file)?.set_times(FileTimes::new().set_modified(SystemTime::now()))?;
        prune(cache)?;
        return Ok(PrefetchOutcome::Ready);
    }
    let tracks = track_metadata(id)?;
    let cues = [tracks.manual, tracks.automatic]
        .iter()
        .filter_map(|group| choose(group.as_ref()?, tracks.language.as_deref()))
        .find_map(download);
    let Some(cues) = cues else {
        return Ok(PrefetchOutcome::Missing);
    };
    let encoded = serde_json::to_string(&cues)?;
    anyhow::ensure!(
        encoded.len() <= CACHE_BYTES,
        "caption cache entry exceeded its size limit"
    );
    write_private(&file, &encoded)?;
    prune(cache)?;
    Ok(PrefetchOutcome::Ready)
}

pub(super) fn window(cache: &Path, id: &str, position: u64) -> Value {
    let Ok(cues) = read_cues(&entry(cache, id)) else {
        return json!({"status": "not_ready"});
    };
    let from = position.saturating_sub(WINDOW_MS);
    let through = cues.partition_point(|cue| cue.start <= position);
    let mut parts = Vec::new();
    let mut remaining = WINDOW_BYTES;
    for cue in cues[..through].iter().rev().filter(|cue| cue.end > from) {
        let size = cue.text.len();
        if size < remaining {
            remaining -= size + 1;
            parts.push(cue.text.as_str());
        } else {
            let tail = utf8_tail(&cue.text, remaining.saturating_sub(1));
            if !tail.is_empty() {
                parts.push(tail);
            }
            break;
        }
    }
    parts.reverse();
    let text = parts.join(" ");
    json!({"status": "ready", "from_ms": from, "text": text})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn active_video_recovers_after_a_failed_fetch() {
        let cache = tempfile::tempdir().unwrap();
        let id = "abcdefghijk";
        write_private(&entry(cache.path(), id), "[]").unwrap();
        let started = Instant::now();
        let now = Cell::new(started);
        let attempts = Cell::new(0);
        let fetch = |fetch_id: &str| {
            assert_eq!(fetch_id, id);
            attempts.set(attempts.get() + 1);
            anyhow::ensure!(attempts.get() > 1, "temporary YouTube failure");
            write_private(
                &entry(cache.path(), id),
                r#"[{"start":1000,"end":2000,"text":"recovered captions"}]"#,
            )?;
            Ok(PrefetchOutcome::Ready)
        };

        let mut schedule = PrefetchSchedule::default();
        assert!(schedule.update(Some(id), || now.get(), fetch).is_err());
        assert_eq!(window(cache.path(), id, 1500)["status"], "not_ready");

        now.set(started + Duration::from_secs(4));
        schedule.update(Some(id), || now.get(), fetch).unwrap();
        assert_eq!(attempts.get(), 1);

        now.set(started + Duration::from_secs(8));
        schedule.update(Some(id), || now.get(), fetch).unwrap();
        assert_eq!(window(cache.path(), id, 1500)["text"], "recovered captions");

        now.set(started + Duration::from_secs(90));
        schedule.update(Some(id), || now.get(), fetch).unwrap();
        assert_eq!(attempts.get(), 2);
    }

    #[test]
    fn missing_tracks_exhaust_the_retry_budget_until_selection_changes() {
        let started = Instant::now();
        let mut schedule = PrefetchSchedule::default();
        let mut attempted_at = Vec::new();
        for second in 0..=180 {
            schedule
                .update(
                    Some("abcdefghijk"),
                    || started + Duration::from_secs(second),
                    |_| {
                        attempted_at.push(second);
                        Ok(PrefetchOutcome::Missing)
                    },
                )
                .unwrap();
        }
        assert_eq!(attempted_at, [0, 5, 20, 65]);

        schedule
            .update(None, Instant::now, |_| panic!("no selected video"))
            .unwrap();
        schedule
            .update(Some("abcdefghijk"), Instant::now, |_| {
                attempted_at.push(181);
                Ok(PrefetchOutcome::Ready)
            })
            .unwrap();
        assert_eq!(attempted_at.last(), Some(&181));
    }

    #[test]
    fn playback_window_uses_overlapping_cues_and_excludes_future_cues() {
        let cache = tempfile::tempdir().unwrap();
        let id = "abcdefghijk";
        let cues = r#"[
            {"start":1000,"end":2000,"text":"before"},
            {"start":19000,"end":22000,"text":"overlap"},
            {"start":98000,"end":110000,"text":"newest"},
            {"start":111000,"end":112000,"text":"future"}
        ]"#;
        write_private(&entry(cache.path(), id), cues).unwrap();
        let context = window(cache.path(), id, 110_000);
        assert_eq!(context["from_ms"], 20_000);
        assert_eq!(context["text"], "overlap newest");
        assert_eq!(window(cache.path(), id, 500)["text"], "");
    }

    #[test]
    fn playback_window_limits_utf8_bytes_and_keeps_latest_content() {
        let cache = tempfile::tempdir().unwrap();
        let id = "abcdefghijk";
        let cues = [
            Cue {
                start: 1,
                end: 20,
                text: "界".repeat(1100),
            },
            Cue {
                start: 20,
                end: 30,
                text: "last".to_owned(),
            },
        ];
        write_private(
            &entry(cache.path(), id),
            &serde_json::to_string(&cues).unwrap(),
        )
        .unwrap();
        let context = window(cache.path(), id, 30);
        let text = context["text"].as_str().unwrap();
        assert!(text.len() <= WINDOW_BYTES);
        assert!(text.ends_with(" last"));
    }
}
