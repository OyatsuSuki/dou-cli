//! 标签表：把候选标签交给用户勾选，再读回批准的结果。

use crate::error::{Result, invalid};
use crate::model::{Record, parse_tags};
use crate::table::{CHECKED, Fill, Table, UNCHECKED, choices, parse_checkbox, xlsx_error};
use crate::tagging::{Details, Group, Tag, suggest};
use rust_xlsxwriter::{ConditionalFormatFormula, Format, FormatAlign, Workbook, XlsxError};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// 一行候选。
#[derive(Debug, Serialize)]
pub struct Candidate {
    #[serde(flatten)]
    pub tag: Tag,
    pub approved: bool,
    pub note: String,
    /// 按规则大约适用几条记录。
    pub count: usize,
    pub examples: Vec<String>,
}

/// 其他用户的一个常用标签在这批作品里的使用情况。
#[derive(Debug, Serialize)]
pub struct CommonTag {
    pub tag: String,
    pub count: usize,
    pub examples: Vec<String>,
}

const EXAMPLES: usize = 3;
const COLUMNS: [(&str, f64); 8] = [
    ("批准", 7.0),
    ("标签", 18.0),
    ("类别", 9.0),
    ("约几条", 8.0),
    ("举例", 48.0),
    ("合并的写法", 40.0),
    ("说明", 36.0),
    ("原名", 12.0),
];

pub fn common_tags(records: &[Record], details: &HashMap<String, Details>) -> Vec<CommonTag> {
    let mut found: BTreeMap<&str, (usize, Vec<String>)> = BTreeMap::new();
    for record in records {
        let Some(details) = details.get(&record.id) else {
            continue;
        };
        for tag in &details.common_tags {
            let (count, examples) = found.entry(tag).or_default();
            *count += 1;
            if examples.len() < EXAMPLES {
                examples.push(record.title.clone());
            }
        }
    }
    let mut tags: Vec<_> = found
        .into_iter()
        .map(|(tag, (count, examples))| CommonTag {
            tag: tag.into(),
            count,
            examples,
        })
        .collect();
    tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
    tags
}

/// 候选：先是已批准的和用户在豆瓣上已有的标签，再是 `proposed` 里适用够多作品的新标签。
/// 返回候选，以及因适用太少而没有列入的标签名。
pub fn candidates(
    approved: &[Tag],
    proposed: Vec<(Tag, String)>,
    records: &[Record],
    details: &HashMap<String, Details>,
    min_count: usize,
) -> Result<(Vec<Candidate>, Vec<String>)> {
    let empty = Details::default();
    let candidate = |tag: Tag, approved: bool, note: String| {
        let titles: Vec<_> = records
            .iter()
            .filter(|r| {
                r.state.tags.contains(&tag.name)
                    || !suggest(
                        std::slice::from_ref(&tag),
                        r,
                        details.get(&r.id).unwrap_or(&empty),
                    )
                    .is_empty()
            })
            .map(|r| r.title.clone())
            .collect();
        Candidate {
            tag,
            approved,
            note,
            count: titles.len(),
            examples: titles.into_iter().take(EXAMPLES).collect(),
        }
    };

    let mut rows: Vec<Candidate> = approved
        .iter()
        .map(|t| candidate(t.clone(), true, "已批准".into()))
        .collect();
    let known = |rows: &[Candidate], name: &str| rows.iter().any(|r| r.tag.is_called(name));
    for name in records.iter().flat_map(|r| &r.state.tags) {
        if !known(&rows, name) {
            let tag = Tag::new(name, Group::Subject, "")?;
            rows.push(candidate(tag, true, "你在豆瓣上已有的标签".into()));
        }
    }
    let mut too_few = Vec::new();
    let mut new = Vec::new();
    for (tag, note) in proposed {
        if known(&rows, &tag.name) || known(&new, &tag.name) {
            continue;
        }
        let row = candidate(tag, false, note);
        if row.count < min_count {
            too_few.push(row.tag.name);
        } else {
            new.push(row);
        }
    }
    let order = |g: Group| Group::ALL.iter().position(|x| *x == g);
    new.sort_by(|a, b| {
        order(a.tag.group)
            .cmp(&order(b.tag.group))
            .then(b.count.cmp(&a.count))
    });
    rows.extend(new);
    Ok((rows, too_few))
}

/// 读取整理好的候选：`name`、`group`、`aliases`（用 `|` 分隔）、`note`。
pub fn read_proposal(file: &Path) -> Result<Vec<(Tag, String)>> {
    let table = Table::read(file)?;
    let [name, group, aliases, note] =
        ["name", "group", "aliases", "note"].map(|c| table.column(&[c]));
    if name.is_none() || group.is_none() {
        return invalid("候选文件需要 name 和 group 列");
    }
    let mut tags = Vec::new();
    for row in &table.rows {
        let tag = Group::parse(row.cell(group))
            .and_then(|g| Tag::new(row.cell(name), g, row.cell(aliases)));
        match tag {
            Ok(tag) => tags.push((tag, row.cell(note).to_string())),
            Err(e) => return invalid(format!("第 {} 行：{e}", row.line)),
        }
    }
    Ok(tags)
}

