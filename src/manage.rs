//! 删除和修改自己的文章、回复、草稿和豆列。

use crate::App;
use crate::actions::{MAX_TARGETS, shorten, unsure};
use crate::cli::{EditArgs, EffectArgs, WriteArgs};
use crate::create::{MIN_REVIEW, list_images, read_article};
use crate::doulists::MAX_NAME;
use crate::output::{Output, new_table, outcome_label};
use dou_cli::apply::Outcome;
use dou_cli::douban::Douban;
use dou_cli::doulist::{Content, Item, Settings};
use dou_cli::engage::Target;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::images::{Upload, prepare};
use dou_cli::post::{PostKind, PostLink, normalize};
use dou_cli::publish::Own;
use dou_cli::revise::Version;
use dou_cli::richtext::RichText;
use dou_cli::store::{Action, ActionLog, new_batch};
use serde::Serialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;

/// 要删除的一项。
#[derive(Serialize)]
struct Row {
    #[serde(skip)]
    own: Option<Own>,
    kind: &'static str,
    title: String,
    /// 正文，或豆列的介绍。
    #[serde(skip_serializing_if = "String::is_empty")]
    text: String,
    url: String,
    outcome: Outcome,
    #[serde(skip_serializing_if = "String::is_empty")]
    note: String,
    /// 豆列的条目删除前存在这里。
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip)]
    contents: Value,
}

/// 一项设置在修改前后的样子。
struct Difference {
    name: &'static str,
    before: String,
    after: String,
}

/// 准备修改的对象。
struct Revision {
    /// 配置里管这种修改的一项。
    key: &'static str,
    what: String,
    log: ActionLog,
    differences: Vec<Difference>,
    /// 换上的正文，和其中要上传的图片。
    new_text: Option<String>,
    uploads: Vec<Upload>,
    notices: Vec<String>,
}

/// 改动一篇文章时，除了新内容之外要知道的。
#[derive(Default)]
struct Change {
    uploads: Vec<Upload>,
    notices: Vec<String>,
}

impl App {
    /// 作品的链接返回 `None`，它要删除的是记录。
    pub fn owned(&self, targets: &[String]) -> Result<Option<Vec<Own>>> {
        let is_short_review =
            |t: &String| matches!(Target::parse(t), Some(Target::ShortReview(..)));
        if targets.iter().any(is_short_review) {
            return invalid("短评是记录的一部分，请用 dou set <作品> --comment 修改，写 '' 是清空");
        }
        let owned: Vec<_> = targets.iter().filter_map(|t| Own::parse(t)).collect();
        match owned.len() {
            0 => Ok(None),
            n if n == targets.len() => Ok(Some(owned)),
            _ => invalid("作品的记录和自己的文章、豆列要分开处理，请分成两条命令"),
        }
    }

    pub fn delete_own(&self, targets: Vec<Own>, write: &WriteArgs) -> Result<Output> {
        if targets.len() > MAX_TARGETS {
            return invalid(format!("一次最多删除 {MAX_TARGETS} 个，请分几次进行"));
        }
        let (apply, notices) = self.may_write("write_delete", write)?;
        let douban = self.douban()?;
        let me = self.session()?.user_id;
        let only_one = targets.len() == 1;
        let mut rows: Vec<Row> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for own in targets {
            if seen.contains(&own.key()) {
                continue;
            }
            seen.push(own.key());
            rows.push(match plan(&douban, &own, &me) {
                Ok(row) => row,
                // 一批里有一个不能处理时，其余的照常。
                Err(e) if !only_one && e.is_local_to_work() => Row {
                    outcome: Outcome::Failed,
                    error: Some(e.to_string()),
                    ..Row::new(own)
                },
                Err(e) => return Err(e),
            });
        }

        let batch = new_batch();
        let mut stop: Option<Error> = None;
        if apply {
            for row in &mut rows {
                if row.outcome != Outcome::Planned {
                    continue;
                }
                if stop.is_some() {
                    row.outcome = Outcome::Pending;
                    continue;
                }
                stop = self.delete_row(&douban, row, &batch)?;
                eprintln!("{} {}", outcome_label(row.outcome), shorten(&row.title));
            }
        }

        let mut table = new_table(&["类型", "内容", "结果", "说明", "链接"]);
        for row in &rows {
            let backup = row.backup.as_ref();
            let backup = backup.map(|file| format!("条目已存到 {}", file.display()));
            let notes = [Some(row.note.clone()), backup, row.error.clone()];
            let notes = notes.into_iter().flatten().filter(|n| !n.is_empty());
            let title = if row.title.is_empty() {
                &row.text
            } else {
                &row.title
            };
            table.add_row([
                row.kind,
                &shorten(title),
                match row.outcome {
                    Outcome::Planned => "将删除",
                    Outcome::Applied => "已删除",
                    Outcome::Unchanged => "已经不在",
                    other => outcome_label(other),
                },
                &notes.collect::<Vec<_>>().join("；"),
                &row.url,
            ]);
        }
        let is_done = |r: &Row| {
            matches!(
                r.outcome,
                Outcome::Planned | Outcome::Applied | Outcome::Unchanged
            )
        };
        let mut data = json!({
            "applied": apply, "action": Action::Delete.as_str(), "rows": rows,
        });
        if apply {
            data["batch"] = json!(batch);
        }
        let mut out: Output = data.into();
        out.exit = match &stop {
            Some(e @ (Error::Auth(_) | Error::Blocked(_))) => e.exit_code(),
            _ if rows.iter().all(is_done) => 0,
            _ => 5,
        };
        out.table = Some(table);
        out.notices = notices;
        Ok(out)
    }

