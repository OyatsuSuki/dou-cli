use crate::apply::{Change, Target};
use crate::error::{Error, Result, invalid};
use crate::model::{NO_RECORD, Patch, Record, Status, Work, WorkKind, parse_read_date, parse_tags};
use crate::table::{CHECKED, Fill, Table, UNCHECKED, choices, parse_checkbox, xlsx_error};
use rust_xlsxwriter::{ConditionalFormatFormula, Format, FormatAlign, Workbook, XlsxError};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const EDITABLE: [&str; 6] = [
    "new_status",
    "new_rating",
    "new_comment",
    "new_tags",
    "read_date",
    "broadcast",
];
/// 清单的列：内部名称、Excel 表头、宽度。可改列紧跟在书的基本信息后面，方便填写。
const COLUMNS: [(&str, &str, f64); 22] = [
    ("query", "查找的内容", 24.0),
    ("title", "书名", 38.0),
    ("authors", "作者", 20.0),
    ("translators", "译者", 14.0),
    ("press", "出版社", 18.0),
    ("marked_at", "标记日期", 12.0),
    ("new_status", "新状态", 10.0),
    ("new_rating", "新评分", 8.0),
    ("new_comment", "新短评", 32.0),
    ("new_tags", "新标签", 18.0),
    ("read_date", "读过日期", 12.0),
    ("broadcast", "发广播", 8.0),
    ("note", "说明", 44.0),
    ("status", "现状态", 8.0),
    ("rating", "现评分", 8.0),
    ("comment", "现短评", 28.0),
    ("tags", "现标签", 16.0),
    ("current_read_date", "现读过日期", 12.0),
    ("private", "仅自己可见", 11.0),
    ("pubdate", "出版时间", 12.0),
    ("id", "ID", 11.0),
    ("rev", "版本标记", 20.0),
];
/// 只在用得上时出现的列。
const OPTIONAL: [&str; 3] = ["query", "translators", "note"];

/// 从文件读出的修改清单。
pub struct Plan {
    pub changes: Vec<Change>,
    /// 有多少行的状态是按单元格颜色认出来的。
    pub by_color: usize,
}

/// 说明以它开头的行会突出显示。
pub const UNSURE: &str = "待核对";

/// 填在可改列里表示清空。
const CLEAR: &str = "-";

/// 清单里的一行：列名和内容。
pub type Cells = HashMap<&'static str, String>;

/// 一条已有记录的现状。
pub fn record_cells(r: &Record) -> Cells {
    let mut cells = work_cells(&r.work());
    let day = |t: &String| t.chars().take(10).collect();
    let rating = r.state.rating.map(|v| v.to_string());
    cells.extend([
        (
            "marked_at",
            r.marked_at.as_ref().map(day).unwrap_or_default(),
        ),
        ("status", r.state.status.label().into()),
        ("rating", rating.unwrap_or_default()),
        ("comment", r.state.comment.clone()),
        ("tags", r.state.tags.join(" ")),
        ("private", if r.state.private { "是" } else { "" }.into()),
        ("current_read_date", r.read_date.clone().unwrap_or_default()),
        ("rev", r.state.rev()),
    ]);
    cells
}

/// 一个还没有记录的作品。
pub fn work_cells(w: &Work) -> Cells {
    let title = match w.subtitle.as_str() {
        "" => w.title.clone(),
        subtitle => format!("{} : {subtitle}", w.title),
    };
    HashMap::from([
        ("id", w.id.clone()),
        ("title", title),
        ("authors", w.authors.join(" / ")),
        ("translators", w.translators.join(" / ")),
        ("press", w.press.join(" / ")),
        ("pubdate", w.pubdate.clone()),
        ("rev", NO_RECORD.into()),
    ])
}

fn columns(rows: &[Cells]) -> Vec<(&'static str, &'static str, f64)> {
    let used = |name: &str| {
        rows.iter()
            .any(|r| r.get(name).is_some_and(|v| !v.is_empty()))
    };
    let mut columns = COLUMNS.to_vec();
    columns.retain(|(name, _, _)| !OPTIONAL.contains(name) || used(name));
    columns
}

fn value<'a>(row: &'a Cells, column: &str) -> &'a str {
    row.get(column).map_or("", String::as_str)
}

pub fn write_csv(rows: &[Cells]) -> Result<Vec<u8>> {
    let columns = columns(rows);
    let mut csv = csv::Writer::from_writer(Vec::new());
    csv.write_record(columns.iter().map(|c| c.0))?;
    for row in rows {
        csv.write_record(columns.iter().map(|c| value(row, c.0)))?;
    }
    // 开头的 BOM 让 Excel 按 UTF-8 打开。
    let mut bytes = "\u{feff}".as_bytes().to_vec();
    bytes.extend(csv.into_inner().map_err(|e| Error::Io(e.into_error()))?);
    Ok(bytes)
}

/// Excel 清单：状态和评分用下拉框，选好状态后整行变色。
/// `broadcast` 决定“发广播”一开始是否勾选。
pub fn write_xlsx(rows: &[Cells], broadcast: bool) -> Result<Vec<u8>> {
    build_sheet(rows, broadcast).map_err(xlsx_error)
}

fn build_sheet(rows: &[Cells], broadcast: bool) -> std::result::Result<Vec<u8>, XlsxError> {
    let columns = columns(rows);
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
    let find = |name: &str| columns.iter().position(|c| c.0 == name).map(|i| i as u16);
    let column = |name: &str| find(name).unwrap_or(0);

    for (i, (name, label, width)) in (0..).zip(&columns) {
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
    let mark = if broadcast { CHECKED } else { UNCHECKED };
    for (line, row) in (1..).zip(rows) {
        for (i, (name, _, _)) in (0..).zip(&columns) {
            if *name == "broadcast" {
                sheet.write_string_with_format(line, i, mark, &checkbox)?;
            } else {
                sheet.write_string_with_format(line, i, value(row, name), &wrap)?;
            }
        }
    }

    let last = (rows.len() as u32).max(1);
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

    if let Some(note) = find("note") {
        let letter = char::from(b'A' + note as u8);
        let rule = ConditionalFormatFormula::new()
            .set_rule(format!("=LEFT(${letter}2,3)=\"{UNSURE}\"").as_str())
            .set_format(Format::new().set_background_color("FBD9A5"));
        // 查找结果要填的是状态，归类结果要核对的是标签。
        let to_fill = if find("query").is_some() {
            status
        } else {
            column("new_tags")
        };
        for column in [to_fill, note] {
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
    sheet.set_freeze_panes(1, column("title") + 1)?;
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
            let known = COLUMNS.iter().find(|(_, label, _)| label == name);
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
