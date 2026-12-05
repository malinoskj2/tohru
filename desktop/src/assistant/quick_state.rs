//! Read-only projection of the local Orca item and orchestration stores.

mod progress;

pub use progress::refresh as refresh_progress;

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use rusqlite::{Connection, OpenFlags, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{home, now_ms, store};
use crate::paths::{self, Xdg};

const OPEN_LIMIT: usize = 16;
const RECENT_LIMIT: usize = 8;
const SNAPSHOT_BYTES: usize = 850;
const FINISHED_RESERVE_BYTES: usize = 220;
const RECENT_MS: i64 = 3 * 60 * 60 * 1000;
const READ_BUDGET: Duration = Duration::from_millis(15);

// A later comment or status action can change which question Orca considers open.
// Project only an untouched structured ask, leaving the item status when the history is ambiguous.
const ITEMS: &str = "
    SELECT i.number, substr(i.title, 1, 160), i.status, i.closed_at,
           CASE WHEN i.status = 'needs_you' AND e.kind = 'commented' AND json_valid(e.data)
                AND NOT EXISTS (
                    SELECT 1 FROM item_events later WHERE later.item_uid=i.uid AND later.id>e.id
                      AND (later.kind = 'commented'
                           OR (later.kind = 'status' AND later.action IS NOT e.action))
                ) THEN
               CASE WHEN json_type(e.data, '$.ask.questions[0].prompt') = 'text'
                    THEN substr(json_extract(e.data, '$.ask.questions[0].prompt'), 1, 160) END
           END,
           (SELECT json_group_array(ref) FROM item_links WHERE item_uid=i.uid AND kind='dispatch'),
           i.uid
    FROM items i LEFT JOIN item_events e ON i.question_event=e.id AND i.uid=e.item_uid
    WHERE i.owner_bot_id=?1 AND i.status IN (SELECT value FROM json_each(?2))
      AND (i.closed_at IS NULL OR i.closed_at >= ?3)
    ORDER BY COALESCE((SELECT sum(length(value)) FROM json_each(?5)
                       WHERE instr(lower(i.title), value) > 0), 0) DESC,
             CASE i.status WHEN 'needs_you' THEN 0 WHEN 'working' THEN 1 ELSE 2 END,
             i.last_activity_at DESC, i.number DESC LIMIT ?4";

// Dispatch links can point to an older step of the same worker. Follow local follow-ups and
// deduplicate the latest Dispatch per item. No provider, paired host or terminal is queried.
const LINKED_WORKERS: &str = "
    WITH RECURSIVE lineage(id) AS (
      SELECT value FROM json_each(?1)
      UNION
      SELECT id FROM dispatch_contexts WHERE origin_ref=?2
      UNION
      SELECT next.id FROM lineage
      JOIN dispatch_contexts next ON next.follow_up_of_dispatch_id=lineage.id
    ),
    local_workers AS (
      SELECT d.task_id, d.status, d.completed_at, w.state
      FROM lineage
      JOIN dispatch_contexts d ON d.id=lineage.id
      JOIN worker_dispatches w ON w.dispatch_id=d.id
      WHERE NOT EXISTS (SELECT 1 FROM dispatch_contexts n WHERE n.follow_up_of_dispatch_id=d.id)
        AND NOT EXISTS (SELECT 1 FROM federated_dispatches f WHERE f.dispatch_id=d.id)
    )";

const ACTIVE_WORKERS: &str = "
    SELECT count(*) FROM local_workers w JOIN tasks t ON t.id=w.task_id
    WHERE w.state='ready' AND w.status='dispatched' AND t.status='dispatched'";

const RECENT_WORKERS: &str = "
    , finished AS (
      SELECT task_id, state, CAST(round(unixepoch(completed_at, 'subsec') * 1000) AS INTEGER) AS at
      FROM local_workers WHERE state IN ('succeeded','failed','stopped','abandoned')
    )
    SELECT w.state, substr(t.task_title, 1, 80), w.at,
           CASE WHEN json_valid(t.result) THEN substr(json_extract(t.result, '$.subject'), 1, 80) END
    FROM finished w LEFT JOIN tasks t ON t.id=w.task_id
    WHERE w.at BETWEEN ?3 AND ?4
    ORDER BY w.at DESC, w.task_id LIMIT ?5";

#[derive(Deserialize)]
struct Bot {
    id: String,
    name: String,
}

struct Item {
    number: i64,
    title: String,
    status: String,
    closed_at: Option<i64>,
    question: Option<String>,
    dispatches: String,
    uid: String,
}

#[derive(Ord, PartialOrd, Eq, PartialEq)]
struct ResultRow {
    at: i64,
    number: i64,
    title: String,
    outcome: String,
}

static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:gh[pousr]_|github_pat_|sk-|xox[baprs]-|AKIA|ASIA)[A-Za-z0-9_-]{8,}",
        r"|\b(?:token|password|secret|api[_ -]?key)\s*[:=]\s*\S+",
        r"|\bbearer\s+[A-Za-z0-9._-]{8,}"
    ))
    .expect("fixed credential pattern is valid")
});