pub fn write_xlsx(rows: &[Candidate]) -> Result<Vec<u8>> {
    build(rows).map_err(xlsx_error)
}

fn build(rows: &[Candidate]) -> std::result::Result<Vec<u8>, XlsxError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet().set_name("标签表")?;
    let text = Format::new()
        .set_num_format("@")
        .set_align(FormatAlign::Top)
        .set_text_wrap();
    let checkbox = text
        .clone()
        .set_align(FormatAlign::Center)
        .set_font_size(14);
    let head = Format::new().set_bold().set_background_color("E8E4DA");
    let head_editable = Format::new().set_bold().set_background_color("F6D98B");
    for (i, (label, width)) in COLUMNS.iter().enumerate() {
        let editable = matches!(*label, "批准" | "标签" | "类别");
        let head = if editable { &head_editable } else { &head };
        sheet.set_column_width(i as u16, *width)?;
        sheet.write_string_with_format(0, i as u16, *label, head)?;
    }
    for (row, c) in (1..).zip(rows) {
        let mark = if c.approved { CHECKED } else { UNCHECKED };
        sheet.write_string_with_format(row, 0, mark, &checkbox)?;
        let cells = [
            (1, c.tag.name.clone()),
            (2, c.tag.group.label().into()),
            (4, c.examples.join("；")),
            (5, c.tag.aliases.join(" | ")),
            (6, c.note.clone()),
            (7, c.tag.name.clone()),
        ];
        for (column, value) in cells {
            sheet.write_string_with_format(row, column, value, &text)?;
        }
        sheet.write_number(row, 3, c.count as f64)?;
    }
    let last = (rows.len() as u32).max(1);
    let boxes = choices(&[CHECKED, UNCHECKED], "请选 ☑ 或 ☐")?;
    sheet.add_data_validation(1, 0, last, 0, &boxes)?;
    let groups = choices(&Group::ALL.map(Group::label), "请从下拉框里选择")?;
    sheet.add_data_validation(1, 2, last, 2, &groups)?;
    let rule = ConditionalFormatFormula::new()
        .set_rule(format!("=$A2=\"{CHECKED}\"").as_str())
        .set_format(Format::new().set_background_color("CFE8CF"));
    sheet.add_conditional_format(1, 0, last, 6, &rule)?;
    sheet.set_freeze_panes(1, 2)?;
    sheet.autofilter(0, 0, last, 6)?;
    sheet.set_column_hidden(7)?;
    book.save_to_buffer()
}

/// 读回用户勾选的标签表，得到新的标签表。表里没有列出的旧标签保持不变。
pub fn read_approved(file: &Path, approved: &[Tag]) -> Result<Vec<Tag>> {
    let table = Table::read(file)?;
    let [check, name, group, aliases, original] =
        ["批准", "标签", "类别", "合并的写法", "原名"].map(|c| table.column(&[c]));
    let (Some(check), Some(_), Some(_)) = (check, name, group) else {
        return invalid("这不是标签表：缺少“批准”“标签”或“类别”列");
    };
    let listed = |tag: &Tag| table.rows.iter().any(|r| r.cell(original) == tag.name);
    let mut tags: Vec<Tag> = approved.iter().filter(|t| !listed(t)).cloned().collect();
    let mut errors = Vec::new();
    for row in &table.rows {
        let text = row.cell(Some(check));
        // ☐ 是预先放好的，所以涂成绿色也算批准。
        let checked = match row.fill(check) {
            Fill::Green => Ok(true),
            _ if text.is_empty() => Ok(false),
            _ => parse_checkbox(text),
        };
        let tag = checked.and_then(|checked| {
            if !checked {
                return Ok(None);
            }
            let group = Group::parse(row.cell(group))?;
            let mut tag = Tag::new(row.cell(name), group, row.cell(aliases))?;
            tag.add_alias(row.cell(original));
            Ok(Some(tag))
        });
        match tag {
            Ok(None) => {}
            Ok(Some(tag)) => match tags.iter_mut().find(|t| t.name == tag.name) {
                // 用户把两行改成同一个名字，就是要合并。
                Some(same) => tag.aliases.iter().for_each(|a| same.add_alias(a)),
                None => tags.push(tag),
            },
            Err(e) => errors.push(format!("第 {} 行：{e}", row.line)),
        }
    }
    if !errors.is_empty() {
        return invalid(errors.join("\n"));
    }
    Ok(tags)
}

/// agent 为一个作品选定的标签；`unsure` 不为空时请用户核对。
pub struct Pick {
    pub tags: Vec<String>,
    pub unsure: String,
}

/// 读取归类结果：`id`、`tags`、`unsure`。
pub fn read_picks(file: &Path) -> Result<HashMap<String, Pick>> {
    let table = Table::read(file)?;
    let [id, tags, unsure] = ["id", "tags", "unsure"].map(|c| table.column(&[c]));
    if id.is_none() || tags.is_none() {
        return invalid("归类结果需要 id 和 tags 列");
    }
    Ok(table
        .rows
        .iter()
        .map(|row| {
            let pick = Pick {
                tags: parse_tags(row.cell(tags)),
                unsure: row.cell(unsure).into(),
            };
            (row.cell(id).to_string(), pick)
        })
        .collect())
}
