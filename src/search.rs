//! 在豆瓣上查找作品，标出已有的记录；批量查找时把结果存成修改清单。
//! 查找文章的部分在 `posts` 里。

use crate::cli::SearchArgs;
use crate::output::{Output, describe_state, list_records, new_table, work_url};
use crate::posts::is_me;
use crate::{App, check_overwrite};
use dou_cli::douban::Douban;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::model::{Record, Reference, StatusWord, Work, WorkKind, bare_title, section_label};
use dou_cli::plan::{self, Cells, UNSURE};
use dou_cli::post::PostKind;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

/// 搜索太频繁被拦下后，等这么多个请求间隔（默认一分钟）再继续。
const COOL_DOWN: u32 = 60;
const MAX_WAITS: usize = 3;
/// 豆瓣一页给出的作品数。
const MAX_WORKS: usize = 15;

type Records = BTreeMap<String, Record>;

impl App {
    pub fn search(&self, args: SearchArgs) -> Result<Output> {
        match wanted(&args)? {
            Wanted::Work(kind) => self.search_works(kind, args),
            Wanted::Posts(kinds) => self.search_posts(kinds, args),
        }
    }

    fn search_works(&self, kind: WorkKind, args: SearchArgs) -> Result<Output> {
        let is_for_posts = args.full.is_some() || args.sort.is_some();
        if is_for_posts {
            return invalid("--full 和 --sort 只用于查找文章，请加上 --kind 社区 等");
        }
        if args.from.is_none() && (args.output.output.is_some() || args.output.force) {
            return invalid("查找单个作品时不保存文件；批量查找请用 --from");
        }
        let limit = args.limit.unwrap_or(10);
        if !(1..=MAX_WORKS).contains(&limit) {
            return invalid(format!("查找作品时 --limit 应为 1 到 {MAX_WORKS}"));
        }
        let store = self.store()?;
        let marked: Records = store
            .records()?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let mut out = match args.from.clone() {
            Some(file) => self.search_many(&file, kind, limit, args, &marked)?,
            None => self.search_one(kind, limit, &args, &marked)?,
        };
        if store.last_sync(kind.section())?.is_none() {
            out.notices.push(format!(
                "还没有同步过{}，无法标出你已有的记录。请先运行 dou sync",
                section_label(kind.section())
            ));
        }
        Ok(out)
    }

    fn search_one(
        &self,
        kind: WorkKind,
        limit: usize,
        args: &SearchArgs,
        marked: &Records,
    ) -> Result<Output> {
        let query = args.query.join(" ").trim().to_string();
        if query.is_empty() {
            return invalid("没有指定要查找的内容");
        }
        let douban = self.douban()?;
        let (mut works, total) = find(&douban, kind, &query, args.offset)?;
        works.truncate(limit);

        let mut table = new_table(&["ID", "类型", "标题", "版本", "豆瓣评分", "我的记录"]);
        for work in &works {
            let record = marked.get(&work.id);
            table.add_row([
                work.id.clone(),
                work.kind.label().into(),
                work.title.clone(),
                work.edition(),
                work.douban_rating
                    .map(|r| r.to_string())
                    .unwrap_or_default(),
                (record.map(|r| describe_state(r.kind, &r.state))).unwrap_or_default(),
            ]);
        }
        let others = other_editions(&works, marked);
        let mut out: Output = json!({
            "query": query,
            "total": total,
            "works": works_json(&works, marked),
            "other_editions": others,
        })
        .into();
        out.table = Some(table);
        if !others.is_empty() {
            let others = list_records(&others);
            out.notices
                .push(format!("你标记过同一作品的其他版本：{others}"));
        }
        Ok(out)
    }

