//! 用户在豆瓣上发表的内容：小组帖子、日记、评论和广播。

use crate::error::{Result, invalid};
use crate::richtext::RichText;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::cmp::Reverse;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PostKind {
    /// 小组里的帖子。
    Topic,
    Note,
    /// 书评、影评、乐评等长篇评论，不是短评。
    Review,
    /// 广播，包括豆瓣新版的“动态”。
    Status,
    /// 读书笔记。默认不含在“社区”中，需显式指定“笔记”。
    Annotation,
}

impl PostKind {
    /// “社区”默认包含的四类文章（不含读书笔记，避免大量摘录混入）。
    pub const COMMUNITY: [PostKind; 4] = [
        PostKind::Topic,
        PostKind::Note,
        PostKind::Review,
        PostKind::Status,
    ];

    pub const ALL: [PostKind; 5] = [
        PostKind::Topic,
        PostKind::Note,
        PostKind::Review,
        PostKind::Status,
        PostKind::Annotation,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PostKind::Topic => "topic",
            PostKind::Note => "note",
            PostKind::Review => "review",
            PostKind::Status => "status",
            PostKind::Annotation => "annotation",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PostKind::Topic => "帖子",
            PostKind::Note => "日记",
            PostKind::Review => "评论",
            PostKind::Status => "广播",
            PostKind::Annotation => "笔记",
        }
    }

    /// 用户写的类型；`None` 表示不是社区内容。
    pub fn parse(text: &str) -> Option<Vec<Self>> {
        let text = text.trim().to_lowercase();
        if matches!(text.as_str(), "社区" | "community") {
            return Some(Self::COMMUNITY.to_vec());
        }
        if matches!(text.as_str(), "书评" | "影评" | "乐评" | "长评") {
            return Some(vec![PostKind::Review]);
        }
        let mut all = Self::ALL.into_iter();
        let found = all.find(|k| k.as_str() == text || k.label() == text);
        found.map(|k| vec![k])
    }
}

/// 一篇内容的地址。种类、ID 和读取方式都由它决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostLink {
    pub kind: PostKind,
    pub id: String,
    /// 豆瓣附在搜索结果和列表链接里的来源标记。较新的帖子没有它就打不开。
    source: Option<String>,
    /// 新版“动态”与小组帖子用同一套接口。
    pub(crate) is_topic: bool,
}

impl PostLink {
    pub fn parse(url: &str) -> Option<Self> {
        // App 分享的链接把真正的地址编码后放在参数里。
        let url = [("%2F", "/"), ("%3F", "?"), ("%3D", "="), ("%26", "&")]
            .iter()
            .fold(url.to_string(), |url, (from, to)| url.replace(from, to));
        let path = url.split_once("douban.com")?.1;
        let paths = [
            ("/group/topic/", PostKind::Topic, true),
            ("/topic/", PostKind::Status, true),
            ("/status/", PostKind::Status, false),
            ("/note/", PostKind::Note, false),
            ("/review/", PostKind::Review, false),
            ("/annotation/", PostKind::Annotation, false),
        ];
        let (kind, is_topic, rest) = paths.iter().find_map(|(prefix, kind, is_topic)| {
            Some((*kind, *is_topic, path.split_once(prefix)?.1))
        })?;
        let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if id.is_empty() {
            return None;
        }
        let source = rest.split_once("_spm_id=").map(|(_, tail)| {
            let is_token = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=');
            tail.chars().take_while(is_token).collect::<String>()
        });
        Some(PostLink {
            kind,
            id,
            source: source.filter(|s| !s.is_empty()),
            is_topic,
        })
    }

