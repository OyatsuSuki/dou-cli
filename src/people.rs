//! 人、小组和豆列各自的介绍，以及谁关注了谁。

use crate::community::{Batch, count, next_start, parse_author};
use crate::douban::{Douban, encode, text};
use crate::error::{Error, Result};
use crate::html::{between, plain, unescape};
use crate::post::Author;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Following,
    Followers,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Contact {
    /// 数字 ID 或自己起的短名，两者在豆瓣都能用。
    pub id: String,
    pub name: String,
    pub url: String,
    /// 常居地，只有自己关注的人才给。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub location: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub url: String,
    pub intro: String,
    pub location: String,
    pub registered_at: String,
    pub following: u64,
    pub followers: u64,
    /// 我关注了对方。
    pub followed_by_me: bool,
    pub follows_me: bool,
    pub books_done: u64,
    pub movies_done: u64,
    pub music_done: u64,
    pub notes: u64,
    pub reviews: u64,
    pub statuses: u64,
    pub groups: u64,
}

/// 我在小组里的身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Stranger,
    Member,
    Manager,
    Banned,
    /// 已申请，等待通过。
    Requested,
}

impl Role {
    /// 编号以小组页面的脚本为准。
    fn parse(code: u64) -> Self {
        match code {
            1001 => Role::Member,
            1002 => Role::Manager,
            1004 => Role::Banned,
            1005 | 1006 => Role::Requested,
            _ => Role::Stranger,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupProfile {
    pub id: String,
    pub name: String,
    pub url: String,
    pub intro: String,
    pub created_at: String,
    pub owner: Author,
    pub members: u64,
    pub joined: bool,
    #[serde(skip)]
    pub role: Role,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoulistProfile {
    pub id: String,
    pub name: String,
    pub url: String,
    pub intro: String,
    pub owner: Author,
    pub created_at: String,
    pub updated_at: String,
    pub items: u64,
    pub followers: u64,
    pub followed_by_me: bool,
    pub private: bool,
}

impl GroupProfile {
    pub fn manages(&self) -> bool {
        self.role == Role::Manager
    }
}

impl Douban {
    pub fn profile(&self, id: &str) -> Result<Profile> {
        let user = self.api(&format!("user/{}", encode(id)), None)?;
        let number = |name: &str| count(&user[name]);
        Ok(Profile {
            id: text(&user["id"]),
            name: text(&user["name"]),
            url: person_url(&text(&user["id"])),
            intro: text(&user["intro"]),
            location: text(&user["loc"]["name"]),
            registered_at: text(&user["reg_time"]),
            following: number("following_count"),
            followers: number("followers_count"),
            followed_by_me: user["followed"] == true,
            follows_me: user["following_me"] == true,
            books_done: number("book_collected_count"),
            movies_done: number("movie_collected_count"),
            music_done: number("music_collected_count"),
            notes: number("notes_count"),
            reviews: number("reviews_count"),
            statuses: number("statuses_count"),
            groups: number("joined_group_count"),
        })
    }

    pub fn group_profile(&self, group: &str) -> Result<GroupProfile> {
        let path = format!("group/{}", encode(group));
        let found = self.api(&path, None).map_err(|e| match e {
            Error::Api { status: 404, .. } => Error::Invalid(format!("没有找到小组“{group}”")),
            e => e,
        })?;
        let id = text(&found["id"]);
        let role = Role::parse(count(&found["member_role"]));
        Ok(GroupProfile {
            url: format!("https://www.douban.com/group/{id}/"),
            id,
            name: text(&found["name"]),
            intro: text(&found["desc"]),
            created_at: text(&found["create_time"]),
            owner: parse_author(&found["owner"]),
            members: count(&found["member_count"]),
            joined: matches!(role, Role::Member | Role::Manager),
            role,
        })
    }

    /// 自己的非公开豆列读不到，返回 `None`。
    pub fn doulist_profile(&self, id: &str) -> Result<Option<DoulistProfile>> {
        let found: Value = match self.api(&format!("doulist/{id}"), None) {
            Ok(found) => found,
            Err(Error::Api { status: 403, .. }) => return Ok(None),
            Err(Error::Api {
                status: 400 | 404, ..
            }) => {
                return Err(Error::Invalid(format!("没有找到豆列 {id}")));
            }
            Err(e) => return Err(e),
        };
        Ok(Some(DoulistProfile {
            id: id.into(),
            name: text(&found["title"]),
            url: format!("https://www.douban.com/doulist/{id}/"),
            intro: text(&found["desc"]),
            owner: parse_author(&found["owner"]),
            created_at: text(&found["create_time"]),
            updated_at: text(&found["update_time"]),
            items: count(&found["items_count"]),
            followers: count(&found["followers_count"]),
            followed_by_me: found["is_follow"] == true,
            private: found["is_private"] == true,
        }))
    }

    /// 一个人关注的人，或关注这个人的人。自己的和别人的在不同的页面上。
    pub fn contacts(&self, user: &str, relation: Relation, page: usize) -> Result<Batch<Contact>> {
        let is_me = self.session()?.user_id == user;
        let (path, page_size, entry) = match (relation, is_me) {
            (Relation::Following, true) => ("contacts/list?tag=0&".into(), 20, "<li id=\"u"),
            (Relation::Followers, true) => ("contacts/rlist?".into(), 20, "<li id=\"u"),
            (Relation::Following, false) => {
                (format!("people/{user}/contacts?"), 45, "<dl class=\"obu\"")
            }
            (Relation::Followers, false) => (
                format!("people/{user}/rev_contacts?"),
                45,
                "<dl class=\"obu\"",
            ),
        };
        let start = page * page_size;
        let html = self.web_page(&self.hosts.www, &format!("{path}start={start}"))?;
        // “某人关注的人(301)”
        let heading = plain(between(&html, "<h1>", "</h1>").unwrap_or_default());
        let total = heading
            .rsplit_once('(')
            .and_then(|(_, n)| n.trim_end_matches(')').parse().ok());
        Ok(Batch {
            items: (html.split(entry).skip(1))
                .filter_map(parse_contact)
                .collect(),
            more: next_start(&html, start).is_some(),
            total,
        })
    }
}

pub fn person_url(id: &str) -> String {
    format!("https://www.douban.com/people/{id}/")
}

fn parse_contact(html: &str) -> Option<Contact> {
    // 头像的链接在前面，名字在 `<h3>` 或 `<dd>` 里。
    let named = html.split_once("<h3>").or(html.split_once("<dd>"))?.1;
    let id = between(named, "/people/", "/")?;
    let name = named.split_once("</a>")?.0.rsplit_once('>')?.1;
    let location = between(html, "class=\"loc\">", "</span>").unwrap_or_default();
    Some(Contact {
        id: id.into(),
        name: unescape(name).trim().into(),
        url: person_url(id),
        location: plain(location).trim_start_matches("常居：").into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contacts_are_read_from_both_kinds_of_page() {
        let mine = r#"7" class="clearfix"><a href="https://www.douban.com/people/abc/" title="甲"><img></a>
            <div class="info"><h3><a href="https://www.douban.com/people/abc/" title="甲">甲&amp;乙</a></h3>
            <p><span class="loc">常居：合肥</span></p></div></li>"#;
        let contact = parse_contact(mine).unwrap();
        assert_eq!(
            (contact.id.as_str(), contact.name.as_str()),
            ("abc", "甲&乙")
        );
        assert_eq!(contact.location, "合肥");
        let theirs = r#" ><dt><a href="https://www.douban.com/people/9/"><img></a></dt>
            <dd><a href="https://www.douban.com/people/9/">丙</a></dd></dl>"#;
        assert_eq!(parse_contact(theirs).unwrap().name, "丙");
    }
}
