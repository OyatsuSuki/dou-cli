//! 关注、赞、回复和豆邮。接口取自豆瓣网页自己的脚本。

use crate::community::count;
use crate::douban::{Douban, text};
use crate::error::{Error, Result, invalid};
use crate::html::plain;
use crate::model::WorkKind;
use crate::people::Role;
use crate::post::{Author, PostLink};
use serde_json::Value;

/// 可以关注或赞的一个对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// 用户的数字 ID。
    Person(String),
    Group(String),
    Doulist(String),
    Post(PostLink),
    /// 一篇文章下的一条回复。
    Reply(PostLink, String),
    /// 作品的种类、ID 和短评的 ID。
    ShortReview(WorkKind, String, String),
}

/// 对象现在的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub title: String,
    pub url: String,
    /// 已经关注、加入或赞过；豆瓣没有给出时为 `None`。
    pub on: Option<bool>,
    /// 已申请加入小组，还没有通过。
    pub requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    On,
    /// 申请加入需要审核的小组，附上理由。
    Request(Option<String>),
    Off,
}

/// 陌生人怎样才能加入一个小组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joining {
    Free,
    Request { needs_reason: bool },
}

impl Target {
    /// 文章、回复和短评的链接。
    pub fn parse(url: &str) -> Option<Self> {
        if let Some(link) = PostLink::parse(url) {
            return Some(match comment_id(url) {
                Some(id) => Target::Reply(link, id),
                None => Target::Post(link),
            });
        }
        // 豆瓣 App 分享短评时用的地址。
        let url = url.replace("%2F", "/");
        let path = url.split_once("doubanapp/dispatch?uri=/")?.1;
        let mut parts = path.split(['/', '&', '#']);
        let kind = WorkKind::from_douban(parts.next()?)?;
        let work = parts.next()?;
        let id = parts
            .next()
            .filter(|p| *p == "interest")
            .and(parts.next())?;
        let is_id = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
        (is_id(work) && is_id(id)).then(|| Target::ShortReview(kind, work.into(), id.into()))
    }
}

/// 链接指向的那条回复。
fn comment_id(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next()?;
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let id = pairs
        .find(|(name, _)| matches!(*name, "comment_id" | "cid"))?
        .1;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.into())
}

pub fn reply_url(post: &PostLink, original: &str, id: &str) -> String {
    let url = post.web_url(original);
    let mark = if url.contains('?') { '&' } else { '?' };
    format!("{url}{mark}comment_id={id}")
}

pub fn short_review_url(kind: WorkKind, work: &str, id: &str) -> String {
    format!(
        "https://www.douban.com/doubanapp/dispatch?uri=/{}/{work}/interest/{id}",
        kind.as_str()
    )
}

fn reaction_path(link: &PostLink, reply: Option<&str>) -> String {
    let path = match reply {
        None => format!("{}/react", link.api_path()),
        Some(id) if link.is_topic => format!("{}/comment/{id}/react", link.api_path()),
        Some(id) => format!("{}/comment/{id}/react", link.section()),
    };
    format!("{path}?{}", link.api_query())
}

