use crate::error::{Result, invalid};
use serde::{Deserialize, Serialize};

/// 豆瓣短评的长度上限。网页脚本对图书以外的类型写的是 140，但 App 里都是 350。
pub const MAX_COMMENT_CHARS: usize = 350;

/// 作品的类型，名称与豆瓣接口一致。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum WorkKind {
    #[default]
    Book,
    Movie,
    Tv,
    Music,
    Game,
}

/// 豆瓣上一起列出的类型。影视在同一份列表和同一种搜索里。
pub const SECTIONS: [(&str, &[WorkKind]); 4] = [
    ("book", &[WorkKind::Book]),
    ("movie", &[WorkKind::Movie, WorkKind::Tv]),
    ("music", &[WorkKind::Music]),
    ("game", &[WorkKind::Game]),
];

impl WorkKind {
    pub const ALL: [WorkKind; 5] = [
        WorkKind::Book,
        WorkKind::Movie,
        WorkKind::Tv,
        WorkKind::Music,
        WorkKind::Game,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkKind::Book => "book",
            WorkKind::Movie => "movie",
            WorkKind::Tv => "tv",
            WorkKind::Music => "music",
            WorkKind::Game => "game",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WorkKind::Book => "图书",
            WorkKind::Movie => "电影",
            WorkKind::Tv => "剧集",
            WorkKind::Music => "音乐",
            WorkKind::Game => "游戏",
        }
    }

    /// 状态里的动词：想读、在看、听过、玩过。
    fn verb(self) -> char {
        match self {
            WorkKind::Book => '读',
            WorkKind::Movie | WorkKind::Tv => '看',
            WorkKind::Music => '听',
            WorkKind::Game => '玩',
        }
    }

    /// 接口返回的类型名；`None` 表示 dou 还不支持，例如舞台剧。
    pub fn from_douban(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == name)
    }

    /// 用户写的类型，可以一次指明几种：`影视` 包括电影和剧集。
    pub fn parse(text: &str) -> Result<Vec<Self>> {
        let text = text.trim().to_lowercase();
        if text == "影视" {
            return Ok(vec![WorkKind::Movie, WorkKind::Tv]);
        }
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == text || k.label() == text)
            .map(|k| vec![k])
            .map_or_else(
                || {
                    invalid(format!(
                        "无法识别类型“{text}”，可用：book、movie、tv、music、game，或 图书、电影、剧集、影视、音乐、游戏"
                    ))
                },
                Ok,
            )
    }

    /// 创作者在这个类型里的叫法。
    pub fn creator_label(self) -> &'static str {
        match self {
            WorkKind::Book => "作者",
            WorkKind::Movie | WorkKind::Tv => "导演",
            WorkKind::Music => "音乐人",
            WorkKind::Game => "开发商",
        }
    }

    pub fn section(self) -> &'static str {
        SECTIONS
            .iter()
            .find(|(_, kinds)| kinds.contains(&self))
            .map_or("", |s| s.0)
    }
}

pub fn section_label(section: &str) -> &'static str {
    match section {
        "book" => "图书",
        "movie" => "影视",
        "music" => "音乐",
        _ => "游戏",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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

    /// 豆瓣上的电影没有“在看”，因为一次就能看完。
    pub fn exists_for(self, kind: WorkKind) -> bool {
        !(kind == WorkKind::Movie && self == Status::Doing)
    }

    pub fn label(self, kind: WorkKind) -> String {
        let verb = kind.verb();
        match self {
            Status::Wish => format!("想{verb}"),
            Status::Doing => format!("在{verb}"),
            Status::Done => format!("{verb}过"),
        }
    }
}

/// 用户写的状态。“看过”只适用于影视，`done` 适用于所有类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusWord {
    pub status: Status,
    verb: Option<char>,
}

impl From<Status> for StatusWord {
    fn from(status: Status) -> Self {
        StatusWord { status, verb: None }
    }
}

