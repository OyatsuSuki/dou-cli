//! 修改已经发表的文章。编辑页带有完整的原文和设置，改掉其中几项后整篇交回。

use crate::douban::{Douban, text};
use crate::engage::refused;
use crate::error::{Error, Result, invalid};
use crate::html::{attribute, between};
use crate::images::Album;
use crate::model::WorkKind;
use crate::post::{PostKind, PostLink, normalize};
use crate::publish::{add_images, refused_review};
use crate::richtext::{image_ids, images_in};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// 一篇文章可以修改的部分。撤销修改时原样写回，所以保留豆瓣自己的格式。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    /// 广播没有标题。
    pub title: String,
    /// 豆瓣编辑器的内容，见 `RichText`。
    pub content: Value,
    /// 可见范围，新旧两版的写法不同；帖子和长评没有。
    pub access: Option<String>,
}

/// 编辑页上的一篇文章。
pub struct Editable {
    pub now: Version,
    form: Form,
}

/// 三种编辑页，提交时没改的项都要带上。
enum Form {
    /// 新版的日记、广播和小组帖子。
    Topic {
        settings: Value,
        group: Option<String>,
        photos: Value,
    },
    Note(Fields),
    Review {
        host: String,
        id: String,
        fields: Fields,
    },
}

type Fields = Vec<(String, String)>;

impl Version {
    pub fn is_private(&self) -> Option<bool> {
        let access = self.access.as_deref()?;
        Some(!matches!(access, "public" | "P"))
    }

    pub fn set_private(&mut self, private: bool) -> Result<()> {
        let Some(access) = &mut self.access else {
            return invalid("只有日记和广播能设置可见范围，帖子和长评不能");
        };
        // 旧版日记用 P（公开）、S（朋友可见）和 X（仅自己可见）。
        let is_old = matches!(access.as_str(), "P" | "S" | "X");
        *access = match (is_old, private) {
            (true, true) => "X",
            (true, false) => "P",
            (false, true) => "private",
            (false, false) => "public",
        }
        .into();
        Ok(())
    }

    /// 两份正文的文字和图片是否相同。豆瓣存下来的写法会有细微差别，所以不直接比较。
    pub fn reads_like(&self, other: &Version) -> bool {
        normalize(&self.text()) == normalize(&other.text())
            && image_ids(&self.content) == image_ids(&other.content)
    }

    /// 不带格式的正文，每段一行。
    pub fn text(&self) -> String {
        let blocks = self.content["blocks"].as_array().into_iter().flatten();
        let lines: Vec<_> = blocks.map(|b| text(&b["text"])).collect();
        lines.join("\n")
    }

    /// 正文里嵌入了哪几类东西，例如 LINK、IMAGE。
    fn embeds(&self) -> impl Iterator<Item = &str> {
        let entities = self.content["entityMap"].as_object().into_iter().flatten();
        entities.filter_map(|(_, entity)| entity["type"].as_str())
    }
}

impl Editable {
    pub fn has_title(&self) -> bool {
        !matches!(&self.form, Form::Topic { settings, .. } if settings["subtype"] == "personal")
    }

    /// 新图片要上传到哪里。
    pub fn album(&self) -> Result<Album> {
        match &self.form {
            Form::Topic { .. } => Ok(Album::Topic),
            Form::Review { host, id, .. } => Ok(Album::Review(host.clone(), id.clone())),
            Form::Note(_) => {
                invalid("旧版日记只能保留原有的图片，不能用 dou 添加新图片，请到网页上添加")
            }
        }
    }

    /// 重新提交视频和画廊的规则没有弄清，换掉正文又会丢掉里面的卡片，这些情况不修改。
    pub fn check(&self, new: &Version) -> Result<()> {
        if self.only_access_changes(new) {
            return Ok(());
        }
        // 画廊里的图片不在正文的任何一段里。
        let in_text = images_in(&self.now.content).len();
        let images = self.now.embeds().filter(|e| *e == "IMAGE").count();
        let (has_video, photos) = match &self.form {
            Form::Topic {
                settings, photos, ..
            } => (
                !settings["video_info"].is_null(),
                photos.as_array().map_or(0, Vec::len),
            ),
            _ => (false, 0),
        };
        if has_video || self.now.embeds().any(|e| e == "VIDEO") {
            return invalid("原文里有视频，用 dou 修改可能会丢掉它，请到网页上修改");
        }
        if images > in_text || photos > in_text {
            return invalid("原文的图片排成了画廊，用 dou 修改可能会丢掉它们，请到网页上修改");
        }
        let is_plain = |e: &str| matches!(e, "LINK" | "SEPARATOR" | "IMAGE");
        if new.content != self.now.content && !self.now.embeds().all(is_plain) {
            return invalid("原文里有作品卡片之类的内容，换掉正文会丢掉它们，请到网页上修改");
        }
        Ok(())
    }