    fn search_many(
        &self,
        file: &Path,
        kind: WorkKind,
        limit: usize,
        args: SearchArgs,
        marked: &Records,
    ) -> Result<Output> {
        let status = args.status.as_deref().map(StatusWord::parse).transpose()?;
        let queries = read_queries(file)?;
        // 查找可能要几分钟，不能等查完才发现存不了。
        if let Some(path) = &args.output.output {
            check_overwrite(path, args.output.force)?;
        }
        let douban = self.douban()?;

        let mut rows: Vec<Cells> = Vec::new();
        let mut results: Vec<Value> = Vec::new();
        let mut summary: BTreeMap<&str, usize> = BTreeMap::new();
        let mut filled = BTreeSet::new();
        let mut stopped: Option<Error> = None;
        let mut table = new_table(&["查找的内容", "结果", "版本数"]);
        for (at, query) in (1..).zip(&queries) {
            let (mut works, mut title_matches) = (Vec::new(), false);
            if stopped.is_none() {
                match self.find_patiently(&douban, kind, query) {
                    Ok(found) => (works, title_matches) = found,
                    Err(e) => stopped = Some(e),
                }
            }
            works.truncate(limit);
            let result = match &works[..] {
                _ if stopped.is_some() => Match::Pending,
                [] => Match::NotFound,
                [work] if marked.contains_key(&work.id) => Match::Marked,
                [_] if title_matches => Match::Exact,
                _ => Match::Choose,
            };
            let others = other_editions(&works, marked);
            // 两行查到同一个作品时只填一次，否则清单会因重复而被拒绝。
            let status = status.filter(|_| match (&result, &works[..]) {
                (Match::Exact, [work]) => filled.insert(work.id.clone()),
                _ => false,
            });
            rows.extend(plan_rows(query, &works, &result, status, marked, &others));
            *summary.entry(result.name()).or_default() += 1;
            table.add_row([query, result.label(), &works.len().to_string()]);
            results.push(json!({
                "query": query, "result": result.name(),
                "works": works_json(&works, marked), "other_editions": others,
            }));
            if stopped.is_none() {
                eprintln!("[{at}/{}] {query}：{}", queries.len(), result.label());
            }
        }
        let file = self.save_plan(args.output, "search", &rows)?;
        let mut out: Output = json!({"file": file, "summary": summary, "results": results}).into();
        out.table = Some(table);
        if let Some(error) = stopped {
            out.exit = error.exit_code();
            out.notices.push(format!(
                "中途停下：{error}。结果为 pending 的还没有查，可以稍后单独再查"
            ));
        }
        Ok(out)
    }

    /// 搜索太频繁被拦下时，等一会儿再继续，而不是放弃整批。
    fn find_patiently(
        &self,
        douban: &Douban,
        kind: WorkKind,
        query: &str,
    ) -> Result<(Vec<Work>, bool)> {
        let wait = self.config.request_interval()? * COOL_DOWN;
        for _ in 0..MAX_WAITS {
            match find(douban, kind, query, 0) {
                Err(Error::Blocked(_)) => {
                    eprintln!("搜索次数暂时用完，等 {} 秒再继续…", wait.as_secs());
                    std::thread::sleep(wait);
                }
                other => return other.map(|(works, _)| same_title(query, works)),
            }
        }
        find(douban, kind, query, 0).map(|(works, _)| same_title(query, works))
    }
}

/// 批量查找中一项的结果。
enum Match {
    /// 只有一个符合的作品。
    Exact,
    /// 唯一符合的作品已经有记录。
    Marked,
    /// 有几个版本，需要用户选。
    Choose,
    NotFound,
    Pending,
}

impl Match {
    fn name(&self) -> &'static str {
        match self {
            Match::Exact => "exact",
            Match::Marked => "marked",
            Match::Choose => "choose",
            Match::NotFound => "not_found",
            Match::Pending => "pending",
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Match::Exact => "已确定",
            Match::Marked => "已标记过",
            Match::Choose => "要选版本",
            Match::NotFound => "没有找到",
            Match::Pending => "还没有查",
        }
    }
}

