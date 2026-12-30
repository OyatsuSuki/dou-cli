//! 查找、列出和阅读用户发表的内容：合并各入口的结果，按需核对正文，存成表格或 Markdown。

use crate::cli::{ListArgs, OutputArgs, Place, SearchArgs};
use crate::objects::{Object, Person};
use crate::output::{Output, new_table};
use crate::{App, absolute, check_overwrite, extension, write_file};
use dou_cli::community::{Activity, Batch, Group};
use dou_cli::douban::Douban;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::model::WorkKind;
use dou_cli::post::{Article, Found, Match, Post, PostKind, PostLink, Query, Sort};
use dou_cli::post::{merge, normalize, rank};
use dou_cli::store::Store;
use dou_cli::table::write_report;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const COLUMNS: [(&str, f64); 10] = [
    ("类型", 7.0),
    ("标题", 40.0),
    ("作者", 16.0),
    ("小组或作品", 20.0),
    ("时间", 19.0),
    ("赞", 7.0),
    ("回复", 7.0),
    ("所在豆列", 20.0),
    ("摘录", 70.0),
    ("链接", 50.0),
];
const MATCH_COLUMN: (&str, f64) = ("相符之处", 10.0);

/// 指定了小组、作者或作品时，一个入口最多翻这么多页，不够时告诉用户。
/// 在全站查找时只看前几页，不必每次说明。
const THOROUGH: usize = 10;

/// 一个要读的入口。
struct Source<'a> {
    /// 入口的名字。同名的共用豆瓣的一处限制，一个被限流，其余也不再尝试。
    entry: &'static str,
    /// 这个入口下的具体对象，例如小组名。
    of: String,
    /// 最多读多少页。
    pages: usize,
    read: Box<dyn Fn(usize) -> Result<Batch> + 'a>,
}

impl<'a> Source<'a> {
    fn new(entry: &'static str, pages: usize, read: impl Fn(usize) -> Result<Batch> + 'a) -> Self {
        Source {
            entry,
            of: String::new(),
            pages,
            read: Box::new(read),
        }
    }

    fn group(douban: &'a Douban, group: Group, words: &'a str, pages: usize) -> Self {
        Source {
            of: format!("“{}”", group.name),
            ..Source::new("小组内搜索", pages, move |page| {
                douban.search_group(&group.id, words, page)
            })
        }
    }
}

/// 在哪里找文章，或列出哪里的文章。
pub enum Range {
    /// 全豆瓣，只能查找，不能列出。
    Everywhere,
    /// 小组里的帖子；`by` 是只要这个人发的。
    Groups {
        groups: Vec<Group>,
        by: Option<Person>,
    },
    /// 一个人写的。
    Person(Person),
    /// 作品的长篇评论。
    Works(Vec<(WorkKind, String)>),
    Collections(Vec<Collection>),
    /// 关注的人的动态。
    Feed,
    /// 加入的所有小组。
    JoinedGroups,
}

/// 翻页翻到哪里为止。
#[derive(Clone, Copy)]
pub enum Until<'a> {
    End,
    /// 每个入口够这么多篇就停。
    Enough(usize),
    /// 遇到这个时间以前的就停。
    Seen(&'a str),
}

/// 从一个范围里读到的文章。
pub struct Posts {
    pub list: Vec<Post>,
    /// 一共有多少篇；没有读全、豆瓣也没有写明时不知道。
    total: Option<usize>,
    /// 后面还有。
    more: bool,
}

/// 收着文章的一处地方。
pub enum Collection {
    Topics(Activity),
    Doulist { id: String, name: String },
}

