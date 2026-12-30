//! 列出人、小组、作品、回复、提醒和豆邮。要翻页的只读到够用为止。

use crate::App;
use crate::cli::{ListArgs, OutputArgs};
use crate::objects::{Object, Person};
use crate::output::{Output, describe_state, new_table, work_url};
use crate::posts::more_notice;
use crate::sort_records;
use dou_cli::charts::{Chart, Listed};
use dou_cli::community::{Batch, Group};
use dou_cli::douban::Douban;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::model::{Record, SECTIONS, Work, WorkKind};
use dou_cli::people::Relation;
use dou_cli::plan::{self, Cells};
use dou_cli::post::PostLink;
use serde::Serialize;
use serde_json::{Value, json};
use std::ops::Range;

/// 豆瓣给出的一组作品。
pub enum Works {
    /// 榜单的 ID。
    Chart(String),
    Similar(WorkKind, String),
    Recommended(WorkKind),
}

pub enum Comments {
    OfWork(WorkKind, String),
    OfPost(PostLink),
}

/// 要显示的那一段。
struct Page<T> {
    items: Vec<T>,
    total: Option<usize>,
    more: bool,
}

impl<T: Serialize> Page<T> {
    fn output(self, name: &str, header: &[&str], row: impl Fn(&T) -> Vec<String>) -> Output {
        let mut table = new_table(header);
        table.add_rows(self.items.iter().map(row));
        let mut data = json!({
            "total": self.total, "returned": self.items.len(), "more": self.more,
        });
        data[name] = json!(self.items);
        let mut out: Output = data.into();
        out.table = Some(table);
        out.notices.extend(more_notice(self.more));
        out
    }

    fn map<U>(self, change: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(change).collect(),
            total: self.total,
            more: self.more,
        }
    }
}

/// 一页页读，够了就停。
fn read<T>(window: Range<usize>, read: impl Fn(usize) -> Result<Batch<T>>) -> Result<Page<T>> {
    let mut items = Vec::new();
    let mut page = 0;
    let (total, more) = loop {
        let batch = read(page)?;
        items.extend(batch.items);
        page += 1;
        if page > 1 {
            eprintln!("已读 {} 条", items.len());
        }
        if !batch.more || items.len() >= window.end {
            let total = batch.total.or((!batch.more).then_some(items.len()));
            break (total, batch.more);
        }
    };
    Ok(cut(items, total, more, window))
}

fn cut<T>(mut items: Vec<T>, total: Option<usize>, more: bool, window: Range<usize>) -> Page<T> {
    let more = more || items.len() > window.end;
    items.truncate(window.end);
    items.drain(..window.start.min(items.len()));
    Page { items, total, more }
}

/// 一次就能读全的。
fn whole<T>(items: Vec<T>) -> Batch<T> {
    Batch::new(items, false)
}

#[derive(Serialize)]
struct WorkRow {
    #[serde(flatten)]
    listed: Listed,
    url: String,
    /// 我的记录。
    record: Option<Record>,
}

#[derive(Serialize)]
struct GroupRow {
    #[serde(flatten)]
    group: Group,
    url: String,
}

/// 别人的一条记录，附上我自己的。
#[derive(Serialize)]
struct TheirRecord {
    #[serde(flatten)]
    record: Record,
    mine: Option<Record>,
}

impl App {
    pub fn list_people(
        &self,
        person: &Person,
        relation: Relation,
        args: &ListArgs,
    ) -> Result<Output> {
        let (douban, id) = (self.douban()?, &person.author.id);
        let page = read(args.window(), |page| douban.contacts(id, relation, page))?;
        Ok(page.output("people", &["名字", "常居", "主页"], |c| {
            vec![c.name.clone(), c.location.clone(), c.url.clone()]
        }))
    }

    pub fn list_groups(&self, person: &Person, args: &ListArgs) -> Result<Output> {
        let douban = self.douban()?;
        let read_all = |_| Ok(whole(douban.groups_of(&person.author.id)?));
        let page = read(args.window(), read_all)?;
        let page = page.map(|group| GroupRow {
            url: format!("https://www.douban.com/group/{}/", group.id),
            group,
        });
        Ok(page.output("groups", &["名字", "链接"], |g| {
            vec![g.group.name.clone(), g.url.clone()]
        }))
    }

    pub fn charts(&self, douban: &Douban, kinds: &[WorkKind]) -> Result<Vec<Chart>> {
        let mut charts: Vec<Chart> = Vec::new();
        for kind in WorkKind::ALL {
            if !kinds.is_empty() && !kinds.contains(&kind) {
                continue;
            }
            for chart in douban.charts(kind)? {
                if charts.iter().all(|c| c.id != chart.id) {
                    charts.push(chart);
                }
            }
        }
        Ok(charts)
    }

