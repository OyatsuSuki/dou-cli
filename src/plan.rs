use crate::apply::{Change, Target};
use crate::error::{Error, Result, invalid};
use crate::model::{Patch, Record, Status, WorkKind, parse_read_date, parse_tags};
use crate::table::{CHECKED, Fill, Table, UNCHECKED, choices, parse_checkbox, xlsx_error};
use rust_xlsxwriter::{ConditionalFormatFormula, Format, FormatAlign, Workbook, XlsxError};
use std::collections::{HashMap, HashSet};
use std::path::Path;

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
const EDITABLE: [&str; 6] = [
    "new_status",
    "new_rating",
    "new_comment",
    "new_tags",
    "read_date",
    "broadcast",
];
/// Excel 清单的列：内部名称、表头、宽度。可改列紧跟在书的基本信息后面，方便填写。
const SHEET: [(&str, &str, f64); 17] = [
    ("title", "书名", 38.0),
    ("authors", "作者", 20.0),
    ("press", "出版社", 18.0),
    ("marked_at", "标记日期", 12.0),
    ("new_status", "新状态", 10.0),
    ("new_rating", "新评分", 8.0),
    ("new_comment", "新短评", 32.0),
    ("new_tags", "新标签", 18.0),
    ("read_date", "读过日期", 12.0),
    ("broadcast", "发广播", 8.0),
    ("status", "现状态", 8.0),
    ("rating", "现评分", 8.0),
    ("comment", "现短评", 28.0),
    ("tags", "现标签", 16.0),
    ("pubdate", "出版时间", 12.0),
    ("id", "ID", 11.0),
    ("rev", "版本标记", 20.0),
];
/// 从文件读出的修改清单。
pub struct Plan {
    pub changes: Vec<Change>,
    /// 有多少行的状态是按单元格颜色认出来的。
    pub by_color: usize,
}

/// 归类说明列，只在带归类结果的清单里出现。
const NOTE: (&str, &str, f64) = ("note", "归类说明", 44.0);
/// 归类说明以它开头的行会突出显示。
pub const UNSURE: &str = "待核对";

/// 替用户预先填好的标签。
pub struct Prefill {
    pub tags: Vec<String>,
    pub note: String,
}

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

/// Excel 清单：状态和评分用下拉框，选好状态后整行变色。
/// `broadcast` 决定“发广播”一开始是否勾选，`prefill` 是按作品 ID 预先填好的标签。
pub fn write_plan_xlsx(
    records: &[Record],
    broadcast: bool,
    prefill: &HashMap<String, Prefill>,
) -> Result<Vec<u8>> {
    build_sheet(records, broadcast, prefill).map_err(xlsx_error)
}

fn build_sheet(
    records: &[Record],
    broadcast: bool,
    prefill: &HashMap<String, Prefill>,
) -> std::result::Result<Vec<u8>, XlsxError> {
    let mut columns = SHEET.to_vec();
    if !prefill.is_empty() {
        let at = columns.iter().position(|c| c.0 == "status").unwrap_or(0);
        columns.insert(at, NOTE);
    }
    let mut book = Workbook::new();
    let sheet = book.add_worksheet().set_name("修改清单")?;
    // 文本格式防止表格软件把日期和 ID 改写成别的样子。
    let text = Format::new()
        .set_num_format("@")
        .set_align(FormatAlign::Top);
    let wrap = text.clone().set_text_wrap();
    let checkbox = text
        .clone()
        .set_align(FormatAlign::Center)
        .set_font_size(14);
    let head = Format::new().set_bold().set_background_color("E8E4DA");
    let head_editable = Format::new().set_bold().set_background_color("F6D98B");
    let column = |name: &str| columns.iter().position(|c| c.0 == name).unwrap_or(0) as u16;

    for (i, (name, label, width)) in columns.iter().enumerate() {
        let i = i as u16;
        let editable = EDITABLE.contains(name);
        sheet.set_column_width(i, *width)?;
        sheet.set_column_format(i, &text)?;
        sheet.write_string_with_format(
            0,
            i,
            *label,
            if editable { &head_editable } else { &head },
        )?;
    }
    for (row, record) in records.iter().enumerate() {
        let row = row as u32 + 1;
        let mut values = current_columns(record);
        values.push(record.state.rev());
        for (name, value) in CURRENT.iter().zip(values) {
            let value = if *name == "marked_at" {
                value.chars().take(10).collect()
            } else {
                value
            };
            sheet.write_string_with_format(row, column(name), value, &wrap)?;
        }
        for name in EDITABLE {
            sheet.write_blank(row, column(name), &wrap)?;
        }
        let mark = if broadcast { CHECKED } else { UNCHECKED };
        sheet.write_string_with_format(row, column("broadcast"), mark, &checkbox)?;
        if let Some(prefill) = prefill.get(&record.id) {
            let tags = prefill.tags.join(" ");
            sheet.write_string_with_format(row, column("new_tags"), tags, &wrap)?;
            sheet.write_string_with_format(row, column("note"), &prefill.note, &wrap)?;
        }
    }

    let last = (records.len() as u32).max(1);
    let status = column("new_status");
    let labels = Status::ALL.map(Status::label);
    sheet.add_data_validation(
        1,
        status,
        last,
        status,
        &choices(&labels, "请从下拉框里选择")?,
    )?;
    let rating = column("new_rating");
    let ratings = choices(
        &["1", "2", "3", "4", "5", CLEAR],
        "请填 1 到 5，或用 - 清空",
    )?;
    sheet.add_data_validation(1, rating, last, rating, &ratings)?;

    let broadcast = column("broadcast");
    let yes_no = choices(&[CHECKED, UNCHECKED], "请选 ☑ 或 ☐")?;
    sheet.add_data_validation(1, broadcast, last, broadcast, &yes_no)?;

    if !prefill.is_empty() {
        let (tags, note) = (column("new_tags"), column("note"));
        let letter = char::from(b'A' + note as u8);
        let rule = ConditionalFormatFormula::new()
            .set_rule(format!("=LEFT(${letter}2,3)=\"{UNSURE}\"").as_str())
            .set_format(Format::new().set_background_color("FBD9A5"));
        for column in [tags, note] {
            sheet.add_conditional_format(1, column, last, column, &rule)?;
        }
    }

    let letter = char::from(b'A' + status as u8);
    for (status, color) in [
        (Status::Done, "CFE8CF"),
        (Status::Doing, "CFE0F5"),
        (Status::Wish, "F5EBCB"),
    ] {
        let rule = ConditionalFormatFormula::new()
            .set_rule(format!("=${letter}2=\"{}\"", status.label()).as_str())
            .set_format(Format::new().set_background_color(color));
        sheet.add_conditional_format(1, 0, last, columns.len() as u16 - 1, &rule)?;
    }
    sheet.set_freeze_panes(1, 1)?;
    sheet.autofilter(0, 0, last, columns.len() as u16 - 1)?;
    sheet.set_column_hidden(column("rev"))?;
    book.save_to_buffer()
}

