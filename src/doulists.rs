//! 查看、导出和修改豆列。

use crate::App;
use crate::cli::{KindArgs, ListArgs, OutputArgs, WriteArgs};
use crate::objects::Person;
use crate::output::{Output, describe_state, new_table, outcome_label, work_url};
use crate::posts::named;
use dou_cli::apply::Outcome;
use dou_cli::douban::Douban;
use dou_cli::doulist::{Content, Doulist, Item, ItemKey, doulist_id};
use dou_cli::error::{Error, Result, invalid};
use dou_cli::model::{Record, Work, WorkKind, section_label};
use dou_cli::plan::{self, Cells};
use dou_cli::post::{PostKind, PostLink};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// 网页输入框的上限。
pub const MAX_NAME: usize = 40;

/// 对一个条目的改动。
pub enum Edit {
    /// 附言为 `None` 时，已有的附言不变。
    Add(Option<String>),
    Remove,
}

#[derive(Serialize)]
struct Row {
    #[serde(skip)]
    key: ItemKey,
    title: String,
    outcome: Outcome,
    /// 现在的附言；不在豆列里时为 `None`。
    comment_before: Option<String>,
    /// 改动之后的附言；移除时为 `None`。
    comment_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl App {
    pub fn list_doulists(&self, person: &Person, args: &ListArgs) -> Result<Output> {
        let doulists = self.douban()?.doulists(&person.author.id)?;
        let mut table = new_table(&["ID", "名字", "来源", "条目", "更新时间"]);
        let page = args.page(&doulists);
        for d in page {
            let source = match (d.own, d.private) {
                (true, true) => "创建的，仅自己可见",
                (true, false) => "创建的",
                (false, _) => "关注的",
            };
            table.add_row([
                d.id.as_str(),
                &d.name,
                source,
                &d.items.to_string(),
                &d.updated_at,
            ]);
        }
        let mut out: Output =
            json!({"total": doulists.len(), "returned": page.len(), "doulists": page}).into();
        out.table = Some(table);
        Ok(out)
    }

    pub fn new_doulist(&self, name: &str, private: bool, write: &WriteArgs) -> Result<Output> {
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return invalid(format!("豆列的名字应为 1 到 {MAX_NAME} 个字"));
        }
        let (apply, mut notices) = self.may_write("write_single", write)?;
        let douban = self.douban()?;
        if let Some(same) =
            (douban.doulists(&self.session()?.user_id)?.iter()).find(|d| d.own && d.name == name)
        {
            notices.push(format!("你已经有一个同名的豆列：{}", same.url));
        }
        let mut data = json!({"applied": apply, "name": name, "private": private});
        let visible = if private { "仅自己可见" } else { "公开" };
        let mut text = format!("将新建豆列“{name}”（{visible}）");
        if apply {
            let id = douban.create_doulist(name, private)?;
            let url = format!("https://www.douban.com/doulist/{id}/");
            text = format!("已新建豆列“{name}”（{visible}）：{url}");
            data["id"] = json!(id);
            data["url"] = json!(url);
        }
        let mut out: Output = data.into();
        out.text = Some(text);
        out.notices = notices;
        Ok(out)
    }

    pub fn edit_doulist(
        &self,
        doulist: &str,
        targets: &[String],
        edit: &Edit,
        write: &WriteArgs,
    ) -> Result<Output> {
        let setting = match (edit, targets.len()) {
            (Edit::Remove, _) => "write_delete",
            (Edit::Add(_), 1) => "write_single",
            (Edit::Add(_), _) => "write_batch",
        };
        let (apply, notices) = self.may_write(setting, write)?;
        let douban = self.douban()?;
        let id = self.find_doulist(&douban, doulist)?;
        let before = douban.doulist(&id)?;
        if !before.own {
            return invalid(format!("豆列“{}”不是你创建的，不能修改", before.name));
        }
        let mut rows: Vec<Row> = Vec::new();
        for target in targets {
            let row = self.plan_row(&douban, &before.items, target, edit)?;
            if rows.iter().all(|r| r.key != row.key) {
                rows.push(row);
            }
        }

        let mut stop: Option<Error> = None;
        if apply {
            for row in rows.iter_mut().filter(|r| r.outcome == Outcome::Planned) {
                if stop.is_some() {
                    row.outcome = Outcome::Pending;
                    continue;
                }
                let written = match &row.comment_after {
                    Some(comment) => douban.add_to_doulist(&id, &row.key, comment),
                    None => douban.remove_from_doulist(&id, &row.key),
                };
                match written {
                    Ok(()) => row.outcome = Outcome::Applied,
                    Err(e) => {
                        // 断网时不知道豆瓣有没有收到，下面读回来再看。
                        row.outcome = Outcome::Failed;
                        row.error = Some(e.to_string());
                        if !e.is_local_to_work() {
                            stop = Some(e);
                        }
                    }
                }
            }
            verify(&mut rows, douban.doulist(&id).map(|d| d.items));
        }

        let mut table = new_table(&["标题", "结果", "附言", "说明"]);
        for row in &rows {
            let comment = match (&row.comment_before, &row.comment_after) {
                (Some(before), Some(after)) if before != after => format!("{before} → {after}"),
                (_, Some(comment)) | (Some(comment), None) => comment.clone(),
                (None, None) => String::new(),
            };
            table.add_row([
                row.title.as_str(),
                outcome_label(row.outcome),
                &comment,
                row.error.as_deref().unwrap_or_default(),
            ]);
        }
        let is_done = |r: &Row| {
            matches!(
                r.outcome,
                Outcome::Applied | Outcome::Unchanged | Outcome::Planned
            )
        };
        let mut out: Output = json!({
            "applied": apply,
            "doulist": {"id": id, "name": before.name, "private": before.private},
            "rows": rows,
        })
        .into();
        out.exit = match &stop {
            Some(e @ (Error::Auth(_) | Error::Blocked(_))) => e.exit_code(),
            _ if rows.iter().all(is_done) => 0,
            _ => 5,
        };
        out.table = Some(table);
        out.notices = notices;
        Ok(out)
    }

