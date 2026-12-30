use crate::error::Result;
use crate::model::{EditState, Record, Status, WorkKind};
use crate::tagging::{Details, Tag};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS records (
    kind TEXT NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL,
    authors TEXT NOT NULL, press TEXT NOT NULL, pubdate TEXT NOT NULL,
    state TEXT NOT NULL, marked_at TEXT,
    removed_at TEXT,
    PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS read_dates (
    kind TEXT NOT NULL, id TEXT NOT NULL, read_date TEXT NOT NULL,
    PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS writes (
    seq INTEGER PRIMARY KEY, batch TEXT NOT NULL, at TEXT NOT NULL,
    kind TEXT NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL,
    before TEXT, after TEXT, outcome TEXT NOT NULL, error TEXT,
    marked_at_before TEXT, marked_at_after TEXT
);
CREATE TABLE IF NOT EXISTS details (
    kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL,
    PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS tags (
    name TEXT PRIMARY KEY, tag_group TEXT NOT NULL, aliases TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
PRAGMA user_version = 1;
";

pub struct Store {
    db: Connection,
}

/// 一次写入的日志。`outcome` 为 `started` 表示提交后没有得到确认。
#[derive(Debug, Clone, Serialize)]
pub struct WriteLog {
    pub batch: String,
    pub at: String,
    pub kind: WorkKind,
    pub id: String,
    pub title: String,
    pub before: Option<EditState>,
    pub after: Option<EditState>,
    pub outcome: String,
    pub error: Option<String>,
    pub marked_at_before: Option<String>,
    pub marked_at_after: Option<String>,
}

pub struct SyncCounts {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    pub fn records(&self, kind: WorkKind) -> Result<Vec<Record>> {
        let mut query = self.db.prepare(
            "SELECT r.*, d.read_date FROM records r LEFT JOIN read_dates d USING (kind, id)
             WHERE kind = ?1 AND removed_at IS NULL ORDER BY marked_at DESC, id",
        )?;
        let rows = query.query_map([kind.as_str()], |row| read_record(row, kind))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn record(&self, kind: WorkKind, id: &str) -> Result<Option<Record>> {
        Ok(self
            .db
            .query_row(
                "SELECT r.*, d.read_date FROM records r LEFT JOIN read_dates d USING (kind, id)
                 WHERE kind = ?1 AND id = ?2 AND removed_at IS NULL",
                [kind.as_str(), id],
                |row| read_record(row, kind),
            )
            .optional()?)
    }

    /// 写入一次同步的结果。只有 `complete` 时，才把没出现的记录标为已移除。
    pub fn save_sync(
        &mut self,
        kind: WorkKind,
        records: &[Record],
        complete: bool,
    ) -> Result<SyncCounts> {
        let old: std::collections::HashMap<String, Record> = self
            .records(kind)?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let mut counts = SyncCounts {
            added: 0,
            updated: 0,
            removed: 0,
        };
        let tx = self.db.transaction()?;
        for record in records {
            match old.get(&record.id) {
                None => counts.added += 1,
                Some(o) if !o.state.same_as(&record.state) || o.marked_at != record.marked_at => {
                    counts.updated += 1
                }
                Some(_) => {}
            }
            put_record(&tx, record)?;
        }
        if complete {
            let seen: std::collections::HashSet<&str> =
                records.iter().map(|r| r.id.as_str()).collect();
            for id in old.keys().filter(|id| !seen.contains(id.as_str())) {
                counts.removed += mark_removed(&tx, kind, id)?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES ('last_sync', ?1)",
                [now()],
            )?;
        }
        tx.commit()?;
        Ok(counts)
    }

    pub fn last_sync(&self) -> Result<Option<String>> {
        self.meta("last_sync")
    }

    pub fn save_read_date(&self, kind: WorkKind, id: &str, date: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO read_dates VALUES (?1, ?2, ?3)",
            [kind.as_str(), id, date],
        )?;
        Ok(())
    }

    pub fn save_details(&self, kind: WorkKind, id: &str, details: &Details) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO details VALUES (?1, ?2, ?3)",
            [kind.as_str(), id, &serde_json::to_string(details)?],
        )?;
        Ok(())
    }

    /// 已收集的归类线索，按作品 ID。
    pub fn details(&self, kind: WorkKind) -> Result<HashMap<String, Details>> {
        let mut query = self
            .db
            .prepare("SELECT id, data FROM details WHERE kind = ?1")?;
        let rows = query.query_map([kind.as_str()], |row| {
            Ok((row.get(0)?, json_column(row, "data")?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 用户批准过的标签。
    pub fn tags(&self) -> Result<Vec<Tag>> {
        let mut query = self
            .db
            .prepare("SELECT name, tag_group, aliases FROM tags ORDER BY rowid")?;
        let rows = query.query_map([], |row| {
            Ok(Tag {
                name: row.get("name")?,
                group: json_column(row, "tag_group")?,
                aliases: json_column(row, "aliases")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 用新的标签表替换旧的。
    pub fn save_tags(&mut self, tags: &[Tag]) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM tags", [])?;
        for tag in tags {
            tx.execute(
                "INSERT INTO tags VALUES (?1, ?2, ?3)",
                [
                    &tag.name,
                    &serde_json::to_string(&tag.group)?,
                    &serde_json::to_string(&tag.aliases)?,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 在提交前记下旧值，返回日志编号。
    pub fn begin_write(&self, log: &WriteLog) -> Result<i64> {
        self.db.execute(
            "INSERT INTO writes (batch, at, kind, id, title, before, after, outcome, marked_at_before)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'started', ?8)",
            params![
                log.batch,
                log.at,
                log.kind.as_str(),
                log.id,
                log.title,
                to_json(&log.before)?,
                to_json(&log.after)?,
                log.marked_at_before
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// 写入得到确认：更新日志和本地记录。
    pub fn finish_write(
        &mut self,
        seq: i64,
        kind: WorkKind,
        id: &str,
        live: Option<&Record>,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE writes SET outcome = 'applied', marked_at_after = ?2 WHERE seq = ?1",
            params![seq, live.and_then(|r| r.marked_at.as_deref())],
        )?;
        match live {
            Some(record) => put_record(&tx, record)?,
            None => {
                mark_removed(&tx, kind, id)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn fail_write(&self, seq: i64, outcome: &str, error: &str) -> Result<()> {
        self.db.execute(
            "UPDATE writes SET outcome = ?2, error = ?3 WHERE seq = ?1",
            params![seq, outcome, error],
        )?;
        Ok(())
    }

    /// 写入日志，新的在前。
    pub fn writes(&self, batch: Option<&str>, id: Option<&str>) -> Result<Vec<WriteLog>> {
        let mut query = self.db.prepare(
            "SELECT batch, at, id, title, before, after, outcome, error, marked_at_before, marked_at_after
             FROM writes WHERE (?1 IS NULL OR batch = ?1) AND (?2 IS NULL OR id = ?2) ORDER BY seq DESC",
        )?;
        let rows = query.query_map(params![batch, id], |row| {
            Ok(WriteLog {
                batch: row.get(0)?,
                at: row.get(1)?,
                kind: WorkKind::Book,
                id: row.get(2)?,
                title: row.get(3)?,
                before: from_json(row, 4)?,
                after: from_json(row, 5)?,
                outcome: row.get(6)?,
                error: row.get(7)?,
                marked_at_before: row.get(8)?,
                marked_at_after: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    /// 某条提示是否第一次出现；调用后即视为已提示。
    pub fn first_time(&self, notice: &str) -> Result<bool> {
        let changed = self.db.execute(
            "INSERT OR IGNORE INTO meta VALUES (?1, '1')",
            [format!("notice:{notice}")],
        )?;
        Ok(changed == 1)
    }
}

pub fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn put_record(db: &Connection, r: &Record) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO records VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
        params![
            r.kind.as_str(),
            r.id,
            r.title,
            serde_json::to_string(&r.authors)?,
            serde_json::to_string(&r.press)?,
            r.pubdate,
            serde_json::to_string(&r.state)?,
            r.marked_at
        ],
    )?;
    Ok(())
}

fn mark_removed(db: &Connection, kind: WorkKind, id: &str) -> Result<usize> {
    Ok(db.execute(
        "UPDATE records SET removed_at = ?3 WHERE kind = ?1 AND id = ?2",
        [kind.as_str(), id, &now()],
    )?)
}

fn read_record(row: &Row, kind: WorkKind) -> rusqlite::Result<Record> {
    Ok(Record {
        kind,
        id: row.get("id")?,
        title: row.get("title")?,
        authors: json_column(row, "authors")?,
        press: json_column(row, "press")?,
        pubdate: row.get("pubdate")?,
        state: json_column::<EditState>(row, "state")?,
        marked_at: row.get("marked_at")?,
        read_date: row.get("read_date")?,
    })
}

fn json_column<T: serde::de::DeserializeOwned>(row: &Row, name: &str) -> rusqlite::Result<T> {
    let text: String = row.get(name)?;
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn to_json(state: &Option<EditState>) -> Result<Option<String>> {
    Ok(state.as_ref().map(serde_json::to_string).transpose()?)
}

fn from_json(row: &Row, index: usize) -> rusqlite::Result<Option<EditState>> {
    let text: Option<String> = row.get(index)?;
    text.map(|t| serde_json::from_str(&t))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })
}

/// `dou list` 等命令的筛选条件，只查本地库。
#[derive(Debug, Default)]
pub struct Filter {
    pub status: Option<Status>,
    pub tag: Option<String>,
    pub untagged: bool,
    pub query: Option<String>,
    pub marked_before: Option<String>,
    pub marked_after: Option<String>,
    pub author: Option<String>,
    pub press: Option<String>,
    /// `Some(None)` 表示还没有评分。
    pub rating: Option<Option<u8>>,
    pub min_rating: Option<u8>,
    /// 有没有短评。
    pub commented: Option<bool>,
}

impl Filter {
    pub fn matches(&self, r: &Record) -> bool {
        let any_contains = |texts: &[String], part: &str| {
            let part = part.to_lowercase();
            texts.iter().any(|t| t.to_lowercase().contains(&part))
        };
        let day = r.marked_at.as_deref().and_then(|t| t.get(..10));
        self.status.is_none_or(|s| s == r.state.status)
            && self.tag.as_ref().is_none_or(|t| r.state.tags.contains(t))
            && (!self.untagged || r.state.tags.is_empty())
            && self
                .marked_before
                .as_deref()
                .is_none_or(|d| day.is_some_and(|x| x < d))
            && self
                .marked_after
                .as_deref()
                .is_none_or(|d| day.is_some_and(|x| x >= d))
            && (self.author.as_ref()).is_none_or(|a| any_contains(&r.authors, a))
            && (self.press.as_ref()).is_none_or(|p| any_contains(&r.press, p))
            && self.rating.is_none_or(|x| r.state.rating == x)
            && (self.min_rating).is_none_or(|x| r.state.rating.is_some_and(|y| y >= x))
            && (self.commented).is_none_or(|c| c != r.state.comment.is_empty())
            && self.query.as_ref().is_none_or(|q| {
                let q = q.to_lowercase();
                std::iter::once(&r.title)
                    .chain(&r.authors)
                    .chain(&r.press)
                    .chain(std::iter::once(&r.state.comment))
                    .any(|text| text.to_lowercase().contains(&q))
            })
    }
}
