//! 归类：根据已批准的标签表和每个作品的线索，给出候选标签。
//! 这里只做能写成规则的判断；主题是否合适由 agent 或用户决定。

use crate::error::{Result, invalid};
use crate::model::{Record, WorkKind, parse_tags};
use serde::{Deserialize, Serialize};
use whatlang::{Detector, Lang};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Subject,
    Person,
    Genre,
    Language,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Subject, Group::Person, Group::Genre, Group::Language];

    pub fn label(self) -> &'static str {
        match self {
            Group::Subject => "主题",
            Group::Person => "人物",
            Group::Genre => "体裁",
            Group::Language => "语言",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "subject" | "主题" => Ok(Group::Subject),
            "person" | "人物" => Ok(Group::Person),
            "genre" | "体裁" => Ok(Group::Genre),
            "language" | "语言" => Ok(Group::Language),
            other => invalid(format!("类别“{other}”应为 主题、人物、体裁 或 语言")),
        }
    }
}

/// 用户批准过的一个标签。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub name: String,
    pub group: Group,
    /// 归到这个标签的其他写法。
    pub aliases: Vec<String>,
}

impl Tag {
    /// `aliases` 用 `|` 分隔，因为人名里会有空格和逗号。
    pub fn new(name: &str, group: Group, aliases: &str) -> Result<Self> {
        if parse_tags(name) != [name] {
            return invalid(format!("标签“{name}”不能为空，也不能含空格、逗号或顿号"));
        }
        let mut tag = Tag {
            name: name.into(),
            group,
            aliases: Vec::new(),
        };
        for alias in aliases.split('|') {
            tag.add_alias(alias.trim());
        }
        Ok(tag)
    }

    pub fn add_alias(&mut self, alias: &str) {
        if !alias.is_empty() && alias != self.name && !self.aliases.iter().any(|a| a == alias) {
            self.aliases.push(alias.into());
        }
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str()).chain(self.aliases.iter().map(String::as_str))
    }

    pub fn is_mentioned_in(&self, text: &str) -> bool {
        self.names().any(|name| mentions(text, name))
    }

    pub fn is_called(&self, name: &str) -> bool {
        self.names().any(|n| n.eq_ignore_ascii_case(name))
    }
}

/// 豆瓣作品页上可用来归类的线索。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub subtitle: String,
    pub intro: String,
    pub series: String,
    pub translators: Vec<String>,
    /// 其他用户常用的标签，常用的在前。
    pub common_tags: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Clue {
    pub tag: String,
    pub group: Group,
    /// 依据来自哪里。
    pub basis: &'static str,
}

pub fn suggest(tags: &[Tag], record: &Record, details: &Details) -> Vec<Clue> {
    let language = language(record, details);
    tags.iter()
        .filter_map(|tag| {
            let basis = match tag.group {
                Group::Language => language.is_some_and(|l| tag.is_called(l)).then_some("语言"),
                _ => basis(tag, record, details),
            }?;
            Some(Clue {
                tag: tag.name.clone(),
                group: tag.group,
                basis,
            })
        })
        .collect()
}

fn basis(tag: &Tag, record: &Record, details: &Details) -> Option<&'static str> {
    let mentioned = |text: &str| tag.is_mentioned_in(text);
    if tag.group == Group::Person && record.creators.iter().any(|a| mentioned(a)) {
        Some(record.kind.creator_label())
    } else if tag.group == Group::Person && record.actors.iter().any(|a| mentioned(a)) {
        Some("演员")
    } else if mentioned(&record.title) || mentioned(&details.subtitle) {
        Some("标题")
    } else if mentioned(&details.series) {
        Some("丛书")
    } else if record.genres.iter().any(|g| tag.is_called(g)) {
        Some("题材")
    } else if details.common_tags.iter().any(|t| tag.is_called(t)) {
        Some("常用标签")
    } else {
        None
    }
}

