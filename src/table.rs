//! 读取用户填好的表格（CSV 或 Excel），以及各张表共用的写法。

use crate::error::{Error, Result, invalid};
use calamine::{Color, Data, DataType, Reader};
use rust_xlsxwriter::{DataValidation, Format, FormatAlign, Workbook, XlsxError};
use std::path::Path;

/// 勾选框用字符表示：Excel 自带的勾选框在 OnlyOffice 等软件里只会显示 TRUE 和 FALSE。
pub const UNCHECKED: &str = "☐";
pub const CHECKED: &str = "☑";

pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Row>,
}

pub struct Row {
    /// 在文件里的行号，用于报错。
    pub line: u64,
    pub cells: Vec<String>,
    /// 单元格底色，与 `cells` 对应；CSV 没有颜色。
    fills: Vec<Option<Color>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fill {
    /// 没有涂色，或只是白、灰、黑。
    None,
    Green,
    Blue,
    Other,
}

impl Table {
    pub fn read(file: &Path) -> Result<Self> {
        let cannot_read = |e: String| Error::Invalid(format!("无法读取 {}：{e}", file.display()));
        let extension = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_lowercase();
        if !matches!(extension.as_str(), "xlsx" | "xlsm" | "xls" | "ods") {
            let bytes = std::fs::read(file).map_err(|e| cannot_read(e.to_string()))?;
            let Ok(text) = String::from_utf8(bytes) else {
                return invalid("文件不是 UTF-8 编码，请在表格软件里另存为“CSV UTF-8”或 .xlsx");
            };
            return Self::from_csv(&text);
        }
        let mut book =
            calamine::open_workbook_auto(file).map_err(|e| cannot_read(e.to_string()))?;
        let Some(sheet) = book.sheet_names().into_iter().next() else {
            return Err(cannot_read("没有工作表".into()));
        };
        let range = book
            .worksheet_range(&sheet)
            .map_err(|e| cannot_read(e.to_string()))?;
        let styles = book
            .worksheet_style(&sheet)
            .map_err(|e| cannot_read(e.to_string()))?;
        let (top, left) = range.start().unwrap_or_default();
        let mut rows = range.rows().zip(top..).map(|(cells, row)| Row {
            line: u64::from(row) + 1,
            cells: cells.iter().map(cell_text).collect(),
            fills: (left..)
                .take(cells.len())
                .map(|column| styles.get((row, column))?.fill.as_ref()?.get_color())
                .collect(),
        });
        let header = rows.next().map(|r| r.cells).unwrap_or_default();
        Ok(Table {
            header,
            rows: rows.collect(),
        })
    }

    fn from_csv(text: &str) -> Result<Self> {
        // Windows 的换行会让行号数错。
        let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        // 有的表格软件用分号或制表符分隔。
        let first = text.lines().next().unwrap_or_default();
        let count = |mark: &u8| first.bytes().filter(|b| b == mark).count();
        let delimiter = b";\t,".iter().copied().max_by_key(count);
        let mut csv = csv::ReaderBuilder::new()
            .flexible(true)
            .delimiter(delimiter.unwrap_or(b','))
            .trim(csv::Trim::All)
            .from_reader(text.as_bytes());
        let header = csv.headers()?.iter().map(str::to_string).collect();
        let mut rows = Vec::new();
        for row in csv.records() {
            let row = row?;
            rows.push(Row {
                line: row.position().map_or(0, |p| p.line()),
                cells: row.iter().map(str::to_string).collect(),
                fills: Vec::new(),
            });
        }
        Ok(Table { header, rows })
    }

    /// 按表头找列，`names` 是同一列的几种写法。
    pub fn column(&self, names: &[&str]) -> Option<usize> {
        self.header.iter().position(|h| names.contains(&h.as_str()))
    }
}

impl Row {
    pub fn cell(&self, column: Option<usize>) -> &str {
        column
            .and_then(|i| self.cells.get(i))
            .map_or("", String::as_str)
    }