    /// 旧版日记的可见范围可以单独设置，不用重新提交正文。
    fn only_access_changes(&self, new: &Version) -> bool {
        matches!(self.form, Form::Note(_))
            && new.title == self.now.title
            && new.content == self.now.content
    }
}

impl Douban {
    /// 打开自己一篇文章的编辑页。
    pub fn editable(&self, link: &PostLink) -> Result<Editable> {
        let (www, id) = (&self.hosts.www, &link.id);
        match link.section() {
            "group/topic" => {
                let section = match link.kind {
                    PostKind::Topic => "group/topic",
                    _ => "topic",
                };
                let path = format!("{section}/{id}/edit?{}", link.api_query());
                read_topic(&self.web_page(www, &path)?)
            }
            "note" => read_note(&self.web_page(www, &format!("note/{id}/edit"))?),
            "review" => {
                let kind = self.kind_of_review(link)?;
                let host = self.hosts.of_kind(kind);
                let html = self.web_page(host, &format!("review/{id}/edit"))?;
                read_review(&html, host, id)
            }
            _ => invalid("豆瓣不能修改旧式的广播和读书笔记，只能删除"),
        }
    }

    /// 长评在图书、电影等站点上，要先知道评的是哪类作品。
    pub(crate) fn kind_of_review(&self, link: &PostLink) -> Result<WorkKind> {
        let review = self.api(&link.api_path(), None)?;
        WorkKind::from_douban(&text(&review["subject"]["type"]))
            .ok_or_else(|| Error::Parse("不知道这篇评论属于哪类作品".into()))
    }

    pub fn revise(&self, link: &PostLink, article: &Editable, new: &Version) -> Result<()> {
        article.check(new)?;
        let content = new.content.to_string();
        match &article.form {
            Form::Topic {
                settings,
                group,
                photos,
            } => {
                let list = |name: &str| join(&settings[name], ",");
                let mut post = json!({
                    "id": link.id, "title": new.title, "content": content,
                    "subtype": settings["subtype"], "original": settings["is_original"],
                    "explanation_types": list("explanation_types"),
                    "topic_tag_ids": list("topic_tag_ids"),
                    "interest_tags": join(&settings["interest_tags"], "#"),
                    "accessible": settings["accessible"],
                    "reply_limit": settings["reply_limit"], "send_status": false,
                });
                add_images(&mut post, &new.content, photos);
                if new.access != article.now.access {
                    post["accessible"] = json!(new.access);
                    // 网页设为仅自己可见时会关掉回复，公开时要重新打开。
                    post["reply_limit"] = json!("A");
                }
                if let Some(group) = group {
                    post["group_id"] = json!(group);
                }
                if !settings["anthology_id"].is_null() {
                    post["anthology_id"] = settings["anthology_id"].clone();
                }
                self.api_json(&format!("group/topic/{}/post", link.id), &post)
                    .map(drop)
            }
            Form::Note(fields) => {
                let access = new.access.clone().unwrap_or_default();
                let changed = [("note_privacy", access.as_str())];
                if article.only_access_changes(new) {
                    let names = [
                        "note_id",
                        "note_privacy",
                        "author_tags",
                        "is_original",
                        "cannot_reply",
                        "accept_donation",
                        "donation_notice",
                        "ntype",
                    ];
                    let mut form = submitted(fields, &changed);
                    form.retain(|(name, _)| names.contains(name));
                    return self.web_post("j/note/settings", &form).map(drop);
                }
                let [privacy] = changed;
                let changed = [
                    privacy,
                    ("note_title", new.title.as_str()),
                    ("note_text", content.as_str()),
                ];
                let mut form = submitted(fields, &changed);
                form.push(("action", "edit".into()));
                let saved = self.web_post("j/note/publish", &form)?;
                if !text(&saved["captcha_id"]).is_empty() {
                    return Err(Error::Blocked("修改这篇日记要填验证码".into()));
                }
                refused(&saved, !text(&saved["error"]).is_empty())
            }
            Form::Review { host, id, fields } => {
                let changed = [
                    ("review[title]", new.title.as_str()),
                    ("review[text]", content.as_str()),
                ];
                let form = submitted(fields, &changed);
                refused_review(&self.post_to(host, &format!("j/review/{id}/update"), &form)?)
            }
        }
    }
}

