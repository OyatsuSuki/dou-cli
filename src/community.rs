//! 从豆瓣的各个入口查找和读取用户发表的内容。
//!
//! 豆瓣没有一个入口能找全：综合搜索四类都有但只给前一百来条，小组搜索和日记搜索各管一类，
//! 小组内搜索最准但一次只搜一个小组。这里每个方法读一个入口的一页，由调用方合并。

use crate::douban::{Douban, encode, text};
use crate::error::{Error, Result, invalid};
use crate::html::{between, plain, to_markdown, unescape};
use crate::model::WorkKind;
use crate::post::{Article, Author, Comment, Post, PostKind, PostLink};
use serde_json::Value;

/// 综合搜索能翻到的范围（起点、条数）；再往后豆瓣不给。
const MIXED_PAGES: [(usize, usize); 3] = [(0, 10), (10, 50), (60, 40)];
const GROUP_PAGE: usize = 50;
const NOTE_PAGE: usize = 20;
const USER_PAGE: usize = 20;
const REVIEW_PAGE: usize = 20;
/// 要得再多，豆瓣一次也只给这么多。
const COMMENT_PAGE: usize = 50;
/// 一篇内容最多读这么多页回复。
const COMMENT_PAGES: usize = 20;

/// 一页结果。
pub struct Batch {
    pub posts: Vec<Post>,
    /// 后面还有。
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Posted,
    Replied,
    Liked,
}

#[derive(Debug, Clone)]
pub struct Group {
    /// 数字 ID 或小组自己起的短名，两者在豆瓣都能用。
    pub id: String,
    pub name: String,
}

impl Douban {
    /// 综合搜索，四类都有，按豆瓣认为的相关程度排列。
    pub fn search_mixed(&self, words: &str, page: usize) -> Result<Batch> {
        let (start, count) = MIXED_PAGES[page];
        let path = format!("search?q={}&start={start}&count={count}", encode(words));
        let found = self.api(&path, None).map_err(|e| match e {
            // 这个接口查得太频繁时也回答“需要登录”，过一会儿就好。
            Error::Auth(message) => Error::Blocked(message),
            e => e,
        })?;
        let found = &found["contents"];
        let targets = items(found, "items")?.iter().map(|item| &item["target"]);
        let end = start + count;
        Ok(Batch {
            posts: targets.filter_map(parse_post).collect(),
            more: page + 1 < MIXED_PAGES.len() && total(found) > end,
        })
    }

    /// 在一个小组里搜帖子，没加入的公开小组也可以。
    pub fn search_group(&self, group: &str, words: &str, page: usize) -> Result<Batch> {
        let start = page * GROUP_PAGE;
        let path = format!(
            "group/{group}/search/topic?q={}&start={start}&count={GROUP_PAGE}",
            encode(words)
        );
        let found = self.api(&path, None).map_err(|e| match e {
            Error::Api { status: 404, .. } => Error::Invalid(format!("没有找到小组“{group}”")),
            e => e,
        })?;
        listing(&found, "topics", start + GROUP_PAGE)
    }

    /// 在所有小组里搜帖子。只给标题、时间和小组，而且会漏掉一些小组。
    pub fn search_all_groups(&self, words: &str, page: usize) -> Result<Batch> {
        let start = page * GROUP_PAGE;
        let path = format!(
            "group/search?cat=1013&sort=relevance&start={start}&q={}",
            encode(words)
        );
        let html = self.web_page(&self.hosts.www, &path)?;
        let posts: Vec<Post> = (html.split("<tr class=\"pl\">").skip(1))
            .filter_map(parse_group_row)
            .collect();
        Ok(Batch {
            more: posts.len() == GROUP_PAGE,
            posts,
        })
    }