fn text(value: &str, limit: usize) -> String {
    let value = CREDENTIAL.replace_all(value, "[redacted]");
    store::chars(&store::squash(&value), limit)
}

fn bot_id(directory: &Path, name: &str) -> Option<String> {
    let name = store::casefold(name);
    std::fs::read_dir(directory)
        .ok()?
        .take(64)
        .find_map(|entry| {
            let file = File::open(entry.ok()?.path().join("bot.json")).ok()?;
            let bot: Bot = serde_json::from_reader(file.take(16 * 1024)).ok()?;
            (store::casefold(&bot.name) == name || bot.id == name).then_some(bot.id)
        })
}

fn open(path: &Path, deadline: Instant) -> rusqlite::Result<Connection> {
    let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::ZERO)?;
    connection.progress_handler(512, Some(move || Instant::now() >= deadline))?;
    Ok(connection)
}

fn items(
    db: &Connection,
    owner: &str,
    statuses: &str,
    since: i64,
    limit: usize,
    terms: &str,
) -> rusqlite::Result<Vec<Item>> {
    let page_size = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    db.prepare(ITEMS)?
        .query_map(params![owner, statuses, since, page_size, terms], |row| {
            Ok(Item {
                number: row.get(0)?,
                title: row.get(1)?,
                status: row.get(2)?,
                closed_at: row.get(3)?,
                question: row.get(4)?,
                dispatches: row.get(5)?,
                uid: row.get(6)?,
            })
        })?
        .collect()
}

fn title_terms(question: &str) -> Vec<String> {
    let folded = question
        .chars()
        .take(1024)
        .collect::<String>()
        .to_lowercase();
    let mut words = Vec::new();
    for word in folded.split(|character: char| !character.is_alphanumeric()) {
        if word.len() >= 3
            && !matches!(
                word,
                "the"
                    | "and"
                    | "for"
                    | "with"
                    | "about"
                    | "what"
                    | "how"
                    | "are"
                    | "you"
                    | "can"
                    | "still"
                    | "work"
                    | "working"
                    | "progress"
                    | "progressing"
                    | "running"
                    | "going"
                    | "status"
                    | "item"
                    | "anything"
                    | "that"
                    | "this"
            )
            && !words.iter().any(|previous| previous == word)
        {
            words.push(word.to_owned());
        }
    }
    words.sort_unstable_by_key(|word| std::cmp::Reverse(word.len()));
    words.truncate(8);
    words
}

fn worker_results(
    query: &mut rusqlite::Statement<'_>,
    item: &Item,
    since: i64,
    now: i64,
) -> rusqlite::Result<Vec<ResultRow>> {
    query
        .query_map(
            params![
                item.dispatches,
                format!("bot-item:{}", item.uid),
                since,
                now,
                i64::try_from(RECENT_LIMIT + 1).unwrap_or(i64::MAX)
            ],
            |row| {
                let title: Option<String> = row.get(1)?;
                let subject: Option<String> = row.get(3)?;
                Ok(ResultRow {
                    at: row.get(2)?,
                    number: item.number,
                    title: text(
                        subject
                            .as_deref()
                            .or(title.as_deref())
                            .unwrap_or(&item.title),
                        64,
                    ),
                    outcome: row.get(0)?,
                })
            },
        )?
        .collect()
}

fn push_row(bundle: &mut Value, section: &str, row: Value, limit: usize) {
    if let Some(rows) = bundle[section].as_array_mut() {
        rows.push(row);
    }
    if crate::pyjson::dumps_unicode(bundle).len() > limit {
        if let Some(rows) = bundle[section].as_array_mut() {
            rows.pop();
        }
        bundle["partial"] = json!(true);
    }
}