    /// 移动接口里这类文章所在的部分。
    pub(crate) fn section(&self) -> &'static str {
        if self.is_topic {
            "group/topic"
        } else {
            self.kind.as_str()
        }
    }

    /// 移动接口里的路径，不含参数。
    pub fn api_path(&self) -> String {
        format!("{}/{}", self.section(), self.id)
    }

    pub fn api_query(&self) -> String {
        (self.source.as_ref())
            .map(|s| format!("_spm_id={s}"))
            .unwrap_or_default()
    }

    /// 能在浏览器里打开的地址。
    pub fn web_url(&self, original: &str) -> String {
        let id = &self.id;
        let url = match self.kind {
            PostKind::Topic => format!("https://www.douban.com/group/topic/{id}/"),
            PostKind::Status if self.is_topic => format!("https://www.douban.com/topic/{id}/"),
            PostKind::Note => format!("https://www.douban.com/note/{id}/"),
            PostKind::Annotation => format!("https://book.douban.com/annotation/{id}/"),
            // 豆瓣会转到所属的图书、电影等站点。
            PostKind::Review => format!("https://www.douban.com/review/{id}/"),
            // 广播的地址里有作者的 ID，没有时用豆瓣 App 分享的写法，它会转过去。
            PostKind::Status => match original.split_once("/people/") {
                Some((_, path)) => {
                    let user = path.split('/').next().unwrap_or_default();
                    format!("https://www.douban.com/people/{user}/status/{id}/")
                }
                None => format!("https://www.douban.com/doubanapp/dispatch?uri=/status/{id}/"),
            },
        };
        match self.api_query() {
            query if query.is_empty() => url,
            query if url.contains('?') => format!("{url}&{query}"),
            query => format!("{url}?{query}"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    /// 有的搜索结果只给名字。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub kind: PostKind,
    pub id: String,
    pub url: String,
    pub title: String,
    pub author: Author,
    /// 所在的小组，或评论的作品。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    pub created_at: String,
    /// 最后回复的时间，只有小组的帖子列表给出。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_at: String,
    pub likes: u64,
    /// 我赞过。只有读全文时才知道，不知道时不写。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub liked_by_me: bool,
    pub replies: u64,
    /// 豆瓣给出的摘要，可能为空。
    pub excerpt: String,
    /// 在哪些豆列里找到的。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doulists: Vec<String>,
}

impl Post {
    pub fn new(url: &str) -> Option<Self> {
        let link = PostLink::parse(url)?;
        Some(Post {
            url: link.web_url(url),
            kind: link.kind,
            id: link.id,
            title: String::new(),
            author: Author::default(),
            about: String::new(),
            created_at: String::new(),
            active_at: String::new(),
            likes: 0,
            liked_by_me: false,
            replies: 0,
            excerpt: String::new(),
            doulists: Vec::new(),
        })
    }

    /// 补上另一个入口给出的、这里缺少的信息。
    fn absorb(&mut self, other: Post) {
        let fill = |mine: &mut String, theirs: String| {
            if mine.is_empty() {
                *mine = theirs;
            }
        };
        // 有的入口会截短标题。
        if other.title.len() > self.title.len() {
            self.title = other.title;
        }
        fill(&mut self.author.name, other.author.name);
        fill(&mut self.author.id, other.author.id);
        fill(&mut self.about, other.about);
        fill(&mut self.created_at, other.created_at);
        if other.excerpt.len() > self.excerpt.len() {
            self.excerpt = other.excerpt;
        }
        for doulist in other.doulists {
            if !self.doulists.contains(&doulist) {
                self.doulists.push(doulist);
            }
        }
        self.likes = self.likes.max(other.likes);
        self.replies = self.replies.max(other.replies);
    }

    /// 最近一次有新内容的时间：有回复时是最后回复，否则是发表。
    pub fn updated_at(&self) -> &str {
        if self.active_at.is_empty() {
            &self.created_at
        } else {
            &self.active_at
        }
    }

    /// 没有标题的广播用正文开头代替。
    pub fn heading(&self) -> String {
        if self.title.is_empty() {
            self.excerpt.chars().take(30).collect()
        } else {
            self.title.clone()
        }
    }
}

/// 要找的词。
#[derive(Debug)]
pub struct Query {
    /// 交给豆瓣搜索的文字。
    pub text: String,
    terms: Vec<String>,
}

impl Query {
    /// 空格隔开的每个词都要出现；引号里的内容即使有空格也要原样出现。
    pub fn parse(text: &str) -> Result<Self> {
        let mut terms = Vec::new();
        for (at, part) in text.split(['"', '“', '”']).enumerate() {
            if at % 2 == 1 {
                terms.push(part.to_string());
            } else {
                terms.extend(part.split_whitespace().map(str::to_string));
            }
        }
        let text = terms.join(" ").trim().to_string();
        let terms: Vec<String> = terms.iter().map(|t| normalize(t)).collect();
        let terms: Vec<String> = terms.into_iter().filter(|t| !t.is_empty()).collect();
        if terms.is_empty() {
            return invalid("没有指定要查找的内容");
        }
        Ok(Query { text, terms })
    }

    fn count_in(&self, text: &str) -> usize {
        let text = normalize(text);
        self.terms.iter().filter(|t| text.contains(*t)).count()
    }

    fn all_in(&self, text: &str) -> bool {
        self.count_in(text) == self.terms.len()
    }

    /// 文中要找的词最集中的那一段；一个都没有时取开头。
    pub fn passage(&self, text: &str) -> String {
        const BEFORE: usize = 30;
        const LENGTH: usize = 120;
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let chars: Vec<char> = text.chars().collect();
        // 逐字规范化，才能把命中的位置对应回原文。
        let mut plain = String::new();
        let mut positions = Vec::new();
        for (at, c) in chars.iter().enumerate() {
            let piece = normalize(&c.to_string());
            positions.extend(std::iter::repeat_n(at, piece.len()));
            plain.push_str(&piece);
        }
        let terms = self.terms.iter().enumerate();
        let mut hits: Vec<(usize, usize)> = terms
            .flat_map(|(term, t)| plain.match_indices(t).map(move |(at, _)| (at, term)))
            .map(|(at, term)| (positions[at], term))
            .collect();
        hits.sort();
        let mut hit = 0;
        let mut most = 0;
        for (i, (at, _)) in hits.iter().enumerate() {
            let near = hits[i..].iter().take_while(|h| h.0 < at + LENGTH - BEFORE);
            let terms = near.map(|h| h.1).collect::<BTreeSet<_>>().len();
            if terms > most {
                (hit, most) = (*at, terms);
            }
        }
        let start = hit.saturating_sub(BEFORE);
        let end = (start + LENGTH).min(chars.len());
        let mut passage: String = chars[start..end].iter().collect();
        if start > 0 {
            passage.insert(0, '…');
        }
        if end < chars.len() {
            passage.push('…');
        }
        passage
    }
}

/// 比对时忽略大小写和空白。
pub fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{200b}')
        .flat_map(char::to_lowercase)
        .collect()
}

/// 要找的词出现在哪里，越靠前越可信。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    Title,
    Text,
    /// 标题和摘要里没有全部的词，还没有读过正文。
    Unchecked,
}

