//! 查找和阅读用户发表的内容：合并各入口的结果，按需核对正文，存成表格或 Markdown。

use crate::cli::{SearchArgs, ShowArgs};
use crate::doulists::find_doulist;
use crate::output::{Output, new_table};
use crate::{App, absolute, check_overwrite, extension, write_file};
use dou_cli::community::{Activity, Batch, Group, user_id};
use dou_cli::douban::Douban;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::post::{Article, Author, Found, Match, Post, PostKind, PostLink, Query, Sort};
use dou_cli::post::{merge, rank};
use dou_cli::store::Store;
use dou_cli::table::write_report;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const COLUMNS: [(&str, f64); 10] = [
    ("类型", 7.0),
    ("标题", 40.0),
    ("作者", 16.0),
    ("小组或作品", 20.0),
    ("时间", 19.0),
    ("赞", 7.0),
    ("回复", 7.0),
    ("相符之处", 10.0),
    ("摘录", 70.0),
    ("链接", 50.0),
];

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

impl App {
    pub fn search_posts(&self, kinds: Vec<PostKind>, args: SearchArgs) -> Result<Output> {
        if args.status.is_some() {
            return invalid("--status 只用于查找作品");
        }
        let words = args.query.join(" ");
        let has_range = !args.r#in.is_empty() || args.by.is_some();
        let query = if words.trim().is_empty() && has_range && args.group.is_empty() {
            Query::everything()
        } else {
            Query::parse(&words)?
        };
        check_kinds(&kinds, &args)?;
        // 查找要一会儿，不能等查完才发现存不了。
        if let Some(path) = &args.output.output {
            check_overwrite(path, args.output.force)?;
            write_report(extension(path), &COLUMNS, &[])?;
        }
        let douban = self.douban()?;
        let author = match &args.by {
            Some(target) if is_me(target) => Some(douban.user(&self.session()?.user_id)?),
            Some(target) => Some(douban.user(user_id(target)?)?),
            None => None,
        };
        let mut notices = Vec::new();
        let sources = self.sources(
            &douban,
            &query,
            &kinds,
            author.as_ref(),
            &args,
            &mut notices,
        )?;
        let mut posts = read_sources(sources, &mut notices)?;
        posts.retain(|p| kinds.contains(&p.kind));
        if let Some(author) = &author {
            posts.retain(|p| p.author.id == author.id);
        }

        let mut found = merge(posts, &query);
        let sort = match args.sort.as_deref() {
            Some("time") => Sort::Time,
            Some("likes") => Sort::Likes,
            _ => Sort::Match,
        };
        rank(&mut found, Sort::Match);
        if let Some(quota) = args.full {
            notices.extend(self.check_full_text(&douban, &query, &mut found, quota)?);
        }
        // 列出某个范围的全部文章时，不沾边的不是搜索结果；搜索得到的则可能只是正文里才有。
        let is_listing = args.about.is_some() || (has_range && args.group.is_empty());
        let unchecked = found.iter().filter(|f| f.matched == Match::Unchecked);
        let unchecked = unchecked.count();
        if unchecked > 0 {
            let hint = match args.full {
                None => "加 --full 可以读正文核对",
                Some(_) => "再加 --full 可以继续核对，已经读过的不会重读",
            };
            notices.push(if is_listing {
                format!(
                    "另有 {unchecked} 篇没有列出：标题和摘要里没有要找的词，正文还没有核对。{hint}"
                )
            } else {
                format!(
                    "其中 {unchecked} 篇是豆瓣给出的，但标题和摘要里没有全部的词，排在最后。{hint}"
                )
            });
        }
        if is_listing {
            found.retain(|f| f.matched != Match::Unchecked);
        }
        rank(&mut found, sort);

        let mut by_match: BTreeMap<Match, usize> = BTreeMap::new();
        for f in &found {
            *by_match.entry(f.matched).or_default() += 1;
        }
        let mut data = json!({"query": words, "total": found.len(), "by_match": by_match});
        if args.output.output.is_some() {
            let mut columns = COLUMNS.to_vec();
            let mut rows: Vec<_> = found.iter().map(cells).collect();
            if found.iter().any(|f| !f.post.doulists.is_empty()) {
                columns.push(("所在豆列", 30.0));
                for (row, f) in rows.iter_mut().zip(&found) {
                    row.push(f.post.doulists.join("、"));
                }
            }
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
            "相符",
            "链接",
        ]);
        for f in &page {
            let post = &f.post;
            let mut place = String::new();
            for name in [&post.about, &post.doulists.join("、")] {
                if !name.is_empty() {
                    place += &format!("\n{name}");
                }
            }
            table.add_row([
                post.kind.label().into(),
                format!("{}\n{}", post.heading(), f.passage),
                format!("{}{place}", post.author.name),
                post.created_at.get(..10).unwrap_or_default().into(),
                format!("{}/{}", post.likes, post.replies),
                f.matched.label().into(),
                post.url.clone(),
            ]);
        }
        data["posts"] = json!(page);
        let mut out: Output = data.into();
        out.table = Some(table);
        out.notices = notices;
        Ok(out)
    }

    /// 要读哪些入口。
    fn sources<'a>(
        &self,
        douban: &'a Douban,
        query: &'a Query,
        kinds: &[PostKind],
        author: Option<&'a Author>,
        args: &SearchArgs,
        notices: &mut Vec<String>,
    ) -> Result<Vec<Source<'a>>> {
        let words = query.text.as_str();
        let wants = |kind| kinds.contains(&kind);
        if let Some(work) = &args.about {
            let (kind, id) = self.resolve(std::slice::from_ref(work))?.remove(0);
            let read = move |page| douban.work_reviews(kind, &id, page);
            return Ok(vec![Source::new("作品的评论", THOROUGH, read)]);
        }
        if !args.group.is_empty() {
            let groups = find_groups(douban, &args.group)?;
            let sources = groups
                .into_iter()
                .map(|g| Source::group(douban, g, words, THOROUGH));
            return Ok(sources.collect());
        }
        let mut sources = Vec::new();
        if !args.r#in.is_empty() {
            return self.collections(douban, &args.r#in);
        }
        if let Some(author) = author {
            if wants(PostKind::Note) {
                let read = |page| douban.user_notes(&author.id, page);
                sources.push(Source::new("日记列表", usize::MAX, read));
            }
            if wants(PostKind::Review) {
                let read = |page| douban.user_reviews(&author.id, page);
                sources.push(Source::new("评论列表", usize::MAX, read));
            }
            if wants(PostKind::Status) {
                let read = |page| douban.user_statuses(author, page);
                sources.push(Source::new("广播列表", THOROUGH, read));
            }
            if wants(PostKind::Topic) && args.by.as_deref().is_some_and(is_me) {
                sources.push(my_topics(douban, "发过的帖子", Activity::Posted));
            } else if wants(PostKind::Topic) {
                notices.push(
                    "没有包括帖子：豆瓣不提供某个人发过的帖子，只能用 --group 指定小组来找".into(),
                );
            }
            return Ok(sources);
        }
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
        Ok(sources)
    }

    /// `--in` 指定的范围。
    fn collections<'a>(&self, douban: &'a Douban, targets: &[String]) -> Result<Vec<Source<'a>>> {
        let mut sources = Vec::new();
        let mut doulists = Vec::new();
        for target in targets {
            match target.trim() {
                "回复过" => {
                    sources.push(my_topics(douban, "回复过的帖子", Activity::Replied));
                }
                "喜欢过" => {
                    sources.push(my_topics(douban, "喜欢过的帖子", Activity::Liked));
                }
                "豆列" => {
                    let all = douban.my_doulists()?.into_iter();
                    doulists.extend(all.map(|d| (d.id, d.name)));
                }
                target => doulists.push(find_doulist(douban, target)?),
            }
        }
        doulists.sort();
        doulists.dedup_by(|a, b| a.0 == b.0);
        for (id, name) in doulists {
            sources.push(Source {
                of: format!("“{name}”"),
                ..Source::new("豆列", usize::MAX, move |page| {
                    douban.doulist_posts(&id, page)
                })
            });
        }
        Ok(sources)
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

    pub fn show_posts(&self, links: Vec<PostLink>, args: ShowArgs) -> Result<Output> {
        if args.raw {
            return invalid("--raw 只用于作品");
        }
        let (douban, store) = (self.douban()?, self.store()?);
        let mut out: Output = Value::Null.into();
        let mut texts = Vec::new();
        let (mut posts, mut failed) = (Vec::new(), Vec::new());
        let mut stop: Option<Error> = None;
        for (at, (link, url)) in (1..).zip(links.iter().zip(&args.targets)) {
            if let Some(error) = &stop {
                failed.push(json!({"url": url, "error": error.to_string()}));
                continue;
            }
            let read = || {
                let mut article = douban.article(link)?;
                store.save_article(&article)?;
                let mut is_complete = true;
                if args.replies {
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
            if let Some(dir) = &args.output {
                std::fs::create_dir_all(dir)?;
                let path = absolute(&dir.join(article.file_name()));
                write_file(&path, markdown.as_bytes(), args.force)?;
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
        let separator = if args.output.is_some() {
            "\n"
        } else {
            "\n\n---\n\n"
        };
        out.text = Some(texts.join(separator));
        Ok(out)
    }
}

pub fn is_me(target: &str) -> bool {
    matches!(target.trim(), "我" | "me")
}

fn my_topics<'a>(douban: &'a Douban, name: &'static str, activity: Activity) -> Source<'a> {
    Source::new(name, usize::MAX, move |page| {
        douban.my_topics(activity, page)
    })
}

/// 指定了范围时，要找的类型必须是那里有的。
fn check_kinds(kinds: &[PostKind], args: &SearchArgs) -> Result<()> {
    let only = |kind| kinds == [kind];
    if !args.group.is_empty() && !only(PostKind::Topic) {
        return invalid("小组里只有帖子，--kind 应为 帖子，或者省略");
    }
    if args.about.is_some() && !only(PostKind::Review) {
        return invalid("--about 只能找作品的长篇评论，--kind 应为 评论，或者省略");
    }
    let is_someone_else = args.by.as_deref().is_some_and(|by| !is_me(by));
    if is_someone_else && args.group.is_empty() && only(PostKind::Topic) {
        return invalid(
            "豆瓣不提供某个人发过的帖子，请同时用 --group 指定小组，例如 --by 主页链接 --group 小组链接",
        );
    }
    Ok(())
}

/// 逐个读入口。个别入口失败时保留其他入口的结果，全部失败才算出错。
fn read_sources(sources: Vec<Source>, notices: &mut Vec<String>) -> Result<Vec<Post>> {
    let mut posts = Vec::new();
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
        for page in 0..source.pages {
            match (source.read)(page) {
                Ok(batch) => {
                    has_read = true;
                    posts.extend(batch.posts);
                    if !batch.more {
                        break;
                    }
                    if page + 1 == source.pages && source.pages >= THOROUGH {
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
    Ok(posts)
}

/// 名字相同的；没有时找名字里包含这段文字的。
pub fn named<'a, T>(items: &'a [T], name: impl Fn(&T) -> &str, target: &str) -> Vec<&'a T> {
    let exact: Vec<&T> = items.iter().filter(|i| name(i) == target).collect();
    if !exact.is_empty() {
        return exact;
    }
    let partial = items.iter().filter(|i| name(i).contains(target));
    partial.collect()
}

fn find_groups(douban: &Douban, targets: &[String]) -> Result<Vec<Group>> {
    let mut joined: Option<Vec<Group>> = None;
    let mut groups = Vec::new();
    for target in targets {
        let target = target.trim();
        let id = match target.split_once("/group/") {
            Some((_, path)) => path.split(['/', '?']).next().unwrap_or_default(),
            None => target,
        };
        let is_id = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if !id.is_empty() && id.chars().all(is_id) {
            groups.push(Group {
                id: id.into(),
                name: id.into(),
            });
            continue;
        }
        let joined = match &joined {
            Some(joined) => joined,
            None => joined.insert(douban.joined_groups()?),
        };
        match &named(joined, |g| &g.name, target)[..] {
            [group] => groups.push(Group {
                id: group.id.clone(),
                name: group.name.clone(),
            }),
            [] => {
                return invalid(format!(
                    "你加入的小组里没有“{target}”。没有加入的小组请写链接或 ID"
                ));
            }
            several => {
                let names: Vec<_> = several.iter().map(|g| g.name.as_str()).collect();
                return invalid(format!("“{target}”对应几个小组：{}", names.join("、")));
            }
        }
    }
    Ok(groups)
}

fn read_article(douban: &Douban, store: &Store, post: &Post) -> Result<Article> {
    let link = PostLink::parse(&post.url)
        .ok_or_else(|| Error::Parse(format!("无法识别链接 {}", post.url)))?;
    let article = douban.article(&link)?;
    store.save_article(&article)?;
    Ok(article)
}

fn cells(f: &Found) -> Vec<String> {
    let post = &f.post;
    vec![
        post.kind.label().into(),
        post.heading(),
        post.author.name.clone(),
        post.about.clone(),
        post.created_at.clone(),
        post.likes.to_string(),
        post.replies.to_string(),
        f.matched.label().into(),
        f.passage.clone(),
        post.url.clone(),
    ]
}