impl Range {
    /// 这里没有某种文章时，说明原因。
    fn lacks(&self, kind: PostKind) -> Option<&'static str> {
        let only = |has: PostKind, reason| (kind != has).then_some(reason);
        match self {
            Range::Everywhere => (kind == PostKind::Annotation)
                .then_some("豆瓣没有全站读书笔记搜索；请加 --of <人或图书>"),
            Range::Groups { .. } | Range::JoinedGroups => only(PostKind::Topic, "小组里只有帖子"),
            Range::Feed => only(PostKind::Status, "动态里只有广播"),
            Range::Works(works) => match kind {
                PostKind::Review => None,
                PostKind::Annotation => works
                    .iter()
                    .all(|(k, _)| *k != WorkKind::Book)
                    .then_some("只有图书有读书笔记"),
                _ => Some("作品里只有长篇评论和图书笔记"),
            },
            Range::Person(person) => match kind {
                PostKind::Topic if !person.is_me => Some(
                    "豆瓣不提供某个人发过的帖子，请同时写上小组，例如 --of <主页链接> --of <小组链接>",
                ),
                _ => None,
            },
            Range::Collections(places) => {
                let has_doulist = places
                    .iter()
                    .any(|p| matches!(p, Collection::Doulist { .. }));
                (kind != PostKind::Topic && !has_doulist).then_some("喜欢过和回复过的只有小组帖子")
            }
        }
    }

    /// 留下这里有的类型；`kinds` 为空表示不限。点名要的没有时告诉用户。
    fn kinds(&self, kinds: &[PostKind], notices: &mut Vec<String>) -> Result<Vec<PostKind>> {
        let wanted: &[PostKind] = if kinds.is_empty() {
            match self {
                Range::Collections(_) => &PostKind::ALL,
                _ => &PostKind::COMMUNITY,
            }
        } else {
            kinds
        };
        let (lacking, available): (Vec<PostKind>, Vec<PostKind>) =
            wanted.iter().partition(|k| self.lacks(**k).is_some());
        let mut reasons = BTreeMap::new();
        for kind in lacking {
            if let Some(reason) = self.lacks(kind) {
                let labels: &mut Vec<_> = reasons.entry(reason).or_default();
                labels.push(kind.label());
            }
        }
        if available.is_empty() {
            let reasons: Vec<_> = reasons.into_keys().collect();
            return invalid(reasons.join("；"));
        }
        // 没有写类型，或写的是“社区”时，只提一下容易以为已经包括的帖子。
        let is_named = !kinds.is_empty() && kinds.len() < PostKind::COMMUNITY.len();
        for (reason, labels) in reasons {
            if is_named || labels.contains(&PostKind::Topic.label()) {
                notices.push(format!("没有包括{}：{reason}", labels.join("、")));
            }
        }
        Ok(available)
    }

    /// 会不断有新内容的地方，记下上次看到哪里时用的名字。
    fn place(&self) -> Option<String> {
        match self {
            Range::Feed => Some("feed".into()),
            Range::JoinedGroups => Some("groups".into()),
            Range::Groups { groups, .. } => match &groups[..] {
                [group] => Some(format!("group:{}", group.id)),
                _ => None,
            },
            _ => None,
        }
    }

    /// 这里的文章是一个确定的集合，而不是豆瓣搜索给出的。
    fn is_listed(&self) -> bool {
        !matches!(self, Range::Everywhere | Range::Groups { .. })
    }
}

