//! 发表日记、广播、帖子和长评，转发，存草稿，以及删除。接口取自豆瓣网页自己的脚本。

use crate::douban::{Douban, text};
use crate::doulist::doulist_id;
use crate::engage::Target;
use crate::error::{Error, Result, invalid};
use crate::model::WorkKind;
use crate::post::{PostKind, PostLink};
use crate::richtext::image_ids;
use serde_json::{Value, json};

/// 发表在哪里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Note,
    Status,
    /// 小组的数字 ID 和名字。
    Group(String, String),
    /// 给一部作品写长评。
    Work {
        kind: WorkKind,
        id: String,
        rating: Option<u8>,
        spoiler: bool,
    },
}

/// 准备发表的一篇内容。
#[derive(Debug, Clone)]
pub struct Piece {
    pub place: Place,
    /// 广播没有标题。
    pub title: String,
    /// 豆瓣编辑器的内容，图片已经上传。
    pub content: Value,
    pub private: bool,
    /// 同步到动态，关注的人会看到。
    pub broadcast: bool,
}

/// 用户自己在豆瓣上的、可以删除的东西，不包括对作品的记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Own {
    Post(PostLink),
    Reply(PostLink, String),
    Draft(String),
    Doulist(String),
}

impl Own {
    pub fn parse(url: &str) -> Option<Self> {
        if let Some((_, tail)) = url.split_once("draft_id=") {
            let id: String = tail.chars().take_while(char::is_ascii_digit).collect();
            return (!id.is_empty()).then_some(Own::Draft(id));
        }
        if let Some(id) = doulist_id(url) {
            return Some(Own::Doulist(id.into()));
        }
        match Target::parse(url)? {
            Target::Post(link) => Some(Own::Post(link)),
            Target::Reply(link, id) => Some(Own::Reply(link, id)),
            _ => None,
        }
    }

    /// 同一个东西的链接有时带来源标记，有时不带，比较时用这个。
    pub fn key(&self) -> String {
        match self {
            Own::Post(link) => link.api_path(),
            Own::Reply(link, id) => format!("{}#{id}", link.api_path()),
            Own::Draft(id) => format!("dwarf/{id}"),
            Own::Doulist(id) => format!("doulist/{id}"),
        }
    }
}

/// 网页上继续写草稿的地址。
fn draft_url(place: &Place, id: &str) -> String {
    match place {
        Place::Group(group, _) => {
            format!("https://www.douban.com/group/{group}/new_topic?draft_id={id}&group_id={group}")
        }
        _ => format!("https://www.douban.com/topic/create?draft_id={id}"),
    }
}

impl Place {
    /// 豆瓣给这类内容的名字。
    fn subtype(&self) -> &'static str {
        match self {
            Place::Note => "note",
            Place::Status => "personal",
            Place::Group(..) => "group",
            Place::Work { .. } => "review",
        }
    }

    /// 发表后的网址。
    fn url_of(&self, id: &str) -> String {
        let section = match self {
            Place::Note => "note",
            Place::Status => "topic",
            Place::Group(..) => "group/topic",
            Place::Work { .. } => "review",
        };
        format!("https://www.douban.com/{section}/{id}/")
    }
}