impl Douban {
    pub fn standing(&self, target: &Target) -> Result<Standing> {
        let standing = |title: String, url: String, on: bool| Standing {
            title,
            url,
            on: Some(on),
            requested: false,
        };
        Ok(match target {
            Target::Person(id) => {
                let person = self.profile(id)?;
                standing(person.name, person.url, person.followed_by_me)
            }
            Target::Group(id) => {
                let group = self.group_profile(id)?;
                match group.role {
                    Role::Banned => {
                        return invalid(format!("你被小组“{}”禁止加入", group.name));
                    }
                    role => Standing {
                        requested: role == Role::Requested,
                        ..standing(group.name, group.url, group.joined)
                    },
                }
            }
            Target::Doulist(id) => match self.doulist_profile(id)? {
                Some(doulist) if doulist.owner.id != self.session()?.user_id => {
                    standing(doulist.name, doulist.url, doulist.followed_by_me)
                }
                _ => return invalid(format!("豆列 {id} 是你自己的，或者不公开，不能关注")),
            },
            Target::Post(link) => {
                let post = self.article(link)?.post;
                standing(post.heading(), post.url, post.liked_by_me)
            }
            Target::Reply(link, id) => {
                let reply = self
                    .reply_to(link, id)?
                    .ok_or_else(|| Error::Invalid(format!("回复 {id} 不存在或已被删除")))?;
                let said = format!("{}：{}", reply.author.name, reply.text);
                standing(said, reply_url(link, "", id), reply.liked)
            }
            Target::ShortReview(kind, work, id) => {
                let url = short_review_url(*kind, work, id);
                let found = self.api(
                    &format!("{}/{work}/interests?order_by=hot&count=50", kind.as_str()),
                    None,
                )?;
                let reviews = found["interests"].as_array().map_or(&[][..], Vec::as_slice);
                match reviews.iter().find(|r| text(&r["id"]) == *id) {
                    Some(r) => {
                        let said = format!("{}：{}", text(&r["user"]["name"]), text(&r["comment"]));
                        standing(said, url, r["is_voted"] == true)
                    }
                    // 豆瓣不能按 ID 读取短评，不够热门的看不到。
                    None => Standing {
                        title: format!("短评 {id}"),
                        url,
                        on: None,
                        requested: false,
                    },
                }
            }
        })
    }

    pub fn joining(&self, group: &str) -> Result<Joining> {
        let allowed = self.api(&format!("group/{group}/allow_join"), None)?;
        let kind = text(&self.api(&format!("group/{group}"), None)?["join_type"]);
        let check = text(&allowed["approve_join_apply"]);
        match (kind.as_str(), check.as_str()) {
            (_, "quiz") => invalid("加入这个小组要先答题，请在浏览器里打开小组页面完成"),
            ("A", _) => Ok(Joining::Free),
            ("R", check) => Ok(Joining::Request {
                needs_reason: check != "unlimited",
            }),
            _ => {
                invalid("这个小组只能通过邀请加入，或者要先验证手机，请在浏览器里打开小组页面查看")
            }
        }
    }

    /// 关注、加入、赞，或取消。
    pub fn change_standing(&self, target: &Target, change: &Change) -> Result<()> {
        let on = *change != Change::Off;
        let post = |path: &str, form: &[(&str, String)]| {
            let mut form = form.to_vec();
            form.push(("ck", self.ck()?));
            self.api(path, Some(&form)).map(drop)
        };
        let reaction = [("reaction_type", if on { "1" } else { "0" }.to_string())];
        match target {
            Target::Person(id) => {
                let action = if on { "addcontact" } else { "removecontact" };
                let path = format!("j/contact/{action}");
                let done = self.web_post(&path, &[("people", id.clone())])?;
                refused(&done, done["result"] == false)
            }
            Target::Group(id) => {
                let mut form = vec![(
                    "type",
                    match change {
                        Change::On => "join",
                        Change::Request(_) => "request_join",
                        Change::Off => "quit",
                    }
                    .to_string(),
                )];
                if let Change::Request(Some(reason)) = change {
                    form.push(("reason", reason.clone()));
                }
                post(&format!("group/{id}/join"), &form)
            }
            Target::Doulist(id) if on => self.follow_doulist(id),
            Target::Doulist(id) => self
                .web_post("j/doulist/decollect", &[("dl_id", id.clone())])
                .map(drop),
            Target::Post(link) => post(&reaction_path(link, None), &reaction),
            Target::Reply(link, id) => post(&reaction_path(link, Some(id)), &reaction),
            Target::ShortReview(kind, _, id) if on => {
                let path = format!("j/comment/{id}/vote");
                let host = self.hosts.of_kind(*kind);
                self.post_to(host, &path, &[("id", id.clone())]).map(drop)
            }
            Target::ShortReview(..) => invalid("豆瓣没有取消短评“有用”的办法"),
        }
    }