    pub fn search_notes(&self, words: &str, page: usize) -> Result<Batch> {
        let (www, words) = (&self.hosts.www, encode(words));
        let start = page * NOTE_PAGE;
        // 翻页用的接口不给第一页。
        let html = if page == 0 {
            self.web_page(www, &format!("search?cat=1015&q={words}"))?
        } else {
            let path = format!("j/search?cat=1015&start={start}&q={words}");
            let found: Value = serde_json::from_str(&self.web_page(www, &path)?)?;
            let items = items(&found, "items")?.iter().map(text);
            items.collect::<Vec<_>>().join("\n")
        };
        let posts: Vec<Post> = (html.split("class=\"result\"").skip(1))
            .filter_map(parse_note)
            .collect();
        Ok(Batch {
            more: !posts.is_empty(),
            posts,
        })
    }

    pub fn user_notes(&self, user: &str, page: usize) -> Result<Batch> {
        let start = page * USER_PAGE;
        let ck = self.ck()?;
        let path = format!("user/{user}/notes?start={start}&count={USER_PAGE}&ck={ck}");
        listing(&self.api(&path, None)?, "notes", start + USER_PAGE)
    }

    pub fn user_reviews(&self, user: &str, page: usize) -> Result<Batch> {
        let start = page * USER_PAGE;
        let path = format!("user/{user}/reviews?start={start}&count={USER_PAGE}");
        listing(&self.api(&path, None)?, "reviews", start + USER_PAGE)
    }

    /// 某人的广播，新的在前。不含“想读”“看过”这类标记。
    pub fn user_statuses(&self, user: &Author, page: usize) -> Result<Batch> {
        let path = format!("people/{}/statuses?p={}", user.id, page + 1);
        let html = self.web_page(&self.hosts.www, &path)?;
        let blocks: Vec<&str> = (html.split("<div class=\"new-status status-wrapper").skip(1))
            // 转发时，后面跟着被转发的原文。
            .filter_map(|block| block.split("status-real-wrapper").next())
            .collect();
        Ok(Batch {
            more: !blocks.is_empty(),
            posts: blocks
                .into_iter()
                .filter_map(|b| parse_status(b, user))
                .collect(),
        })
    }

    /// 一个作品（包括它的其他版本）的长篇评论，热门的在前。
    ///
    /// 用的是网页：移动接口只给前 40 篇。
    pub fn work_reviews(&self, kind: WorkKind, id: &str, page: usize) -> Result<Batch> {
        let section = match kind {
            WorkKind::Game => "game",
            _ => "subject",
        };
        let start = page * REVIEW_PAGE;
        let path = format!("{section}/{id}/reviews?start={start}");
        let html = self.web_page(self.hosts.of_kind(kind), &path)?;
        // “某书的书评 (8333)”
        let heading = plain(between(&html, "<h1>", "</h1>").unwrap_or_default());
        let work = heading.rsplit_once('的').map_or("", |(work, _)| work);
        let total = heading.rsplit_once('(').map_or("", |(_, total)| total);
        let total: usize = total.trim_end_matches(')').parse().unwrap_or_default();
        let reviews = html.split("<div data-cid=\"").skip(1);
        Ok(Batch {
            posts: reviews.filter_map(|r| parse_review(r, work)).collect(),
            more: total > start + REVIEW_PAGE,
        })
    }

    /// 自己在小组里发过、回复过或喜欢过的帖子。页面上的时间是最后回复的时间，所以不取。
    pub fn my_topics(&self, activity: Activity, page: usize) -> Result<Batch> {
        let session = self.session()?;
        let start = page * GROUP_PAGE;
        let section = match activity {
            Activity::Posted => "publish",
            Activity::Replied => "reply",
            Activity::Liked => "likes",
        };
        let path = format!("group/people/{}/{section}?start={start}", session.user_id);
        let html = self.web_page(&self.hosts.www, &path)?;
        let mut posts: Vec<Post> = html.split("<tr").filter_map(parse_group_row).collect();
        if activity == Activity::Posted {
            for post in &mut posts {
                post.author.id = session.user_id.clone();
                post.author.name = session.name.clone().unwrap_or_default();
            }
        }
        Ok(Batch {
            posts,
            more: next_start(&html, start).is_some(),
        })
    }