impl Douban {
    /// 发表，返回新内容的链接。
    pub fn publish(&self, piece: &Piece) -> Result<String> {
        let content = piece.content.to_string();
        let created = match &piece.place {
            Place::Work {
                kind,
                id,
                rating,
                spoiler,
            } => {
                let mut form = vec![
                    ("is_rich", "1".to_string()),
                    ("review[subject_id]", id.clone()),
                    ("review[title]", piece.title.clone()),
                    ("review[introduction]", String::new()),
                    ("review[text]", content),
                    (
                        "review[rating]",
                        rating.map_or(String::new(), |r| r.to_string()),
                    ),
                    (
                        "review[spoiler]",
                        if *spoiler { "on" } else { "" }.to_string(),
                    ),
                    ("review[donate]", String::new()),
                    ("review[original]", String::new()),
                    ("review[explanation_types]", String::new()),
                ];
                if *kind == WorkKind::Game {
                    form.push(("review[rtype]", "R".into()));
                }
                let host = self.hosts.of_kind(*kind);
                let created = self.post_to(host, "j/review/create", &form)?;
                refused_review(&created)?;
                created
            }
            place => {
                let mut post = json!({
                    "title": piece.title, "content": content, "subtype": place.subtype(),
                    "send_status": piece.broadcast, "original": false,
                });
                add_images(&mut post, &piece.content, &Value::Null);
                match place {
                    Place::Group(id, _) => post["group_id"] = json!(id),
                    _ => {
                        let accessible = if piece.private { "private" } else { "public" };
                        post["accessible"] = json!(accessible);
                        post["reply_limit"] = json!("A");
                    }
                }
                self.api_json("topic/post", &post)?
            }
        };
        new_url(&created, |id| piece.place.url_of(id))
    }

    /// 存成豆瓣草稿，返回在网页上接着写的地址。
    pub fn save_draft(&self, piece: &Piece) -> Result<String> {
        let mut props = json!({
            "title": piece.title, "content": piece.content, "subtype": piece.place.subtype(),
        });
        if let Place::Group(id, name) = &piece.place {
            props["group_id"] = json!(id);
            props["group"] = json!({"id": id, "name": name});
        }
        let draft = json!({"draft_props": props.to_string()});
        let saved = self.api_json("dwarf/drafts", &draft)?;
        match id_of(&saved) {
            id if id.is_empty() => Err(Error::Parse("没有拿到草稿的 ID".into())),
            id => Ok(draft_url(&piece.place, &id)),
        }
    }

    /// 转发到自己的动态，返回新广播的链接。
    pub fn reshare(&self, link: &PostLink, words: &str) -> Result<String> {
        let words = ("text", words.to_string());
        let created = if link.section() == "status" {
            self.web_post("j/status/reshare", &[("sid", link.id.clone()), words])?
        } else {
            let path = format!("{}/reshare?{}", link.api_path(), link.api_query());
            self.api(&path, Some(&[words, ("ck", self.ck()?)]))?
        };
        let me = &self.session()?.user_id;
        new_url(&created, |id| {
            format!("https://www.douban.com/people/{me}/status/{id}/")
        })
    }

    /// 草稿的标题和正文。
    pub fn draft(&self, id: &str) -> Result<(String, String)> {
        let draft = self.api(&format!("dwarf/{id}"), None)?;
        let props: Value =
            serde_json::from_str(&text(&draft["draft_props"])).unwrap_or(Value::Null);
        let blocks = props["content"]["blocks"].as_array().into_iter().flatten();
        let lines: Vec<_> = blocks.map(|b| text(&b["text"])).collect();
        Ok((text(&props["title"]), lines.join("\n")))
    }

    /// 我的一篇内容是否仅自己可见；豆瓣没有说明时为 `None`。
    pub fn is_private(&self, link: &PostLink) -> Result<Option<bool>> {
        let found = self.api(&format!("{}?{}", link.api_path(), link.api_query()), None)?;
        // 新版内容用 is_private，旧版日记用 domain。
        Ok(match (&found["is_private"], &found["domain"]) {
            (Value::Bool(private), _) => Some(*private),
            (_, Value::String(domain)) => Some(domain != "P"),
            _ => None,
        })
    }