impl Match {
    pub fn label(self) -> &'static str {
        match self {
            Match::Title => "标题",
            Match::Text => "正文",
            Match::Unchecked => "未核对",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    #[serde(flatten)]
    pub post: Post,
    #[serde(rename = "match")]
    pub matched: Match,
    /// 命中的那一段；没有核对上的是摘要开头。
    pub passage: String,
    #[serde(skip)]
    words: usize,
}

impl Found {
    pub fn new(post: Post, query: &Query) -> Self {
        let all = format!("{}\n{}", post.title, post.excerpt);
        let matched = if query.all_in(&post.title) {
            Match::Title
        } else if query.all_in(&all) {
            Match::Text
        } else {
            Match::Unchecked
        };
        Found {
            matched,
            passage: query.passage(&post.excerpt),
            words: query.count_in(&all),
            post,
        }
    }

    /// 用全文核对，并补上搜索结果里没有的信息。返回是否相符。
    pub fn check(&mut self, query: &Query, article: Article) -> bool {
        // 加粗之类的标记会把词隔开，核对时去掉。
        let text = RichText::from_markdown(&article.text).map_or(article.text, |t| t.text());
        self.post.absorb(article.post);
        let all = format!("{}\n{text}", self.post.title);
        if !query.all_in(&all) {
            return false;
        }
        self.matched = self.matched.min(Match::Text);
        self.passage = query.passage(&text);
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Match,
    Time,
    Likes,
}

/// 合并几个入口的结果，去掉重复的。
pub fn merge(posts: Vec<Post>) -> Vec<Post> {
    let mut unique: Vec<Post> = Vec::new();
    for post in posts {
        // 同步到动态的新式日记，在广播里也是同一个地址。
        let same = |p: &&mut Post| p.id == post.id && (p.kind == post.kind || p.url == post.url);
        match unique.iter_mut().find(same) {
            Some(known) => known.absorb(post),
            None => unique.push(post),
        }
    }
    unique
}

/// 核对上的总在前面；没核对上的按沾边的程度和豆瓣给出的次序排。没有指定词时保持原来的次序。
pub fn rank(found: &mut [Found], sort: Sort) {
    let likes = |f: &Found| f.post.likes + f.post.replies;
    let unchecked = |f: &Found| f.matched == Match::Unchecked;
    match sort {
        Sort::Match => found.sort_by_key(|f| {
            let popularity = match f.matched {
                Match::Title | Match::Text => likes(f),
                Match::Unchecked => 0,
            };
            (f.matched, Reverse(f.words), Reverse(popularity))
        }),
        Sort::Time => {
            found.sort_by_key(|f| (unchecked(f), Reverse(f.post.created_at.clone())));
        }
        Sort::Likes => found.sort_by_key(|f| (unchecked(f), Reverse(f.post.likes))),
    }
}

/// 一条回复，或作品的一条短评。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comment {
    #[serde(default)]
    pub id: String,
    /// 指向这一条，可以交给 `dou like` 和 `dou reply`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    pub author: Author,
    pub created_at: String,
    pub text: String,
    pub likes: u64,
    /// 短评附带的评分，1 到 5。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<u8>,
    /// 回复的是谁。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply_to: String,
}

/// 读下来的一篇完整内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Article {
    #[serde(flatten)]
    pub post: Post,
    /// Markdown。
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<Vec<Comment>>,
}