    pub fn joined_groups(&self) -> Result<Vec<Group>> {
        let user = &self.session()?.user_id;
        let html = self.web_page(&self.hosts.www, &format!("group/people/{user}/joins"))?;
        let titles = html.split("<div class=\"title\">").skip(1);
        let groups = titles.filter_map(|title| {
            let link = title.split_once("</a>")?.0;
            Some(Group {
                id: between(link, "/group/", "/")?.to_string(),
                name: unescape(between(link, "title=\"", "\"")?),
            })
        });
        Ok(groups.collect())
    }

    /// 按数字 ID 或自己起的短名找到一个用户。
    pub fn user(&self, id: &str) -> Result<Author> {
        let user = self
            .api(&format!("user/{}", encode(id)), None)
            .map_err(|e| match e {
                Error::Api { status: 404, .. } => Error::Invalid(format!("没有找到用户“{id}”")),
                e => e,
            })?;
        Ok(parse_author(&user))
    }

    /// 全文，不含回复。
    pub fn article(&self, link: &PostLink) -> Result<Article> {
        let path = format!("{}?{}", link.api_path(), link.api_query());
        let found = self.api(&path, None).map_err(|e| match e {
            Error::Api { status: 404, .. } => {
                Error::Invalid(format!("这篇{}不存在或已被删除", link.kind.label()))
            }
            Error::Api { status: 403, .. } if link.api_query().is_empty() => Error::Invalid(
                "豆瓣不让直接打开这个链接。请先用 dou search 找到这篇内容，再用结果里的完整链接（带 _spm_id）".into(),
            ),
            e => e,
        })?;
        let mut post = parse_post(&found)
            .filter(|p| p.id == link.id)
            .ok_or_else(|| Error::Parse("返回的内容与链接不符".into()))?;
        // 返回的地址可能缺少来源标记，以传入的为准。
        post.url = link.web_url(&post.url);
        let text = match link.kind {
            PostKind::Status if found["content"].is_null() => text(&found["text"]),
            _ => to_markdown(found["content"].as_str().unwrap_or_default()),
        };
        Ok(Article {
            post,
            text,
            comments: None,
        })
    }

    /// 回复，以及是否已经读全。
    pub fn comments(&self, link: &PostLink) -> Result<(Vec<Comment>, bool)> {
        let mut comments = Vec::new();
        let mut is_complete = true;
        for page in 0..COMMENT_PAGES {
            let start = page * COMMENT_PAGE;
            let path = format!(
                "{}/comments?start={start}&count={COMMENT_PAGE}&{}",
                link.api_path(),
                link.api_query()
            );
            let found = self.api(&path, None)?;
            let threads = items(&found, "comments")?;
            for thread in threads {
                comments.push(parse_comment(thread, None));
                let author = text(&thread["author"]["name"]);
                let replies = thread["replies"].as_array().map_or(&[][..], Vec::as_slice);
                is_complete &= count(&thread["total_replies"]) <= replies.len() as u64;
                comments.extend(replies.iter().map(|r| parse_comment(r, Some(&author))));
            }
            if threads.is_empty() || total(&found) <= start + COMMENT_PAGE {
                return Ok((comments, is_complete));
            }
        }
        Ok((comments, false))
    }
}

fn items<'a>(page: &'a Value, name: &str) -> Result<&'a Vec<Value>> {
    (page[name].as_array()).ok_or_else(|| Error::Parse(format!("返回的内容缺少 {name}")))
}

fn total(page: &Value) -> usize {
    count(&page["total"]) as usize
}

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

/// 移动接口的一页列表；`end` 是这一页的末尾。
fn listing(page: &Value, name: &str, end: usize) -> Result<Batch> {
    Ok(Batch {
        posts: items(page, name)?.iter().filter_map(parse_post).collect(),
        more: total(page) > end,
    })
}

fn parse_author(user: &Value) -> Author {
    Author {
        name: text(&user["name"]),
        id: text(&user["id"]),
    }
}