    fn plan_row(&self, douban: &Douban, items: &[Item], target: &str, edit: &Edit) -> Result<Row> {
        let link = PostLink::parse(target);
        let work = match &link {
            Some(_) => None,
            None => Some(self.resolve(&[target.to_string()])?.remove(0)),
        };
        let key = match (&link, &work) {
            (Some(link), _) => ItemKey::of_post(link),
            (None, Some((kind, id))) => ItemKey::of_work(*kind, id),
            (None, None) => return invalid(format!("无法识别“{target}”")),
        };
        let existing = items.iter().find(|i| i.key == key);
        let title = match (existing, edit, &link, &work) {
            (Some(item), ..) => item.title(),
            (None, Edit::Remove, ..) => target.to_string(),
            // 顺便确认内容存在。
            (None, _, Some(link), _) => douban.article(link)?.post.heading(),
            (None, _, _, Some((kind, id))) => douban.work(*kind, id)?.title,
            (None, ..) => target.to_string(),
        };
        let comment_before = existing.map(|i| i.comment.clone());
        let comment_after = match edit {
            Edit::Add(comment) => comment
                .clone()
                .or(comment_before.clone())
                .or(Some(String::new())),
            Edit::Remove => None,
        };
        let is_same = comment_before == comment_after;
        let is_missing = matches!(edit, Edit::Remove) && existing.is_none();
        Ok(Row {
            key,
            title,
            outcome: if is_same {
                Outcome::Unchanged
            } else {
                Outcome::Planned
            },
            comment_before,
            comment_after,
            error: is_missing.then(|| "不在这个豆列里".into()),
        })
    }

    pub fn list_items(&self, id: &str, args: &ListArgs) -> Result<Output> {
        let (works, posts) = KindArgs::split(&args.filter.kinds.kind)?;
        let posts = with_annotations(posts);
        let contents = self.douban()?.doulist(id)?;
        let marked = self.marked()?;
        let mut table = new_table(&["类型", "标题", "作者", "我的记录", "附言", "加入时间"]);
        let mut items: Vec<Value> = Vec::new();
        let wanted: Vec<&Item> = (contents.items.iter())
            .filter(|item| match &item.content {
                _ if works.is_empty() && posts.is_empty() => true,
                Content::Work(work) => works.iter().any(|k| may_be(*k, work, marked.get(&work.id))),
                Content::Post(post) => posts.contains(&post.kind),
                Content::Other { .. } => false,
            })
            .collect();
        for item in args.page(&wanted) {
            let (label, author, record, mut value) = match &item.content {
                Content::Work(work) => {
                    let record = marked.get(&work.id);
                    // 豆列里分不出电影和剧集，标记过的才知道。
                    let kind = record.map(|r| r.kind).or(match work.kind {
                        WorkKind::Movie => None,
                        kind => Some(kind),
                    });
                    let mut value = json!(work);
                    value["kind"] = json!(kind);
                    value["url"] = json!(work_url(work.kind, &work.id));
                    value["record"] = json!(record);
                    let label = kind.map_or(section_label(work.kind.section()), WorkKind::label);
                    (label, work.creators.join(" / "), record, value)
                }
                Content::Post(post) => (
                    post.kind.label(),
                    post.author.name.clone(),
                    None,
                    json!(post),
                ),
                Content::Other { title, url } => {
                    let value = json!({"kind": null, "title": title, "url": url});
                    ("其他", String::new(), None, value)
                }
            };
            value["doulist_comment"] = json!(item.comment);
            value["added_at"] = json!(item.added_at);
            items.push(value);
            table.add_row([
                label.to_string(),
                item.title(),
                author,
                record
                    .map(|r| describe_state(r.kind, &r.state))
                    .unwrap_or_default(),
                item.comment.clone(),
                item.added_at.chars().take(10).collect(),
            ]);
        }
        let mut out: Output = json!({
            "doulist": {"id": id, "name": contents.name, "private": contents.private},
            "total": wanted.len(),
            "returned": items.len(),
            "items": items,
        })
        .into();
        out.table = Some(table);
        out.notices.extend(unavailable_notice(contents.unavailable));
        Ok(out)
    }