    pub fn list_charts(&self, kinds: &[WorkKind], args: &ListArgs) -> Result<Output> {
        let douban = self.douban()?;
        let page = read(args.window(), |_| Ok(whole(self.charts(&douban, kinds)?)))?;
        Ok(page.output("charts", &["名字", "作品数", "链接"], |c| {
            vec![c.name.clone(), c.items.to_string(), c.url.clone()]
        }))
    }

    fn read_works(&self, works: &Works, window: Range<usize>) -> Result<Page<Listed>> {
        let douban = self.douban()?;
        read(window, |page| match works {
            Works::Chart(id) => douban.chart_works(id, page),
            Works::Similar(kind, id) => Ok(whole(douban.similar_works(*kind, id)?)),
            Works::Recommended(kind) => douban.recommended_works(*kind, page),
        })
    }

    pub fn list_works(&self, works: &Works, args: &ListArgs) -> Result<Output> {
        let mut marked = self.marked()?;
        let page = self
            .read_works(works, args.window())?
            .map(|listed| WorkRow {
                url: work_url(listed.work.kind, &listed.work.id),
                record: marked.remove(&listed.work.id),
                listed,
            });
        let header = ["ID", "类型", "标题", "介绍", "豆瓣评分", "我的记录"];
        Ok(page.output("works", &header, |w| {
            let work = &w.listed.work;
            vec![
                work.id.clone(),
                work.kind.label().into(),
                work.title.clone(),
                w.listed.info.clone(),
                work.douban_rating
                    .map(|r| r.to_string())
                    .unwrap_or_default(),
                describe_mine(w.record.as_ref()),
            ]
        }))
    }

    /// 做成修改清单：标记过的带上现状，介绍写在备注里。
    pub fn export_works(&self, works: &Works, output: OutputArgs) -> Result<Output> {
        // 推荐没有尽头，取前面一些。
        let count = match works {
            Works::Recommended(_) => 100,
            _ => usize::MAX,
        };
        let page = self.read_works(works, 0..count)?;
        let rows = self.plan_rows(page.items.into_iter().map(|l| (l.work, l.info)))?;
        if rows.is_empty() {
            return invalid("没有可以导出的作品");
        }
        let file = self.save_plan(output, "works", &rows)?;
        Ok(json!({"file": file, "works": rows.len()}).into())
    }

    /// 作品和它的备注变成清单里的行。
    pub fn plan_rows(&self, works: impl Iterator<Item = (Work, String)>) -> Result<Vec<Cells>> {
        let marked = self.marked()?;
        let rows = works.map(|(work, note)| {
            let mut cells = match marked.get(&work.id) {
                Some(record) => plan::record_cells(record),
                None => plan::work_cells(&work),
            };
            cells.insert("note", note);
            cells
        });
        Ok(rows.collect())
    }

    /// 别人的记录，注明我有没有标记过。
    pub fn list_records_of(&self, person: &Person, args: &ListArgs) -> Result<Output> {
        // 按评分等排序要先读全。
        let enough = match args.sort.as_deref() {
            None | Some("marked") => args.window().end,
            Some(_) => usize::MAX,
        };
        let (mut records, more) = self.records_of(person, &args.filter, enough)?;
        sort_records(&mut records, args.sort.as_deref())?;
        let total = (!more).then_some(records.len());
        let page = cut(records, total, more, args.window());
        let mut marked = self.marked()?;
        let page = page.map(|record| TheirRecord {
            mine: marked.remove(&record.id),
            record,
        });
        let header = [
            "ID",
            "类型",
            "标题",
            "创作者",
            "对方的记录",
            "标记日期",
            "我的记录",
        ];
        let mut out = page.output("records", &header, |r| {
            let theirs = &r.record;
            vec![
                theirs.id.clone(),
                theirs.kind.label().into(),
                theirs.title.clone(),
                theirs.creators.join(" / "),
                describe_state(theirs.kind, &theirs.state),
                theirs
                    .marked_at
                    .iter()
                    .flat_map(|t| t.chars().take(10))
                    .collect(),
                describe_mine(r.mine.as_ref()),
            ]
        });
        out.data["of"] = json!(person.author);
        out.notices.extend(self.stale_notice()?);
        Ok(out)
    }

    pub fn list_comments(&self, comments: &Comments, args: &ListArgs) -> Result<Output> {
        let douban = self.douban()?;
        let missing = std::cell::Cell::new(false);
        let page = read(args.window(), |page| match comments {
            Comments::OfWork(kind, id) => douban.short_reviews(*kind, id, page),
            Comments::OfPost(link) => {
                let (batch, is_complete) = douban.comments_page(link, page)?;
                missing.set(missing.get() || !is_complete);
                Ok(batch)
            }
        })?;
        let name = match comments {
            Comments::OfWork(..) => "short_reviews",
            Comments::OfPost(_) => "replies",
        };
        let mut out = page.output(
            name,
            &["作者", "内容", "评分", "赞", "时间", "链接"],
            |c| {
                let to = match c.reply_to.as_str() {
                    "" => String::new(),
                    name => format!("回复 {name}："),
                };
                vec![
                    c.author.name.clone(),
                    to + &c.text,
                    c.rating.map(|r| r.to_string()).unwrap_or_default(),
                    c.likes.to_string(),
                    c.created_at.clone(),
                    c.url.clone(),
                ]
            },
        );
        if missing.get() {
            out.notices
                .push("有的回复下面还有更多回复，豆瓣没有一次给全".into());
        }
        Ok(out)
    }