    /// 一条回复；不存在或已被删除时为 `None`。
    pub fn reply_to(&self, link: &PostLink, id: &str) -> Result<Option<Reply>> {
        let path = format!("{}/comment/{id}?{}", link.section(), link.api_query());
        let comment = match self.api(&path, None) {
            Ok(found) => found["comment"].clone(),
            Err(Error::Api { status: 404, .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        if comment["is_deleted"] == true {
            return Ok(None);
        }
        Ok(Some(Reply {
            author: Author {
                id: text(&comment["author"]["id"]),
                name: text(&comment["author"]["name"]),
            },
            text: text(&comment["text"]),
            liked: count(&comment["reaction_type"]) == 1,
        }))
    }

    pub fn may_reply(&self, link: &PostLink) -> Result<bool> {
        let path = format!("{}/allow_comment?{}", link.api_path(), link.api_query());
        Ok(self.api(&path, None)?["allow_comment"] != false)
    }

    /// 回复文章，或回复其中的一条回复；不同步到广播。返回新回复的 ID。
    pub fn reply(&self, link: &PostLink, to: Option<&str>, words: &str) -> Result<String> {
        let mut form = vec![("text", words.to_string()), ("ck", self.ck()?)];
        form.extend(to.map(|id| ("ref_cid", id.to_string())));
        let path = format!("{}/create_comment?{}", link.api_path(), link.api_query());
        let created = self.api(&path, Some(&form))?;
        let id = [&created["id"], &created["comment"]["id"]]
            .map(text)
            .into_iter()
            .find(|id| !id.is_empty());
        id.ok_or_else(|| Error::Parse("没有拿到新回复的 ID".into()))
    }

    pub fn delete_reply(&self, link: &PostLink, id: &str) -> Result<()> {
        let form = [
            ("comment_id", id.to_string()),
            ("cid", id.to_string()),
            ("ck", self.ck()?),
        ];
        let path = format!("{}/delete_comment?{}", link.api_path(), link.api_query());
        self.api(&path, Some(&form)).map(drop)
    }

    pub fn send_mail(&self, to: &str, words: &str) -> Result<()> {
        let form = [
            ("to", to.to_string()),
            ("m_text", words.to_string()),
            ("m_reply", "回应".to_string()),
        ];
        let sent = self.web_post("j/doumail/send", &form)?;
        let failed = [&sent["error"], &sent["failed"]]
            .iter()
            .any(|v| !v.is_null() && **v != false && v.as_str() != Some(""));
        refused(&sent, failed)
    }
}

pub struct Reply {
    pub author: Author,
    pub text: String,
    pub liked: bool,
}

/// 网页接口用 200 返回的拒绝。
pub(crate) fn refused(reply: &Value, is_refused: bool) -> Result<()> {
    if !is_refused {
        return Ok(());
    }
    let reason = ["error", "msg", "message", "err"]
        .iter()
        .find_map(|name| reply[*name].as_str().filter(|s| !s.is_empty()));
    let reason = plain(reason.unwrap_or("豆瓣没有说明原因"));
    if reason.contains("验证码") || reason.contains("captcha") {
        return Err(Error::Blocked(reason));
    }
    Err(Error::Api {
        status: 200,
        message: reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_tell_articles_replies_and_short_reviews_apart() {
        let note = "https://www.douban.com/note/12/";
        let link = PostLink::parse(note).unwrap();
        assert_eq!(Target::parse(note), Some(Target::Post(link.clone())));
        let reply = Target::Reply(link.clone(), "34".into());
        assert_eq!(
            Target::parse(&reply_url(&link, "", "34")),
            Some(reply.clone())
        );
        assert_eq!(
            Target::parse("https://www.douban.com/note/12/?cid=34#last"),
            Some(reply)
        );
        let topic = "https://www.douban.com/group/topic/5/?_spm_id=QUJD&comment_id=6";
        let link = PostLink::parse(topic).unwrap();
        assert_eq!(link.api_query(), "_spm_id=QUJD");
        assert_eq!(Target::parse(topic), Some(Target::Reply(link, "6".into())));
        let review = Target::ShortReview(WorkKind::Movie, "7".into(), "8".into());
        assert_eq!(
            Target::parse(&short_review_url(WorkKind::Movie, "7", "8")),
            Some(review)
        );
        assert_eq!(Target::parse("https://movie.douban.com/subject/7/"), None);
    }
}
