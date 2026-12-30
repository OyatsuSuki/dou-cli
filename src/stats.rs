//! 对本地记录计数。

use crate::error::{Result, invalid};
use crate::model::Record;
use crate::tagging::{Details, Group, Tag};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dimension {
    Status,
    Year,
    Month,
    Rating,
    Author,
    Press,
    Tag,
    PubYear,
    CommonTag,
}

impl Dimension {
    pub const NAMES: [&str; 9] = [
        "status",
        "year",
        "month",
        "rating",
        "author",
        "press",
        "tag",
        "pub-year",
        "common-tag",
    ];

    /// 不指定维度时显示的概览。
    pub const OVERVIEW: [Dimension; 6] = [
        Dimension::Status,
        Dimension::Year,
        Dimension::Rating,
        Dimension::Author,
        Dimension::Press,
        Dimension::Tag,
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn label(self) -> &'static str {
        [
            "状态",
            "年份",
            "月份",
            "评分",
            "作者",
            "出版社",
            "标签",
            "出版年份",
            "常用标签",
        ][self as usize]
    }

    pub fn parse(name: &str) -> Result<Self> {
        use Dimension::*;
        [
            Status, Year, Month, Rating, Author, Press, Tag, PubYear, CommonTag,
        ]
        .into_iter()
        .find(|d| d.name() == name)
        .map_or_else(
            || {
                invalid(format!(
                    "无法按“{name}”统计，可用：{}",
                    Self::NAMES.join("、")
                ))
            },
            Ok,
        )
    }

    /// 年月、评分有自己的顺序，其余按数量排。
    fn is_ordered(self) -> bool {
        matches!(
            self,
            Dimension::Year | Dimension::Month | Dimension::Rating | Dimension::PubYear
        )
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Count {
    pub name: String,
    pub books: usize,
}

/// 一本书可以属于几个作者或标签，每个各计一次。空值归为“无”。
pub fn count(
    records: &[Record],
    by: Dimension,
    tags: &[Tag],
    details: &HashMap<String, Details>,
) -> Vec<Count> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for record in records {
        let mut names = names(record, by, tags, details);
        names.retain(|n| !n.is_empty());
        if names.is_empty() {
            names.insert("无".into());
        }
        for name in names {
            *counts.entry(name).or_default() += 1;
        }
    }
    let mut counts: Vec<Count> = counts
        .into_iter()
        .map(|(name, books)| Count { name, books })
        .collect();
    if by.is_ordered() {
        counts.reverse();
    } else {
        counts.sort_by_key(|c| std::cmp::Reverse(c.books));
    }
    counts
}

fn names(
    record: &Record,
    by: Dimension,
    tags: &[Tag],
    details: &HashMap<String, Details>,
) -> BTreeSet<String> {
    let date = record.read_date.as_deref().or(record.marked_at.as_deref());
    let prefix = |n: usize| {
        date.and_then(|d| d.get(..n))
            .unwrap_or_default()
            .to_string()
    };
    let one = |name: String| BTreeSet::from([name]);
    match by {
        Dimension::Status => one(record.state.status.label().into()),
        Dimension::Year => one(prefix(4)),
        Dimension::Month => one(prefix(7)),
        Dimension::Rating => one(record
            .state
            .rating
            .map(|r| format!("{r} 星"))
            .unwrap_or_default()),
        Dimension::Author => record.authors.iter().map(|a| author(a, tags)).collect(),
        Dimension::Press => record.press.iter().map(|p| p.trim().to_string()).collect(),
        Dimension::Tag => record.state.tags.iter().cloned().collect(),
        Dimension::CommonTag => (details.get(&record.id))
            .map(|d| d.common_tags.iter().cloned().collect())
            .unwrap_or_default(),
        Dimension::PubYear => one(record
            .pubdate
            .get(..4)
            .filter(|y| y.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or_default()
            .into()),
    }
}

/// 豆瓣上同一位作者有多种写法。标签表里有的人用标签名，其余去掉国籍和职责。
fn author(name: &str, tags: &[Tag]) -> String {
    let person = tags
        .iter()
        .find(|t| t.group == Group::Person && t.is_mentioned_in(name));
    if let Some(tag) = person {
        return tag.name.clone();
    }
    let name = name.trim();
    let closing = [
        ('[', ']'),
        ('［', '］'),
        ('【', '】'),
        ('(', ')'),
        ('（', '）'),
        ('〔', '〕'),
    ];
    let bare = closing
        .iter()
        .find_map(|(open, close)| name.strip_prefix(*open)?.split_once(*close))
        .map_or(name, |(_, rest)| rest.trim());
    let role = [" 著", " 编", " 主编", " 编著", " 译"];
    let bare = role
        .iter()
        .find_map(|r| bare.strip_suffix(r))
        .unwrap_or(bare);
    if bare.is_empty() { name } else { bare.trim() }.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_author_are_counted_together() {
        for name in [
            "[德]谢林",
            "[德] 谢林",
            "（德）谢林",
            "【德】谢林 著",
            "谢林",
        ] {
            assert_eq!(author(name, &[]), "谢林");
        }
        assert_eq!(author("Dieter Henrich", &[]), "Dieter Henrich");
        assert_eq!(author("[佚名]", &[]), "[佚名]");
        let table = [Tag::new("谢林", Group::Person, "Schelling").unwrap()];
        assert_eq!(author("F. W. J. Schelling", &table), "谢林");
    }
}