impl App {
    pub fn search_posts(&self, kinds: &[PostKind], args: SearchArgs) -> Result<Output> {
        if args.status.is_some() {
            return invalid("--status 只用于查找作品");
        }
        let words = args.query.join(" ");
        let query = Query::parse(&words)?;
        let mut columns = COLUMNS.to_vec();
        columns.push(MATCH_COLUMN);
        // 查找要一会儿，不能等查完才发现存不了。
        if let Some(path) = &args.output.output {
            check_overwrite(path, args.output.force)?;
            write_report(extension(path), &columns, &[])?;
        }
        let douban = self.douban()?;
        let range = self.range(&douban, &args)?;
        let mut notices = Vec::new();
        let (text, end) = (&query.text, Until::End);
        let posts = self.posts_in(&douban, &range, kinds, text, end, &mut notices)?;

        let mut found: Vec<Found> = (posts.list.into_iter())
            .map(|p| Found::new(p, &query))
            .collect();
        let sort = match args.sort.as_deref() {
            Some("time") => Sort::Time,
            Some("likes") => Sort::Likes,
            _ => Sort::Match,
        };
        rank(&mut found, Sort::Match);
        if let Some(quota) = args.full {
            notices.extend(self.check_full_text(&douban, &query, &mut found, quota)?);
        }
        let unchecked = found.iter().filter(|f| f.matched == Match::Unchecked);
        let unchecked = unchecked.count();
        if unchecked > 0 {
            let hint = match args.full {
                None => "加 --full 可以读正文核对",
                Some(_) => "再加 --full 可以继续核对，已经读过的不会重读",
            };
            // 一个确定的集合里，不沾边的不是搜索结果；搜索得到的则可能只是正文里才有。
            notices.push(if range.is_listed() {
                format!(
                    "另有 {unchecked} 篇没有列出：标题和摘要里没有要找的词，正文还没有核对。{hint}"
                )
            } else {
                format!(
                    "其中 {unchecked} 篇是豆瓣给出的，但标题和摘要里没有全部的词，排在最后。{hint}"
                )
            });
        }
        if range.is_listed() {
            found.retain(|f| f.matched != Match::Unchecked);
        }
        rank(&mut found, sort);

        let mut by_match: BTreeMap<Match, usize> = BTreeMap::new();
        for f in &found {
            *by_match.entry(f.matched).or_default() += 1;
        }
        let mut data = json!({"query": words, "total": found.len(), "by_match": by_match});
        if args.output.output.is_some() {
            let rows = found.iter().map(|f| {
                let mut row = cells(&f.post, &f.passage);
                row.push(f.matched.label().into());
                row
            });
            let rows: Vec<_> = rows.collect();
            let file = self.save(args.output, "", |extension| {
                write_report(extension, &columns, &rows)
            })?;
            data["file"] = json!(file);
        }
        let limit = args.limit.unwrap_or(20);
        let page: Vec<_> = found.iter().skip(args.offset).take(limit).collect();
        let mut table = new_table(&[
            "类型",
            "标题和摘录",
            "作者",
            "时间",
            "赞/回复",
            "链接",
            "相符",
        ]);
        for f in &page {
            let mut row = table_row(&f.post, &f.passage);
            row.push(f.matched.label().into());
            table.add_row(row);
        }
        data["posts"] = json!(page);
        let mut out: Output = data.into();
        out.table = Some(table);
        out.notices = notices;
        Ok(out)
    }

    pub fn list_posts(&self, range: &Range, kinds: &[PostKind], args: &ListArgs) -> Result<Output> {
        let mut notices = Vec::new();
        let (store, place) = (self.store()?, range.place());
        if args.new && place.is_none() {
            return invalid("--new 只用于动态、小组动态、小组的帖子和提醒");
        }
        let seen = match &place {
            Some(place) => store.last_seen(place)?,
            None => None,
        };
        let until = match (&seen, &args.sort) {
            (Some(seen), _) if args.new => Until::Seen(seen),
            // 要排序就得先读全。
            (_, Some(_)) => Until::End,
            _ => Until::Enough(args.window().end),
        };
        let Posts {
            list: mut posts,
            mut total,
            mut more,
        } = self.posts_in(&self.douban()?, range, kinds, "", until, &mut notices)?;
        if let Some(place) = &place
            && args.offset == 0
        {
            let newest = posts.iter().map(Post::updated_at).max().unwrap_or_default();
            if newest > seen.as_deref().unwrap_or_default() {
                store.save_seen(place, newest)?;
            }
            if args.new && seen.is_none() {
                notices.push("这里是第一次看，列出的是最近的；下次加 --new 就只列新增的".into());
            }
        }
        let is_new = |post: &Post| (seen.as_deref()).map(|seen| post.updated_at() > seen);
        if args.new {
            posts.retain(|p| is_new(p) != Some(false));
            total = None;
        }
        match args.sort.as_deref() {
            // 几种文章放在一起时按时间排，免得前面全是一种。
            None if kinds.len() > 1 => posts.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
            None => {}
            Some("time") => posts.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
            Some("likes") => posts.sort_by_key(|p| std::cmp::Reverse(p.likes)),
            Some(_) => return invalid("文章的 --sort 应为 time 或 likes"),
        }
        if !more {
            total = Some(posts.len());
        }
        if !(args.new && seen.is_some()) {
            more |= posts.len() > args.window().end;
            posts.truncate(args.window().end);
        }
        posts.drain(..args.offset.min(posts.len()));

        let mut rows = json!(posts);
        let mut table = new_table(&["类型", "标题和摘录", "作者", "时间", "赞/回复", "链接"]);
        for (row, post) in rows.as_array_mut().into_iter().flatten().zip(&posts) {
            let mut cells = table_row(post, &post.excerpt);
            if let Some(is_new) = is_new(post) {
                row["new"] = json!(is_new);
                if is_new {
                    cells[0] += "\n新";
                }
            }
            table.add_row(cells);
        }
        let mut out: Output =
            json!({"total": total, "returned": posts.len(), "more": more, "posts": rows}).into();
        out.table = Some(table);
        out.notices = notices;
        out.notices.extend(more_notice(more));
        Ok(out)
    }