/// 读取 CSV 或 Excel 清单。没有填写任何可改列的行会被忽略。
/// 任何一行有错就整体拒绝，避免只执行一半用户没检查过的清单。
pub fn read_plan_file(file: &Path) -> Result<Plan> {
    let table = Table::read(file)?;
    // 表头可以是内部名称，也可以是 Excel 清单里的中文。
    let columns: HashMap<&str, usize> = table
        .header
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let known = SHEET.iter().find(|(_, label, _)| label == name);
            (known.map_or(name.as_str(), |c| c.0), i)
        })
        .collect();
    if !columns.contains_key("id") {
        return invalid("清单缺少 id 列");
    }
    if let Some(unknown) = columns.keys().find(|name| {
        (name.starts_with("new_") || name.starts_with('新')) && !EDITABLE.contains(name)
    }) {
        return invalid(format!(
            "无法识别列“{unknown}”，可填写的列：{}",
            EDITABLE.join("、")
        ));
    }

    let status_column = columns.get("new_status").copied();
    let mut plan = Plan {
        changes: Vec::new(),
        by_color: 0,
    };
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    for row in &table.rows {
        let line = row.line;
        // “新状态”没有文字但涂了色时，按颜色识别。
        let colored = match status_column.filter(|c| row.cell(Some(*c)).is_empty()) {
            None => None,
            Some(column) => match row.fill(column) {
                Fill::None => None,
                Fill::Green => Some(Status::Done),
                Fill::Blue => Some(Status::Doing),
                Fill::Other => {
                    errors.push(format!(
                        "第 {line} 行：“新状态”涂了无法识别的颜色。绿色为读过，蓝色为在读；也可以直接填写文字"
                    ));
                    continue;
                }
            },
        };
        let cell = |name: &str| match colored {
            Some(status) if name == "new_status" => status.label(),
            _ => row.cell(columns.get(name).copied()),
        };
        match read_row(&cell) {
            Ok(None) => {}
            Ok(Some(change)) if !seen.insert(change.id.clone()) => {
                errors.push(format!("第 {line} 行：作品 {} 重复出现", change.id));
            }
            Ok(Some(change)) => {
                plan.by_color += usize::from(colored.is_some());
                plan.changes.push(change);
            }
            Err(e) => errors.push(format!("第 {line} 行：{e}")),
        }
    }
    if !errors.is_empty() {
        return invalid(errors.join("\n"));
    }
    if plan.changes.is_empty() {
        return invalid(
            "清单里没有填写任何改动。请在“新状态”（new_status）等列里填写，或在 .xlsx 清单的“新状态”格子里涂色：绿色为读过，蓝色为在读。存成 CSV 会丢失颜色",
        );
    }
    Ok(plan)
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
    let broadcast = filled("broadcast").map(parse_checkbox).transpose()?;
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
        broadcast,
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