/// 西文按整词匹配，免得 Kant 匹配到 Kantorowicz；中日文没有词界，直接查找。
fn mentions(text: &str, name: &str) -> bool {
    let (text, name) = (text.to_lowercase(), name.to_lowercase());
    let in_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric());
    let latin = |c: Option<char>| c.is_some_and(|c| c.is_alphabetic() && c < '\u{2e80}');
    text.match_indices(&name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !(latin(name.chars().next()) && in_word(before) && latin(before)
            || latin(name.chars().next_back()) && in_word(after) && latin(after))
    })
}

/// 图书这个版本的语言。中文书返回 `None`，因为只标外文书；认不准时也返回 `None`。
fn language(record: &Record, details: &Details) -> Option<&'static str> {
    if record.kind != WorkKind::Book {
        return None;
    }
    let title = format!("{} {}", record.title, details.subtitle);
    let is_kana = |c: char| ('\u{3041}'..='\u{30fa}').contains(&c);
    let is_han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
    if title.chars().any(is_kana) || record.creators.iter().any(|a| a.chars().any(is_kana)) {
        return Some("日语");
    }
    if title.chars().any(is_han) {
        return None;
    }
    if let Some(language) = by_function_words(&title) {
        return Some(language);
    }
    let detector =
        Detector::with_allowlist(vec![Lang::Eng, Lang::Deu, Lang::Fra, Lang::Ita, Lang::Spa]);
    // 简介可能是别的语言写的，只在书名太短认不准时参考。
    let latin_intro = !details.intro.chars().any(|c| is_han(c) || is_kana(c));
    let info = [&title, &details.intro]
        .into_iter()
        .take(if latin_intro { 2 } else { 1 })
        .filter_map(|text| detector.detect(text))
        .find(whatlang::Info::is_reliable)?;
    match info.lang() {
        Lang::Eng => Some("英语"),
        Lang::Deu => Some("德语"),
        Lang::Fra => Some("法语"),
        Lang::Ita => Some("意大利语"),
        Lang::Spa => Some("西班牙语"),
        _ => None,
    }
}

/// 书名往往太短，统计方法认不准，但里面的虚词很能说明问题。
fn by_function_words(title: &str) -> Option<&'static str> {
    const WORDS: [(&str, &str); 5] = [
        (
            "德语",
            "der die das des dem den und zur zum im vom ein eine einer für von über als",
        ),
        (
            "英语",
            "the of and to on for with from by at an is how what its",
        ),
        ("法语", "le la les du et une dans sur pour des au aux"),
        ("意大利语", "il lo gli della del di e nella per"),
        ("西班牙语", "el los las y del una para por en"),
    ];
    let title = title.to_lowercase();
    let words: Vec<&str> = title.split(|c: char| !c.is_alphabetic()).collect();
    let mut scores = WORDS.map(|(language, list)| {
        let hits = words.iter().filter(|w| list.split(' ').any(|x| x == **w));
        (hits.count(), language)
    });
    scores.sort_by_key(|(hits, _)| std::cmp::Reverse(*hits));
    // 几种语言不分高下时不猜。
    (scores[0].0 > scores[1].0).then_some(scores[0].1)
}