    /// 存成表格，或在一个目录里每篇存成一个 Markdown 文件。
    pub fn export_posts(
        &self,
        posts: &[Post],
        replies: bool,
        output: OutputArgs,
    ) -> Result<Output> {
        let Some(path) = output.output.clone() else {
            return invalid(
                "请用 -o 指定保存位置：.xlsx 或 .csv 是表格，目录则每篇存成一个 Markdown 文件",
            );
        };
        if posts.is_empty() {
            return invalid("没有可以导出的文章");
        }
        if extension(&path).is_empty() {
            let urls: Vec<_> = posts.iter().map(|p| p.url.clone()).collect();
            return self.read_posts(&urls, replies, Some(&path), output.force);
        }
        if replies {
            return invalid("表格里放不下回复；要保存回复，-o 请写一个目录");
        }
        let rows: Vec<_> = posts.iter().map(|p| cells(p, &p.excerpt)).collect();
        let file = self.save(output, "", |extension| {
            write_report(extension, &COLUMNS, &rows)
        })?;
        Ok(json!({"file": file, "posts": posts.len()}).into())
    }

    /// `--of` 和 `--in` 合起来的范围。同一种对象写几个是“其中任何一个”，人和小组一起写是“两者都要”。
    fn range(&self, douban: &Douban, args: &SearchArgs) -> Result<Range> {
        let (mut people, mut works, mut groups) = (Vec::new(), Vec::new(), Vec::new());
        let mut doulists = Vec::new();
        for target in &args.of {
            match self.object(douban, target)? {
                Object::Person(person) => people.push(person),
                Object::Work(kind, id) => works.push((kind, id)),
                Object::Group(group) => groups.push(group),
                Object::Doulist { id, name } => doulists.push(Collection::Doulist { id, name }),
                Object::Chart(_) | Object::Article(_) => {
                    return invalid(format!("“{target}”里没有可以查找的文章"));
                }
            }
        }
        if people.len() > 1 {
            return invalid("一次只能找一个人写的");
        }
        let person = people.pop();
        let is_empty = [works.is_empty(), groups.is_empty(), doulists.is_empty()];
        match is_empty {
            [true, true, true] if !args.r#in.is_empty() => {
                self.places(douban, &args.r#in, person.map_or_else(|| self.me(), Ok)?)
            }
            _ if !args.r#in.is_empty() => invalid("--in 只能和 --of <人> 一起写"),
            [true, true, true] => Ok(person.map_or(Range::Everywhere, Range::Person)),
            [true, false, true] => Ok(Range::Groups { groups, by: person }),
            [false, true, true] if person.is_none() => Ok(Range::Works(works)),
            [true, true, false] if person.is_none() => Ok(Range::Collections(doulists)),
            _ => invalid("--of 可以写几个同类的对象，或者一个人加上小组，其他对象不能一起写"),
        }
    }

    /// 一个人收着文章的地方。
    fn places(&self, douban: &Douban, places: &[Place], person: Person) -> Result<Range> {
        let mut collections = Vec::new();
        for place in places {
            let activity = match place {
                Place::Liked => Activity::Liked,
                Place::Replied => Activity::Replied,
                Place::Doulists => {
                    let doulists = douban.doulists(&person.author.id)?.into_iter();
                    collections.extend(doulists.map(|d| Collection::Doulist {
                        id: d.id,
                        name: d.name,
                    }));
                    continue;
                }
            };
            if !person.is_me {
                return invalid("喜欢过和回复过的帖子，豆瓣只让本人看");
            }
            collections.push(Collection::Topics(activity));
        }
        Ok(Range::Collections(collections))
    }

    /// 读出一个范围里的文章，去掉重复的，以及后面是不是还有。`words` 是交给豆瓣搜索的文字，列出时为空。
    pub fn posts_in(
        &self,
        douban: &Douban,
        range: &Range,
        kinds: &[PostKind],
        words: &str,
        until: Until,
        notices: &mut Vec<String>,
    ) -> Result<Posts> {
        let kinds = range.kinds(kinds, notices)?;
        let sources = sources(douban, range, &kinds, words, notices);
        let mut posts = read_sources(sources, until, notices)?;
        posts.list.retain(|p| kinds.contains(&p.kind));
        if let Range::Person(by) | Range::Groups { by: Some(by), .. } = range {
            posts.list.retain(|p| p.author.id == by.author.id);
        }
        posts.list = merge(posts.list);
        Ok(posts)
    }