    /// 删除一项并读回确认。返回值是不应继续处理后面几项的原因。
    fn delete_row(&self, douban: &Douban, row: &mut Row, batch: &str) -> Result<Option<Error>> {
        let Some(own) = &row.own else {
            return Ok(None);
        };
        let mut said = row.text.clone();
        if let Own::Doulist(id) = own {
            let file = self.back_up(id, &row.contents)?;
            said = format!("{said}\n条目已存到 {}", file.display());
            row.backup = Some(file);
        }
        let store = self.store()?;
        let seq = store.begin_action(&ActionLog {
            batch: batch.into(),
            action: match own {
                Own::Reply(..) => Action::DeleteReply,
                _ => Action::Delete,
            },
            url: row.url.clone(),
            title: row.title.clone(),
            text: said.trim().into(),
            ..ActionLog::default()
        })?;
        let deleted = douban.delete_own(own);
        let is_there = douban.is_there(own);
        (row.outcome, row.error) = match (&deleted, is_there) {
            (_, Ok(false)) => (Outcome::Applied, None),
            (Err(e), _) => (Outcome::Failed, Some(e.to_string())),
            (Ok(()), Ok(true)) => (
                Outcome::Unverified,
                Some("豆瓣接受了请求，但读回来还在".into()),
            ),
            (Ok(()), Err(e)) => (Outcome::Unverified, Some(format!("没能读回核对：{e}"))),
        };
        store.finish_action(seq, row.outcome, "", row.error.as_deref())?;
        Ok(deleted
            .err()
            .filter(|e| row.outcome != Outcome::Applied && !e.is_local_to_work()))
    }