/// 移动接口里的一篇内容。各处的字段名不同，取有的那个；播客等不支持的返回 `None`。
fn parse_post(item: &Value) -> Option<Post> {
    let mut post = [&item["url"], &item["uri"]]
        .into_iter()
        .find_map(|url| Post::new(url.as_str()?))?;
    let owner = &item["owner"];
    let is_in_group = owner["type"] == "group";
    let author = [&item["author"], &item["user"], owner]
        .into_iter()
        .find(|a| a.is_object());
    if let Some(author) = author.filter(|_| !is_in_group) {
        post.author = parse_author(author);
    }
    let group = if is_in_group { owner } else { &item["group"] };
    let about = [
        &group["name"],
        &item["subject"]["title"],
        &item["subject_label"]["title"],
    ];
    let about = about.into_iter().map(text).find(|t| !t.is_empty());
    post.about = about
        .unwrap_or_default()
        .trim_matches(['《', '》'])
        .to_string();
    post.title = text(&item["title"]);
    post.excerpt = plain(&text(&item["abstract"]));
    post.created_at = text(&item["create_time"]);
    // 综合搜索把数字写在一句话里：“觅 31赞 · 5回复”。
    let summary = text(&item["card_subtitle"]);
    let likes = [
        "likers_count",
        "like_count",
        "reactions_count",
        "useful_count",
    ];
    let likes = likes.iter().map(|name| count(&item[*name])).max();
    post.likes = likes.unwrap_or_default().max(number_before(&summary, "赞"));
    post.replies = count(&item["comments_count"]).max(number_before(&summary, "回复"));
    Some(post)
}

/// 网页列表下一页的起点；必须在当前页之后，以免来回翻。
pub(crate) fn next_start(html: &str, current: usize) -> Option<usize> {
    let next = between(html, "<link rel=\"next\" href=\"", "\"")?;
    let digits = next.split_once("start=")?.1;
    let digits: String = digits.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|start| *start > current)
}

fn number_before(text: &str, unit: &str) -> u64 {
    let Some((before, _)) = text.split_once(unit) else {
        return 0;
    };
    let digits = before.trim_end();
    let start = digits.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    digits[start..].parse().unwrap_or_default()
}

/// 全站小组搜索里的一行。
fn parse_group_row(row: &str) -> Option<Post> {
    let link = between(row, "<a ", "</a>")?;
    let mut post = Post::new(&unescape(between(link, "href=\"", "\"")?))?;
    post.title = unescape(between(link, "title=\"", "\"")?);
    let time = between(row, "td-time", "</td>").unwrap_or_default();
    post.created_at = between(time, "title=\"", "\"").unwrap_or_default().into();
    let (_, rest) = row.split_once("td-reply")?;
    post.replies = number_before(&plain(&format!("<{rest}")), "回复");
    let group = rest.rsplit_once("</a>").map_or("", |(before, _)| before);
    let group = group.rsplit_once('>').map_or("", |(_, name)| name);
    post.about = unescape(group).trim().into();
    Some(post)
}

/// 日记搜索里的一条。作者只有名字，没有时间；标题和摘要可能被截短。
fn parse_note(html: &str) -> Option<Post> {
    let id: String = html
        .split_once("sid: ")?
        .1
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let mut post = Post::new(&format!("https://www.douban.com/note/{id}/"))?;
    let title = html.split_once("</a></h3>")?.0.rsplit_once('>')?.1;
    post.title = unescape(title).trim().into();
    let info = between(html, "class=\"info\">", "</div>").unwrap_or_default();
    post.likes = number_before(&plain(info), "人喜欢");
    let author = info.rsplit_once("</span>").map_or(info, |(_, name)| name);
    post.author.name = plain(author);
    post.excerpt = plain(between(html, "<p>", "</p>").unwrap_or_default());
    Some(post)
}

