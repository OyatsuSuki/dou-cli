use crate::apply::{Change, Target};
use crate::error::{Error, Result, invalid};
use crate::model::{Patch, Record, Status, WorkKind, parse_read_date, parse_tags};
use calamine::{Color, Data, DataType, Reader};
use rust_xlsxwriter::{
    ConditionalFormatFormula, DataValidation, Format, FormatAlign, Workbook, XlsxError,
};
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

/// 勾选框用字符表示：Excel 自带的勾选框在 OnlyOffice 等软件里只会显示 TRUE 和 FALSE。
const UNCHECKED: &str = "☐";
const CHECKED: &str = "☑";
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
/// `broadcast` 决定“发广播”一开始是否勾选。
pub fn write_plan_xlsx(records: &[Record], broadcast: bool) -> Result<Vec<u8>> {
    build_sheet(records, broadcast).map_err(|e| Error::Io(std::io::Error::other(e)))
}

fn build_sheet(records: &[Record], broadcast: bool) -> std::result::Result<Vec<u8>, XlsxError> {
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
    let column = |name: &str| SHEET.iter().position(|c| c.0 == name).unwrap_or(0) as u16;

    for (i, (name, label, width)) in SHEET.iter().enumerate() {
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
    }

    let last = (records.len() as u32).max(1);
    let choices = |list: &[&str], message: &str| {
        DataValidation::new()
            .allow_list_strings(list)?
            .set_error_title("无法识别")?
            .set_error_message(message)
    };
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

    let letter = char::from(b'A' + status as u8);
    for (status, color) in [
        (Status::Done, "CFE8CF"),
        (Status::Doing, "CFE0F5"),
        (Status::Wish, "F5EBCB"),
    ] {
        let rule = ConditionalFormatFormula::new()
            .set_rule(format!("=${letter}2=\"{}\"", status.label()).as_str())
            .set_format(Format::new().set_background_color(color));
        sheet.add_conditional_format(1, 0, last, SHEET.len() as u16 - 1, &rule)?;
    }
    sheet.set_freeze_panes(1, 1)?;
    sheet.autofilter(0, 0, last, SHEET.len() as u16 - 1)?;
    sheet.set_column_hidden(column("rev"))?;
    book.save_to_buffer()
}

/// 按扩展名读取 CSV 或 Excel 清单。
pub fn read_plan_file(file: &Path) -> Result<Plan> {
    let mut by_color = 0;
    let cannot_read = |e: String| Error::Invalid(format!("无法读取清单 {}：{e}", file.display()));
    let extension = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let changes = if matches!(extension.as_str(), "xlsx" | "xlsm" | "xls" | "ods") {
        let mut book =
            calamine::open_workbook_auto(file).map_err(|e| cannot_read(e.to_string()))?;
        let range = book
            .worksheet_range_at(0)
            .ok_or_else(|| cannot_read("没有工作表".into()))?
            .map_err(|e| cannot_read(e.to_string()))?;
        let mut rows: Vec<Vec<String>> = range
            .rows()
            .map(|row| row.iter().map(cell_text).collect())
            .collect();
        let sheet = book.sheet_names().swap_remove(0);
        let styles = book
            .worksheet_style(&sheet)
            .map_err(|e| cannot_read(e.to_string()))?;
        let (top, left) = range.start().unwrap_or_default();
        by_color = fill_status_from_color(&mut rows, |row, column| {
            let style = styles.get((top + row as u32, left + column as u32))?;
            style.fill.as_ref()?.get_color()
        })?;
        let mut rows = rows.into_iter();
        let header = rows.next().unwrap_or_default();
        read_rows(
            &header,
            rows.enumerate().map(|(i, row)| (i as u64 + 2, row)),
        )?
    } else {
        let bytes = std::fs::read(file).map_err(|e| cannot_read(e.to_string()))?;
        let Ok(text) = String::from_utf8(bytes) else {
            return invalid("清单不是 UTF-8 编码，请在表格软件里另存为“CSV UTF-8”或 .xlsx");
        };
        read_plan_csv(&text)?
    };
    if changes.is_empty() {
        return invalid(
            "清单里没有填写任何改动。请在“新状态”（new_status）等列里填写，或在 .xlsx 清单的“新状态”格子里涂色：绿色为读过，蓝色为在读。存成 CSV 会丢失颜色",
        );
    }
    Ok(Plan { changes, by_color })
}