impl Article {
    pub fn to_markdown(&self) -> String {
        let post = &self.post;
        let mut out = "---\n".to_string();
        let about = match post.kind {
            PostKind::Topic => "小组",
            _ => "作品",
        };
        // `title` 是发表时会读取的名字，见 `RichText::take_title`。
        for (name, value) in [
            ("title", post.title.as_str()),
            ("作者", post.author.name.as_str()),
            (about, &post.about),
            ("时间", &post.created_at),
            ("原文", &post.url),
        ] {
            if !value.is_empty() {
                out += &format!("{name}: {}\n", json!(value));
            }
        }
        out += &format!("---\n\n{}\n", self.text);
        if let Some(comments) = self.comments.as_ref().filter(|c| !c.is_empty()) {
            out += &format!("\n## 回复（{}）\n", comments.len());
            for c in comments {
                let to = match c.reply_to.as_str() {
                    "" => String::new(),
                    name => format!(" 回复 {name}"),
                };
                let head = format!("**{}**{to}（{}）", c.author.name, c.created_at);
                out += &format!("\n{head}\n\n{}\n", c.text);
            }
        }
        out
    }

    /// 用标题作文件名，去掉各系统不允许的字符。
    pub fn file_name(&self) -> String {
        let title: String = (self.post.heading().chars())
            .map(|c| {
                if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                    ' '
                } else {
                    c
                }
            })
            .take(60)
            .collect();
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = title.trim_matches('.');
        format!("{title} {}.md", self.post.id).trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(id: &str, title: &str, excerpt: &str, likes: u64) -> Post {
        Post {
            title: title.into(),
            excerpt: excerpt.into(),
            likes,
            ..Post::new(&format!("https://www.douban.com/note/{id}/")).unwrap()
        }
    }