    /// 把豆列里的作品做成修改清单，标记过的带上现状；`--kind` 是文章时则保存文章。
    pub fn export_items(
        &self,
        id: &str,
        kinds: &KindArgs,
        replies: bool,
        output: OutputArgs,
    ) -> Result<Output> {
        let (kinds, posts) = KindArgs::split(&kinds.kind)?;
        let posts = with_annotations(posts);
        if !posts.is_empty() && !kinds.is_empty() {
            return invalid("作品和文章要分开导出，--kind 不能混写");
        }
        let douban = self.douban()?;
        let contents = douban.doulist(id)?;
        let mut out = if posts.is_empty() {
            if replies {
                return invalid("--replies 只用于文章");
            }
            let marked = self.marked()?;
            let mut rows: Vec<Cells> = Vec::new();
            let mut new = 0;
            for item in contents.items {
                let Content::Work(mut work) = item.content else {
                    continue;
                };
                let record = marked.get(&work.id);
                if !kinds.is_empty() && !kinds.iter().any(|k| may_be(*k, &work, record)) {
                    continue;
                }
                if let Some(record) = record {
                    rows.push(plan::record_cells(record));
                    continue;
                }
                // 豆列里分不出电影和剧集，而两者能用的状态不同。
                if work.kind == WorkKind::Movie {
                    eprintln!("查类型：{}", work.title);
                    work.kind = douban.kind_of(&work.id)?;
                }
                if kinds.is_empty() || kinds.contains(&work.kind) {
                    new += 1;
                    rows.push(plan::work_cells(&work));
                }
            }
            if rows.is_empty() {
                return invalid(format!(
                    "豆列“{}”里没有符合条件的作品。要导出文章，请加 --kind 社区 和 -o",
                    contents.name
                ));
            }
            let file = self.save_plan(output, "doulist", &rows)?;
            json!({"file": file, "works": rows.len(), "unmarked": new}).into()
        } else {
            let wanted = contents.items.into_iter().filter_map(|i| match i.content {
                Content::Post(post) if posts.contains(&post.kind) => Some(post),
                _ => None,
            });
            self.export_posts(&wanted.collect::<Vec<_>>(), replies, output)?
        };
        out.notices.extend(unavailable_notice(contents.unavailable));
        Ok(out)
    }

    /// 按链接、ID 或名字找到用户的一个豆列。
    fn find_doulist(&self, douban: &Douban, target: &str) -> Result<String> {
        let is_id = target.bytes().all(|b| b.is_ascii_digit());
        if let Some(id) = doulist_id(target).or(is_id.then_some(target)) {
            return Ok(id.into());
        }
        let mut doulists = douban.doulists(&self.session()?.user_id)?;
        doulists.retain(|d| d.own);
        match &named(&doulists, |d: &Doulist| &d.name, target)[..] {
            [one] => Ok(one.id.clone()),
            [] => invalid(format!(
                "你创建的豆列里没有“{target}”，可以用 dou list 豆列 查看"
            )),
            several => {
                let list: Vec<_> = (several.iter())
                    .map(|d| format!("{}（{}）", d.name, d.id))
                    .collect();
                invalid(format!("“{target}”对应几个豆列：{}", list.join("、")))
            }
        }
    }

    pub fn marked(&self) -> Result<BTreeMap<String, Record>> {
        let records = self.store()?.records()?.into_iter();
        Ok(records.map(|r| (r.id.clone(), r)).collect())
    }
}

/// 读回豆列，确认改动是否生效。
fn verify(rows: &mut [Row], after: Result<Vec<Item>>) {
    for row in rows {
        if !matches!(row.outcome, Outcome::Applied | Outcome::Failed) {
            continue;
        }
        match &after {
            Ok(items) => {
                let item = items.iter().find(|i| i.key == row.key);
                if item.map(|i| &i.comment) == row.comment_after.as_ref() {
                    row.outcome = Outcome::Applied;
                    row.error = None;
                } else if row.outcome == Outcome::Applied {
                    row.outcome = Outcome::Unverified;
                    row.error = Some("豆瓣接受了请求，但读回来的内容不一致".into());
                }
            }
            Err(e) if row.outcome == Outcome::Applied => {
                row.outcome = Outcome::Unverified;
                row.error = Some(format!("没能读回核对：{e}"));
            }
            Err(_) => {}
        }
    }
}

/// 豆列里分不出电影和剧集，没有标记过的两者都算。
fn may_be(kind: WorkKind, work: &Work, record: Option<&Record>) -> bool {
    match record {
        Some(record) => record.kind == kind,
        None => work.kind.section() == kind.section(),
    }
}

fn unavailable_notice(count: usize) -> Option<String> {
    (count > 0).then(|| format!("另有 {count} 条已被删除或没有权限查看，没有列出"))
}

/// 在豆列里，“社区”也包括读书笔记。
fn with_annotations(mut kinds: Vec<PostKind>) -> Vec<PostKind> {
    if PostKind::COMMUNITY.iter().all(|kind| kinds.contains(kind)) {
        kinds = PostKind::ALL.to_vec();
    }
    kinds
}