fn open_item_row(item: &Item, active: Option<&mut rusqlite::Statement<'_>>) -> Value {
    let mut row =
        json!({"item": item.number, "title": text(&item.title, 64), "status": item.status});
    let running: Option<i64> = active.and_then(|query| {
        query
            .query_row(
                params![item.dispatches, format!("bot-item:{}", item.uid)],
                |row| row.get(0),
            )
            .ok()
    });
    if let Some(running) = running {
        row["workers"] = json!(running);
    }
    if let Some(question) = &item.question {
        let ask = text(question.lines().next().unwrap_or_default(), 95);
        if !ask.is_empty() {
            row["ask"] = json!(ask);
        }
    }
    row
}

fn build_at(profile: &Path, bots: &Path, name: &str, question: &str, now: i64) -> Option<Value> {
    let deadline = Instant::now() + READ_BUDGET;
    let owner = bot_id(bots, name)?;
    let db = open(&profile.join("bot-items.sqlite"), deadline).ok()?;
    let since = now - RECENT_MS;
    let open = items(
        &db,
        &owner,
        r#"["needs_you","working","waiting","planned"]"#,
        since,
        OPEN_LIMIT,
        &json!(title_terms(question)).to_string(),
    )
    .ok()?;
    let closed = items(
        &db,
        &owner,
        r#"["done","canceled"]"#,
        since,
        RECENT_LIMIT,
        "[]",
    )
    .ok()?;
    let worker_db = self::open(&profile.join("orchestration.db"), deadline).ok();
    let mut active = worker_db.as_ref().and_then(|db| {
        db.prepare(&format!("{LINKED_WORKERS}{ACTIVE_WORKERS}"))
            .ok()
    });
    let mut finished = worker_db.as_ref().and_then(|db| {
        db.prepare(&format!("{LINKED_WORKERS}{RECENT_WORKERS}"))
            .ok()
    });
    let mut bundle = json!({
        "time": time(now), "open": [], "finished_3h": [],
        "worker_records": active.is_some() && finished.is_some(),
        "partial": open.len() > OPEN_LIMIT || closed.len() > RECENT_LIMIT
    });
    for item in open.iter().take(OPEN_LIMIT) {
        let row = open_item_row(item, active.as_mut());
        if row["workers"].is_null() {
            bundle["worker_records"] = json!(false);
            bundle["partial"] = json!(true);
        }
        push_row(
            &mut bundle,
            "open",
            row,
            SNAPSHOT_BYTES - FINISHED_RESERVE_BYTES,
        );
    }
    let mut recent = Vec::new();
    for item in open
        .iter()
        .take(OPEN_LIMIT)
        .chain(closed.iter().take(RECENT_LIMIT))
    {
        if let Some(results) = finished
            .as_mut()
            .and_then(|query| worker_results(query, item, since, now).ok())
        {
            if results.len() > RECENT_LIMIT {
                bundle["partial"] = json!(true);
            }
            recent.extend(results);
        } else {
            bundle["worker_records"] = json!(false);
            bundle["partial"] = json!(true);
        }
        if let Some(at) = item.closed_at {
            recent.push(ResultRow {
                at,
                number: item.number,
                title: text(&item.title, 64),
                outcome: item.status.clone(),
            });
        }
    }
    recent.sort_unstable_by(|a, b| b.cmp(a));
    recent.dedup();
    if recent.len() > RECENT_LIMIT {
        bundle["partial"] = json!(true);
    }
    for row in recent.into_iter().take(RECENT_LIMIT) {
        push_row(
            &mut bundle,
            "finished_3h",
            json!([row.number, row.title, row.outcome]),
            SNAPSHOT_BYTES,
        );
    }
    Some(bundle)
}

fn time(now: i64) -> String {
    store::strftime("%F %R %:z", now.div_euclid(1000))
}

fn locations() -> (PathBuf, PathBuf) {
    let home = home();
    let default = paths::xdg_absolute(Xdg::Config).join("orca");
    let profile = std::env::var_os("ORCA_USER_DATA_PATH")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| default.clone());
    let bots = if profile == default || profile == home.join(".config/orca") {
        home.join(".orca/bots")
    } else {
        profile.join("bots")
    };
    (profile, bots)
}

