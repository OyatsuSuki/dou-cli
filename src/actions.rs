//! 关注、赞和回复，以及撤销发出的内容：预览、执行、读回核对，并记入历史。

use crate::App;
use crate::cli::WriteArgs;
use crate::objects::Object;
use crate::output::{Output, new_table, outcome_label};
use dou_cli::apply::Outcome;
use dou_cli::douban::Douban;
use dou_cli::engage::{Change, Joining, Standing, Target, reply_url};
use dou_cli::error::{Error, Result, invalid};
use dou_cli::publish::Own;
use dou_cli::store::{Action, ActionLog, new_batch};
use serde::Serialize;
use serde_json::json;
use std::io::Read;

/// 一次最多关注或赞多少个，免得被豆瓣当成机器人。
const MAX_TARGETS: usize = 20;

/// 申请加入小组时，网页允许的理由长度。
const MAX_REASON: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Follow,
    Like,
}

#[derive(Serialize)]
struct Row {
    #[serde(skip)]
    target: Target,
    #[serde(skip)]
    change: Change,
    title: String,
    url: String,
    outcome: Outcome,
    #[serde(skip_serializing_if = "String::is_empty")]
    note: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// 回复给谁。
enum Recipient {
    Post(Target),
    /// 豆邮对话的另一方：数字 ID 和名字。
    Mail(String, String),
}

impl Verb {
    fn action(self, cancel: bool) -> Action {
        match (self, cancel) {
            (Verb::Follow, false) => Action::Follow,
            (Verb::Follow, true) => Action::Unfollow,
            (Verb::Like, false) => Action::Like,
            (Verb::Like, true) => Action::Unlike,
        }
    }
}

impl App {
    pub fn engage(
        &self,
        verb: Verb,
        targets: &[String],
        cancel: bool,
        reason: Option<&str>,
        write: &WriteArgs,
    ) -> Result<Output> {
        let key = if targets.len() == 1 {
            "write_single"
        } else {
            "write_batch"
        };
        self.engage_as(key, verb, targets, cancel, reason, write)
    }