    pub fn is_there(&self, own: &Own) -> Result<bool> {
        let path = match own {
            Own::Post(link) => format!("{}?{}", link.api_path(), link.api_query()),
            Own::Reply(link, id) => return Ok(self.reply_to(link, id)?.is_some()),
            Own::Draft(id) => format!("dwarf/{id}"),
            Own::Doulist(id) => {
                return match self.web_page(&self.hosts.www, &format!("doulist/{id}/")) {
                    Ok(_) => Ok(true),
                    Err(Error::Api { status: 404, .. }) => Ok(false),
                    Err(e) => Err(e),
                };
            }
        };
        match self.api(&path, None) {
            Ok(_) => Ok(true),
            Err(Error::Api { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn delete_own(&self, own: &Own) -> Result<()> {
        let link = match own {
            Own::Post(link) => link,
            Own::Reply(link, id) => return self.delete_reply(link, id),
            Own::Draft(id) => return self.api_delete(&format!("dwarf/{id}")),
            Own::Doulist(id) => {
                return self.submit(&self.hosts.www, &format!("doulist/{id}/remove"));
            }
        };
        let id = &link.id;
        match link.section() {
            "group/topic" => {
                let form = [("id", id.clone()), ("ck", self.ck()?)];
                self.api(&format!("group/topic/{id}/delete"), Some(&form))
                    .map(drop)
            }
            "status" => self
                .web_post("j/status/delete", &[("sid", id.clone())])
                .map(drop),
            // 长评在图书、电影等站点上，主站会转过去，所以用它自己的地址。
            "review" => {
                let kind = self.kind_of_review(link)?;
                self.submit(self.hosts.of_kind(kind), &format!("review/{id}/remove"))
            }
            _ if link.kind == PostKind::Annotation => {
                invalid("读书笔记不能用 dou 删除，请到网页上删除")
            }
            section => self.submit(&self.hosts.www, &format!("{section}/{id}/remove")),
        }
    }
}

/// 新版编辑器提交时另外列出图片，写成“次序_ID”。`old` 是编辑页上已有的图片，它们的次序不变。
pub(crate) fn add_images(post: &mut Value, content: &Value, old: &Value) {
    let old = old.as_array().map_or(&[][..], Vec::as_slice);
    let place = |photo: &Value| match &photo["seq_id"] {
        Value::Number(n) => n.as_u64(),
        n => text(n).parse().ok(),
    };
    let mut last = old.iter().filter_map(place).max().unwrap_or(0);
    let ids = image_ids(content).into_iter().map(|id| {
        let known = old.iter().find(|photo| id_of(photo) == id).and_then(place);
        let place = known.unwrap_or_else(|| {
            last += 1;
            last
        });
        format!("{place}_{id}")
    });
    let ids: Vec<_> = ids.collect();
    if !ids.is_empty() {
        post["image_ids"] = json!(ids.join(","));
        // 图片夹在文字之间；另一种布局是画廊。
        post["image_layout"] = json!("vertical");
    }
}

/// 发表长评的接口用 200 返回各项错误。
pub(crate) fn refused_review(reply: &Value) -> Result<()> {
    let Some(errors) = reply["errors"].as_object().filter(|e| !e.is_empty()) else {
        return Ok(());
    };
    if errors.contains_key("captcha") {
        return Err(Error::Blocked("发表这篇评论要填验证码".into()));
    }
    let reasons: Vec<_> = errors.values().map(text).collect();
    Err(Error::Api {
        status: 200,
        message: reasons.join("；"),
    })
}

/// 草稿的 ID 是数字，其他内容的是文字。
fn id_of(created: &Value) -> String {
    match &created["id"] {
        Value::Number(id) => id.to_string(),
        id => text(id),
    }
}

/// 从回应里找出新内容的链接。
fn new_url(created: &Value, url_of: impl Fn(&str) -> String) -> Result<String> {
    let id = id_of(created);
    // 回应里的链接可能带有打开它必需的来源标记。
    let given = ["url", "uri", "sharing_url"]
        .iter()
        .filter_map(|name| created[*name].as_str());
    for url in given {
        if let Some(link) = PostLink::parse(url).filter(|l| id.is_empty() || l.id == id) {
            return Ok(link.web_url(url));
        }
    }
    if id.is_empty() {
        return Err(Error::Parse("没有拿到新内容的链接".into()));
    }
    Ok(url_of(&id))
}
