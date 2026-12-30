//! 豆列：用户把作品和文章收在一起的清单。
//!
//! 用的是网页：移动接口读不到自己的非公开豆列。

use crate::community::{Batch, next_start};
use crate::douban::{Douban, text};
use crate::error::{Error, Result};
use crate::html::{attribute, between, plain, unescape};
use crate::model::{Work, WorkKind};
use crate::post::{Author, Post, PostKind, PostLink};
use serde::{Deserialize, Serialize};

const ITEM_PAGE: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Doulist {
    pub id: String,
    pub name: String,
    pub url: String,
    /// 是这个人创建的；否则是关注的。
    pub own: bool,
    pub private: bool,
    pub items: usize,
    pub updated_at: String,
}

/// 自己的豆列可以修改的部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub name: String,
    pub about: String,
    pub private: bool,
    /// 豆瓣的分类，提交时要带上，否则会被清掉。
    pub tags: Vec<String>,
}

/// 豆瓣给每种内容的编号，和内容的 ID 一起才能确定是哪一个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemKey {
    category: String,
    id: String,
}

impl ItemKey {
    pub fn of_work(kind: WorkKind, id: &str) -> Self {
        let category = match kind {
            WorkKind::Book => "1001",
            WorkKind::Movie | WorkKind::Tv => "1002",
            WorkKind::Music => "1003",
            WorkKind::Game => "3114",
        };
        ItemKey {
            category: category.into(),
            id: id.into(),
        }
    }

