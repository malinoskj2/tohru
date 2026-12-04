//! Read-only projection of the local Orca item and orchestration stores.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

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

// Select only fields used by the voice prompt. The recorded question is the only event text
// eligible for projection. Descriptions, report bodies, comments and specs stay in Orca.
const ITEMS: &str = "
    SELECT i.number, substr(i.title, 1, 160), i.status, i.closed_at,
           CASE WHEN i.status = 'needs_you' AND json_valid(e.data) THEN
               substr(COALESCE(json_extract(e.data, '$.ask.questions[0].prompt'),
                               json_extract(e.data, '$.text')), 1, 160)
           END,
           (SELECT json_group_array(ref) FROM
              (SELECT ref FROM item_links WHERE item_uid=i.uid AND kind='dispatch'
                 ORDER BY added_event DESC LIMIT 16)),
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
const WORKERS: &str = "
    WITH RECURSIVE lineage(id, depth) AS (
      SELECT value, 0 FROM json_each(?1)
      UNION
      SELECT id, 0 FROM dispatch_contexts WHERE origin_ref=?2
      UNION
      SELECT next.id, lineage.depth+1 FROM lineage
      JOIN dispatch_contexts next ON next.follow_up_of_dispatch_id=lineage.id
      WHERE lineage.depth < 16
    )
    SELECT DISTINCT d.id, w.state, substr(t.task_title, 1, 80), d.completed_at,
           CASE WHEN json_valid(t.result) THEN substr(json_extract(t.result, '$.subject'), 1, 80) END
    FROM lineage
    JOIN dispatch_contexts d ON d.id=lineage.id
    JOIN worker_dispatches w ON w.dispatch_id=d.id
    LEFT JOIN tasks t ON t.id=d.task_id
    WHERE NOT EXISTS (SELECT 1 FROM dispatch_contexts n WHERE n.follow_up_of_dispatch_id=d.id)
      AND NOT EXISTS (SELECT 1 FROM federated_dispatches f WHERE f.dispatch_id=d.id)
      AND ((w.state='ready' AND d.status='dispatched' AND t.status='dispatched')
           OR (w.state IN ('succeeded','failed','stopped','abandoned') AND d.completed_at IS NOT NULL))
    ORDER BY d.completed_at DESC LIMIT 64";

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

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(std::time::Duration::ZERO)?;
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

fn title_terms(question: &str) -> String {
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
            && !words.contains(&word)
        {
            words.push(word);
        }
    }
    words.sort_unstable_by_key(|word| std::cmp::Reverse(word.len()));
    words.truncate(8);
    json!(words).to_string()
}

fn worker_results(
    query: &mut rusqlite::Statement<'_>,
    item: &Item,
    since: i64,
    recent: &mut Vec<ResultRow>,
) -> rusqlite::Result<usize> {
    let rows = query.query_map(
        params![item.dispatches, format!("bot-item:{}", item.uid)],
        |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        },
    )?;
    let mut running = 0;
    for row in rows {
        let (state, title, completed, subject) = row?;
        if state == "ready" {
            running += 1;
        } else if let Some(at) = completed
            .as_deref()
            .and_then(sqlite_time)
            .filter(|at| *at >= since)
        {
            recent.push(ResultRow {
                at,
                number: item.number,
                title: text(
                    subject
                        .as_deref()
                        .or(title.as_deref())
                        .unwrap_or(&item.title),
                    64,
                ),
                outcome: state,
            });
        }
    }
    Ok(running)
}

fn sqlite_time(value: &str) -> Option<i64> {
    let timestamp = value
        .parse::<jiff::Timestamp>()
        .or_else(|_| format!("{value}Z").parse());
    timestamp.ok().map(jiff::Timestamp::as_millisecond)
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

fn build_at(profile: &Path, bots: &Path, name: &str, question: &str, now: i64) -> Option<Value> {
    let owner = bot_id(bots, name)?;
    let db = open(&profile.join("bot-items.sqlite")).ok()?;
    let since = now - RECENT_MS;
    let open = items(
        &db,
        &owner,
        r#"["needs_you","working","waiting","planned"]"#,
        since,
        OPEN_LIMIT,
        &title_terms(question),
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
    let worker_db = self::open(&profile.join("orchestration.db")).ok();
    let mut query = worker_db.as_ref().and_then(|db| db.prepare(WORKERS).ok());
    let mut recent = Vec::new();
    let mut bundle = json!({
        "time": time(now), "open": [], "finished_3h": [],
        "worker_records": query.is_some(),
        "partial": open.len() > OPEN_LIMIT || closed.len() > RECENT_LIMIT
    });
    for item in open
        .iter()
        .take(OPEN_LIMIT)
        .chain(closed.iter().take(RECENT_LIMIT))
    {
        let running = query
            .as_mut()
            .and_then(|query| worker_results(query, item, since, &mut recent).ok());
        if let Some(at) = item.closed_at {
            recent.push(ResultRow {
                at,
                number: item.number,
                title: text(&item.title, 64),
                outcome: item.status.clone(),
            });
            continue;
        }
        let mut row =
            json!({"item": item.number, "title": text(&item.title, 64), "status": item.status});
        if let Some(running) = running {
            row["workers"] = json!(running);
        } else {
            bundle["worker_records"] = json!(false);
        }
        if let Some(question) = &item.question {
            row["ask"] = json!(text(question.lines().next().unwrap_or_default(), 95));
        }
        push_row(
            &mut bundle,
            "open",
            row,
            SNAPSHOT_BYTES - FINISHED_RESERVE_BYTES,
        );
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
pub(super) fn snapshot(bot: &str, question: &str) -> Value {
    let (profile, bots) = locations();
    let now = now_ms();
    build_at(&profile, &bots, bot, question, now)
        .unwrap_or_else(|| json!({"time": time(now), "unavailable": true}))
}

/// Measures complete snapshot builds against the configured local Orca profile.
pub fn benchmark(bot: &str) -> io::Result<Value> {
    let mut times = Vec::with_capacity(200);
    let mut largest = 0;
    for _ in 0..200 {
        let started = std::time::Instant::now();
        let value = snapshot(bot, "Is the Lyra work progressing?");
        let encoded = crate::pyjson::dumps_unicode(&value);
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        if value["unavailable"] == true || value["worker_records"] != true {
            return Err(io::Error::other(
                "the real local Orca item and worker stores are required",
            ));
        }
        largest = largest.max(encoded.len());
    }
    times.sort_unstable_by(f64::total_cmp);
    Ok(
        json!({"builds": times.len(), "p50_ms": times[99], "p95_ms": times[189],
              "max_ms": times[199], "largest_bytes": largest, "failures": 0}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn stores() -> (tempfile::TempDir, Connection, Connection) {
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
            CREATE TABLE item_events (id INTEGER, item_uid TEXT, data TEXT);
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
              (4, 'ask', '{"text":"Full comment that must stay private","ask":{"questions":[{"prompt":"Which date?"}]}}');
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