    /// 对标题和摘要里没有要找的词的，读正文核对；不相符的去掉。返回要告诉用户的情况。
    fn check_full_text(
        &self,
        douban: &Douban,
        query: &Query,
        found: &mut Vec<Found>,
        quota: usize,
    ) -> Result<Vec<String>> {
        let store = self.store()?;
        let mut notices = Vec::new();
        let (mut read, mut unreadable, mut dropped) = (0, 0, 0);
        let mut is_stopped = false;
        let mut kept = Vec::new();
        for mut f in std::mem::take(found) {
            if f.matched != Match::Unchecked {
                kept.push(f);
                continue;
            }
            let mut article = store.article(f.post.kind, &f.post.id)?;
            if article.is_none() && !is_stopped && read < quota {
                read += 1;
                eprintln!("读正文 {read}：{}", f.post.heading());
                match read_article(douban, &store, &f.post) {
                    Ok(read) => article = Some(read),
                    Err(e @ (Error::Blocked(_) | Error::Auth(_) | Error::Network(_))) => {
                        is_stopped = true;
                        notices.push(format!("读正文时中途停下：{e}"));
                    }
                    Err(e @ Error::Db(_)) => return Err(e),
                    Err(_) => unreadable += 1,
                }
            }
            if article.is_none_or(|article| f.check(query, article)) {
                kept.push(f);
            } else {
                dropped += 1;
            }
        }
        *found = kept;
        if dropped > 0 {
            notices.push(format!("去掉了 {dropped} 篇，正文里也没有要找的词"));
        }
        if unreadable > 0 {
            notices.push(format!("有 {unreadable} 篇的正文读不到，仍标为未核对"));
        }
        Ok(notices)
    }

    /// 读全文。`dir` 是保存的目录，省略时直接显示。
    pub fn read_posts(
        &self,
        urls: &[String],
        replies: bool,
        dir: Option<&Path>,
        force: bool,
    ) -> Result<Output> {
        let links = urls.iter().map(|url| {
            let not_a_post = || Error::Invalid(format!("“{url}”不是文章的链接"));
            PostLink::parse(url).ok_or_else(not_a_post)
        });
        let links: Vec<PostLink> = links.collect::<Result<_>>()?;
        let (douban, store) = (self.douban()?, self.store()?);
        let mut out: Output = Value::Null.into();
        let mut texts = Vec::new();
        let (mut posts, mut failed) = (Vec::new(), Vec::new());
        let mut stop: Option<Error> = None;
        for (at, (link, url)) in (1..).zip(links.iter().zip(urls)) {
            if let Some(error) = &stop {
                failed.push(json!({"url": url, "error": error.to_string()}));
                continue;
            }
            let read = || {
                let mut article = douban.article(link)?;
                store.save_article(&article)?;
                let mut is_complete = true;
                if replies {
                    let (comments, all) = douban.comments(link)?;
                    article.comments = Some(comments);
                    is_complete = all;
                }
                Ok((article, is_complete))
            };
            let (article, is_complete) = match read() {
                Ok(read) => read,
                Err(e) if links.len() == 1 => return Err(e),
                Err(e) => {
                    failed.push(json!({"url": url, "error": e.to_string()}));
                    if !e.is_local_to_work() {
                        stop = Some(e);
                    }
                    continue;
                }
            };
            let title = article.post.heading();
            if !is_complete {
                out.notices.push(format!("“{title}”的回复没有读全"));
            }
            if links.len() > 1 {
                eprintln!("[{at}/{}] {title}", links.len());
            }
            let markdown = article.to_markdown();
            let mut value = json!(article);
            if let Some(dir) = dir {
                std::fs::create_dir_all(dir)?;
                let path = absolute(&dir.join(article.file_name()));
                write_file(&path, markdown.as_bytes(), force)?;
                // 全文已经在文件里，不重复输出。
                value = json!({"title": title, "url": article.post.url, "file": path});
                texts.push(format!("已保存 {}", path.display()));
            } else {
                texts.push(markdown);
            }
            posts.push(value);
        }
        if !failed.is_empty() {
            out.exit = stop.map_or(5, |e| e.exit_code());
            out.notices.push(format!("有 {} 篇没有读到", failed.len()));
        }
        out.data = json!({"posts": posts, "failed": failed});
        let separator = if dir.is_some() { "\n" } else { "\n\n---\n\n" };
        out.text = Some(texts.join(separator));
        Ok(out)
    }
}

