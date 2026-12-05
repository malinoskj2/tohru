//! The desktop refreshes Orca's worker projection outside the Quick Voice turn.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension as _, params};
use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{bot_id, locations, open, push_row, text, time, title_terms};
use crate::assistant::{now_ms, orca, private_dir, store, write_private};
use crate::paths;

const WORKER_LIMIT: usize = 32;
const CACHE_BYTES: usize = 24 * 1024;
const SLICE_BYTES: usize = 650;
const FRESH_MS: i64 = 24_000;
const CACHE_FILE: &str = "quick-worker-progress.json";

// Use sender provenance so a reused worker or another sender in the Run cannot supply
// a milestone for this worker. Follow-ups inherit reports from their own predecessors.
const LINEAGE: &str = "
    WITH RECURSIVE lineage(id, origin, parent) AS (
      SELECT id, origin_ref, follow_up_of_dispatch_id FROM dispatch_contexts WHERE id=?1
      UNION
      SELECT d.id, d.origin_ref, d.follow_up_of_dispatch_id
        FROM lineage l JOIN dispatch_contexts d ON d.id=l.parent LIMIT 32
    )
    SELECT substr(t.task_title,1,512),
           (SELECT json_group_array(id) FROM lineage),
           (SELECT json_group_array(substr(origin,10)) FROM lineage WHERE origin LIKE 'bot-item:%')
    FROM dispatch_contexts d JOIN worker_dispatches w ON w.dispatch_id=d.id
    JOIN tasks t ON t.id=d.task_id
    WHERE d.id=?1 AND w.state=?2 AND d.status='dispatched' AND t.status='dispatched'
      AND NOT EXISTS (SELECT 1 FROM dispatch_contexts n WHERE n.follow_up_of_dispatch_id=d.id)
      AND NOT EXISTS (SELECT 1 FROM federated_dispatches f WHERE f.dispatch_id=d.id)";

const MILESTONE: &str = "
    SELECT substr(m.subject,1,512)
    FROM message_dispatch_provenance p JOIN messages m ON m.id=p.message_id
    WHERE p.dispatch_id IN (SELECT value FROM json_each(?1))
      AND m.type IN ('status','worker_done') AND trim(m.subject)<>''
    ORDER BY m.sequence DESC LIMIT 1";

const ITEM: &str = "
    SELECT i.number, substr(i.title,1,512) FROM items i
    WHERE i.owner_bot_id=?1 AND i.closed_at IS NULL
      AND (i.uid IN (SELECT value FROM json_each(?2)) OR EXISTS (
        SELECT 1 FROM item_links k WHERE k.item_uid=i.uid AND k.kind='dispatch'
          AND k.ref IN (SELECT value FROM json_each(?3))))
    ORDER BY i.last_activity_at DESC, i.number DESC LIMIT 1";

const BOT_WORK: &str = "
    SELECT EXISTS (
      SELECT 1 FROM bot_work w WHERE w.bot_id=?1 AND w.host='local' AND w.closed_at IS NULL
        AND w.dispatch_id IN (SELECT value FROM json_each(?2)))";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerPage {
    page: PageInfo,
    workers: Vec<ObservedWorker>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObservedWorker {
    dispatch_id: String,
    worker_state: Option<WorkerState>,
    projection: Option<Observation>,
}

#[derive(Deserialize)]
struct Observation {
    host: Host,
    stage: ObservedStage,
    liveness: Verdict,
    evidence: Evidence,
}

#[derive(Deserialize)]
struct Host {
    kind: String,
}

#[derive(Deserialize)]
struct ObservedStage {
    detail: Option<String>,
    activity: Activity,
}

