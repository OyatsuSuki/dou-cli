//! 对本地记录计数。

use crate::error::{Result, invalid};
use crate::model::{Record, WorkKind};
use crate::tagging::{Details, Group, Tag};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dimension {
    Kind,
    Status,
    Year,
    Month,
    Rating,
    Creator,
    Actor,
    Publisher,
    Genre,
    Tag,
    PubYear,
    CommonTag,
}

impl Dimension {
    const ALL: [Dimension; 12] = [
        Dimension::Kind,
        Dimension::Status,
        Dimension::Year,
        Dimension::Month,
        Dimension::Rating,
        Dimension::Creator,
        Dimension::Actor,
        Dimension::Publisher,
        Dimension::Genre,
        Dimension::Tag,
        Dimension::PubYear,
        Dimension::CommonTag,
    ];

    pub const NAMES: [&str; 12] = [
        "kind",
        "status",
        "year",
        "month",
        "rating",
        "creator",
        "actor",
        "publisher",
        "genre",
        "tag",
        "pub-year",
        "common-tag",
    ];

    /// 不指定维度时显示的概览。
    pub const OVERVIEW: [Dimension; 9] = [
        Dimension::Kind,
        Dimension::Status,
        Dimension::Year,
        Dimension::Rating,
        Dimension::Creator,
        Dimension::Actor,
        Dimension::Publisher,
        Dimension::Genre,
        Dimension::Tag,
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn label(self) -> &'static str {
        [
            "类型",
            "状态",
            "年份",
            "月份",
            "评分",
            "创作者",
            "演员",
            "出版方",
            "题材",
            "标签",
            "出版年份",
            "常用标签",
        ][self as usize]
    }

    pub fn parse(name: &str) -> Result<Self> {
        Self::ALL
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

    /// 图书没有演员、影视没有出版方，不该算进“无”里。
    fn applies_to(self, kind: WorkKind) -> bool {
        let is_film = matches!(kind, WorkKind::Movie | WorkKind::Tv);
        match self {
            Dimension::Actor => is_film,
            Dimension::Publisher => !is_film,
            Dimension::Genre => kind != WorkKind::Book,
            _ => true,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Count {
    pub name: String,
    pub count: usize,
}

/// 空值的名称。
pub const NONE: &str = "无";

/// 一个作品可以属于几个创作者或标签，每个各计一次。空值归为“无”。
pub fn count(
    records: &[Record],
    by: Dimension,
    tags: &[Tag],
    details: &HashMap<String, Details>,
) -> Vec<Count> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for record in records.iter().filter(|r| by.applies_to(r.kind)) {
        let mut names = names(record, by, tags, details);
        names.retain(|n| !n.is_empty());
        if names.is_empty() {
            names.insert(NONE.into());
        }
        for name in names {
            *counts.entry(name).or_default() += 1;
        }
    }
    let mut counts: Vec<Count> = counts
        .into_iter()
        .map(|(name, count)| Count { name, count })
        .collect();
    if by.is_ordered() {
        counts.reverse();
    } else {
        counts.sort_by_key(|c| std::cmp::Reverse(c.count));
    }
    counts
}

fn names(
    record: &Record,
    by: Dimension,
    tags: &[Tag],
    details: &HashMap<String, Details>,
) -> BTreeSet<String> {
    let date = record.done_date.as_deref().or(record.marked_at.as_deref());
    let prefix = |n: usize| {
        date.and_then(|d| d.get(..n))
            .unwrap_or_default()
            .to_string()
    };
    let one = |name: String| BTreeSet::from([name]);
    match by {
        Dimension::Kind => one(record.kind.label().into()),
        Dimension::Status => one(record.state.status.label(record.kind)),
        Dimension::Year => one(prefix(4)),
        Dimension::Month => one(prefix(7)),
        Dimension::Rating => one(record
            .state
            .rating
            .map(|r| format!("{r} 星"))
            .unwrap_or_default()),
        Dimension::Creator => (record.creators.iter()).map(|c| creator(c, tags)).collect(),
        Dimension::Actor => record.actors.iter().cloned().collect(),
        Dimension::Genre => record.genres.iter().cloned().collect(),
        Dimension::Publisher => (record.publishers.iter())
            .map(|p| p.trim().to_string())
            .collect(),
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
fn creator(name: &str, tags: &[Tag]) -> String {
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
            assert_eq!(creator(name, &[]), "谢林");
        }
        assert_eq!(creator("Dieter Henrich", &[]), "Dieter Henrich");
        assert_eq!(creator("[佚名]", &[]), "[佚名]");
        let table = [Tag::new("谢林", Group::Person, "Schelling").unwrap()];
        assert_eq!(creator("F. W. J. Schelling", &table), "谢林");
    }
}