impl StatusWord {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim().to_lowercase();
        let status = match text.as_str() {
            "wish" | "mark" => Some(Status::Wish),
            "doing" | "do" => Some(Status::Doing),
            "done" | "collect" => Some(Status::Done),
            _ => None,
        };
        if let Some(status) = status {
            return Ok(status.into());
        }
        for kind in WorkKind::ALL {
            for status in Status::ALL {
                if status.label(kind) == text {
                    let verb = Some(kind.verb());
                    return Ok(StatusWord { status, verb });
                }
            }
        }
        invalid(format!(
            "无法识别状态“{text}”，请用 wish、doing、done，或 想读、在读、读过（影视为“看”，音乐为“听”，游戏为“玩”）"
        ))
    }

    /// 从说法看出的栏目：“看过”只能是影视。
    pub fn section(self) -> Option<&'static str> {
        let kind = WorkKind::ALL
            .into_iter()
            .find(|k| self.verb == Some(k.verb()));
        kind.map(WorkKind::section)
    }

    pub fn fits(self, kind: WorkKind) -> bool {
        self.verb.is_none_or(|v| v == kind.verb())
    }

    /// 对这个类型来说的状态。说法与类型对不上，往往是 ID 写错了。
    fn on(self, kind: WorkKind) -> Result<Status> {
        if !self.fits(kind) {
            return invalid(format!(
                "这是{}，状态应写成“{}”。请确认没有写错 ID",
                kind.label(),
                self.status.label(kind)
            ));
        }
        if !self.status.exists_for(kind) {
            return invalid("豆瓣上的电影没有“在看”状态，只有想看和看过");
        }
        Ok(self.status)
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

/// 没有记录时的版本标记。
pub const NO_RECORD: &str = "none";

pub fn rev_of(state: Option<&EditState>) -> String {
    state.map_or(NO_RECORD.into(), EditState::rev)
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
    pub creators: Vec<String>,
    pub publishers: Vec<String>,
    pub pubdate: String,
    #[serde(flatten)]
    pub state: EditState,
    pub marked_at: Option<String>,
    #[serde(default)]
    pub actors: Vec<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    /// 只存在本地的完成日期。
    pub done_date: Option<String>,
}

impl Record {
    pub fn work(&self) -> Work {
        Work {
            kind: self.kind,
            id: self.id.clone(),
            title: self.title.clone(),
            creators: self.creators.clone(),
            publishers: self.publishers.clone(),
            pubdate: self.pubdate.clone(),
            actors: self.actors.clone(),
            genres: self.genres.clone(),
            ..Work::default()
        }
    }
}

/// 作品的公开信息，与个人记录无关。搜索结果里只有其中一部分，缺少的为空。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Work {
    pub kind: WorkKind,
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    /// 作者、导演、音乐人或游戏开发商。
    pub creators: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub translators: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actors: Vec<String>,
    /// 出版社、唱片公司或游戏发行商；影视没有。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publishers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub countries: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
    pub pubdate: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub series: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub intro: String,
    /// 豆瓣评分，满分 10；`None` 表示评价人数不足。
    pub douban_rating: Option<f64>,
    pub rating_count: u64,
}

impl Work {
    /// 副标题、创作者、译者、出版方和时间等，用来分辨版本。
    pub fn edition(&self) -> String {
        let translators = match self.translators.join("、") {
            names if names.is_empty() => names,
            names => format!("{names} 译"),
        };
        // 游戏的搜索结果里没有开发商，只能靠平台分辨。
        let platforms = match self.creators[..] {
            [] => self.platforms.join("、"),
            _ => String::new(),
        };
        let mut parts = vec![
            self.subtitle.clone(),
            self.creators.join("、"),
            translators,
            platforms,
            // 没有出版方的影视用国家来分辨。
            self.publishers.join("、"),
            self.countries.join("、"),
            self.pubdate.clone(),
        ];
        parts.retain(|part| !part.is_empty());
        // 独立游戏的开发商和发行商常常是同一家。
        parts.dedup();
        parts.join(" / ")
    }

    /// 是否看起来是同一作品的不同版本：标题相同，创作者也对得上。
    pub fn is_edition_of(&self, other: &Work) -> bool {
        let names = |w: &Work| -> Vec<String> {
            w.creators.iter().filter_map(|a| family_name(a)).collect()
        };
        let (mine, theirs) = (names(self), names(other));
        self.kind.section() == other.kind.section()
            && bare_title(&self.title) == bare_title(&other.title)
            && (mine.is_empty() || theirs.is_empty() || mine.iter().any(|a| theirs.contains(a)))
    }
}

/// 用来粗略比对的名字：“康德”“[德] 伊曼努尔·康德”“康德 著”都得到“康德”。
fn family_name(name: &str) -> Option<String> {
    const ROLES: [&str; 11] = [
        "著", "原著", "编", "编著", "主编", "译", "合译", "译注", "校", "修订", "注",
    ];
    let name = without_brackets(name).to_lowercase();
    let mut words = name.split_whitespace().filter(|w| !ROLES.contains(w));
    let last = words.next_back()?.rsplit(['·', '•', '・']).next()?;
    Some(last.to_string())
}