/// Builds the data passed to the model at the start of each Quick turn.
pub(super) fn provider_snapshot(bot: &str, question: &str) -> Value {
    let (profile, bots) = locations();
    let now = now_ms();
    let mut snapshot = build_at(&profile, &bots, bot, question, now)
        .unwrap_or_else(|| json!({"time": time(now), "unavailable": true}));
    snapshot["worker_progress"] = progress::snapshot(&profile, bot, question, now);
    snapshot
}

/// Builds the local snapshot, including context that stays out of provider requests.
#[must_use]
pub fn snapshot(bot: &str, question: &str) -> Value {
    let mut value = provider_snapshot(bot, question);
    if let Some(video) = crate::youtube::snapshot(now_ms()) {
        value["youtube"] = video;
    }
    value
}

/// Measures complete snapshot builds against the configured local Orca profile.
pub fn benchmark(bot: &str) -> io::Result<Value> {
    let mut times = Vec::with_capacity(200);
    let mut largest = 0;
    let mut progress_builds = 0;
    for _ in 0..200 {
        let started = Instant::now();
        let value = snapshot(bot, "Is the Lyra work progressing?");
        let encoded = crate::pyjson::dumps_unicode(&value);
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        if value["unavailable"] == true || value["worker_records"] != true {
            return Err(io::Error::other(
                "the real local Orca item and worker stores are required",
            ));
        }
        largest = largest.max(encoded.len());
        if value["worker_progress"]["workers"]
            .as_array()
            .is_some_and(|workers| !workers.is_empty())
        {
            progress_builds += 1;
        }
    }
    times.sort_unstable_by(f64::total_cmp);
    Ok(
        json!({"builds": times.len(), "p50_ms": times[99], "p95_ms": times[189],
              "max_ms": times[199], "largest_bytes": largest, "failures": 0,
              "builds_with_worker_progress": progress_builds}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    pub(super) fn stores() -> (tempfile::TempDir, Connection, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let bot = dir.path().join("bots/tohru");
        std::fs::create_dir_all(&bot).unwrap();
        std::fs::write(bot.join("bot.json"), r#"{"id":"owner","name":"Tohru"}"#).unwrap();

        let items = Connection::open(dir.path().join("bot-items.sqlite")).unwrap();
        items
            .execute_batch(
                "
            CREATE TABLE items (uid TEXT, number INTEGER, owner_bot_id TEXT, title TEXT,
              status TEXT, closed_at INTEGER, question_event INTEGER, last_activity_at INTEGER);
            CREATE TABLE item_events (id INTEGER, item_uid TEXT, data TEXT, kind TEXT, action INTEGER);
            CREATE TABLE item_links (item_uid TEXT, kind TEXT, ref TEXT, added_event INTEGER);
        ",
            )
            .unwrap();
        let workers = Connection::open(dir.path().join("orchestration.db")).unwrap();
        workers
            .execute_batch(
                "
            CREATE TABLE dispatch_contexts (id TEXT, follow_up_of_dispatch_id TEXT, origin_ref TEXT,
              task_id TEXT, status TEXT, completed_at TEXT);
            CREATE TABLE worker_dispatches (dispatch_id TEXT, state TEXT);
            CREATE TABLE federated_dispatches (dispatch_id TEXT);
            CREATE TABLE tasks (id TEXT, task_title TEXT, status TEXT, result TEXT);
        ",
            )
            .unwrap();
        (dir, items, workers)
    }

    #[test]
    fn projects_owner_items_questions_and_local_worker_results() {
        let (dir, items, workers) = stores();
        items.execute_batch(r#"
            INSERT INTO items VALUES
              ('build', 7, 'owner', 'Native build', 'working', NULL, NULL, 1),
              ('ask', 8, 'owner', 'Launch plan', 'needs_you', NULL, 4, 1),
              ('other', 9, 'other', 'Other bot title', 'working', NULL, NULL, 2),
              ('old', 10, 'owner', 'Old close', 'done', 1000, NULL, 3),
              ('recent', 11, 'owner', 'Recent close', 'done', 1800000000000, NULL, 4);
            INSERT INTO item_events VALUES
              (4, 'ask', '{"text":"Full comment that must stay private","ask":{"questions":[{"prompt":"Which date?"}]}}', 'commented', 4),
              (5, 'ask', '{"to":"needs_you"}', 'status', 4);
            INSERT INTO item_links VALUES
              ('build', 'dispatch', 'first', 1), ('build', 'dispatch', 'next', 2),
              ('build', 'dispatch', 'remote', 3), ('build', 'dispatch', 'finished', 4);
        "#).unwrap();
        workers.execute_batch(r#"
            INSERT INTO dispatch_contexts VALUES
              ('first', NULL, NULL, 'running', 'completed', NULL),
              ('next', 'first', 'bot-item:build', 'running', 'dispatched', NULL),
              ('remote', NULL, NULL, 'running', 'dispatched', NULL),
              ('finished', NULL, NULL, 'done', 'completed', '2027-01-15 08:00:00');
            INSERT INTO worker_dispatches VALUES
              ('next', 'ready'), ('remote', 'ready'), ('finished', 'succeeded');
            INSERT INTO federated_dispatches VALUES ('remote');
            INSERT INTO tasks VALUES
              ('running', 'Build task', 'dispatched', NULL),
              ('done', 'Other build', 'completed', '{"subject":"Unit tests passed","body":"Private result"}');
        "#).unwrap();

        let snapshot = build_at(dir.path(), &dir.path().join("bots"), "TOHRU", "", NOW).unwrap();
        assert_eq!(
            snapshot["open"],
            json!([
                {"item": 8, "title": "Launch plan", "status": "needs_you", "workers": 0, "ask": "Which date?"},
                {"item": 7, "title": "Native build", "status": "working", "workers": 1}
            ])
        );
        assert_eq!(
            snapshot["finished_3h"],
            json!([
                [11, "Recent close", "done"],
                [7, "Unit tests passed", "succeeded"]
            ])
        );
        assert_eq!(snapshot["worker_records"], true);
        assert_eq!(snapshot["partial"], false);
    }

    #[test]
    fn bounds_large_snapshots_and_exposes_unavailable_worker_records() {
        let (dir, items, workers) = stores();
        workers.execute("DROP TABLE worker_dispatches", []).unwrap();
        for number in 1..=25 {
            items
                .execute(
                    "INSERT INTO items VALUES (?1,?2,'owner',?3,'working',NULL,NULL,?2)",
                    params![
                        number.to_string(),
                        number,
                        format!("{} ghp_secretAuthorization", "龍".repeat(40))
                    ],
                )
                .unwrap();
        }
        let snapshot = build_at(dir.path(), &dir.path().join("bots"), "Tohru", "", NOW).unwrap();
        assert_eq!(snapshot["partial"], true);
        assert_eq!(snapshot["worker_records"], false);
        assert!(snapshot["open"][0].get("workers").is_none());
        assert!(crate::pyjson::dumps_unicode(&snapshot).len() <= SNAPSHOT_BYTES);
        assert!(!snapshot.to_string().contains("secretAuthorization"));
        assert!(
            build_at(
                dir.path(),
                &dir.path().join("bots"),
                "Unconfigured",
                "",
                NOW
            )
            .is_none()
        );
    }

    #[test]
    fn recent_pages_do_not_hide_active_workers_or_include_old_results() {
        let (dir, items, workers) = stores();
        items
            .execute_batch(
                "
            INSERT INTO items VALUES
              ('build', 7, 'owner', 'Build', 'working', NULL, NULL, 2),
              ('old', 8, 'owner', 'Old work', 'working', NULL, NULL, 1);
            INSERT INTO item_links VALUES ('build','dispatch','active',0);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<70)
              INSERT INTO item_links SELECT 'build','dispatch','finished-'||i,i FROM n;
        ",
            )
            .unwrap();
        workers.execute_batch("
            INSERT INTO dispatch_contexts VALUES
              ('active', NULL, NULL, 'active-task', 'dispatched', NULL),
              ('old', NULL, 'bot-item:old', 'old-task', 'completed', '2027-01-14 12:00:00'),
              ('future', NULL, 'bot-item:old', 'future-task', 'completed', '2027-01-16T12:00:00.000Z');
            INSERT INTO worker_dispatches VALUES ('active','ready'), ('old','succeeded'), ('future','succeeded');
            INSERT INTO tasks VALUES
              ('active-task','Active worker','dispatched',NULL),
              ('old-task','Past result','completed',NULL),
              ('future-task','Future result','completed',NULL);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<70)
              INSERT INTO dispatch_contexts
              SELECT 'finished-'||i,NULL,'bot-item:build','finished-task-'||i,'completed','2027-01-15T07:59:00.000Z'
              FROM n;
            INSERT INTO worker_dispatches SELECT id,'succeeded' FROM dispatch_contexts WHERE id LIKE 'finished-%';
        ").unwrap();

        let snapshot = build_at(dir.path(), &dir.path().join("bots"), "Tohru", "", NOW).unwrap();
        assert_eq!(snapshot["open"][0]["workers"], 1);
        assert_eq!(snapshot["open"][1]["workers"], 0);
        assert_eq!(snapshot["partial"], true);
        let results = snapshot["finished_3h"].as_array().unwrap();
        assert!(!results.is_empty());
        assert!(results.iter().all(|row| row[0] == 7));
    }

    #[test]
    fn projects_only_an_untouched_structured_needs_you_question() {
        let (dir, items, _) = stores();
        items.execute_batch(r#"
            INSERT INTO items VALUES
              ('partial', 1, 'owner', 'Partial answer', 'needs_you', NULL, 1, 3),
              ('skipped', 2, 'owner', 'Skipped', 'needs_you', NULL, 2, 2),
              ('plain', 3, 'owner', 'Plain', 'needs_you', NULL, 3, 1);
            INSERT INTO item_events VALUES
              (1, 'partial', '{"ask":{"questions":[{"prompt":"First?"},{"prompt":"Second?"}]}}', 'commented', 1),
              (2, 'skipped', '{"ask":{"questions":[{"prompt":"Skip this?"}]}}', 'commented', 2),
              (3, 'plain', '{"text":"Private comment body"}', 'commented', 3),
              (4, 'partial', '{"text":"First? → Yes","answers":"1"}', 'commented', 4),
              (5, 'skipped', '{"text":"Done","answers":"2","skipped":["Skip this?"]}', 'commented', 5);
        "#).unwrap();
        let snapshot = build_at(dir.path(), &dir.path().join("bots"), "Tohru", "", NOW).unwrap();
        let open = snapshot["open"].as_array().unwrap();
        assert_eq!(open.len(), 3);
        assert!(
            open.iter()
                .all(|item| item["status"] == "needs_you" && item.get("ask").is_none())
        );
        assert!(!snapshot.to_string().contains("Private comment body"));
    }

    #[test]
    fn expired_read_deadline_interrupts_an_expensive_statement() {
        let (dir, _, _) = stores();
        let connection = open(&dir.path().join("orchestration.db"), Instant::now()).unwrap();
        let result = connection.query_row(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10000)
             SELECT sum(i) FROM n",
            [],
            |row| row.get::<_, i64>(0),
        );
        assert_eq!(
            result.unwrap_err().sqlite_error_code(),
            Some(rusqlite::ErrorCode::OperationInterrupted)
        );
    }

    #[test]
    fn spoken_project_name_keeps_older_working_item_in_budget() {
        let (dir, items, workers) = stores();
        items.execute(
            "INSERT INTO items VALUES ('lyra',243,'owner','Lyra: sharp walkthrough','working',NULL,NULL,0)",
            [],
        ).unwrap();
        for number in 1..=25 {
            items.execute(
                "INSERT INTO items VALUES (?1,?2,'owner','Another long-running build','working',NULL,NULL,?2)",
                params![number.to_string(), number],
            ).unwrap();
        }
        workers.execute_batch("
            INSERT INTO dispatch_contexts VALUES ('lyra-worker',NULL,'bot-item:lyra','lyra-task','dispatched',NULL);
            INSERT INTO worker_dispatches VALUES ('lyra-worker','ready');
            INSERT INTO tasks VALUES ('lyra-task','Walkthrough','dispatched',NULL);
        ").unwrap();
        let snapshot = build_at(
            dir.path(),
            &dir.path().join("bots"),
            "Tohru",
            "Is the LYRA work progressing?",
            NOW,
        )
        .unwrap();
        assert_eq!(
            snapshot["open"][0],
            json!({
                "item": 243, "title": "Lyra: sharp walkthrough", "status": "working", "workers": 1
            })
        );
        assert_eq!(snapshot["partial"], true);
    }
}
