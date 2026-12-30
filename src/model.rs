use crate::error::{Result, invalid};
use serde::{Deserialize, Serialize};

/// 豆瓣图书短评的长度上限。
pub const MAX_COMMENT_CHARS: usize = 350;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkKind {
    Book,
}

impl WorkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkKind::Book => "book",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Wish,
    Doing,
    Done,
}

impl Status {
    pub const ALL: [Status; 3] = [Status::Wish, Status::Doing, Status::Done];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Wish => "wish",
            Status::Doing => "doing",
            Status::Done => "done",
        }
    }

    /// 豆瓣接口使用的名称。
    pub fn douban_name(self) -> &'static str {
        match self {
            Status::Wish => "mark",
            Status::Doing => "doing",
            Status::Done => "done",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Wish => "想读",
            Status::Doing => "在读",
            Status::Done => "读过",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "wish" | "mark" | "想读" => Ok(Status::Wish),
            "doing" | "do" | "在读" => Ok(Status::Doing),
            "done" | "collect" | "读过" => Ok(Status::Done),
            other => invalid(format!(
                "无法识别状态“{other}”，请用 wish、doing、done 或 想读、在读、读过"
            )),
        }
    }
}

/// 记录中用户可以修改的部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditState {
    pub status: Status,
    pub rating: Option<u8>,
    pub comment: String,
    pub tags: Vec<String>,
    pub private: bool,
}

impl EditState {
    /// 版本标记。标签顺序和首尾空白不影响结果。
    /// 以字母开头，避免电子表格软件把它当成数字改写。
    pub fn rev(&self) -> String {
        let mut tags = self.tags.clone();
        tags.sort();
        let text = format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
            self.status.as_str(),
            self.rating.unwrap_or(0),
            normalize_comment(&self.comment),
            tags.join("\u{1e}"),
            self.private
        );
        // FNV-1a：需要跨版本稳定，标准库的哈希不保证这一点。
        let hash = text.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        format!("r{hash:016x}")
    }

    pub fn same_as(&self, other: &EditState) -> bool {
        self.rev() == other.rev()
    }
}

pub fn normalize_comment(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub kind: WorkKind,
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub press: Vec<String>,
    pub pubdate: String,
    #[serde(flatten)]
    pub state: EditState,
    pub marked_at: Option<String>,
    /// 只存在本地的读过日期。
    pub read_date: Option<String>,
}

/// 对记录的部分修改。外层 `None` 表示不改。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Patch {
    pub status: Option<Status>,
    pub rating: Option<Option<u8>>,
    pub comment: Option<String>,
    pub tags: Option<Vec<String>>,
    pub private: Option<bool>,
}

impl Patch {
    pub fn is_empty(&self) -> bool {
        *self == Patch::default()
    }

    pub fn apply(&self, before: Option<&EditState>) -> Result<EditState> {
        let Some(status) = self.status.or(before.map(|b| b.status)) else {
            return invalid("豆瓣上还没有这本书的记录，请同时指定状态");
        };
        if status == Status::Wish && matches!(self.rating, Some(Some(_))) {
            return invalid("“想读”状态不能评分");
        }
        let rating = match status {
            Status::Wish => None,
            _ => self.rating.unwrap_or(before.and_then(|b| b.rating)),
        };
        if rating.is_some_and(|r| !(1..=5).contains(&r)) {
            return invalid("评分必须是 1 到 5 的整数");
        }
        let comment = self
            .comment
            .as_deref()
            .or(before.map(|b| b.comment.as_str()))
            .map(normalize_comment)
            .unwrap_or_default();
        if self.comment.is_some() {
            check_comment_length(&comment)?;
        }
        Ok(EditState {
            status,
            rating,
            comment,
            tags: self
                .tags
                .clone()
                .or(before.map(|b| b.tags.clone()))
                .unwrap_or_default(),
            private: self.private.or(before.map(|b| b.private)).unwrap_or(false),
        })
    }
}

/// 按豆瓣的算法计数：半角字符算半个字。
pub fn check_comment_length(comment: &str) -> Result<()> {
    let half_widths: usize = comment
        .encode_utf16()
        .map(|unit| if (27..=126).contains(&unit) { 1 } else { 2 })
        .sum();
    let length = half_widths.div_ceil(2);
    if length > MAX_COMMENT_CHARS {
        return invalid(format!(
            "短评有 {length} 字，超过 {MAX_COMMENT_CHARS} 字上限"
        ));
    }
    Ok(())
}