/// 去掉书名号、空白和括号里的版本说明，“存在与时间（修订译本）”与“存在与时间”视为同名。
pub fn bare_title(title: &str) -> String {
    without_brackets(title)
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '《' | '》'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn without_brackets(text: &str) -> String {
    let mut depth = 0;
    let mut kept = String::new();
    for c in text.chars() {
        match c {
            '(' | '（' | '[' | '【' => depth += 1,
            ')' | '）' | ']' | '】' => depth -= 1,
            _ if depth <= 0 => kept.push(c),
            _ => {}
        }
    }
    kept
}

/// 用户指明一个作品的写法。
#[derive(Debug, PartialEq, Eq)]
pub enum Reference {
    Id(String),
    /// 13 位，不带连字符。
    Isbn(String),
}

impl Reference {
    /// 接受作品 ID、ISBN 和豆瓣链接。
    pub fn parse(text: &str) -> Result<Self> {
        let is_id = |t: &str| (1..10).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit());
        if is_id(text) {
            return Ok(Reference::Id(text.into()));
        }
        Self::parse_exact(text).map_or_else(
            || {
                invalid(format!(
                    "“{text}”不是作品 ID、ISBN 或豆瓣链接。可以先用 dou search 按标题查找"
                ))
            },
            Ok,
        )
    }

    /// 只认 ISBN 和豆瓣链接：像 `1984` 这样的短数字也可能是书名。
    pub fn parse_exact(text: &str) -> Option<Self> {
        if let Some((_, path)) = text.split_once("douban.com/") {
            let rest = ["subject/", "game/", "book/", "movie/", "tv/", "music/"]
                .iter()
                .find_map(|p| path.split_once(p))?
                .1;
            let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
            return (!id.is_empty()).then_some(Reference::Id(id));
        }
        isbn13(text).map(Reference::Isbn)
    }
}

/// 校验 ISBN；旧的 10 位写法换算成 13 位。
fn isbn13(text: &str) -> Option<String> {
    let text: String = text.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    let digits: Vec<u32> = text
        .chars()
        .enumerate()
        .map(|(i, c)| match c {
            'X' | 'x' if i == 9 => Some(10),
            _ => c.to_digit(10),
        })
        .collect::<Option<_>>()?;
    let check = |digits: &[u32]| {
        let sum: u32 = digits
            .iter()
            .zip([1, 3].iter().cycle())
            .map(|(d, w)| d * w)
            .sum();
        (10 - sum % 10) % 10
    };
    match digits.len() {
        13 if (text.starts_with("978") || text.starts_with("979"))
            && check(&digits[..12]) == digits[12] =>
        {
            Some(text)
        }
        10 if digits
            .iter()
            .zip((1..=10).rev())
            .map(|(d, w)| d * w)
            .sum::<u32>()
            % 11
            == 0 =>
        {
            let mut full = vec![9, 7, 8];
            full.extend(&digits[..9]);
            full.push(check(&full));
            Some(full.iter().map(u32::to_string).collect())
        }
        _ => None,
    }
}

/// 对记录的部分修改。外层 `None` 表示不改。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Patch {
    pub status: Option<StatusWord>,
    pub rating: Option<Option<u8>>,
    pub comment: Option<String>,
    pub tags: Option<Vec<String>>,
    pub private: Option<bool>,
}

impl Patch {
    pub fn is_empty(&self) -> bool {
        *self == Patch::default()
    }

    pub fn apply(&self, kind: WorkKind, before: Option<&EditState>) -> Result<EditState> {
        let asked = self.status.map(|word| word.on(kind)).transpose()?;
        let Some(status) = asked.or(before.map(|b| b.status)) else {
            return invalid("你在豆瓣上还没有标记过它，请同时指定状态");
        };
        if status == Status::Wish && matches!(self.rating, Some(Some(_))) {
            return invalid(format!("“{}”状态不能评分", status.label(kind)));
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
    for tag in text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | '，' | '、' | ';' | '；' | '|' | '｜')
    }) {
        if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    }
    tags
}

