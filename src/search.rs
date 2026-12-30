//! 在豆瓣上查找作品，标出已有的记录；批量查找时把结果存成修改清单。

use crate::cli::SearchArgs;
use crate::output::{Output, describe_state, list_records, new_table, work_url};
use crate::{App, KIND, check_overwrite};
use dou_cli::douban::Douban;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::model::{Record, Reference, Status, Work, bare_title};
use dou_cli::plan::{self, Cells, UNSURE};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

/// 搜索太频繁被拦下后，等这么多个请求间隔（默认一分钟）再继续。
const COOL_DOWN: u32 = 60;
const MAX_WAITS: usize = 3;

type Records = BTreeMap<String, Record>;

impl App {
    pub fn search(&self, args: SearchArgs) -> Result<Output> {
        let store = self.store()?;
        let marked: Records = store
            .records(KIND)?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let mut out = match args.from.clone() {
            Some(file) => self.search_many(&file, args, &marked)?,
            None => self.search_one(&args, &marked)?,
        };
        if store.last_sync()?.is_none() {
            let notice = "还没有同步过，无法标出你标记过的书。请先运行 dou sync";
            out.notices.push(notice.into());
        }
        Ok(out)
    }

    fn search_one(&self, args: &SearchArgs, marked: &Records) -> Result<Output> {
        let query = args.query.join(" ").trim().to_string();
        if query.is_empty() {
            return invalid("没有指定要查找的内容");
        }
        let douban = self.douban()?;
        let (mut works, total) = find(&douban, &query, args.offset)?;
        works.truncate(args.limit.into());

        let mut table = new_table(&["ID", "书名", "版本", "豆瓣评分", "我的记录"]);
        for work in &works {
            let record = marked.get(&work.id);
            table.add_row([
                work.id.clone(),
                work.title.clone(),
                work.edition(),
                work.douban_rating
                    .map(|r| r.to_string())
                    .unwrap_or_default(),
                record.map(|r| describe_state(&r.state)).unwrap_or_default(),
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
                .push(format!("你标记过同一本书的其他版本：{others}"));
        }
        Ok(out)
    }

    fn search_many(&self, file: &Path, args: SearchArgs, marked: &Records) -> Result<Output> {
        let status = args.status.as_deref().map(Status::parse).transpose()?;
        let queries = read_queries(file)?;
        // 查找可能要几分钟，不能等查完才发现存不了。
        if let Some(path) = &args.output.output {
            check_overwrite(path, args.output.force)?;
        }
        let douban = self.douban()?;
        let limit = usize::from(args.limit);

        let mut rows: Vec<Cells> = Vec::new();
        let mut results: Vec<Value> = Vec::new();
        let mut summary: BTreeMap<&str, usize> = BTreeMap::new();
        let mut filled = BTreeSet::new();
        let mut stopped: Option<Error> = None;
        let mut table = new_table(&["查找的内容", "结果", "版本数"]);
        for (at, query) in (1..).zip(&queries) {
            let (mut works, mut title_matches) = (Vec::new(), false);
            if stopped.is_none() {
                match self.find_patiently(&douban, query) {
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
            // 两行查到同一本书时只填一次，否则清单会因重复而被拒绝。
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
    fn find_patiently(&self, douban: &Douban, query: &str) -> Result<(Vec<Work>, bool)> {
        let wait = self.config.request_interval()? * COOL_DOWN;
        for _ in 0..MAX_WAITS {
            match find(douban, query, 0) {
                Err(Error::Blocked(_)) => {
                    eprintln!("搜索次数暂时用完，等 {} 秒再继续…", wait.as_secs());
                    std::thread::sleep(wait);
                }
                other => return other.map(|(works, _)| same_title(query, works)),
            }
        }
        find(douban, query, 0).map(|(works, _)| same_title(query, works))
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

/// 链接直接定位到一个作品，其余按文字搜索。返回结果和总数。
fn find(douban: &Douban, query: &str, start: usize) -> Result<(Vec<Work>, usize)> {
    let id = match Reference::parse_exact(query) {
        Some(Reference::Id(id)) => id,
        Some(Reference::Isbn(isbn)) => return douban.search(&isbn, start),
        None => return douban.search(query.replace(['《', '》'], " ").trim(), start),
    };
    match douban.work(KIND, &id) {
        Ok(mut work) => {
            work.intro.clear();
            Ok((vec![work], 1))
        }
        Err(Error::Api { status: 404, .. }) => Ok((Vec::new(), 0)),
        Err(e) => Err(e),
    }
}

/// 只留书名对得上的，并说明是否对上了；一个都对不上时保留全部，由用户判断。
/// 书名后面可以跟作者或译者，例如“活着 余华”。
fn same_title(query: &str, mut works: Vec<Work>) -> (Vec<Work>, bool) {
    if Reference::parse_exact(query).is_some() {
        return (works, true);
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    for end in (1..=words.len()).rev() {
        let title = bare_title(&words[..end].concat());
        if works.iter().any(|w| bare_title(&w.title) == title) {
            works.retain(|w| bare_title(&w.title) == title);
            return (works, true);
        }
    }
    (works, false)
}

fn works_json(works: &[Work], marked: &Records) -> Vec<Value> {
    let one = |work: &Work| {
        let mut value = json!(work);
        value["url"] = json!(work_url(&work.id));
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
    status: Option<Status>,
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
            if let Some(status) = status {
                cells.insert("new_status", status.label().into());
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
        return invalid("没有要查找的内容，请每行写一个书名或 ISBN");
    }
    Ok(queries)
}