fn read_topic(html: &str) -> Result<Editable> {
    let state = |name: &str| {
        let (_, rest) = html.split_once(&format!("__INIT_STATE__.{name} = "))?;
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        values.next()?.ok()
    };
    let settings = state("topic").ok_or_else(unreadable)?;
    let subtype = text(&settings["subtype"]);
    let group = state("group").map(|g| text(&g["id"]));
    Ok(Editable {
        now: Version {
            title: text(&settings["title"]),
            content: read_content(&text(&settings["text"]))?,
            access: matches!(subtype.as_str(), "note" | "personal")
                .then(|| text(&settings["accessible"])),
        },
        form: Form::Topic {
            photos: state("topic.photos").unwrap_or_default(),
            group: group.filter(|id| !id.is_empty()),
            settings,
        },
    })
}

fn read_note(html: &str) -> Result<Editable> {
    let fields = form_fields(html, "note-editor-form")?;
    Ok(Editable {
        now: Version {
            title: value(&fields, "note_title")?,
            content: read_content(&value(&fields, "note_text")?)?,
            access: Some(value(&fields, "note_privacy")?),
        },
        form: Form::Note(fields),
    })
}

fn read_review(html: &str, host: &str, id: &str) -> Result<Editable> {
    let fields = form_fields(html, "review-editor-form")?;
    Ok(Editable {
        now: Version {
            title: value(&fields, "review[title]")?,
            content: read_content(&value(&fields, "review[text]")?)?,
            access: None,
        },
        form: Form::Review {
            host: host.into(),
            id: id.into(),
            fields,
        },
    })
}

fn unreadable() -> Error {
    Error::Parse("没有读懂这篇文章的编辑页，请到网页上修改".into())
}

fn read_content(raw: &str) -> Result<Value> {
    let content: Value = serde_json::from_str(raw).map_err(|_| unreadable())?;
    if content["blocks"].is_array() {
        Ok(content)
    } else {
        Err(unreadable())
    }
}

/// 表单里各个输入框的名字和值。
fn form_fields(html: &str, form: &str) -> Result<Fields> {
    let form = between(html, &format!("id=\"{form}\""), "</form>").ok_or_else(unreadable)?;
    let fields = form.split("<input").skip(1).filter_map(|tag| {
        let name = attribute(tag, "name").filter(|name| name != "ck")?;
        Some((name, attribute(tag, "value").unwrap_or_default()))
    });
    Ok(fields.collect())
}

fn value(fields: &Fields, name: &str) -> Result<String> {
    let field = fields.iter().find(|(n, _)| n == name);
    field.map(|(_, v)| v.clone()).ok_or_else(unreadable)
}

/// 要提交的各项：改过的用新值，其余照旧。
fn submitted<'a>(fields: &'a Fields, changed: &[(&str, &str)]) -> Vec<(&'a str, String)> {
    // 编辑页用 0 和 1 表示的开关，提交时写成空和 on。
    const SWITCHES: [&str; 6] = [
        "cannot_reply",
        "is_original",
        "accept_donation",
        "review[spoiler]",
        "review[original]",
        "review[donate]",
    ];
    let new = |name: &str| changed.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let fields = fields.iter().map(|(name, old)| {
        let value = match new(name) {
            Some(value) => value,
            None if SWITCHES.contains(&name.as_str()) => match old.as_str() {
                "1" | "on" => "on",
                _ => "",
            },
            None => old,
        };
        (name.as_str(), value.to_string())
    });
    fields.collect()
}

/// 列表里可能是 ID，也可能是带名字的对象。
fn join(list: &Value, separator: &str) -> String {
    let items = list
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| match item {
            Value::Object(tag) => text(&tag["name"]),
            Value::Number(id) => id.to_string(),
            id => text(id),
        });
    items.collect::<Vec<_>>().join(separator)
}