/// 把写法换成标签表里的名字，合并进原有标签。只补充，不删除。
pub fn merge(tags: &[Tag], existing: &[String], picked: &[String]) -> Result<Vec<String>> {
    let mut merged = existing.to_vec();
    for name in picked {
        let Some(tag) = tags.iter().find(|t| t.is_called(name)) else {
            return invalid(format!(
                "标签“{name}”不在标签表里。请先用 dou tag export 申请、dou tag import 读回批准结果"
            ));
        };
        if !merged.contains(&tag.name) {
            merged.push(tag.name.clone());
        }
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EditState, Status};

    fn book(title: &str, author: &str) -> Record {
        Record {
            kind: WorkKind::Book,
            id: "1".into(),
            title: title.into(),
            creators: vec![author.into()],
            publishers: Vec::new(),
            pubdate: String::new(),
            state: EditState {
                status: Status::Done,
                rating: None,
                comment: String::new(),
                tags: Vec::new(),
                private: false,
            },
            marked_at: None,
            actors: Vec::new(),
            genres: Vec::new(),
            done_date: None,
        }
    }

    fn tagged(title: &str, author: &str, details: &Details) -> Vec<String> {
        let table = [
            Tag::new("谢林", Group::Person, "Schelling|Schellings").unwrap(),
            Tag::new("康德", Group::Person, "Kant").unwrap(),
            Tag::new("德国观念论", Group::Subject, "德国古典哲学|German Idealism").unwrap(),
            Tag::new("德语", Group::Language, "").unwrap(),
            Tag::new("日语", Group::Language, "").unwrap(),
        ];
        let clues = suggest(&table, &book(title, author), details);
        clues.into_iter().map(|c| c.tag).collect()
    }

    #[test]
    fn one_person_is_found_under_every_spelling() {
        let none = Details::default();
        for (title, author) in [
            ("世界时代", "[德] 弗里德里希·威廉·约瑟夫·冯·谢林"),
            ("The Dark Ground of Spirit", "F. W. J. Schelling"),
            ("Schellings Lehre von der Zeit", "某人"),
            ("前期谢林的先验存在论研究", "某人"),
        ] {
            assert!(
                tagged(title, author, &none).contains(&"谢林".into()),
                "{title}"
            );
        }
        assert!(tagged("The King's Two Bodies", "Kantorowicz", &none).is_empty());
    }

    #[test]
    fn common_tags_and_series_are_clues_too() {
        let details = Details {
            common_tags: vec!["赠书".into(), "德国古典哲学".into()],
            ..Details::default()
        };
        assert_eq!(tagged("某书", "某人", &details), ["德国观念论"]);
        let details = Details {
            series: "德国古典哲学丛书".into(),
            ..Details::default()
        };
        assert_eq!(tagged("某书", "某人", &details), ["德国观念论"]);
    }

    #[test]
    fn only_foreign_editions_get_a_language() {
        let none = Details::default();
        let german = "Die Produktivität der Natur und das neue Paradigma der Selbstorganisation in den Naturwissenschaften";
        assert_eq!(tagged(german, "某人", &none), ["德语"]);
        assert_eq!(tagged("System der Weltalter", "某人", &none), ["德语"]);
        assert_eq!(tagged("安達としまむら", "入間人間", &none), ["日语"]);
        assert!(tagged("善恶的彼岸", "[德] 尼采", &none).is_empty());
    }

    #[test]
    fn films_are_tagged_by_genre_and_people_but_not_language() {
        let film = Record {
            kind: WorkKind::Movie,
            actors: vec!["Schelling".into()],
            genres: vec!["科幻".into()],
            ..book("Der Himmel über Berlin", "某导演")
        };
        let table = [
            Tag::new("谢林", Group::Person, "Schelling").unwrap(),
            Tag::new("科幻", Group::Genre, "").unwrap(),
            Tag::new("德语", Group::Language, "").unwrap(),
        ];
        let clues = suggest(&table, &film, &Details::default());
        let found: Vec<_> = clues.iter().map(|c| (c.tag.as_str(), c.basis)).collect();
        assert_eq!(found, [("谢林", "演员"), ("科幻", "题材")]);
    }

    #[test]
    fn merging_adds_approved_names_and_keeps_the_rest() {
        let table = [Tag::new("谢林", Group::Person, "Schelling").unwrap()];
        let old = ["旧标签".to_string()];
        assert_eq!(
            merge(&table, &old, &["schelling".into(), "谢林".into()]).unwrap(),
            ["旧标签", "谢林"]
        );
        assert!(merge(&table, &old, &["没批准".into()]).is_err());
        assert!(Tag::new("两个 词", Group::Subject, "").is_err());
    }
}