#[derive(Deserialize)]
struct Verdict {
    verdict: Liveness,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    last_observed_at: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum WorkerState {
    Starting,
    Ready,
    StartUnknown,
    Stopping,
    StopUnknown,
    #[serde(other)]
    Inactive,
}

impl WorkerState {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::StartUnknown => "start_unknown",
            Self::Stopping => "stopping",
            Self::StopUnknown => "stop_unknown",
            Self::Inactive => "inactive",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Activity {
    Working,
    Blocked,
    Waiting,
    #[serde(rename(deserialize = "done", serialize = "idle"), alias = "idle")]
    Idle,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Liveness {
    Live,
    Exited,
    #[serde(other)]
    Unverifiable,
}

#[derive(Deserialize, Serialize)]
struct Progress {
    scope: String,
    collected_at: i64,
    partial: bool,
    workers: Vec<Worker>,
}

#[derive(Deserialize, Serialize)]
struct Worker {
    #[serde(skip_serializing_if = "Option::is_none")]
    item: Option<i64>,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    state: WorkerState,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
    liveness: Liveness,
    activity: Activity,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_activity_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    milestone: Option<String>,
}

fn cache_path() -> io::Result<PathBuf> {
    let directory = paths::session_directory().map_err(io::Error::other)?;
    Ok(directory.join(CACHE_FILE))
}

fn scope(profile: &Path, bot: &str) -> String {
    let mut key = profile.as_os_str().as_encoded_bytes().to_vec();
    key.push(0);
    key.extend_from_slice(store::casefold(bot).as_bytes());
    paths::sha256_hex(&key)
}

fn excerpt(value: &str, limit: usize) -> String {
    let value = text(value, limit);
    let mut bytes = 0;
    value
        .chars()
        .filter(|character| !character.is_control())
        .take_while(|character| {
            bytes += match character {
                '"' | '\\' => 2,
                _ => character.len_utf8(),
            };
            bytes <= limit
        })
        .collect()
}

fn optional_db(path: &Path, deadline: Instant) -> anyhow::Result<Option<Connection>> {
    path.try_exists()?
        .then(|| open(path, deadline))
        .transpose()
        .map_err(Into::into)
}

fn collect(
    profile: &Path,
    bot: &str,
    owner: &str,
    page: WorkerPage,
    now: i64,
) -> anyhow::Result<Progress> {
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut progress = Progress {
        scope: scope(profile, bot),
        collected_at: now,
        partial: page.page.has_more || page.workers.len() > WORKER_LIMIT,
        workers: Vec::new(),
    };
    if page.workers.is_empty() {
        return Ok(progress);
    }
    let orchestration = open(&profile.join("orchestration.db"), deadline)?;
    let items = optional_db(&profile.join("bot-items.sqlite"), deadline)?;
    let bot_work = optional_db(&profile.join("bot-work.sqlite"), deadline)?;
    for observed in page.workers.into_iter().take(WORKER_LIMIT) {
        if let Some(worker) = owned_worker(
            &orchestration,
            items.as_ref(),
            bot_work.as_ref(),
            owner,
            observed,
            now,
        )? {
            progress.workers.push(worker);
        }
    }
    Ok(progress)
}

fn owned_worker(
    orchestration: &Connection,
    items: Option<&Connection>,
    bot_work: Option<&Connection>,
    owner: &str,
    observed: ObservedWorker,
    now: i64,
) -> rusqlite::Result<Option<Worker>> {
    let Some(view) = observed.projection.filter(|view| view.host.kind == "local") else {
        return Ok(None);
    };
    let Some(state) = observed
        .worker_state
        .filter(|state| !matches!(state, WorkerState::Inactive))
    else {
        return Ok(None);
    };
    let Some((task, dispatches, origins)) = orchestration
        .query_row(
            LINEAGE,
            params![observed.dispatch_id, state.as_str()],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let item: Option<(i64, String)> = items
        .map(|db| {
            db.query_row(ITEM, params![owner, origins, dispatches], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
        })
        .transpose()?
        .flatten();
    if item.is_none()
        && !bot_work
            .map(|db| {
                db.query_row(BOT_WORK, params![owner, dispatches], |row| {
                    row.get::<_, bool>(0)
                })
            })
            .transpose()?
            .unwrap_or(false)
    {
        return Ok(None);
    }
    let milestone: Option<String> = orchestration
        .query_row(MILESTONE, [&dispatches], |row| row.get(0))
        .optional()?;
    let task = task
        .as_deref()
        .map(|title| excerpt(title, 72))
        .filter(|title| !title.is_empty());
    let (number, title, task) = match item {
        Some((number, title)) => {
            let title = excerpt(&title, 80);
            let task = task.filter(|task| task != &title);
            (Some(number), title, task)
        }
        None => (None, task.unwrap_or_default(), None),
    };
    let last_activity_at = view
        .evidence
        .last_observed_at
        .filter(|at| (1..=now).contains(at));
    let activity = match view.liveness.verdict {
        Liveness::Live => view.stage.activity,
        Liveness::Exited | Liveness::Unverifiable => Activity::Unknown,
    };
    Ok(Some(Worker {
        item: number,
        title,
        task,
        state,
        stage: view.stage.detail.and_then(|stage| {
            (stage.len() <= 48
                && !stage.is_empty()
                && stage
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_'))
            .then_some(stage)
        }),
        liveness: view.liveness.verdict,
        activity,
        last_activity_at,
        milestone: milestone.as_deref().and_then(|subject| {
            let subject = excerpt(subject.lines().next().unwrap_or_default(), 100);
            (!subject.is_empty()).then_some(subject)
        }),
    }))
}

/// Refreshes one desktop session's cache with a bounded local worker-list read.
pub fn refresh(bot: &str) -> anyhow::Result<()> {
    let path = cache_path()?;
    let (profile, bots) = locations();
    let collected = (|| -> anyhow::Result<Progress> {
        let owner = bot_id(&bots, bot).ok_or_else(|| io::Error::other("Orca bot unavailable"))?;
        let limit = WORKER_LIMIT.to_string();
        let page = orca::profile_read(
            &profile,
            &[
                "orchestration",
                "worker-list",
                "--environment",
                "local",
                "--terminal-state",
                "active",
                "--limit",
                &limit,
                "--full",
                "--json",
            ],
            Duration::from_secs(3),
        )
        .ok_or_else(|| io::Error::other("Orca worker list unavailable"))?;
        collect(
            &profile,
            bot,
            &owner,
            serde_json::from_value(page)?,
            now_ms(),
        )
    })();
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("Orca progress cache path unavailable"))?;
    private_dir(directory)?;
    // Replace a previous observation on failure. Freshness also covers a stopped desktop.
    let encoded = match collected {
        Ok(progress) => serde_json::to_string(&progress)?,
        Err(_) => "null".to_owned(),
    };
    let encoded = if encoded.len() <= CACHE_BYTES {
        encoded
    } else {
        "null".to_owned()
    };
    write_private(&path, &encoded)?;
    Ok(())
}

fn read(path: &Path, scope: &str, now: i64) -> Option<Progress> {
    let file = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .ok()?,
    );
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((CACHE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > CACHE_BYTES {
        return None;
    }
    let progress: Progress = serde_json::from_slice(&bytes).ok()?;
    let age = now.checked_sub(progress.collected_at)?;
    (progress.scope == scope
        && (0..FRESH_MS).contains(&age)
        && progress.workers.len() <= WORKER_LIMIT)
        .then_some(progress)
}

fn slice(mut progress: Progress, question: &str) -> Value {
    let terms = title_terms(question);
    progress.workers.sort_by_cached_key(|worker| {
        let title = format!(
            "{} {}",
            worker.title,
            worker.task.as_deref().unwrap_or_default()
        )
        .to_lowercase();
        let relevance: usize = terms
            .iter()
            .filter(|word| title.contains(word.as_str()))
            .map(String::len)
            .sum();
        std::cmp::Reverse((relevance, worker.last_activity_at))
    });
    let mut result = json!({"workers": [], "partial": progress.partial});
    for mut worker in progress.workers {
        let last_activity = worker.last_activity_at.take();
        let mut row = json!(worker);
        if let Some(at) = last_activity {
            row["last_activity"] = json!(time(at));
        }
        push_row(&mut result, "workers", row, SLICE_BYTES);
    }
    result
}

pub(super) fn snapshot(profile: &Path, bot: &str, question: &str, now: i64) -> Value {
    cache_path()
        .ok()
        .and_then(|path| read(&path, &scope(profile, bot), now))
        .map_or_else(
            || json!({"unavailable": true}),
            |progress| slice(progress, question),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::quick_state::tests::stores;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn collects_owned_local_workers_and_their_latest_report_subjects() {
        let (dir, items, workers) = stores();
        items
            .execute_batch(
                "
            INSERT INTO items VALUES
              ('lyra', 31, 'owner', 'Lyra job', 'working', NULL, NULL, 10),
              ('foreign', 99, 'other', 'Other bot title', 'working', NULL, NULL, 20);
            INSERT INTO item_links VALUES ('lyra', 'dispatch', 'previous', 1);
        ",
            )
            .unwrap();
        let bot_work = Connection::open(dir.path().join("bot-work.sqlite")).unwrap();
        bot_work
            .execute_batch(
                "
            CREATE TABLE bot_work (bot_id TEXT, host TEXT, closed_at INTEGER, dispatch_id TEXT);
            INSERT INTO bot_work VALUES
              ('owner', 'local', NULL, 'audio'), ('owner', 'peer', NULL, 'peer');
        ",
            )
            .unwrap();
        workers.execute_batch("
            CREATE TABLE messages (id TEXT, sequence INTEGER, type TEXT, subject TEXT, body TEXT);
            CREATE TABLE message_dispatch_provenance (message_id TEXT, dispatch_id TEXT);
            INSERT INTO dispatch_contexts VALUES
              ('previous', NULL, NULL, 'old', 'completed', NULL),
              ('current', 'previous', NULL, 'lyra', 'dispatched', NULL),
              ('foreign', NULL, 'bot-item:foreign', 'lyra', 'dispatched', NULL),
              ('audio', NULL, NULL, 'audio', 'dispatched', NULL),
              ('peer', NULL, 'bot-item:lyra', 'lyra', 'dispatched', NULL);
            INSERT INTO worker_dispatches VALUES
              ('previous', 'succeeded'), ('current', 'ready'), ('foreign', 'ready'),
              ('audio', 'ready'), ('peer', 'ready');
            INSERT INTO federated_dispatches VALUES ('peer');
            INSERT INTO tasks VALUES
              ('old', 'Old stage', 'completed', NULL),
              ('lyra', 'Lyra regression suite', 'dispatched', NULL),
              ('audio', 'Audio cleanup', 'dispatched', NULL);
            INSERT INTO messages VALUES
              ('done', 1, 'worker_done', 'Compilation passed', 'Private finish body'),
              ('status', 2, 'status', 'Canary started password=example-secret', 'Private status body'),
              ('forged', 3, 'status', 'Unattributed milestone', ''),
              ('wrong', 4, 'status', 'Wrong worker milestone', ''),
              ('question', 5, 'question', 'Private question', ''),
              ('audio', 6, 'status', 'Audio exported', '');
            INSERT INTO message_dispatch_provenance VALUES
              ('done', 'previous'), ('status', 'current'), ('wrong', 'foreign'),
              ('question', 'current'), ('audio', 'audio');
        ").unwrap();
        let page: WorkerPage = serde_json::from_value(json!({
            "page": {"hasMore": true},
            "workers": (["foreign", "audio", "current", "peer", "previous"].map(|id| json!({
                "dispatchId": id, "workerState": "ready",
                "projection": {
                    "host": {"kind": "local"},
                    "stage": {"detail": "input_accepted", "activity": "working"},
                    "liveness": {"verdict": if id == "audio" { "unverifiable" } else { "live" }},
                    "evidence": {"lastObservedAt": NOW - 4_000},
                    "ignored": {"body": "Hidden runtime data"}
                }
            })))
        }))
        .unwrap();

        let view = collect(dir.path(), "Tohru", "owner", page, NOW).unwrap();
        assert_eq!(view.workers.len(), 2);
        let view = slice(view, "How's the Lyra job going?");
        assert_eq!(view["workers"][0]["item"], 31);
        assert_eq!(view["workers"][0]["state"], "ready");
        assert_eq!(view["workers"][0]["stage"], "input_accepted");
        assert_eq!(view["workers"][0]["liveness"], "live");
        assert_eq!(view["workers"][0]["activity"], "working");
        assert_eq!(view["workers"][0]["last_activity"], time(NOW - 4_000));
        assert_eq!(view["workers"][0]["milestone"], "Canary started [redacted]");
        assert_eq!(view["workers"][1]["activity"], "unknown");
        assert_eq!(view["workers"][1]["milestone"], "Audio exported");
        assert_eq!(view["partial"], true);
        let view = view.to_string();
        for hidden in [
            "Private",
            "Hidden",
            "Wrong worker",
            "Unattributed",
            "example-secret",
        ] {
            assert!(!view.contains(hidden), "{view}");
        }
        workers
            .execute("DELETE FROM messages WHERE id='status'", [])
            .unwrap();
        let dispatches: String = workers
            .query_row(LINEAGE, ["current", "ready"], |row| row.get(1))
            .unwrap();
        let subject: String = workers
            .query_row(MILESTONE, [&dispatches], |row| row.get(0))
            .unwrap();
        assert_eq!(subject, "Compilation passed");
        assert_eq!(
            workers
                .query_row("SELECT count(*) FROM messages", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            5
        );
    }

    #[test]
    fn rejects_stale_wrong_scope_corrupt_or_oversize_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE);
        let key = scope(dir.path(), "Tohru");
        let progress = Progress {
            scope: key.clone(),
            collected_at: NOW,
            partial: false,
            workers: Vec::new(),
        };
        write_private(&path, &serde_json::to_string(&progress).unwrap()).unwrap();
        assert!(read(&path, &key, NOW + FRESH_MS - 1).is_some());
        assert!(read(&path, &key, NOW + FRESH_MS).is_none());
        assert!(read(&path, &key, NOW - 1).is_none());
        assert!(read(&path, &scope(dir.path(), "Other"), NOW).is_none());
        for bad in [
            "null".to_owned(),
            "{".to_owned(),
            " ".repeat(CACHE_BYTES + 1),
        ] {
            write_private(&path, &bad).unwrap();
            assert!(read(&path, &key, NOW).is_none());
        }
    }

    #[test]
    fn snapshot_prefers_matching_work_and_bounds_encoded_bytes() {
        let workers = (0..WORKER_LIMIT)
            .map(|index| Worker {
                item: None,
                title: if index == 0 { "Lyra" } else { "Other" }.to_owned(),
                task: Some("世".repeat(70)),
                state: WorkerState::Ready,
                stage: Some("input_accepted".to_owned()),
                liveness: Liveness::Live,
                activity: Activity::Working,
                last_activity_at: Some(NOW + i64::try_from(index).unwrap()),
                milestone: Some("世".repeat(75)),
            })
            .collect();
        let progress = Progress {
            scope: String::new(),
            collected_at: NOW,
            partial: false,
            workers,
        };
        let value = slice(progress, "How's the Lyra job going?");
        assert_eq!(value["workers"][0]["title"], "Lyra");
        assert_eq!(value["partial"], true);
        assert!(crate::pyjson::dumps_unicode(&value).len() <= SLICE_BYTES);
    }
}