    /// 豆列删掉就找不回来，先把条目和附言存下来。
    fn back_up(&self, id: &str, contents: &Value) -> Result<PathBuf> {
        let dir = self.plan_dir()?;
        std::fs::create_dir_all(&dir)?;
        let time = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!("deleted-doulist-{id}-{time}.json"));
        crate::write_file(&path, &serde_json::to_vec_pretty(contents)?, false)?;
        Ok(crate::absolute(&path))
    }

    pub fn edit_own(
        &self,
        own: &Own,
        edit: EditArgs,
        effects: &EffectArgs,
        write: &WriteArgs,
    ) -> Result<Output> {
        if edit.is_for_records() || *effects != EffectArgs::default() {
            return invalid(
                "状态、评分、短评、标签和广播等只用于作品。文章可以改 --title、--file、--private 和 --public，豆列可以改 --title、--about、--private 和 --public",
            );
        }
        let private = (edit.private || edit.public).then_some(edit.private);
        let title = edit.title.as_deref().map(str::trim);
        if title.is_some_and(str::is_empty) {
            return invalid("标题是空的");
        }
        let douban = self.douban()?;
        match own {
            Own::Doulist(id) => {
                if edit.file.is_some() {
                    return invalid("豆列没有正文，介绍用 --about 修改");
                }
                if title.is_some_and(|t| t.chars().count() > MAX_NAME) {
                    return invalid(format!("豆列的名字最多 {MAX_NAME} 个字"));
                }
                let mut new = own_settings(&douban, id)?;
                let now = new.clone();
                new.name = title.map_or(new.name, str::to_string);
                new.about = edit.about.map_or(new.about, |a| a.trim().to_string());
                new.private = private.unwrap_or(new.private);
                self.save_doulist(&douban, id, &now, &new, write)
            }
            Own::Post(link) => {
                if edit.about.is_some() {
                    return invalid("--about 是豆列的介绍，文章的正文用 --file 修改");
                }
                let file = edit.file.as_deref().map(read_article).transpose()?;
                let text = file.as_ref().map(|(text, _)| text.clone());
                self.save_article(&douban, link, write, text, |new, has_title| {
                    let mut change = Change::default();
                    if let Some((text, folder)) = &file {
                        let mut article = RichText::from_markdown(text)?;
                        // 没有另写标题时，属性区里写了就用，否则照旧。广播没有标题。
                        if has_title {
                            let title = title.or(article.front_title()).unwrap_or(&new.title);
                            let title = title.to_string();
                            article.take_title(Some(&title));
                            new.title = title;
                        } else if let Some(title) = title {
                            new.title = title.into();
                        }
                        if article.is_empty() {
                            return invalid("正文是空的。要删除文章，请用 dou delete");
                        }
                        let length = article.length();
                        if link.kind == PostKind::Review && length < MIN_REVIEW {
                            return invalid(format!(
                                "豆瓣要求长评至少 {MIN_REVIEW} 字，现在是 {length} 字"
                            ));
                        }
                        (new.content, change.uploads) =
                            prepare(&article, folder, Some(&new.content))?;
                        change.notices = article.notices();
                    } else if let Some(title) = title {
                        new.title = title.into();
                    }
                    if let Some(private) = private {
                        new.set_private(private)?;
                    }
                    Ok(change)
                })
            }
            Own::Reply(..) => invalid("豆瓣的回复不能修改，只能用 dou delete 删除后重新回复"),
            Own::Draft(_) => invalid("草稿请到网页上接着写，或者用 dou delete 删除"),
        }
    }

    /// 撤销一次修改：把当时的内容写回去。
    pub fn restore(&self, edited: &ActionLog, write: &WriteArgs) -> Result<Output> {
        let (Some(own), Some(before)) = (Own::parse(&edited.url), &edited.before) else {
            return invalid("历史里没有修改之前的内容，不能撤销");
        };
        let douban = self.douban()?;
        match &own {
            Own::Doulist(id) => {
                let before: Settings = serde_json::from_value(before.clone())?;
                let now = own_settings(&douban, id)?;
                self.save_doulist(&douban, id, &now, &before, write)
            }
            Own::Post(link) => {
                let before: Version = serde_json::from_value(before.clone())?;
                let text = before.text();
                self.save_article(&douban, link, write, Some(text), |new, _| {
                    *new = before;
                    Ok(Change::default())
                })
            }
            _ => invalid("这次修改不能撤销"),
        }
    }

    fn save_doulist(
        &self,
        douban: &Douban,
        id: &str,
        now: &Settings,
        new: &Settings,
        write: &WriteArgs,
    ) -> Result<Output> {
        let revision = Revision {
            key: "write_single",
            what: format!("豆列“{}”", now.name),
            log: ActionLog {
                action: Action::Edit,
                url: format!("https://www.douban.com/doulist/{id}/"),
                title: now.name.clone(),
                before: Some(json!(now)),
                ..ActionLog::default()
            },
            differences: vec![
                Difference::new("名字", &now.name, &new.name),
                Difference::new("介绍", &now.about, &new.about),
                Difference::new("可见范围", visible(now.private), visible(new.private)),
            ],
            new_text: None,
            uploads: Vec::new(),
            notices: opening(now.private, new.private),
        };
        self.revise(
            revision,
            write,
            || douban.save_doulist_settings(id, new),
            || {
                let saved = own_settings(douban, id)?;
                Ok(saved.name == new.name
                    && saved.private == new.private
                    && normalize(&saved.about) == normalize(&new.about))
            },
        )
    }

    /// `text` 是换上的正文，`change` 把现在的内容改成想要的样子，它还会知道这篇有没有标题。
    fn save_article(
        &self,
        douban: &Douban,
        link: &PostLink,
        write: &WriteArgs,
        text: Option<String>,
        change: impl FnOnce(&mut Version, bool) -> Result<Change>,
    ) -> Result<Output> {
        let post = douban.article(link)?.post;
        if post.author.id != self.session()?.user_id {
            return invalid(format!("“{}”不是你发表的，不能修改", post.heading()));
        }
        let article = douban.editable(link)?;
        let now = &article.now;
        let mut new = now.clone();
        let Change {
            uploads,
            mut notices,
        } = change(&mut new, article.has_title())?;
        if new.title != now.title && !article.has_title() {
            return invalid("广播没有标题，只能修改正文和可见范围");
        }
        article.check(&new)?;
        let album = match uploads[..] {
            [] => None,
            _ => Some(article.album()?),
        };
        if let (Some(before), Some(after)) = (now.is_private(), new.is_private()) {
            notices.extend(opening(before, after));
        }
        let is_rewritten = new.content != now.content;
        let mut differences = vec![Difference::new("标题", &now.title, &new.title)];
        if let (Some(before), Some(after)) = (now.is_private(), new.is_private()) {
            // 旧版日记还有“朋友可见”，它变成“仅自己可见”也算改动。
            let before = match now.access.as_deref() {
                Some("S") => "朋友可见",
                _ => visible(before),
            };
            let after = match new.access.as_deref() {
                Some("S") => "朋友可见",
                _ => visible(after),
            };
            differences.push(Difference::new("可见范围", before, after));
        }
        let revision = Revision {
            key: "write_publish",
            what: format!("{}“{}”", post.kind.label(), shorten(&post.heading())),
            log: ActionLog {
                action: Action::Edit,
                url: post.url.clone(),
                title: post.heading(),
                before: Some(json!(now)),
                ..ActionLog::default()
            },
            differences,
            new_text: text.filter(|_| is_rewritten),
            uploads: uploads.clone(),
            notices,
        };
        // 上传之后才有图片的信息，保存和核对时都要用。
        let new = RefCell::new(new);
        self.revise(
            revision,
            write,
            || {
                let mut new = new.borrow_mut();
                if let Some(album) = &album {
                    douban.upload_images(&mut new.content, &uploads, album)?;
                }
                douban.revise(link, &article, &new)
            },
            || {
                let (saved, new) = (douban.editable(link)?.now, new.borrow());
                Ok(
                    saved.title == new.title
                        && saved.access == new.access
                        && saved.reads_like(&new),
                )
            },
        )
    }

    /// 预览；要写入时执行、读回核对，并记入历史。
    fn revise(
        &self,
        revision: Revision,
        write: &WriteArgs,
        save: impl FnOnce() -> Result<()>,
        is_saved: impl FnOnce() -> Result<bool>,
    ) -> Result<Output> {
        let Revision {
            key,
            what,
            mut log,
            mut differences,
            new_text,
            uploads,
            notices: warnings,
        } = revision;
        let (apply, mut notices) = self.may_write(key, write)?;
        notices.extend(warnings);
        differences.retain(|d| d.before != d.after);
        let list = differences.iter().map(Difference::describe);
        let list = list.chain(new_text.iter().map(|_| match uploads.len() {
            0 => "正文换成新的".to_string(),
            count => format!("正文换成新的，上传 {count} 张图片"),
        }));
        let changes = list.collect::<Vec<_>>().join("；");
        let mut data = json!({
            "applied": apply, "action": Action::Edit.as_str(), "what": what, "url": log.url,
            "changes": differences.iter()
                .map(|d| json!({"name": d.name, "before": d.before, "after": d.after}))
                .collect::<Vec<_>>(),
        });
        let shown = new_text.as_ref();
        let shown = shown.map_or(String::new(), |text| format!("\n\n{text}"));
        if let Some(text) = &new_text {
            data["text"] = json!(text);
        }
        if !uploads.is_empty() {
            data["images"] = list_images(&uploads);
        }
        let mut outcome = Outcome::Planned;
        let mut text = format!("将修改{what}：{changes}{shown}");
        if changes.is_empty() {
            outcome = Outcome::Unchanged;
            text = format!("{what}已经是这样，无需修改");
        } else if apply {
            let store = self.store()?;
            let batch = new_batch();
            log.batch = batch.clone();
            log.text = format!("{changes}{shown}");
            let seq = store.begin_action(&log)?;
            let saved = save();
            if let Err(e @ (Error::Auth(_) | Error::Blocked(_))) = saved {
                store.finish_action(seq, Outcome::Failed, "", Some(&e.to_string()))?;
                return Err(e);
            }
            let error;
            (outcome, error) = match (saved, is_saved()) {
                (_, Ok(true)) => (Outcome::Applied, None),
                (Err(e), Ok(false)) => (Outcome::Failed, Some(e.to_string())),
                (Err(e), Err(_)) => (Outcome::Unverified, Some(unsure(&e))),
                (Ok(()), Ok(false)) => (
                    Outcome::Unverified,
                    Some("豆瓣接受了请求，但读回来和想改成的不一样，可能在审核".into()),
                ),
                (Ok(()), Err(e)) => (Outcome::Unverified, Some(format!("没能读回核对：{e}"))),
            };
            store.finish_action(seq, outcome, "", error.as_deref())?;
            data["batch"] = json!(batch);
            text = match &error {
                None => format!("已修改{what}：{changes}"),
                Some(error) => format!("修改{what}：{error}\n{}", log.url),
            };
            data["error"] = json!(error);
        }
        data["outcome"] = json!(outcome);
        let mut out: Output = data.into();
        out.text = Some(text);
        out.notices = notices;
        out.exit = match outcome {
            Outcome::Failed | Outcome::Unverified => 5,
            _ => 0,
        };
        Ok(out)
    }
}