    pub fn list_notifications(&self, args: &ListArgs) -> Result<Output> {
        let douban = self.douban()?;
        let page = read(args.window(), |_| {
            let mut notices = douban.notifications()?;
            notices.retain(|n| n.new || !args.new);
            Ok(whole(notices))
        })?;
        Ok(page.output("notifications", &["", "内容", "链接"], |n| {
            let mark = if n.new { "新" } else { "" };
            vec![mark.into(), n.text.clone(), n.url.clone()]
        }))
    }

    pub fn need_mail(&self) -> Result<()> {
        if self.config.may_read_mail()? {
            return Ok(());
        }
        Err(Error::Disabled(
            "豆邮默认是关闭的。请先问用户要不要打开；打开的命令是 dou config set doumail on".into(),
        ))
    }

    pub fn list_mail(&self, person: Option<&Person>, args: &ListArgs) -> Result<Output> {
        self.need_mail()?;
        let douban = self.douban()?;
        let page = read(args.window(), |page| match person {
            Some(person) => Ok(whole(douban.conversation(&person.author.id)?)),
            None => douban.conversations(page),
        })?;
        let (name, from) = match person {
            Some(_) => ("mails", "发件人"),
            None => ("conversations", "对方"),
        };
        Ok(page.output(name, &[from, "时间", "内容", "主页"], |m| {
            vec![
                m.from.name.clone(),
                m.time.clone(),
                m.text.clone(),
                m.url.clone(),
            ]
        }))
    }

    /// 人、小组和豆列的介绍。
    pub fn show_profile(&self, object: Object) -> Result<Output> {
        let douban = self.douban()?;
        let (name, data) = match object {
            Object::Person(person) => ("person", json!(douban.profile(&person.author.id)?)),
            Object::Group(group) => ("group", json!(douban.group_profile(&group.id)?)),
            Object::Doulist { id, .. } => {
                let profile = match douban.doulist_profile(&id)? {
                    Some(profile) => json!(profile),
                    // 自己的非公开豆列只有网页能看。
                    None => {
                        let doulist = douban.doulist(&id)?;
                        json!({
                            "id": id, "name": doulist.name, "private": doulist.private,
                            "url": format!("https://www.douban.com/doulist/{id}/"),
                            "items": doulist.items.len(),
                        })
                    }
                };
                ("doulist", profile)
            }
            Object::Chart(_) => return invalid("榜单里的作品请用 dou list --of <榜单> 查看"),
            Object::Work(..) | Object::Article(_) => return invalid("这不是人、小组或豆列"),
        };
        let mut table = new_table(&["项目", "内容"]);
        for (field, label) in PROFILE_LABELS {
            let value = match &data[field] {
                Value::String(text) => text.clone(),
                Value::Bool(yes) => (if *yes { "是" } else { "否" }).into(),
                Value::Number(number) => number.to_string(),
                Value::Object(owner) => owner["name"].as_str().unwrap_or_default().into(),
                _ => continue,
            };
            if !value.is_empty() {
                table.add_row([label, &value]);
            }
        }
        let mut out: Output = json!({name: data}).into();
        out.table = Some(table);
        Ok(out)
    }

    /// 本地还没有同步过时，“我的记录”是空的，要说明一下。
    fn stale_notice(&self) -> Result<Option<String>> {
        let store = self.store()?;
        for (section, _) in SECTIONS {
            if store.last_sync(section)?.is_some() {
                return Ok(None);
            }
        }
        Ok(Some(
            "本地还没有你的记录，看不出哪些你标记过，请先运行 dou sync".into(),
        ))
    }
}

/// 介绍里各项的名目，按显示的次序。
const PROFILE_LABELS: [(&str, &str); 24] = [
    ("id", "ID"),
    ("name", "名字"),
    ("url", "链接"),
    ("intro", "简介"),
    ("owner", "创建者"),
    ("location", "常居"),
    ("registered_at", "注册时间"),
    ("created_at", "创建时间"),
    ("updated_at", "更新时间"),
    ("private", "仅自己可见"),
    ("items", "条目"),
    ("members", "成员"),
    ("following", "关注"),
    ("followers", "粉丝"),
    ("followed_by_me", "我关注了"),
    ("joined", "我加入了"),
    ("follows_me", "关注了我"),
    ("books_done", "读过"),
    ("movies_done", "看过"),
    ("music_done", "听过"),
    ("notes", "日记"),
    ("reviews", "评论"),
    ("statuses", "广播"),
    ("groups", "小组"),
];

fn describe_mine(record: Option<&Record>) -> String {
    record.map_or_else(String::new, |r| describe_state(r.kind, &r.state))
}