    fn engage_as(
        &self,
        key: &str,
        verb: Verb,
        targets: &[String],
        cancel: bool,
        reason: Option<&str>,
        write: &WriteArgs,
    ) -> Result<Output> {
        if targets.len() > MAX_TARGETS {
            return invalid(format!("一次最多 {MAX_TARGETS} 个，请分几次进行"));
        }
        if reason.is_some_and(|r| r.trim().is_empty() || r.chars().count() > MAX_REASON) {
            return invalid(format!("申请理由应为 1 到 {MAX_REASON} 个字"));
        }
        let (apply, notices) = self.may_write(key, write)?;
        let douban = self.douban()?;
        let mut rows: Vec<Row> = Vec::new();
        for written in targets {
            let row = match self.plan(&douban, verb, written, cancel, reason) {
                Ok(row) => row,
                // 一批里有一个不能处理时，其余的照常。
                Err(e) if targets.len() > 1 && e.is_local_to_work() => {
                    rows.push(Row::unusable(written, &e));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if rows.iter().all(|r| r.url != row.url) {
                rows.push(row);
            }
        }

        let batch = new_batch();
        let mut stop: Option<Error> = None;
        if apply {
            let store = self.store()?;
            let total = rows.len();
            for (index, row) in rows.iter_mut().enumerate() {
                if row.outcome != Outcome::Planned {
                    continue;
                }
                if stop.is_some() {
                    row.outcome = Outcome::Pending;
                    continue;
                }
                let seq = store.begin_action(&ActionLog {
                    batch: batch.clone(),
                    action: verb.action(cancel),
                    url: row.url.clone(),
                    title: row.title.clone(),
                    ..ActionLog::default()
                })?;
                let done = douban.change_standing(&row.target, &row.change);
                stop = row.settle(done, &douban);
                store.finish_action(seq, row.outcome, "", row.error.as_deref())?;
                eprintln!(
                    "[{}/{total}] {} {}",
                    index + 1,
                    outcome_label(row.outcome),
                    row.title
                );
            }
        }

        let mut table = new_table(&["对象", "结果", "说明", "链接"]);
        for row in &rows {
            let note = [row.note.as_str(), row.error.as_deref().unwrap_or_default()];
            let note = note.iter().filter(|n| !n.is_empty());
            table.add_row([
                shorten(&row.title).as_str(),
                outcome_label(row.outcome),
                &note.copied().collect::<Vec<_>>().join("；"),
                &row.url,
            ]);
        }
        let is_done = |r: &Row| {
            matches!(
                r.outcome,
                Outcome::Applied | Outcome::Unchanged | Outcome::Planned
            )
        };
        let mut data = json!({
            "applied": apply, "action": verb.action(cancel).as_str(), "rows": rows,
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

    fn plan(
        &self,
        douban: &Douban,
        verb: Verb,
        written: &str,
        cancel: bool,
        reason: Option<&str>,
    ) -> Result<Row> {
        let target = match verb {
            Verb::Follow => self.followable(douban, written)?,
            Verb::Like => Target::parse(written).ok_or_else(|| {
                Error::Invalid(format!(
                    "“{written}”不能赞。请写文章的链接，或者 dou list 回复、dou list 短评 给出的链接"
                ))
            })?,
        };
        if reason.is_some() && !matches!(target, Target::Group(_)) {
            return invalid("--reason 是申请加入小组的理由，只用于小组");
        }
        let Standing {
            title,
            url,
            on,
            requested,
        } = douban.standing(&target)?;
        let mut note = String::new();
        let mut change = if cancel { Change::Off } else { Change::On };
        let is_same = if cancel {
            on == Some(false) && !requested
        } else {
            on == Some(true) || requested
        };
        if requested {
            note = "已申请加入，还没有通过".into();
        }
        match &target {
            _ if is_same => {}
            Target::Group(id) if cancel => {
                if douban.group_profile(id)?.manages() {
                    return invalid(format!("你是小组“{title}”的管理员，退出请到网页上进行"));
                }
                note = "退出后要重新加入，可能需要再次申请".into();
            }
            Target::Group(id) => {
                if let Joining::Request { needs_reason } = douban.joining(id)? {
                    if needs_reason && reason.is_none() {
                        return invalid(format!(
                            "加入小组“{title}”要写申请理由，请先问用户怎么写，再用 --reason 填上"
                        ));
                    }
                    note = "需要管理员通过".into();
                    change = Change::Request(reason.map(|r| r.trim().into()));
                }
            }
            Target::ShortReview(..) if cancel => {
                return invalid("豆瓣没有取消短评“有用”的办法");
            }
            Target::ShortReview(..) => note = "投了“有用”就不能取消".into(),
            _ => {}
        }
        Ok(Row {
            target,
            change,
            title,
            url,
            outcome: if is_same {
                Outcome::Unchanged
            } else {
                Outcome::Planned
            },
            note,
            error: None,
        })
    }

    fn followable(&self, douban: &Douban, written: &str) -> Result<Target> {
        Ok(match self.object(douban, written)? {
            Object::Person(person) if person.is_me => return invalid("不能关注自己"),
            Object::Person(person) => Target::Person(person.author.id),
            // 链接里可能是短名，写入时要用数字 ID。
            Object::Group(group) => Target::Group(douban.group_profile(&group.id)?.id),
            Object::Doulist { id, .. } => Target::Doulist(id),
            Object::Work(..) | Object::Chart(_) | Object::Article(_) => {
                return invalid(format!(
                    "“{written}”不能关注，只能关注人、小组和豆列。文章可以用 dou like，作品用 dou set 标记"
                ));
            }
        })
    }

    pub fn reply(&self, to: &str, words: &str, write: &WriteArgs) -> Result<Output> {
        let words = written(words)?;
        let words = words.as_str();
        if words.is_empty() {
            return invalid("回复的内容是空的");
        }
        let douban = self.douban()?;
        match self.recipient(&douban, to)? {
            Recipient::Post(target) => self.reply_to_post(&douban, &target, words, write),
            Recipient::Mail(id, name) => self.reply_to_mail(&douban, &id, &name, words, write),
        }
    }

    fn recipient(&self, douban: &Douban, to: &str) -> Result<Recipient> {
        match Target::parse(to) {
            Some(Target::ShortReview(..)) => return invalid("豆瓣的短评不能回复"),
            Some(target) => return Ok(Recipient::Post(target)),
            None => {}
        }
        let to = to.replace("/doumail/", "/people/");
        match self.object(douban, &to)? {
            Object::Person(person) if !person.is_me => {
                Ok(Recipient::Mail(person.author.id, person.author.name))
            }
            _ => invalid(
                "可以回复文章、文章下的回复和已有的豆邮对话。回复的链接由 dou list 回复 给出，豆邮写对方主页的链接",
            ),
        }
    }

    fn reply_to_post(
        &self,
        douban: &Douban,
        target: &Target,
        words: &str,
        write: &WriteArgs,
    ) -> Result<Output> {
        let (link, comment) = match target {
            Target::Post(link) => (link, None),
            Target::Reply(link, id) => (link, Some(id.as_str())),
            _ => return invalid("只能回复文章和文章下的回复"),
        };
        let (apply, notices) = self.may_write("write_publish", write)?;
        let article = douban.article(link)?.post;
        let quoted = match comment {
            None => None,
            Some(_) => Some(douban.standing(target)?.title),
        };
        if !douban.may_reply(link)? {
            return invalid("作者或小组不允许你在这里回复");
        }
        let url = match comment {
            None => article.url.clone(),
            Some(id) => reply_url(link, &article.url, id),
        };
        let title = article.heading();
        let log = ActionLog {
            action: Action::Reply,
            url: url.clone(),
            title: title.clone(),
            text: words.into(),
            ..ActionLog::default()
        };
        self.refuse_repeat(&log)?;
        let mut place = format!("“{}”", shorten(&title));
        if let Some(said) = &quoted {
            place += &format!("里的回复“{}”", shorten(said));
        }
        let mut data = json!({
            "applied": apply, "action": Action::Reply.as_str(), "text": words,
            "to": {"title": title, "url": url, "author": article.author,
                "reply": quoted},
        });
        let mut text = format!("将公开回复{place}：\n\n{words}");
        let mut exit = 0;
        if apply {
            let sent = self.send_out(
                log,
                || {
                    let id = douban.reply(link, comment, words)?;
                    Ok(reply_url(link, &article.url, &id))
                },
                |sent| {
                    let is_there = Own::parse(sent).map(|own| douban.is_there(&own));
                    Ok((is_there.transpose()? != Some(true)).then(|| NOT_SHOWN.into()))
                },
            )?;
            sent.describe(&mut data);
            data["reply"] = json!({"url": sent.result});
            text = match &sent.error {
                None => format!("已回复{place}：{}", sent.result),
                Some(error) => format!("回复{place}：{error}"),
            };
            exit = sent.exit_code();
        }
        let mut out: Output = data.into();
        out.text = Some(text);
        out.notices = notices;
        out.exit = exit;
        Ok(out)
    }

    fn reply_to_mail(
        &self,
        douban: &Douban,
        id: &str,
        name: &str,
        words: &str,
        write: &WriteArgs,
    ) -> Result<Output> {
        self.need_mail()?;
        let (apply, notices) = self.may_write("write_publish", write)?;
        let mails = douban.conversation(id)?;
        let Some(last) = mails.first() else {
            return invalid(format!("你和“{name}”还没有豆邮往来。dou 只回复已有的对话"));
        };
        let mut data = json!({
            "applied": apply, "action": Action::Mail.as_str(), "text": words,
            "to": {"name": name, "url": mail_url(id), "last_mail": last},
        });
        let mut text = format!("将给“{name}”发豆邮，发出后不能撤回：\n\n{words}");
        let mut exit = 0;
        if apply {
            let store = self.store()?;
            let batch = new_batch();
            // 豆邮的内容不留在历史里。
            let seq = store.begin_action(&ActionLog {
                batch: batch.clone(),
                action: Action::Mail,
                url: mail_url(id),
                title: name.into(),
                ..ActionLog::default()
            })?;
            let sent = match douban.send_mail(id, words) {
                Err(e @ (Error::Network(_) | Error::Parse(_))) => Some(unsure(&e)),
                Err(e) => {
                    store.finish_action(seq, Outcome::Failed, "", Some(&e.to_string()))?;
                    return Err(e);
                }
                Ok(()) => None,
            };
            let is_shown = douban
                .conversation(id)
                .is_ok_and(|after| after.len() > mails.len() || after.first() != mails.first());
            let (outcome, error) = match (sent, is_shown) {
                (_, true) => (Outcome::Applied, None),
                (Some(error), false) => (Outcome::Unverified, Some(error)),
                (None, false) => (Outcome::Unverified, Some(NOT_SHOWN.into())),
            };
            store.finish_action(seq, outcome, "", error.as_deref())?;
            data["outcome"] = json!(outcome);
            data["batch"] = json!(batch);
            data["error"] = json!(error);
            text = match &error {
                None => format!("已给“{name}”发出豆邮"),
                Some(error) => format!("给“{name}”的豆邮：{error}"),
            };
            exit = if error.is_none() { 0 } else { 5 };
        }
        let mut out: Output = data.into();
        out.text = Some(text);
        out.notices = notices;
        out.exit = exit;
        Ok(out)
    }

    pub fn undo_actions(&self, actions: &[ActionLog], write: &WriteArgs) -> Result<Output> {
        let done: Vec<_> = actions.iter().filter(|a| a.outcome != "failed").collect();
        let Some(first) = done.first() else {
            return invalid("这个批次没有成功的改动");
        };
        let urls: Vec<_> = done.iter().map(|a| a.url.clone()).collect();
        let (verb, cancel) = match first.action {
            Action::Follow => (Verb::Follow, true),
            Action::Unfollow => (Verb::Follow, false),
            Action::Like => (Verb::Like, true),
            Action::Unlike => (Verb::Like, false),
            Action::Reply | Action::Publish | Action::SaveDraft | Action::Reshare => {
                return self.delete_own(first, write);
            }
            Action::DeleteReply | Action::Delete => {
                return invalid("删掉的内容不能恢复。原文还在 dou history 里，可以重新发表");
            }
            Action::Mail => return invalid("豆邮发出后不能撤回"),
        };
        self.engage_as("write_batch", verb, &urls, cancel, None, write)
    }

    /// 发出一条内容，读回核对，并记入历史。`check` 返回读回后发现的问题。
    pub fn send_out(
        &self,
        log: ActionLog,
        send: impl FnOnce() -> Result<String>,
        check: impl FnOnce(&str) -> Result<Option<String>>,
    ) -> Result<Sent> {
        let store = self.store()?;
        let batch = new_batch();
        let seq = store.begin_action(&ActionLog {
            batch: batch.clone(),
            ..log
        })?;
        let (result, error) = match send() {
            Ok(result) => {
                let error = check(&result).unwrap_or_else(|e| Some(e.to_string()));
                (result, error)
            }
            Err(e @ (Error::Network(_) | Error::Parse(_))) => (String::new(), Some(unsure(&e))),
            Err(e) => {
                store.finish_action(seq, Outcome::Failed, "", Some(&e.to_string()))?;
                return Err(e);
            }
        };
        let outcome = match error {
            None => Outcome::Applied,
            Some(_) => Outcome::Unverified,
        };
        store.finish_action(seq, outcome, &result, error.as_deref())?;
        Ok(Sent {
            batch,
            outcome,
            result,
            error,
        })
    }

    /// 重复执行同一条命令时不要发两遍；删掉之后可以再发。
    pub fn refuse_repeat(&self, new: &ActionLog) -> Result<()> {
        let earlier = self.store()?.actions(None)?;
        let is_deleted = |sent: &ActionLog| {
            earlier.iter().any(|a| {
                matches!(a.action, Action::DeleteReply | Action::Delete)
                    && a.url == sent.result
                    && a.outcome == "applied"
            })
        };
        let same = earlier.iter().find(|a| {
            (a.action, &a.url, &a.title, &a.text) == (new.action, &new.url, &new.title, &new.text)
                && a.outcome != "failed"
                && !is_deleted(a)
        });
        match same {
            None => Ok(()),
            Some(sent) => invalid(format!(
                "你已经用 dou {}过同样的内容，没有再发：{}。可以用 dou history --batch {} 查看，或者改一改再发",
                sent.action.label(),
                sent.result,
                sent.batch
            )),
        }
    }

    fn delete_own(&self, sent: &ActionLog, write: &WriteArgs) -> Result<Output> {
        let Some(own) = Own::parse(&sent.result) else {
            return invalid(format!(
                "当时没有得到新内容的链接，请到网页上查看并删除。{}",
                sent.url
            ));
        };
        let (what, action) = match &own {
            Own::Reply(..) => ("回复", Action::DeleteReply),
            Own::Draft(_) => ("草稿", Action::Delete),
            Own::Post(_) => ("发表的内容", Action::Delete),
        };
        let (apply, notices) = self.may_write("write_delete", write)?;
        let douban = self.douban()?;
        let is_there = douban.is_there(&own)?;
        let mut outcome = if is_there {
            Outcome::Planned
        } else {
            Outcome::Unchanged
        };
        let mut data = json!({
            "applied": apply, "action": action.as_str(),
            "title": sent.title, "text": sent.text, "url": sent.result,
        });
        if apply && is_there {
            let store = self.store()?;
            let batch = new_batch();
            let seq = store.begin_action(&ActionLog {
                batch: batch.clone(),
                action,
                url: sent.result.clone(),
                title: sent.title.clone(),
                text: sent.text.clone(),
                ..ActionLog::default()
            })?;
            let deleted = douban.delete_own(&own);
            let error = deleted.as_ref().err().map(ToString::to_string);
            outcome = match douban.is_there(&own) {
                Ok(false) => Outcome::Applied,
                _ if deleted.is_err() => Outcome::Failed,
                _ => Outcome::Unverified,
            };
            store.finish_action(seq, outcome, "", error.as_deref())?;
            data["batch"] = json!(batch);
            data["error"] = json!(error.filter(|_| outcome != Outcome::Applied));
        }
        data["outcome"] = json!(outcome);
        let mut out: Output = data.into();
        let said = shorten(match sent.action {
            Action::Publish | Action::SaveDraft if !sent.title.is_empty() => &sent.title,
            _ => &sent.text,
        });
        out.text = Some(match outcome {
            Outcome::Planned => format!("将删除{what}：{said}"),
            Outcome::Unchanged => format!("{what}已经不在了"),
            Outcome::Applied => format!("已删除{what}：{said}"),
            _ => format!("没能确认{what}已经删除，请查看：{}", sent.result),
        });
        out.exit = match outcome {
            Outcome::Failed | Outcome::Unverified => 5,
            _ => 0,
        };
        out.notices = notices;
        Ok(out)
    }
}

/// 一条内容发出后的结果。
pub struct Sent {
    pub batch: String,
    pub outcome: Outcome,
    /// 新内容的链接；没有得到时为空。
    pub result: String,
    pub error: Option<String>,
}

impl Sent {
    pub fn describe(&self, data: &mut serde_json::Value) {
        data["outcome"] = json!(self.outcome);
        data["batch"] = json!(self.batch);
        data["error"] = json!(self.error);
    }

    pub fn exit_code(&self) -> u8 {
        if self.outcome == Outcome::Applied {
            0
        } else {
            5
        }
    }
}

/// 命令行上写的内容，`-` 表示从标准输入读取。
pub fn written(text: &str) -> Result<String> {
    if text != "-" {
        return Ok(text.trim().into());
    }
    let mut words = String::new();
    std::io::stdin().read_to_string(&mut words)?;
    Ok(words.trim().into())
}

pub const NOT_SHOWN: &str = "豆瓣接受了请求，但读回来看不到，可能在审核。请不要重发";

/// 断网或回应读不懂时，不知道豆瓣有没有收到。
fn unsure(e: &Error) -> String {
    format!("{e}。不知道豆瓣有没有收到，请先打开网页查看，不要直接重发")
}

fn mail_url(id: &str) -> String {
    format!("https://www.douban.com/doumail/{id}/")
}

/// 广播和回复没有标题，用开头的几句代替。
pub fn shorten(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(50) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

impl Row {
    fn unusable(written: &str, e: &Error) -> Self {
        Row {
            target: Target::Person(String::new()),
            change: Change::On,
            title: written.into(),
            url: written.into(),
            outcome: Outcome::Failed,
            note: String::new(),
            error: Some(e.to_string()),
        }
    }

    /// 读回现状，确定这一项的结果。返回值是不应继续处理后面几项的原因。
    fn settle(&mut self, done: Result<()>, douban: &Douban) -> Option<Error> {
        let stop = match &done {
            Err(e @ (Error::Auth(_) | Error::Blocked(_))) => {
                self.outcome = Outcome::Failed;
                self.error = Some(e.to_string());
                return done.err();
            }
            Err(e) => !e.is_local_to_work(),
            Ok(()) => false,
        };
        let is_accepted = done.is_ok();
        let now = douban.standing(&self.target);
        let is_wanted = now.as_ref().is_ok_and(|now| match &self.change {
            Change::On => now.on == Some(true),
            Change::Off => now.on == Some(false) && !now.requested,
            Change::Request(_) => now.requested || now.on == Some(true),
        });
        let is_unknown = now.as_ref().is_ok_and(|now| now.on.is_none());
        (self.outcome, self.error) = match (&done, now) {
            _ if is_wanted || (is_accepted && is_unknown) => (Outcome::Applied, None),
            (Ok(()), Ok(_)) => (
                Outcome::Unverified,
                Some("豆瓣接受了请求，但读回来没有变化".into()),
            ),
            (Ok(()), Err(e)) => (Outcome::Unverified, Some(format!("没能读回核对：{e}"))),
            (Err(e), _) => (Outcome::Failed, Some(e.to_string())),
        };
        done.err()
            .filter(|_| stop && self.outcome != Outcome::Applied)
    }
}
