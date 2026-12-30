use crate::apply::Outcome;
use crate::error::Result;
use crate::model::{EditState, Record, StatusWord, WorkKind};
use crate::post::{Article, PostKind};
use crate::tagging::{Details, Tag};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;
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
CREATE TABLE IF NOT EXISTS articles (
    kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL,
    PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS actions (
    seq INTEGER PRIMARY KEY, batch TEXT NOT NULL, at TEXT NOT NULL,
    action TEXT NOT NULL, url TEXT NOT NULL, title TEXT NOT NULL,
    text TEXT NOT NULL, result TEXT NOT NULL, outcome TEXT NOT NULL, error TEXT
);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

/// 第 2 版起记录演员和类型。
const ADD_ACTORS_AND_GENRES: &str = "
BEGIN;
ALTER TABLE records ADD COLUMN actors TEXT NOT NULL DEFAULT '[]';
ALTER TABLE records ADD COLUMN genres TEXT NOT NULL DEFAULT '[]';
PRAGMA user_version = 2;
COMMIT;
";

/// 第 3 版起记录修改之前的内容。
const ADD_ACTION_BEFORE: &str = "
BEGIN;
ALTER TABLE actions ADD COLUMN before TEXT;
PRAGMA user_version = 3;
COMMIT;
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

/// 标记以外的改动：关注、赞、回复、发表、修改和删除。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    #[default]
    Follow,
    Unfollow,
    Like,
    Unlike,
    Reply,
    DeleteReply,
    Mail,
    Publish,
    SaveDraft,
    Reshare,
    /// 删除自己的文章、草稿或豆列。
    Delete,
    /// 修改自己的文章或豆列。
    Edit,
}

impl Action {
    const ALL: [(Self, &str, &str); 12] = [
        (Action::Follow, "follow", "关注"),
        (Action::Unfollow, "unfollow", "取消关注"),
        (Action::Like, "like", "赞"),
        (Action::Unlike, "unlike", "取消赞"),
        (Action::Reply, "reply", "回复"),
        (Action::DeleteReply, "delete_reply", "删除回复"),
        (Action::Mail, "mail", "发豆邮"),
        (Action::Publish, "publish", "发表"),
        (Action::SaveDraft, "save_draft", "存草稿"),
        (Action::Reshare, "reshare", "转发"),
        (Action::Delete, "delete", "删除"),
        (Action::Edit, "edit", "修改"),
    ];

    pub fn as_str(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    pub fn label(self) -> &'static str {
        Self::ALL[self as usize].2
    }
}