    #[test]
    fn links_tell_what_they_point_to() {
        for (url, kind, path) in [
            (
                "https://www.douban.com/group/topic/12/?_spm_id=MTIz&x=1",
                PostKind::Topic,
                "group/topic/12",
            ),
            (
                "douban://douban.com/topic/12?_spm_id=MTIz",
                PostKind::Status,
                "group/topic/12",
            ),
            (
                "https://www.douban.com/people/a/status/12/",
                PostKind::Status,
                "status/12",
            ),
            (
                "https://movie.douban.com/review/12/",
                PostKind::Review,
                "review/12",
            ),
            (
                "https://www.douban.com/doubanapp/dispatch?uri=%2Fnote%2F12%3Fx",
                PostKind::Note,
                "note/12",
            ),
        ] {
            let link = PostLink::parse(url).unwrap();
            assert_eq!((link.kind, link.api_path().as_str()), (kind, path), "{url}");
            let source = if url.contains("spm") {
                "_spm_id=MTIz"
            } else {
                ""
            };
            assert_eq!(link.api_query(), source);
        }
        let topic = Post::new("douban://douban.com/group/topic/12?_spm_id=MTIz").unwrap();
        assert_eq!(
            topic.url,
            "https://www.douban.com/group/topic/12/?_spm_id=MTIz"
        );
        for url in [
            "https://book.douban.com/subject/12/",
            "https://example.com/note/12/",
            "https://www.douban.com/note/",
        ] {
            assert_eq!(PostLink::parse(url), None, "{url}");
        }
    }

    #[test]
    fn exact_matches_come_before_loose_ones() {
        let query = Query::parse("精神现象学 译本").unwrap();
        let posts = vec![
            post("1", "精神现象学杂谈", "没有提到另一个词", 900),
            post("2", "随便写写", "关于《精神现象学》的几个译本", 3),
            post("3", "精神现象学译本比较", "", 1),
            post("4", "精神现象学 译本", "", 8),
            post("5", "毫不相干", "", 999),
            post("3", "精神现象学译本比较", "补上的摘要", 2),
        ];
        let posts = merge(posts).into_iter();
        let mut found: Vec<_> = posts.map(|p| Found::new(p, &query)).collect();
        rank(&mut found, Sort::Match);
        let order: Vec<_> = found
            .iter()
            .map(|f| (f.post.id.as_str(), f.matched))
            .collect();
        assert_eq!(
            order,
            [
                ("4", Match::Title),
                ("3", Match::Title),
                ("2", Match::Text),
                ("1", Match::Unchecked),
                ("5", Match::Unchecked)
            ]
        );
        assert_eq!(
            (found[1].post.excerpt.as_str(), found[1].post.likes),
            ("补上的摘要", 2)
        );
    }

    #[test]
    fn quotes_keep_words_together() {
        let loose = Query::parse("being time").unwrap();
        let exact = Query::parse("“Being and Time” 海德格尔").unwrap();
        assert_eq!(exact.text, "Being and Time 海德格尔");
        assert!(loose.all_in("time and BEING"));
        assert!(exact.all_in("海德格尔 being  and time"));
        assert!(!exact.all_in("海德格尔 time and being"));
        assert!(Query::parse(" “” ").is_err());
    }

    #[test]
    fn the_passage_surrounds_the_match() {
        let query = Query::parse("目标").unwrap();
        let text = format!("{}目标{}", "前".repeat(100), "后".repeat(200));
        let passage = query.passage(&text);
        assert!(
            passage.starts_with("…前") && passage.contains("前目标后") && passage.ends_with('…')
        );
        assert_eq!(query.passage("短 文\n目标"), "短 文 目标");
        let both = Query::parse("目标 要点").unwrap();
        let text = format!("目标{}要点和目标", "远".repeat(200));
        assert!(both.passage(&text).ends_with("远要点和目标"));
        let mut found = Found::new(post("1", "标题", "摘要", 0), &query);
        let article = |text: &str| Article {
            post: post("1", "没有截短的标题", "", 0),
            text: text.into(),
            comments: None,
        };
        assert!(!found.check(&query, article("没有")));
        assert!(found.check(&query, article(&text)));
        assert_eq!(found.matched, Match::Text);
        assert_eq!(found.post.title, "没有截短的标题");
    }

    #[test]
    fn file_names_are_safe() {
        let article = Article {
            post: post("7", "什么是“启蒙”？/ 康德: 1784", "", 0),
            text: "正文".into(),
            comments: None,
        };
        assert_eq!(article.file_name(), "什么是“启蒙”？ 康德 1784 7.md");
    }
}