/// 豆瓣的标签内部不能有空白和标点。
pub fn parse_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、')) {
        if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    }
    tags
}

/// 接受 `2019`、`2019-05`、`2019-05-03`，分隔符也可以是 `/`（电子表格常会改写）。
pub fn parse_read_date(text: &str) -> Result<String> {
    let bad = || {
        invalid(format!(
            "无法识别日期“{text}”，请用 2019、2019-05 或 2019-05-03；表格软件可能改写了日期，可把这一列设为文本格式"
        ))
    };
    let parts: Vec<&str> = text.trim().split(['-', '/']).collect();
    let numbers: Option<Vec<u32>> = parts.iter().map(|p| p.parse().ok()).collect();
    let Some(numbers) = numbers else { return bad() };
    let (year, month, day) = match numbers[..] {
        [y] => (y, 1, 1),
        [y, m] => (y, m, 1),
        [y, m, d] => (y, m, d),
        _ => return bad(),
    };
    let date = (1900..=9999)
        .contains(&year)
        .then(|| chrono::NaiveDate::from_ymd_opt(year as i32, month, day))
        .flatten();
    let Some(date) = date else { return bad() };
    if date > chrono::Local::now().date_naive() {
        return invalid(format!("读过日期“{text}”在未来"));
    }
    Ok(match numbers.len() {
        1 => format!("{year}"),
        2 => format!("{year}-{month:02}"),
        _ => format!("{year}-{month:02}-{day:02}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wish() -> EditState {
        EditState {
            status: Status::Wish,
            rating: None,
            comment: "朋友推荐".into(),
            tags: vec!["经济".into(), "历史".into()],
            private: true,
        }
    }

    #[test]
    fn patch_changes_only_what_it_names() {
        let patch = Patch {
            status: Some(Status::Done),
            ..Patch::default()
        };
        let after = patch.apply(Some(&wish())).unwrap();
        assert_eq!(
            after,
            EditState {
                status: Status::Done,
                ..wish()
            }
        );
    }

    #[test]
    fn patch_can_clear_fields() {
        let before = EditState {
            status: Status::Done,
            rating: Some(4),
            ..wish()
        };
        let patch = Patch {
            rating: Some(None),
            comment: Some(String::new()),
            tags: Some(vec![]),
            ..Patch::default()
        };
        let after = patch.apply(Some(&before)).unwrap();
        assert_eq!(
            (after.rating, after.comment.as_str(), after.tags.len()),
            (None, "", 0)
        );
        assert!(after.private);
    }

    #[test]
    fn invalid_patches_are_rejected() {
        let rate = |r| Patch {
            rating: Some(Some(r)),
            ..Patch::default()
        };
        let done = EditState {
            status: Status::Done,
            ..wish()
        };
        assert!(rate(5).apply(Some(&wish())).is_err());
        assert!(rate(6).apply(Some(&done)).is_err());
        assert!(rate(5).apply(None).is_err());
        assert!(rate(5).apply(Some(&done)).is_ok());
        let comment = |n| Patch {
            comment: Some("字".repeat(n)),
            ..Patch::default()
        };
        assert!(comment(350).apply(Some(&done)).is_ok());
        assert!(comment(351).apply(Some(&done)).is_err());
        let ascii = Patch {
            comment: Some("a".repeat(700)),
            ..Patch::default()
        };
        assert!(ascii.apply(Some(&done)).is_ok());
    }

    #[test]
    fn rev_ignores_tag_order_but_not_content() {
        let mut reordered = wish();
        reordered.tags.reverse();
        assert_eq!(wish().rev(), reordered.rev());
        let changed = EditState {
            private: false,
            ..wish()
        };
        assert_ne!(wish().rev(), changed.rev());
    }

    #[test]
    fn read_dates_accept_partial_and_slashes() {
        assert_eq!(parse_read_date("2019").unwrap(), "2019");
        assert_eq!(parse_read_date("2019/5").unwrap(), "2019-05");
        assert_eq!(parse_read_date("2019/5/3").unwrap(), "2019-05-03");
        for bad in ["2019-02-30", "去年", "9998", "2019-1-1-1"] {
            assert!(parse_read_date(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tags_split_on_common_separators() {
        assert_eq!(
            parse_tags("经济，历史 经济、小说"),
            ["经济", "历史", "小说"]
        );
    }
}
