use crate::apply::{Change, Target};
use crate::error::{Error, Result, invalid};
use crate::model::{Patch, Record, Status, WorkKind, parse_read_date, parse_tags};
use std::collections::{HashMap, HashSet};

const CURRENT: [&str; 11] = [
    "id",
    "title",
    "authors",
    "press",
    "pubdate",
    "marked_at",
    "status",
    "rating",
    "comment",
    "tags",
    "rev",
];
const EDITABLE: [&str; 5] = [
    "new_status",
    "new_rating",
    "new_comment",
    "new_tags",
    "read_date",
];
/// 填在可改列里表示清空。
const CLEAR: &str = "-";

pub fn write_plan(records: &[Record]) -> Result<String> {
    let mut csv = csv::Writer::from_writer(Vec::new());
    csv.write_record(CURRENT.iter().chain(&EDITABLE))?;
    for r in records {
        let mut row = current_columns(r);
        row.push(r.state.rev());
        row.resize(CURRENT.len() + EDITABLE.len(), String::new());
        csv.write_record(&row)?;
    }
    finish(csv)
}

/// 备份用的 CSV：只有现状，没有可改列。
pub fn write_backup_csv(records: &[Record]) -> Result<String> {
    let mut csv = csv::Writer::from_writer(Vec::new());
    csv.write_record(CURRENT[..10].iter().chain(&["private", "read_date"]))?;
    for r in records {
        let mut row = current_columns(r);
        row.push(r.state.private.to_string());
        row.push(r.read_date.clone().unwrap_or_default());
        csv.write_record(&row)?;
    }
    finish(csv)
}

fn current_columns(r: &Record) -> Vec<String> {
    vec![
        r.id.clone(),
        r.title.clone(),
        r.authors.join(" / "),
        r.press.join(" / "),
        r.pubdate.clone(),
        r.marked_at.clone().unwrap_or_default(),
        r.state.status.label().into(),
        r.state.rating.map(|v| v.to_string()).unwrap_or_default(),
        r.state.comment.clone(),
        r.state.tags.join(" "),
    ]
}

fn finish(csv: csv::Writer<Vec<u8>>) -> Result<String> {
    let bytes = csv.into_inner().map_err(|e| Error::Io(e.into_error()))?;
    // 开头的 BOM 让 Excel 按 UTF-8 打开。
    Ok(format!("\u{feff}{}", String::from_utf8_lossy(&bytes)))
}

/// 读取修改清单。没有填写任何可改列的行会被忽略。
/// 任何一行有错就整体拒绝，避免只执行一半用户没检查过的清单。
pub fn read_plan(text: &str) -> Result<Vec<Change>> {
    let mut csv = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.trim_start_matches('\u{feff}').as_bytes());
    let columns: HashMap<String, usize> = csv
        .headers()?
        .iter()
        .enumerate()
        .map(|(i, name)| (name.to_string(), i))
        .collect();
    if !columns.contains_key("id") {
        return invalid("清单缺少 id 列");
    }
    if let Some(unknown) = columns
        .keys()
        .find(|name| name.starts_with("new_") && !EDITABLE.contains(&name.as_str()))
    {
        return invalid(format!(
            "无法识别列“{unknown}”，可填写的列：{}",
            EDITABLE.join("、")
        ));
    }

    let mut changes = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    for row in csv.records() {
        let row = row?;
        let line = row.position().map_or(0, |p| p.line());
        let cell = |name: &str| {
            columns
                .get(name)
                .and_then(|i| row.get(*i))
                .unwrap_or_default()
        };
        match read_row(&cell) {
            Ok(None) => {}
            Ok(Some(change)) if !seen.insert(change.id.clone()) => {
                errors.push(format!("第 {line} 行：作品 {} 重复出现", change.id));
            }
            Ok(Some(change)) => changes.push(change),
            Err(e) => errors.push(format!("第 {line} 行：{e}")),
        }
    }
    if !errors.is_empty() {
        return invalid(errors.join("\n"));
    }
    Ok(changes)
}

fn read_row<'a>(cell: &impl Fn(&str) -> &'a str) -> Result<Option<Change>> {
    let filled = |name| Some(cell(name)).filter(|v: &&str| !v.is_empty());
    let patch = Patch {
        status: filled("new_status").map(Status::parse).transpose()?,
        rating: filled("new_rating").map(parse_rating).transpose()?,
        comment: filled("new_comment").map(|c| if c == CLEAR { String::new() } else { c.into() }),
        tags: filled("new_tags").map(|t| {
            if t == CLEAR {
                Vec::new()
            } else {
                parse_tags(t)
            }
        }),
        private: None,
    };
    let read_date = filled("read_date").map(parse_read_date).transpose()?;
    if patch.is_empty() && read_date.is_none() {
        return Ok(None);
    }
    let id = cell("id");
    check_id(id)?;
    Ok(Some(Change {
        kind: WorkKind::Book,
        id: id.into(),
        title: cell("title").into(),
        expect_rev: filled("rev").map(str::to_string),
        target: Target::Patch(patch),
        read_date,
    }))
}

pub fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return invalid(format!("作品 ID“{id}”应为纯数字"));
    }
    Ok(())
}

/// `-` 或 `0` 表示清空评分。电子表格可能把 5 存成 5.0。
pub fn parse_rating(text: &str) -> Result<Option<u8>> {
    match text.strip_suffix(".0").unwrap_or(text) {
        CLEAR | "0" => Ok(None),
        digit => match digit.parse() {
            Ok(r @ 1..=5) => Ok(Some(r)),
            _ => invalid(format!("评分“{text}”应为 1 到 5，或用 - 清空")),
        },
    }
}