    pub fn of_post(link: &PostLink) -> Self {
        let category = match link.kind {
            PostKind::Status if !link.is_topic => "3055",
            // 小组帖子和新版“动态”。
            PostKind::Topic | PostKind::Status => "1013",
            PostKind::Note => "1015",
            PostKind::Review => "1012",
            PostKind::Annotation => "3049",
        };
        ItemKey {
            category: category.into(),
            id: link.id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// 豆列里分不出电影和剧集，一律写成电影。
    Work(Work),
    Post(Post),
    /// dou 不支持的内容，例如播客。
    Other {
        title: String,
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: ItemKey,
    pub content: Content,
    /// 收进豆列时写的附言。
    pub comment: String,
    pub added_at: String,
}

impl Item {
    pub fn title(&self) -> String {
        match &self.content {
            Content::Work(work) => work.title.clone(),
            Content::Post(post) => post.heading(),
            Content::Other { title, .. } => title.clone(),
        }
    }
}

/// 一个豆列的全部内容。
pub struct Contents {
    pub name: String,
    /// 自己创建的，可以修改。
    pub own: bool,
    pub private: bool,
    pub items: Vec<Item>,
    /// 已被删除或没有权限查看的条目数。
    pub unavailable: usize,
}

impl Douban {
    /// 一个人的豆列，自己创建的在前，然后是关注的。
    pub fn doulists(&self, user: &str) -> Result<Vec<Doulist>> {
        let mut doulists = Vec::new();
        for (section, own) in [("all", true), ("collect", false)] {
            let mut start = Some(0);
            while let Some(from) = start {
                let path = format!("people/{user}/doulists/{section}?start={from}");
                let html = self.web_page(&self.hosts.www, &path)?;
                let list = html.split_once("doulist-list").map_or("", |(_, rest)| rest);
                doulists.extend(
                    list.split("<li>")
                        .filter_map(|entry| parse_doulist(entry, own)),
                );
                start = next_start(&html, from);
            }
        }
        Ok(doulists)
    }

    pub fn doulist(&self, id: &str) -> Result<Contents> {
        let mut contents = Contents {
            name: String::new(),
            own: false,
            private: false,
            items: Vec::new(),
            unavailable: 0,
        };
        let mut start = Some(0);
        while let Some(from) = start {
            let html = self.doulist_page(id, &format!("start={from}"))?;
            let head = between(&html, "<h1>", "</h1>").unwrap_or_default();
            contents.name = plain(head);
            contents.own = is_own(&html);
            contents.private = head.contains("is-private");
            for item in item_blocks(&html) {
                match parse_item(item) {
                    Some(item) => contents.items.push(item),
                    None => contents.unavailable += 1,
                }
            }
            start = next_start(&html, from);
        }
        Ok(contents)
    }

    /// 豆列里的文章，不含作品。
    pub fn doulist_posts(&self, id: &str, page: usize) -> Result<Batch> {
        let start = page * ITEM_PAGE;
        // 10 是“图文”，豆瓣会跳过作品，少翻很多页。
        let html = self.doulist_page(id, &format!("sub_type=10&sort=time&start={start}"))?;
        let name = plain(between(&html, "<h1>", "</h1>").unwrap_or_default());
        let items = item_blocks(&html).filter_map(parse_item);
        let posts = items.filter_map(|item| match item.content {
            Content::Post(post) => Some(Post {
                doulists: vec![name.clone()],
                ..post
            }),
            _ => None,
        });
        Ok(Batch::new(
            posts.collect(),
            next_start(&html, start).is_some(),
        ))
    }

    fn doulist_page(&self, id: &str, query: &str) -> Result<String> {
        self.web_page(&self.hosts.www, &format!("doulist/{id}/?{query}"))
            .map_err(|e| match e {
                Error::Api { status: 404, .. } => {
                    Error::Invalid(format!("豆列 {id} 不存在，或者你不能查看"))
                }
                e => e,
            })
    }

    /// 自己的豆列的设置；不是自己创建的返回 `None`。
    pub fn doulist_settings(&self, id: &str) -> Result<Option<Settings>> {
        if !is_own(&self.doulist_page(id, "")?) {
            return Ok(None);
        }
        let html = self.web_page(&self.hosts.www, &format!("doulist/{id}/edit"))?;
        parse_settings(&html)
            .map(Some)
            .ok_or_else(|| Error::Parse("没有读懂豆列的修改页，请到网页上修改".into()))
    }

    pub fn save_doulist_settings(&self, id: &str, settings: &Settings) -> Result<()> {
        let mut form = vec![
            ("dl_title", settings.name.clone()),
            ("dl_about", settings.about.clone()),
            ("dl_private", settings.private.to_string()),
            ("dl_submit", "更新豆列".into()),
        ];
        form.extend(settings.tags.iter().map(|tag| ("dl_tags", tag.clone())));
        self.web_post(&format!("doulist/{id}/edit"), &form)
            .map(drop)
    }

    /// 新建豆列，返回它的 ID。参数以网页脚本 `doulist_dialog.js` 为准，下面两个也是。
    pub fn create_doulist(&self, name: &str, private: bool) -> Result<String> {
        let form = [("title", name.into()), ("is_private", private.to_string())];
        let created = self.web_post("j/doulist/add", &form)?;
        match text(&created["id"]) {
            id if id.is_empty() => Err(Error::Parse("没有拿到新豆列的 ID".into())),
            id => Ok(id),
        }
    }

    /// 加进豆列，不发广播。已经在里面的会改掉附言。
    pub fn add_to_doulist(&self, id: &str, item: &ItemKey, comment: &str) -> Result<()> {
        let form = [
            ("sid", item.id.clone()),
            ("skind", item.category.clone()),
            ("comment", comment.into()),
            ("sync_to_mb", String::new()),
        ];
        let path = format!("j/doulist/{id}/additem");
        self.web_post(&path, &form).map(drop)
    }

    pub fn remove_from_doulist(&self, id: &str, item: &ItemKey) -> Result<()> {
        let form = [("tid", item.id.clone()), ("tkind", item.category.clone())];
        let path = format!("j/doulist/{id}/removeitem");
        self.web_post(&path, &form).map(drop)
    }
}

/// 豆列链接里的 ID。
pub fn doulist_id(url: &str) -> Option<&str> {
    let rest = url.split_once("douban.com/doulist/")?.1;
    let id = rest.split(['/', '?', '#']).next()?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

fn is_own(html: &str) -> bool {
    html.contains("class=\"doulist-admin\"")
}

fn parse_settings(html: &str) -> Option<Settings> {
    let form = between(html, "id=\"doulist-form\"", "</form>")?;
    let inputs = || form.split("<input").skip(1);
    let named = |name: &'static str| {
        inputs().filter(move |tag| attribute(tag, "name").as_deref() == Some(name))
    };
    let is_checked =
        |tag: &&str| (tag.split('>').next()).is_some_and(|tag| tag.contains("checked"));
    let about = between(form, "name=\"dl_about\"", "</textarea>")?;
    let private = named("dl_private").find(is_checked)?;
    // 页面脚本里有一个写着 {t} 的模板，不是真正的分类。
    let tags = named("dl_tags").filter(is_checked);
    let tags = tags.filter_map(|tag| attribute(tag, "value").filter(|t| t != "{t}"));
    Some(Settings {
        name: attribute(named("dl_title").next()?, "value")?,
        about: unescape(about.split_once('>')?.1).replace("\r\n", "\n"),
        private: attribute(private, "value")? == "true",
        tags: tags.collect(),
    })
}

fn parse_doulist(entry: &str, own: bool) -> Option<Doulist> {
    let heading = between(entry, "<h3>", "</h3>")?;
    let id = doulist_id(between(heading, "href=\"", "\"")?)?;
    // “2026-07-31 01:44:27 更新 · 读过7/118本”
    let meta = plain(between(entry, "class=\"meta\">", "</div>").unwrap_or_default());
    let count = meta.rsplit_once('/').map_or("", |(_, count)| count);
    let count = count.trim_end_matches(|c: char| !c.is_ascii_digit());
    Some(Doulist {
        id: id.into(),
        name: plain(heading),
        url: format!("https://www.douban.com/doulist/{id}/"),
        own,
        private: heading.contains("is-private"),
        items: count.parse().unwrap_or_default(),
        updated_at: meta.split("更新").next().unwrap_or_default().trim().into(),
    })
}

fn item_blocks(html: &str) -> impl Iterator<Item = &str> {
    html.split("class=\"doulist-item\"").skip(1)
}

/// 豆列里的一条；已被删除的返回 `None`。
fn parse_item(html: &str) -> Option<Item> {
    let data = |name: &str| {
        let value = between(html, &format!("data-{name}=\""), "\"")?;
        Some(unescape(value).trim().to_string())
    };
    let key = ItemKey {
        category: data("cate")?,
        id: data("id")?,
    };
    let (title, url) = (data("title")?, data("url")?);
    let details = between(html, "class=\"abstract\">", "</div>").unwrap_or_default();
    let work_kind = match key.category.as_str() {
        "1001" => Some(WorkKind::Book),
        "1002" => Some(WorkKind::Movie),
        "1003" => Some(WorkKind::Music),
        "3114" => Some(WorkKind::Game),
        _ => None,
    };
    let content = if let Some(kind) = work_kind {
        let mut work = parse_work(kind, &key.id, title, details);
        let rating = between(html, "class=\"rating_nums\">", "<");
        work.douban_rating = rating.and_then(|r| r.parse().ok());
        let count = between(html, "<span>(", "人评价)");
        work.rating_count = count.and_then(|n| n.parse().ok()).unwrap_or_default();
        Content::Work(work)
    } else if let Some(mut post) = Post::new(&url) {
        let author = between(html, "class=\"meta\">", "</div>").unwrap_or_default();
        post.author.name = plain(author);
        post.author.id = people_id(author).into();
        post.excerpt = plain(details);
        post.title = title;
        // 旧式广播没有标题，给出的是“某人的广播”。
        if let Some(name) = post
            .title
            .strip_suffix("的广播")
            .filter(|_| author.is_empty())
        {
            post.author = Author {
                name: name.into(),
                id: people_id(&url).into(),
            };
            post.title.clear();
            let said = between(html, "class=\"status-text\">", "</div>");
            post.excerpt = plain(said.unwrap_or_default());
        }
        Content::Post(post)
    } else {
        Content::Other { title, url }
    };
    let comment = between(html, "<blockquote class=\"comment\">", "</blockquote>");
    let comment = plain(comment.unwrap_or_default());
    let comment = comment.strip_prefix("评语：").unwrap_or(&comment);
    let time = between(html, "<time class=\"time\">", "</time>");
    Some(Item {
        key,
        content,
        comment: comment.trim().into(),
        added_at: time.unwrap_or_default().trim().into(),
    })
}

fn people_id(html: &str) -> &str {
    between(html, "/people/", "/").unwrap_or_default()
}

/// 说明是一行行的“作者: 某人”，各类作品的名目不同。
fn parse_work(kind: WorkKind, id: &str, title: String, details: &str) -> Work {
    let mut work = Work {
        kind,
        id: id.into(),
        title,
        ..Work::default()
    };
    for line in details.split("<br") {
        // 切开后可能剩下标签的结尾“/>”。
        let line = plain(line.trim_start_matches([' ', '/', '>']));
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let values = || value.split(" / ").map(|v| v.trim().to_string()).collect();
        match name.trim() {
            "作者" | "导演" | "表演者" | "开发商" => work.creators = values(),
            "主演" => work.actors = values(),
            "类型" => work.genres = values(),
            "制片国家/地区" => work.countries = values(),
            "出版社" | "出版者" | "发行商" => work.publishers = values(),
            "出版时间" | "年份" | "发行时间" | "发行日期" => {
                work.pubdate = value.trim().into();
            }
            _ => {}
        }
    }
    work
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_works_articles_or_gone() {
        let book = r#" ><div class="bd doulist-subject"><a data-id="7" data-cate="1001"
            data-url="https://book.douban.com/subject/7/" data-title="甲 &amp; 乙"></a></div>
            <span class="rating_nums">8.1</span> <span>(12人评价)</span>
            <div class="abstract"> 作者: 某人 / 另一人 <br /> 出版社: 某社 <br /> 出版时间: 2003-8 </div>
            <blockquote class="comment"><span>评语：</span>好 &lt;书&gt;</blockquote>
            <time class="time">2026-01-02 03:04:05</time>"#;
        let item = parse_item(book).unwrap();
        assert_eq!(item.key, ItemKey::of_work(WorkKind::Book, "7"));
        assert_eq!(
            (item.comment.as_str(), item.added_at.as_str()),
            ("好 <书>", "2026-01-02 03:04:05")
        );
        let Content::Work(work) = item.content else {
            panic!("应为作品");
        };
        assert_eq!(work.title, "甲 & 乙");
        assert_eq!((work.douban_rating, work.rating_count), (Some(8.1), 12));
        assert_eq!(work.creators, ["某人", "另一人"]);
        assert_eq!(
            (work.publishers, work.pubdate.as_str()),
            (vec!["某社".into()], "2003-8")
        );

        let status = r#"<a data-id="9" data-cate="3055" data-title="某人的广播"
            data-url="https://www.douban.com/people/5/status/9/?_spm_id=QQ"></a>
            <div class="status-text"><span>说的话</span></div>"#;
        let item = parse_item(status).unwrap();
        assert_eq!(
            item.key,
            ItemKey::of_post(
                &PostLink::parse("https://www.douban.com/people/5/status/9/").unwrap()
            )
        );
        assert_eq!(item.title(), "说的话");
        assert_eq!(parse_item(">该内容你没有权限查看或已被作者删除。"), None);
    }

    #[test]
    fn settings_keep_the_chosen_categories() {
        let html = r#"<form id="doulist-form" method="post">
            <input name="dl_title" type="text" value="书 &amp; 影"/>
            <textarea name="dl_about" rows="5">第一行
第二行 &#34;引&#34;</textarea>
            <input type="checkbox" value="电影" name="dl_tags" />
            <input type="checkbox" checked value="读书" name="dl_tags" />
            <input type="checkbox" checked="checked" value="{t}" name="dl_tags" />
            <input type="radio" name="dl_private" value="false" id="a"

              >
            <input type="radio" name="dl_private" value="true" id="b"
              checked
              ></form>"#;
        let settings = parse_settings(html).unwrap();
        assert_eq!(
            settings,
            Settings {
                name: "书 & 影".into(),
                about: "第一行\n第二行 \"引\"".into(),
                private: true,
                tags: vec!["读书".into()],
            }
        );
    }

    #[test]
    fn doulists_are_listed_with_their_size() {
        let entry = r#"<h3><a href="https://www.douban.com/doulist/12/">书单</a> <i class="is-private"></i></h3>
            <div class="meta"> 2026-07-31 01:44:27&nbsp;更新 <span>· </span> 读过7/118本 </div>"#;
        let doulist = parse_doulist(entry, true).unwrap();
        assert_eq!((doulist.id.as_str(), doulist.name.as_str()), ("12", "书单"));
        assert_eq!((doulist.items, doulist.private), (118, true));
        assert_eq!(doulist.updated_at, "2026-07-31 01:44:27");
        assert_eq!(
            doulist_id("https://www.douban.com/doulist/12?x=1"),
            Some("12")
        );
        assert_eq!(doulist_id("https://www.douban.com/note/12/"), None);
    }
}