impl Row {
    fn new(own: Own) -> Self {
        let kind = match &own {
            Own::Post(link) => link.kind.label(),
            Own::Reply(..) => "回复",
            Own::Draft(_) => "草稿",
            Own::Doulist(_) => "豆列",
        };
        let url = match &own {
            Own::Post(link) => link.web_url(""),
            Own::Reply(link, id) => dou_cli::engage::reply_url(link, "", id),
            Own::Draft(id) => format!("https://www.douban.com/topic/create?draft_id={id}"),
            Own::Doulist(id) => format!("https://www.douban.com/doulist/{id}/"),
        };
        Row {
            own: Some(own),
            kind,
            title: String::new(),
            text: String::new(),
            url,
            outcome: Outcome::Planned,
            note: String::new(),
            backup: None,
            error: None,
            contents: Value::Null,
        }
    }
}

impl Difference {
    fn new(name: &'static str, before: &str, after: &str) -> Self {
        Difference {
            name,
            before: before.into(),
            after: after.into(),
        }
    }

    fn describe(&self) -> String {
        let show = |text: &str| match text {
            "" => "空".to_string(),
            text => format!("“{}”", shorten(text)),
        };
        let (before, after) = (show(&self.before), show(&self.after));
        format!("{} {before} → {after}", self.name)
    }
}