/// 作品评论列表里的一篇。
fn parse_review(html: &str, work: &str) -> Option<Post> {
    let heading = between(html, "<h2>", "</h2>")?;
    let mut post = Post::new(between(heading, "href=\"", "\"")?)?;
    post.title = plain(heading);
    post.about = work.into();
    let author = between(html, "<header", "class=\"name\">").unwrap_or_default();
    let author = author.rsplit_once("/people/").map_or("", |(_, id)| id);
    post.author = Author {
        id: author.split('/').next().unwrap_or_default().into(),
        name: plain(between(html, "class=\"name\">", "</a>").unwrap_or_default()),
    };
    let time = html.split_once("main-meta\"").map_or("", |(_, rest)| rest);
    post.created_at = between(time, ">", "<").unwrap_or_default().trim().into();
    // 后面是“(展开)”，前面可能有剧透提示。
    let excerpt = between(html, "class=\"short-content\">", "&nbsp;(").unwrap_or_default();
    let excerpt = match excerpt.split_once("spoiler-tip") {
        Some((_, rest)) => rest.split_once("</p>").map_or("", |(_, text)| text),
        None => excerpt,
    };
    post.excerpt = plain(excerpt);
    let useful = html
        .split_once("action-btn up")
        .map_or("", |(_, rest)| rest);
    let useful = between(useful, ">", "</a>").unwrap_or_default();
    post.likes = useful.trim().parse().unwrap_or_default();
    post.replies = number_before(html, "回应</a>");
    Some(post)
}

/// 个人广播页里的一条；没有文字的和书影音标记返回 `None`。
fn parse_status(html: &str, author: &Author) -> Option<Post> {
    if html.contains("block-subject") {
        return None;
    }
    // 新版“动态”的链接在标题上，旧式广播的在单独的属性里。
    let heading = between(html, "<div class=\"title\">", "</div>").unwrap_or_default();
    let url = between(html, "data-status-url=\"", "\"").or(between(heading, "href=\"", "\""))?;
    let mut post = Post::new(&unescape(url))?;
    if post.kind != PostKind::Status {
        return None;
    }
    let after = |name: &str| html.split_once(name).map_or("", |(_, rest)| rest);
    let number = |name: &str| {
        let value = between(after(name), "data-count=\"", "\"");
        value.and_then(|n| n.parse().ok()).unwrap_or_default()
    };
    post.author = author.clone();
    // 豆瓣的标签里有个多余的花括号：`<a href="…"}>`，不影响按尖括号切分。
    post.title = plain(heading);
    post.excerpt = plain(between(html, "<blockquote>", "</blockquote>").unwrap_or_default());
    post.created_at = between(after("created_at\""), "title=\"", "\"")
        .unwrap_or_default()
        .into();
    post.likes = number("like-count");
    post.replies = number("new-reply");
    (!post.heading().is_empty()).then_some(post)
}

fn parse_comment(comment: &Value, thread_author: Option<&str>) -> Comment {
    let quoted = comment["ref_comment"]["author"]["name"].as_str();
    Comment {
        author: parse_author(&comment["author"]),
        created_at: text(&comment["create_time"]),
        text: text(&comment["text"]),
        likes: count(&comment["vote_count"]),
        reply_to: quoted.or(thread_author).unwrap_or_default().into(),
    }
}

/// 用户写的主页链接、数字 ID 或短名。
pub fn user_id(target: &str) -> Result<&str> {
    let id = match target.split_once("/people/") {
        Some((_, rest)) => rest.split(['/', '?']).next().unwrap_or_default(),
        None => target,
    };
    if id.is_empty() || id.contains(['/', '?', '&', '#']) || id.contains(char::is_whitespace) {
        return invalid(format!(
            "“{target}”不是用户主页链接或 ID。昵称可以重复，请打开对方的主页，复制网址"
        ));
    }
    Ok(id)
}