enum Wanted {
    /// 电影和剧集在豆瓣的同一处搜索，用其中一种代表即可。
    Work(WorkKind),
    Posts(Vec<PostKind>),
}

/// 根据 `--kind` 判断要找什么；没有写时由其他参数推断。
fn wanted(args: &SearchArgs) -> Result<Wanted> {
    let status = args.status.as_deref().map(StatusWord::parse).transpose()?;
    let (mut works, mut posts) = (Vec::new(), Vec::new());
    for text in &args.kind {
        match PostKind::parse(text) {
            Some(kinds) => posts.extend(kinds),
            None => works.push(WorkKind::parse(text).map_err(|e| {
                Error::Invalid(format!(
                    "{e}；文章用 topic、note、review、status、community，或 帖子、日记、评论、广播、社区"
                ))
            })?[0]),
        }
    }
    if posts.is_empty() && works.is_empty() {
        if !args.group.is_empty() {
            posts = vec![PostKind::Topic];
        } else if !args.r#in.is_empty() {
            posts = PostKind::ALL.to_vec();
        } else if args.by.is_some() {
            posts = vec![PostKind::Note, PostKind::Review, PostKind::Status];
            if args.by.as_deref().is_some_and(is_me) {
                posts.push(PostKind::Topic);
            }
        } else if args.about.is_some() {
            posts = vec![PostKind::Review];
        }
    }
    if !posts.is_empty() {
        if !works.is_empty() {
            return invalid("作品和文章要分开查找，--kind 不能混写");
        }
        if args.from.is_some() {
            return invalid("批量查找只用于作品");
        }
        posts.sort();
        posts.dedup();
        return Ok(Wanted::Posts(posts));
    }

    if !args.r#in.is_empty() {
        return invalid(
            "--in 只用于查找文章。豆列里的作品用 dou show <豆列链接> 查看，或 dou export --in <豆列> 导出",
        );
    }
    if !args.group.is_empty() || args.by.is_some() || args.about.is_some() {
        return invalid(
            "--group、--by 和 --about 只用于查找文章，--kind 应为 帖子、日记、评论 或 广播",
        );
    }
    let implied = status.and_then(StatusWord::section);
    let kind = works.first().copied().unwrap_or_else(|| {
        let mut all = WorkKind::ALL.into_iter();
        all.find(|k| Some(k.section()) == implied)
            .unwrap_or_default()
    });
    if works.iter().any(|k| k.section() != kind.section()) {
        return invalid("一次只能查找一类作品");
    }
    if let Some(status) = status.filter(|s| !s.fits(kind)) {
        return invalid(format!(
            "要找的是{}，状态应写成“{}”",
            section_label(kind.section()),
            status.status.label(kind)
        ));
    }
    Ok(Wanted::Work(kind))
}

/// 链接直接定位到一个作品，其余按文字搜索。返回结果和总数。
fn find(douban: &Douban, kind: WorkKind, query: &str, start: usize) -> Result<(Vec<Work>, usize)> {
    let id = match Reference::parse_exact(query) {
        Some(Reference::Id(id)) => id,
        Some(Reference::Isbn(isbn)) => return douban.search(WorkKind::Book, &isbn, start),
        None => return douban.search(kind, query.replace(['《', '》'], " ").trim(), start),
    };
    // 链接指向什么就是什么，与要找的类型无关。
    match douban.kind_of(&id).and_then(|kind| douban.work(kind, &id)) {
        Ok(mut work) => {
            work.intro.clear();
            Ok((vec![work], 1))
        }
        Err(Error::NotFound(_)) => Ok((Vec::new(), 0)),
        Err(e) => Err(e),
    }
}