/// 确认要删除的东西还在、是自己的，并读出内容。
fn plan(douban: &Douban, own: &Own, me: &str) -> Result<Row> {
    let mut row = Row::new(own.clone());
    if !douban.is_there(own)? {
        row.outcome = Outcome::Unchanged;
        return Ok(row);
    }
    match own {
        Own::Post(link) if link.kind == PostKind::Annotation => {
            return invalid("读书笔记不能用 dou 删除，请到网页上删除");
        }
        Own::Post(link) => {
            let article = douban.article(link)?;
            let post = article.post;
            if post.author.id != me {
                return invalid(format!("“{}”不是你发表的，不能删除", post.heading()));
            }
            row.kind = post.kind.label();
            if post.replies > 0 {
                row.note = format!("其中的 {} 条回复会一起消失", post.replies);
            }
            (row.title, row.text, row.url) = (post.title, article.text, post.url);
        }
        Own::Reply(link, id) => {
            let Some(reply) = douban.reply_to(link, id)? else {
                row.outcome = Outcome::Unchanged;
                return Ok(row);
            };
            if reply.author.id != me {
                return invalid(format!("“{}”不是你的回复，不能删除", shorten(&reply.text)));
            }
            row.text = reply.text;
        }
        Own::Draft(id) => (row.title, row.text) = douban.draft(id)?,
        Own::Doulist(id) => {
            let settings = own_settings(douban, id)?;
            let items = douban.doulist(id)?.items;
            row.note = format!("{}，{} 个条目", visible(settings.private), items.len());
            row.contents = json!({
                "url": row.url, "name": settings.name, "about": settings.about,
                "private": settings.private,
                "items": items.iter().map(describe_item).collect::<Vec<_>>(),
            });
            (row.title, row.text) = (settings.name, settings.about);
        }
    }
    Ok(row)
}

fn describe_item(item: &Item) -> Value {
    let url = match &item.content {
        Content::Work(work) => crate::output::work_url(work.kind, &work.id),
        Content::Post(post) => post.url.clone(),
        Content::Other { url, .. } => url.clone(),
    };
    json!({
        "title": item.title(), "url": url,
        "comment": item.comment, "added_at": item.added_at,
    })
}

fn own_settings(douban: &Douban, id: &str) -> Result<Settings> {
    match douban.doulist_settings(id)? {
        Some(settings) => Ok(settings),
        None => {
            invalid("这个豆列不是你创建的，不能修改或删除。不想再关注它可以用 dou follow --cancel")
        }
    }
}

fn visible(private: bool) -> &'static str {
    if private { "仅自己可见" } else { "公开" }
}

/// 从仅自己可见改成公开时的提醒。
fn opening(before: bool, after: bool) -> Vec<String> {
    let is_opened = before && !after;
    let warning = || "改成公开后，别人马上就能看到".to_string();
    is_opened.then(warning).into_iter().collect()
}