/// “新状态”没有文字但涂了色时，按颜色填上状态，返回认出的行数。
fn fill_status_from_color(
    rows: &mut [Vec<String>],
    color_at: impl Fn(usize, usize) -> Option<Color>,
) -> Result<usize> {
    let is_status = |name: &String| name == "新状态" || name == "new_status";
    let Some(column) = rows.first().and_then(|h| h.iter().position(is_status)) else {
        return Ok(0);
    };
    let mut count = 0;
    let mut unknown = Vec::new();
    for (i, row) in rows.iter_mut().enumerate().skip(1) {
        let Some(color) = color_at(i, column).filter(|_| row[column].is_empty()) else {
            continue;
        };
        match status_of_color(&color) {
            Some(Ok(status)) => {
                row[column] = status.label().into();
                count += 1;
            }
            Some(Err(())) => unknown.push((i + 1).to_string()),
            None => {}
        }
    }
    if !unknown.is_empty() {
        return invalid(format!(
            "第 {} 行的“新状态”涂了无法识别的颜色。绿色为读过，蓝色为在读；也可以直接填写文字",
            unknown.join("、")
        ));
    }
    Ok(count)
}

/// 白、灰、黑不算标记；绿和蓝之外的颜色不猜。
fn status_of_color(color: &Color) -> Option<std::result::Result<Status, ()>> {
    let [r, g, b] = [color.red, color.green, color.blue].map(f64::from);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 16.0 {
        return None;
    }
    let hue = 60.0
        * if max == r {
            ((g - b) / (max - min)).rem_euclid(6.0)
        } else if max == g {
            (b - r) / (max - min) + 2.0
        } else {
            (r - g) / (max - min) + 4.0
        };
    Some(match hue {
        75.0..170.0 => Ok(Status::Done),
        185.0..255.0 => Ok(Status::Doing),
        _ => Err(()),
    })
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::DateTime(_) | Data::DateTimeIso(_) => {
            cell.as_date().map(|d| d.to_string()).unwrap_or_default()
        }
        other => other.to_string().trim().to_string(),
    }
}

fn read_plan_csv(text: &str) -> Result<Vec<Change>> {
    let mut csv = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.trim_start_matches('\u{feff}').as_bytes());
    let header: Vec<String> = csv.headers()?.iter().map(str::to_string).collect();
    let mut rows = Vec::new();
    for row in csv.records() {
        let row = row?;
        let line = row.position().map_or(0, |p| p.line());
        rows.push((line, row.iter().map(str::to_string).collect()));
    }
    read_rows(&header, rows.into_iter())
}

/// 没有填写任何可改列的行会被忽略。
/// 任何一行有错就整体拒绝，避免只执行一半用户没检查过的清单。
fn read_rows(
    header: &[String],
    rows: impl Iterator<Item = (u64, Vec<String>)>,
) -> Result<Vec<Change>> {
    // 表头可以是内部名称，也可以是 Excel 清单里的中文。
    let columns: HashMap<&str, usize> = header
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

    let mut changes = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    for (line, row) in rows {
        let cell = |name: &str| {
            columns
                .get(name)
                .and_then(|i| row.get(*i))
                .map_or("", String::as_str)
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

fn parse_checkbox(text: &str) -> Result<bool> {
    match text.to_lowercase().as_str() {
        CHECKED | "✓" | "✔" | "√" | "x" | "1" | "true" | "是" => Ok(true),
        UNCHECKED | "0" | "false" | "否" => Ok(false),
        _ => invalid(format!("发广播“{text}”应为 ☑ 或 ☐")),
    }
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