/// 只留标题对得上的，并说明是否对上了；一个都对不上时保留全部，由用户判断。
/// 标题后面可以跟作者或译者，例如“活着 余华”。
fn same_title(query: &str, mut works: Vec<Work>) -> (Vec<Work>, bool) {
    let is_imdb = (query.strip_prefix("tt"))
        .is_some_and(|n| n.len() >= 7 && n.bytes().all(|b| b.is_ascii_digit()));
    if is_imdb || Reference::parse_exact(query).is_some() {
        return (works, true);
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    for end in (1..=words.len()).rev() {
        let title = bare_title(&words[..end].concat());
        if works.iter().any(|w| is_titled(w, &title)) {
            works.retain(|w| is_titled(w, &title));
            return (works, true);
        }
    }
    (works, false)
}

fn is_titled(work: &Work, title: &str) -> bool {
    if bare_title(&work.title) == title {
        return true;
    }
    match work.kind {
        WorkKind::Book => false,
        WorkKind::Music => bare_title(&work.subtitle) == title,
        // 中文名和原名写在一起：“盗梦空间 Inception”，两者都算。
        _ => {
            let words: Vec<&str> = work.title.split_whitespace().collect();
            (1..words.len()).any(|at| {
                let (front, back) = words.split_at(at);
                bare_title(&front.concat()) == title || bare_title(&back.concat()) == title
            })
        }
    }
}

fn works_json(works: &[Work], marked: &Records) -> Vec<Value> {
    let one = |work: &Work| {
        let mut value = json!(work);
        value["url"] = json!(work_url(work.kind, &work.id));
        value["record"] = json!(marked.get(&work.id));
        value
    };
    works.iter().map(one).collect()
}

/// 用户标记过、但不在 `works` 里的其他版本。
fn other_editions(works: &[Work], marked: &Records) -> Vec<Record> {
    marked
        .values()
        .filter(|r| works.iter().all(|w| w.id != r.id))
        .filter(|r| works.iter().any(|w| r.work().is_edition_of(w)))
        .cloned()
        .collect()
}

fn plan_rows(
    query: &str,
    works: &[Work],
    result: &Match,
    status: Option<StatusWord>,
    marked: &Records,
    others: &[Record],
) -> Vec<Cells> {
    let to_do = match result {
        Match::Exact | Match::Marked => String::new(),
        Match::Choose => format!("有 {} 个结果，在要的那一行填新状态", works.len()),
        Match::NotFound => "没有找到".into(),
        Match::Pending => "还没有查".into(),
    };
    let reminder = match others {
        [] => String::new(),
        _ => format!("你标记过另一个版本：{}", list_records(others)),
    };
    let mut notes = vec![to_do, reminder];
    notes.retain(|n| !n.is_empty());
    let note = match &notes[..] {
        [] => String::new(),
        _ => format!("{UNSURE}：{}", notes.join("。")),
    };
    if works.is_empty() {
        return vec![Cells::from([("query", query.into()), ("note", note)])];
    }
    works
        .iter()
        .map(|work| {
            let record = marked.get(&work.id);
            let mut cells = record.map_or_else(|| plan::work_cells(work), plan::record_cells);
            cells.insert("translators", work.translators.join(" / "));
            cells.insert("query", query.into());
            cells.insert("note", note.clone());
            if let Some(status) = status.map(|s| s.status).filter(|s| s.exists_for(work.kind)) {
                cells.insert("new_status", status.label(work.kind));
            }
            cells
        })
        .collect()
}

fn read_queries(file: &Path) -> Result<Vec<String>> {
    let mut text = String::new();
    if file == Path::new("-") {
        std::io::stdin().read_to_string(&mut text)?;
    } else {
        text = std::fs::read_to_string(file)
            .map_err(|e| Error::Invalid(format!("无法读取 {}：{e}", file.display())))?;
    }
    let mut queries: Vec<String> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if !line.is_empty() && !queries.iter().any(|q| q == line) {
            queries.push(line.into());
        }
    }
    if queries.is_empty() {
        return invalid("没有要查找的内容，请每行写一个标题、ISBN 或链接");
    }
    Ok(queries)
}