/// 接受 `2019`、`2019-05`、`2019-05-03`，分隔符也可以是 `/`（电子表格常会改写），或写成“2019年5月3日”。
pub fn parse_done_date(text: &str) -> Result<String> {
    let bad = || {
        invalid(format!(
            "无法识别日期“{text}”，请用 2019、2019-05 或 2019-05-03；表格软件可能改写了日期，可把这一列设为文本格式"
        ))
    };
    let plain = text.trim().replace(['年', '月'], "-");
    let plain = plain.trim_end_matches(['日', '号', '-']);
    let parts: Vec<&str> = plain.split(['-', '/']).map(str::trim).collect();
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
        return invalid(format!("日期“{text}”在未来"));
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
            status: Some(Status::Done.into()),
            ..Patch::default()
        };
        let after = patch.apply(WorkKind::Book, Some(&wish())).unwrap();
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
        let after = patch.apply(WorkKind::Book, Some(&before)).unwrap();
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
        assert!(rate(5).apply(WorkKind::Book, Some(&wish())).is_err());
        assert!(rate(6).apply(WorkKind::Book, Some(&done)).is_err());
        assert!(rate(5).apply(WorkKind::Book, None).is_err());
        assert!(rate(5).apply(WorkKind::Book, Some(&done)).is_ok());
        let comment = |n| Patch {
            comment: Some("字".repeat(n)),
            ..Patch::default()
        };
        assert!(comment(350).apply(WorkKind::Book, Some(&done)).is_ok());
        assert!(comment(351).apply(WorkKind::Book, Some(&done)).is_err());
        let ascii = Patch {
            comment: Some("a".repeat(700)),
            ..Patch::default()
        };
        assert!(ascii.apply(WorkKind::Book, Some(&done)).is_ok());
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
        assert_eq!(parse_done_date("2019").unwrap(), "2019");
        assert_eq!(parse_done_date("2019/5").unwrap(), "2019-05");
        assert_eq!(parse_done_date("2019/5/3").unwrap(), "2019-05-03");
        assert_eq!(parse_done_date("2019年").unwrap(), "2019");
        assert_eq!(parse_done_date("2019年5月").unwrap(), "2019-05");
        assert_eq!(parse_done_date("2019年5月3日").unwrap(), "2019-05-03");
        for bad in ["2019-02-30", "去年", "9998", "2019-1-1-1"] {
            assert!(parse_done_date(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tags_split_on_common_separators() {
        assert_eq!(
            parse_tags("经济，历史；经济、小说"),
            ["经济", "历史", "小说"]
        );
    }

    #[test]
    fn isbns_and_links_identify_a_work() {
        let isbn = Reference::Isbn("9787020042494".into());
        for text in [
            "9787020042494",
            "978-7-02-004249-4",
            "702004249X",
            "7-02-004249-x",
        ] {
            assert_eq!(Reference::parse(text).unwrap(), isbn, "{text}");
        }
        assert_eq!(
            Reference::parse("080442957X").unwrap(),
            Reference::Isbn("9780804429573".into())
        );
        for text in [
            "https://book.douban.com/subject/1084336/?from=x",
            "https://m.douban.com/book/subject/1084336/",
            "https://www.douban.com/doubanapp/dispatch/book/1084336",
            "1084336",
        ] {
            assert_eq!(
                Reference::parse(text).unwrap(),
                Reference::Id("1084336".into())
            );
        }
        for text in ["9787020042495", "小王子", "", "7020042495"] {
            assert!(Reference::parse(text).is_err(), "{text}");
        }
        assert_eq!(Reference::parse_exact("1984"), None);
    }

    #[test]
    fn editions_share_a_title_and_an_author() {
        let work = |title: &str, author: &str| Work {
            title: title.into(),
            creators: vec![author.into()],
            ..Work::default()
        };
        let book = work("纯粹理性批判", "康德");
        assert!(book.is_edition_of(&work("纯粹理性批判（注释本）", "[德] 伊曼努尔·康德")));
        assert!(book.is_edition_of(&work("纯粹 理性批判", "[德]康德")));
        assert!(!book.is_edition_of(&work("实践理性批判", "康德")));
        assert!(!work("美学", "黑格尔").is_edition_of(&work("美学", "朱光潜")));
        assert!(!work("美学", "甲 译").is_edition_of(&work("美学", "乙 译")));
        assert!(work("美学", "黑格尔（G. W. F. Hegel）").is_edition_of(&work("美学", "黑格尔")));
        assert!(work("美学", "黑格尔 著").is_edition_of(&work("美学", "[德]黑格尔")));
    }
}