/// 要读哪些入口。
fn sources<'a>(
    douban: &'a Douban,
    range: &'a Range,
    kinds: &[PostKind],
    words: &'a str,
    notices: &mut Vec<String>,
) -> Vec<Source<'a>> {
    let wants = |kind| kinds.contains(&kind);
    let mut sources = Vec::new();
    match range {
        Range::Works(works) => {
            for (kind, id) in works {
                if wants(PostKind::Review) {
                    let read = |page| douban.work_reviews(*kind, id, page);
                    sources.push(Source::new("作品的评论", THOROUGH, read));
                }
                if wants(PostKind::Annotation) && *kind == WorkKind::Book {
                    let read = |page| douban.book_annotations(id, page);
                    sources.push(Source::new("图书的笔记", THOROUGH, read));
                }
            }
        }
        Range::Feed => sources.push(Source::new("动态", THOROUGH, |page| douban.feed(page))),
        Range::JoinedGroups => {
            let read = |page| douban.joined_group_topics(page);
            sources.push(Source::new("小组动态", THOROUGH, read));
        }
        Range::Groups { groups, .. } if words.is_empty() => {
            sources.extend(groups.iter().map(|group| {
                let read = |page| douban.group_topics(&group.id, page);
                Source::new("小组的帖子", THOROUGH, read)
            }));
        }
        Range::Groups { groups, .. } => {
            let groups = groups.iter().cloned();
            sources.extend(groups.map(|g| Source::group(douban, g, words, THOROUGH)));
        }
        Range::Collections(places) => sources.extend(places.iter().map(|place| match place {
            Collection::Topics(activity) => my_topics(douban, *activity),
            Collection::Doulist { id, name } => Source {
                of: format!("“{name}”"),
                ..Source::new("豆列", usize::MAX, |page| douban.doulist_posts(id, page))
            },
        })),
        Range::Person(Person { author, .. }) => {
            if wants(PostKind::Note) {
                let read = |page| douban.user_notes(author, page);
                sources.push(Source::new("日记列表", usize::MAX, read));
            }
            if wants(PostKind::Review) {
                let read = |page| douban.user_reviews(&author.id, page);
                sources.push(Source::new("评论列表", usize::MAX, read));
            }
            if wants(PostKind::Annotation) {
                let read = |page| douban.user_annotations(author, page);
                sources.push(Source::new("笔记列表", usize::MAX, read));
            }
            if wants(PostKind::Status) {
                let read = |page| douban.user_statuses(author, page);
                sources.push(Source::new("广播列表", THOROUGH, read));
            }
            if wants(PostKind::Topic) {
                sources.push(my_topics(douban, Activity::Posted));
            }
        }
        Range::Everywhere => {
            let mixed = |page| douban.search_mixed(words, page);
            sources.push(Source::new("综合搜索", 3, mixed));
            if wants(PostKind::Note) {
                let read = |page| douban.search_notes(words, page);
                sources.push(Source::new("日记搜索", 3, read));
            }
            if wants(PostKind::Topic) {
                let read = |page| douban.search_all_groups(words, page);
                sources.push(Source::new("全站小组搜索", 1, read));
                match douban.joined_groups() {
                    Ok(groups) => {
                        let groups = groups.into_iter();
                        sources.extend(groups.map(|g| Source::group(douban, g, words, 1)));
                    }
                    Err(e) => notices.push(format!("没能搜索你加入的小组：{e}")),
                }
            }
        }
    }
    sources
}

fn my_topics(douban: &Douban, activity: Activity) -> Source<'_> {
    let name = match activity {
        Activity::Posted => "发过的帖子",
        Activity::Replied => "回复过的帖子",
        Activity::Liked => "喜欢过的帖子",
    };
    Source::new(name, usize::MAX, move |page| {
        douban.my_topics(activity, page)
    })
}