/// 小组链接里的 ID 或短名。
pub fn group_id(url: &str) -> Option<&str> {
    let id = url.split_once("douban.com/group/")?.1;
    let id = id.split(['/', '?', '#']).next()?;
    (!id.is_empty()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_result_rows_are_read() {
        let row = r#"<td class="td-subject"><a class="" href="https://www.douban.com/group/topic/11/?_spm_id=QUJD"
            title="读《甲》&amp;乙">读《甲》…</a></td>
            <td class="td-time" title="2026-01-02 03:04:05"><span>1月2日</span></td>
            <td class="td-reply" nowrap="nowrap"><span class="">12回复</span></td>
            <td><a href="https://www.douban.com/group/99/" class="">读书组</a></td></tr>"#;
        let post = parse_group_row(row).unwrap();
        assert_eq!(post.title, "读《甲》&乙");
        assert_eq!(
            post.url,
            "https://www.douban.com/group/topic/11/?_spm_id=QUJD"
        );
        assert_eq!((post.replies, post.about.as_str()), (12, "读书组"));
        assert_eq!(post.created_at, "2026-01-02 03:04:05");

        let note = r#"><h3><span>[日记] </span>&nbsp;<a href="x" onclick="moreurl(this,{sid: 22, q: '1'})" >某篇日记</a></h3>
            <div class="info"> 9 人喜欢 <span class="separator">&nbsp;/&nbsp;</span> 某 人 </div></div><p>摘要</p>"#;
        let post = parse_note(note).unwrap();
        assert_eq!((post.id.as_str(), post.title.as_str()), ("22", "某篇日记"));
        assert_eq!((post.likes, post.author.name.as_str()), (9, "某 人"));
        assert_eq!(post.excerpt, "摘要");

        let review = r#"33"><header class="main-hd"><a href="https://www.douban.com/people/7/" class="avator"></a>
            <a href="https://www.douban.com/people/7/" class="name">某人</a>
            <span content="2009-11-14" class="main-meta">2009-11-14 20:03:55</span></header>
            <h2><a href="https://book.douban.com/review/33/">某篇评论</a></h2>
            <div class="short-content"><p class="spoiler-tip">可能有剧透</p> 开头... &nbsp;(<a>展开</a>)</div>
            <a class="action-btn up" title="有用"> 67 </a><a class="reply ">16回应</a>"#;
        let post = parse_review(review, "某书").unwrap();
        assert_eq!((post.id.as_str(), post.title.as_str()), ("33", "某篇评论"));
        assert_eq!(
            (post.author.id.as_str(), post.excerpt.as_str()),
            ("7", "开头...")
        );
        assert_eq!((post.likes, post.replies), (67, 16));
        assert_eq!(post.created_at, "2009-11-14 20:03:55");
    }

    #[test]
    fn marks_and_silent_posts_are_not_statuses() {
        let author = Author::default();
        let topic = r#"" data-atype="topic"><div class="title"><a href="https://www.douban.com/topic/5/?_spm_id=QQ"}>一句话</a></div>
            <span class="created_at" title="2026-01-01 00:00:00"></span><a class="new-reply " data-count="3"></a><span class="count like-count" data-count="4">"#;
        let post = parse_status(topic, &author).unwrap();
        assert_eq!(
            (post.title.as_str(), post.likes, post.replies),
            ("一句话", 4, 3)
        );
        assert_eq!(post.url, "https://www.douban.com/topic/5/?_spm_id=QQ");
        let saying = r#"" data-status-url="https://www.douban.com/people/1/status/6/?_spm_id=QQ"><blockquote><p>说的话</p></blockquote>"#;
        assert_eq!(parse_status(saying, &author).unwrap().heading(), "说的话");
        let silent = saying.replace("说的话", "");
        assert_eq!(parse_status(&silent, &author), None);
        let mark = saying.replace("<p>", "<div class=\"block block-subject\">");
        assert_eq!(parse_status(&mark, &author), None);
    }

    #[test]
    fn users_are_named_by_link_or_id() {
        assert_eq!(
            user_id("https://www.douban.com/people/abc/?x=1").unwrap(),
            "abc"
        );
        assert_eq!(user_id("123").unwrap(), "123");
        assert!(user_id("https://www.douban.com/note/1/").is_err());
        assert!(user_id("某 人").is_err());
    }
}