    pub fn fill(&self, column: usize) -> Fill {
        self.fills
            .get(column)
            .and_then(Option::as_ref)
            .map_or(Fill::None, classify)
    }
}

fn classify(color: &Color) -> Fill {
    let [r, g, b] = [color.red, color.green, color.blue].map(f64::from);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 16.0 {
        return Fill::None;
    }
    let hue = 60.0
        * if max == r {
            ((g - b) / (max - min)).rem_euclid(6.0)
        } else if max == g {
            (b - r) / (max - min) + 2.0
        } else {
            (r - g) / (max - min) + 4.0
        };
    match hue {
        75.0..170.0 => Fill::Green,
        185.0..255.0 => Fill::Blue,
        _ => Fill::Other,
    }
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::DateTime(_) | Data::DateTimeIso(_) => {
            cell.as_date().map(|d| d.to_string()).unwrap_or_default()
        }
        other => other.to_string().trim().to_string(),
    }
}

pub fn parse_checkbox(text: &str) -> Result<bool> {
    match text.to_lowercase().as_str() {
        CHECKED | "✓" | "✔" | "√" | "x" | "1" | "true" | "是" => Ok(true),
        UNCHECKED | "0" | "false" | "否" => Ok(false),
        _ => invalid(format!("“{text}”应为 {CHECKED} 或 {UNCHECKED}")),
    }
}

/// 只供查看的表格，格式由扩展名决定。`columns` 是列名和 Excel 里的列宽。
pub fn write_report(
    extension: &str,
    columns: &[(&str, f64)],
    rows: &[Vec<String>],
) -> Result<Vec<u8>> {
    match extension {
        "xlsx" => report_xlsx(columns, rows).map_err(xlsx_error),
        "csv" => csv_bytes(columns.iter().map(|c| c.0), rows),
        _ => invalid("表格要以 .xlsx 或 .csv 结尾"),
    }
}

fn report_xlsx(
    columns: &[(&str, f64)],
    rows: &[Vec<String>],
) -> std::result::Result<Vec<u8>, XlsxError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    let head = Format::new().set_bold().set_background_color("E8E4DA");
    let text = Format::new()
        .set_num_format("@")
        .set_align(FormatAlign::Top)
        .set_text_wrap();
    for (column, (name, width)) in (0..).zip(columns) {
        sheet.set_column_width(column, *width)?;
        sheet.write_string_with_format(0, column, *name, &head)?;
        for (row, cells) in (1..).zip(rows) {
            let cell = &cells[usize::from(column)];
            match cell.parse::<u32>() {
                // 数字按数字存，才能正确排序。
                Ok(number) if number.to_string() == *cell => {
                    sheet.write_number(row, column, number)?
                }
                _ => sheet.write_string_with_format(row, column, cell, &text)?,
            };
        }
    }
    sheet.set_freeze_panes(1, 0)?;
    if let Some(last) = columns.len().checked_sub(1) {
        sheet.autofilter(0, 0, rows.len() as u32, last as u16)?;
    }
    book.save_to_buffer()
}

pub fn csv_bytes<'a>(
    header: impl Iterator<Item = &'a str>,
    rows: impl IntoIterator<Item = impl IntoIterator<Item = impl AsRef<[u8]>>>,
) -> Result<Vec<u8>> {
    let mut csv = csv::Writer::from_writer(Vec::new());
    csv.write_record(header)?;
    for row in rows {
        csv.write_record(row)?;
    }
    // 开头的 BOM 让 Excel 按 UTF-8 打开。
    let mut bytes = "\u{feff}".as_bytes().to_vec();
    bytes.extend(csv.into_inner().map_err(|e| Error::Io(e.into_error()))?);
    Ok(bytes)
}

/// 下拉框。
pub fn choices(list: &[&str], message: &str) -> std::result::Result<DataValidation, XlsxError> {
    DataValidation::new()
        .allow_list_strings(list)?
        .set_error_title("无法识别")?
        .set_error_message(message)
}

pub fn xlsx_error(e: XlsxError) -> Error {
    Error::Io(std::io::Error::other(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_from_other_programs_are_read_the_same() {
        for text in [
            "id,note\n1,甲\n2,\"a,b\"\n",
            "\u{feff}id;note\r\n1;甲\r\n2;a,b\r\n",
            "id\tnote\r\n1\t甲\r\n2\ta,b\r\n",
        ] {
            let table = Table::from_csv(text).unwrap();
            let lines: Vec<_> = table.rows.iter().map(|r| r.line).collect();
            assert_eq!((table.header.len(), lines), (2, vec![2, 3]), "{text:?}");
            assert_eq!(table.rows[1].cells, ["2", "a,b"]);
        }
    }
}