/// 逐个读入口。个别入口失败时保留其他入口的结果，全部失败才算出错。
fn read_sources(sources: Vec<Source>, until: Until, notices: &mut Vec<String>) -> Result<Posts> {
    let mut posts = Vec::new();
    let mut has_more = false;
    let mut total = None;
    // 每个入口第一次失败的原因，以及涉及哪些对象。
    let mut failures: BTreeMap<&str, (Error, Vec<String>)> = BTreeMap::new();
    let mut has_read = false;
    let count = sources.len();
    for (at, source) in (1..).zip(sources) {
        if let Some((Error::Blocked(_), missed)) = failures.get_mut(source.entry) {
            missed.push(source.of);
            continue;
        }
        eprintln!("[{at}/{count}] {}{}", source.entry, source.of);
        let mut read = 0;
        for page in 0..source.pages {
            match (source.read)(page) {
                Ok(batch) => {
                    has_read = true;
                    read += batch.items.len();
                    let is_enough = match until {
                        Until::End => false,
                        Until::Enough(count) => read >= count,
                        Until::Seen(time) => batch.items.iter().all(|p| p.updated_at() <= time),
                    };
                    posts.extend(batch.items);
                    // 几个入口的总数加起来没有意义：里面有重复的。
                    total = batch.total.filter(|_| count == 1);
                    if !batch.more {
                        break;
                    }
                    if is_enough {
                        has_more |= matches!(until, Until::Enough(_));
                        break;
                    }
                    if page + 1 == source.pages && source.pages >= THOROUGH {
                        has_more = true;
                        notices.push(format!(
                            "{}{}只看了前 {} 页，后面还有",
                            source.entry, source.of, source.pages
                        ));
                    }
                }
                Err(e @ Error::Auth(_)) => return Err(e),
                Err(e) => {
                    let failure = failures.entry(source.entry).or_insert((e, Vec::new()));
                    failure.1.push(source.of);
                    break;
                }
            }
        }
    }
    if !has_read && let Some((_, (error, _))) = failures.pop_first() {
        return Err(error);
    }
    for (entry, (error, missed)) in failures {
        let missed = missed.concat();
        notices.push(format!("结果不完整，{entry}{missed}没有读全：{error}"));
    }
    Ok(Posts {
        list: posts,
        total,
        more: has_more,
    })
}

pub fn more_notice(more: bool) -> Option<String> {
    more.then(|| "后面还有，用 --limit 多列一些，或用 --offset 往后翻".into())
}

/// 名字相同的；没有时找名字里包含这段文字的。不管大小写和空格。
pub fn named<'a, T>(items: &'a [T], name: impl Fn(&T) -> &str, target: &str) -> Vec<&'a T> {
    let target = normalize(target);
    let find = |is_match: &dyn Fn(&str) -> bool| -> Vec<&'a T> {
        let items = items.iter().filter(|i| is_match(&normalize(name(i))));
        items.collect()
    };
    let exact = find(&|name| name == target);
    if exact.is_empty() {
        find(&|name| name.contains(&target))
    } else {
        exact
    }
}

fn read_article(douban: &Douban, store: &Store, post: &Post) -> Result<Article> {
    let link = PostLink::parse(&post.url)
        .ok_or_else(|| Error::Parse(format!("无法识别链接 {}", post.url)))?;
    let article = douban.article(&link)?;
    store.save_article(&article)?;
    Ok(article)
}

/// 摘录在查找时是命中的那一段，列出时是开头。
fn table_row(post: &Post, passage: &str) -> Vec<String> {
    let mut author = post.author.name.clone();
    for name in [&post.about, &post.doulists.join("、")] {
        if !name.is_empty() {
            author += &format!("\n{name}");
        }
    }
    vec![
        post.kind.label().into(),
        format!("{}\n{passage}", post.heading()),
        author,
        match post.created_at.as_str() {
            "" => post.active_at.get(..10),
            time => time.get(..10),
        }
        .unwrap_or_default()
        .into(),
        format!("{}/{}", post.likes, post.replies),
        post.url.clone(),
    ]
}

/// 与 `COLUMNS` 对应的一行。
fn cells(post: &Post, passage: &str) -> Vec<String> {
    vec![
        post.kind.label().into(),
        post.heading(),
        post.author.name.clone(),
        post.about.clone(),
        post.created_at.clone(),
        post.likes.to_string(),
        post.replies.to_string(),
        post.doulists.join("、"),
        passage.into(),
        post.url.clone(),
    ]
}