/// 一次关注、赞、回复或发表的日志。
#[derive(Debug, Clone, Default, Serialize)]
pub struct ActionLog {
    pub batch: String,
    pub at: String,
    pub action: Action,
    /// 对象的链接；日记和广播没有。
    pub url: String,
    pub title: String,
    /// 回复或发表的内容；豆邮的不记。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 新回复或新内容的链接。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub result: String,
    /// 修改之前的内容，撤销时写回。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    pub outcome: String,
    pub error: Option<String>,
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
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 2 {
            db.execute_batch(ADD_ACTORS_AND_GENRES)?;
        }
        if version < 3 {
            db.execute_batch(ADD_ACTION_BEFORE)?;
        }
        Ok(Self { db })
    }

    /// 全部记录，最近标记的在前。
    pub fn records(&self) -> Result<Vec<Record>> {
        let mut query = self.db.prepare(
            "SELECT r.*, d.read_date FROM records r LEFT JOIN read_dates d USING (kind, id)
             WHERE removed_at IS NULL ORDER BY marked_at DESC, id",
        )?;
        let rows = query.query_map([], read_record)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 豆瓣所有类型的作品共用一套 ID，所以不需要指明类型。
    pub fn record(&self, id: &str) -> Result<Option<Record>> {
        Ok(self
            .db
            .query_row(
                "SELECT r.*, d.read_date FROM records r LEFT JOIN read_dates d USING (kind, id)
                 WHERE id = ?1 AND removed_at IS NULL",
                [id],
                read_record,
            )
            .optional()?)
    }

    /// 写入一个栏目的同步结果。只有 `complete` 时，才把没出现的记录标为已移除。
    pub fn save_sync(
        &mut self,
        section: &str,
        records: &[Record],
        complete: bool,
    ) -> Result<SyncCounts> {
        let old: std::collections::HashMap<String, Record> = self
            .records()?
            .into_iter()
            .filter(|r| r.kind.section() == section)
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
                counts.removed += mark_removed(&tx, id)?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
                [sync_key(section), now()],
            )?;
        }
        tx.commit()?;
        Ok(counts)
    }

    /// 一个栏目上次完整同步的时间。
    pub fn last_sync(&self, section: &str) -> Result<Option<String>> {
        self.meta(&sync_key(section))
    }

    pub fn save_done_date(&self, kind: WorkKind, id: &str, date: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO read_dates VALUES (?1, ?2, ?3)",
            [kind.as_str(), id, date],
        )?;
        Ok(())
    }

    /// 存下读过的文章，核对搜索结果时不必再读一遍。
    pub fn save_article(&self, article: &Article) -> Result<()> {
        let post = &article.post;
        self.db.execute(
            "INSERT OR REPLACE INTO articles VALUES (?1, ?2, ?3)",
            [
                post.kind.as_str(),
                &post.id,
                &serde_json::to_string(article)?,
            ],
        )?;
        Ok(())
    }

    pub fn article(&self, kind: PostKind, id: &str) -> Result<Option<Article>> {
        let mut query = self
            .db
            .prepare("SELECT data FROM articles WHERE kind = ?1 AND id = ?2")?;
        let data = query.query_row([kind.as_str(), id], |r| r.get::<_, String>(0));
        let data = data.optional()?;
        Ok(data.map(|d| serde_json::from_str(&d)).transpose()?)
    }

    pub fn save_details(&self, kind: WorkKind, id: &str, details: &Details) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO details VALUES (?1, ?2, ?3)",
            [kind.as_str(), id, &serde_json::to_string(details)?],
        )?;
        Ok(())
    }

    /// 已收集的归类线索，按作品 ID。
    pub fn details(&self) -> Result<HashMap<String, Details>> {
        let mut query = self.db.prepare("SELECT id, data FROM details")?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, json_column(row, "data")?)))?;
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
    pub fn finish_write(&mut self, seq: i64, id: &str, live: Option<&Record>) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE writes SET outcome = 'applied', marked_at_after = ?2 WHERE seq = ?1",
            params![seq, live.and_then(|r| r.marked_at.as_deref())],
        )?;
        match live {
            Some(record) => put_record(&tx, record)?,
            None => {
                mark_removed(&tx, id)?;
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
            "SELECT batch, at, id, title, before, after, outcome, error, marked_at_before, marked_at_after, kind
             FROM writes WHERE (?1 IS NULL OR batch = ?1) AND (?2 IS NULL OR id = ?2) ORDER BY seq DESC",
        )?;
        let rows = query.query_map(params![batch, id], |row| {
            Ok(WriteLog {
                batch: row.get(0)?,
                at: row.get(1)?,
                kind: read_kind(row)?,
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

    /// 在提交前记下，返回日志编号。时间由这里填写。
    pub fn begin_action(&self, log: &ActionLog) -> Result<i64> {
        self.db.execute(
            "INSERT INTO actions (batch, at, action, url, title, text, before, result, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '', 'started')",
            params![
                log.batch,
                now(),
                log.action.as_str(),
                log.url,
                log.title,
                log.text,
                log.before.as_ref().map(Value::to_string),
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn finish_action(
        &self,
        seq: i64,
        outcome: Outcome,
        result: &str,
        error: Option<&str>,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE actions SET outcome = ?2, result = ?3, error = ?4 WHERE seq = ?1",
            params![seq, outcome.as_str(), result, error],
        )?;
        Ok(())
    }

    /// 关注、赞、回复和发表的日志，新的在前。
    pub fn actions(&self, batch: Option<&str>) -> Result<Vec<ActionLog>> {
        let mut query = self.db.prepare(
            "SELECT batch, at, action, url, title, text, result, outcome, error, before
             FROM actions WHERE ?1 IS NULL OR batch = ?1 ORDER BY seq DESC",
        )?;
        let rows = query.query_map(params![batch], |row| {
            let name: String = row.get(2)?;
            let before: Option<String> = row.get(9)?;
            let action = Action::ALL.iter().find(|(_, n, _)| *n == name);
            Ok(ActionLog {
                batch: row.get(0)?,
                at: row.get(1)?,
                action: action.map(|a| a.0).unwrap_or_default(),
                url: row.get(3)?,
                title: row.get(4)?,
                text: row.get(5)?,
                result: row.get(6)?,
                outcome: row.get(7)?,
                error: row.get(8)?,
                before: before.and_then(|b| serde_json::from_str(&b).ok()),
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

    /// 上次看到这里时，最新的内容是什么时间的。
    pub fn last_seen(&self, place: &str) -> Result<Option<String>> {
        self.meta(&format!("seen:{place}"))
    }

    pub fn save_seen(&self, place: &str, time: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
            [format!("seen:{place}"), time.into()],
        )?;
        Ok(())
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

/// 一次写入的批次号。
pub fn new_batch() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string()
}

pub fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 图书是最早支持的类型，沿用原来的键名。
fn sync_key(section: &str) -> String {
    match section {
        "book" => "last_sync".into(),
        _ => format!("last_sync:{section}"),
    }
}

fn put_record(db: &Connection, r: &Record) -> Result<()> {
    // 豆瓣偶尔会更正类型，例如把电影改成剧集；旧的一行不能留下。
    db.execute(
        "DELETE FROM records WHERE id = ?1 AND kind <> ?2",
        [&r.id, r.kind.as_str()],
    )?;
    db.execute(
        "INSERT OR REPLACE INTO records
         (kind, id, title, authors, press, pubdate, state, marked_at, actors, genres)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            r.kind.as_str(),
            r.id,
            r.title,
            serde_json::to_string(&r.creators)?,
            serde_json::to_string(&r.publishers)?,
            r.pubdate,
            serde_json::to_string(&r.state)?,
            r.marked_at,
            serde_json::to_string(&r.actors)?,
            serde_json::to_string(&r.genres)?
        ],
    )?;
    Ok(())
}

fn mark_removed(db: &Connection, id: &str) -> Result<usize> {
    Ok(db.execute(
        "UPDATE records SET removed_at = ?2 WHERE id = ?1",
        [id, &now()],
    )?)
}

fn read_kind(row: &Row) -> rusqlite::Result<WorkKind> {
    let name: String = row.get("kind")?;
    WorkKind::from_douban(&name).ok_or_else(|| {
        let error = format!("未知的作品类型 {name}，可能是更新版本的 dou 写入的");
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, error.into())
    })
}

fn read_record(row: &Row) -> rusqlite::Result<Record> {
    Ok(Record {
        kind: read_kind(row)?,
        id: row.get("id")?,
        title: row.get("title")?,
        creators: json_column(row, "authors")?,
        publishers: json_column(row, "press")?,
        pubdate: row.get("pubdate")?,
        state: json_column::<EditState>(row, "state")?,
        marked_at: row.get("marked_at")?,
        actors: json_column(row, "actors")?,
        genres: json_column(row, "genres")?,
        done_date: row.get("read_date")?,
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
    /// 为空时不限类型。
    pub kinds: Vec<WorkKind>,
    /// 为空时不限状态。
    pub statuses: Vec<StatusWord>,
    pub tag: Option<String>,
    pub untagged: bool,
    pub query: Option<String>,
    pub marked_before: Option<String>,
    pub marked_after: Option<String>,
    pub creator: Option<String>,
    pub publisher: Option<String>,
    /// `Some(None)` 表示还没有评分。
    pub rating: Option<Option<u8>>,
    pub min_rating: Option<u8>,
    /// 有没有短评。
    pub commented: Option<bool>,
}

impl Filter {
    pub fn matches(&self, r: &Record) -> bool {
        let any_contains =
            |texts: &[String], part: &str| texts.iter().any(|text| contains(text, part));
        let day = r.marked_at.as_deref().and_then(|t| t.get(..10));
        (self.kinds.is_empty() || self.kinds.contains(&r.kind))
            && (self.statuses.is_empty()
                || self
                    .statuses
                    .iter()
                    .any(|s| s.status == r.state.status && s.fits(r.kind)))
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
            && (self.creator.as_ref()).is_none_or(|c| any_contains(&r.creators, c))
            && (self.publisher.as_ref()).is_none_or(|p| any_contains(&r.publishers, p))
            && self.rating.is_none_or(|x| r.state.rating == x)
            && (self.min_rating).is_none_or(|x| r.state.rating.is_some_and(|y| y >= x))
            && (self.commented).is_none_or(|c| c != r.state.comment.is_empty())
            && self.query.as_ref().is_none_or(|q| {
                q.split_whitespace().all(|word| {
                    std::iter::once(&r.title)
                        .chain(&r.creators)
                        .chain(&r.publishers)
                        .chain(&r.actors)
                        .chain(&r.genres)
                        .chain(std::iter::once(&r.state.comment))
                        .any(|text| contains(text, word))
                })
            })
    }
}

/// 不分大小写，也不计较人名里的间隔号和空格，例如“亚当·斯密”和“亚当斯密”。
fn contains(text: &str, part: &str) -> bool {
    let fold = |text: &str| {
        let is_joint = |c: char| c.is_whitespace() || "·•・‧-－".contains(c);
        let kept = text.chars().filter(|c| !is_joint(*c));
        kept.collect::<String>().to_lowercase()
    };
    match fold(part) {
        part if part.is_empty() => true,
        part => fold(text).contains(&part),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_whatever_joins_their_parts() {
        assert!(contains("亚当·斯密", "亚当斯密"));
        assert!(contains("亚当斯密", "亚当・斯密"));
        assert!(contains("Jean-Paul Sartre", "jean paul"));
        assert!(contains("C++ Primer", "c++"));
        assert!(!contains("卡尔·马克思", "亚当"));
    }
}
