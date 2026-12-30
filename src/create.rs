//! 发表：日记、广播、帖子、长评和转发。

use crate::App;
use crate::actions::{NOT_SHOWN, shorten, written};
use crate::cli::{ArticleArgs, NewCommand, WriteArgs};
use crate::objects::Object;
use crate::output::{Output, work_url};
use dou_cli::douban::Douban;
use dou_cli::engage::Target;
use dou_cli::error::{Error, Result, invalid};
use dou_cli::images::{Album, Upload, prepare};
use dou_cli::post::PostLink;
use dou_cli::publish::{Piece, Place};
use dou_cli::richtext::RichText;
use dou_cli::store::{Action, ActionLog};
use serde_json::{Value, json};
use std::path::PathBuf;

/// 豆瓣要求长评至少写这么多字。
pub const MIN_REVIEW: usize = 140;

/// 转发时网页允许的字数。
const MAX_RESHARE: usize = 350;

/// 写好的一篇内容，以及怎样发表。
#[derive(Default)]
struct Written {
    /// 广播没有标题；文章没有单独写的，从正文里找。
    title: Option<String>,
    text: String,
    /// 图片的路径从这里算起。
    folder: PathBuf,
    private: bool,
    broadcast: bool,
    draft: bool,
}

impl Written {
    fn read(article: &ArticleArgs) -> Result<Self> {
        let title = article.title.as_deref().map(str::trim);
        if title.is_some_and(str::is_empty) {
            return invalid("标题是空的");
        }
        let (text, folder) = read_article(&article.file)?;
        Ok(Written {
            title: title.map(str::to_string),
            text,
            folder,
            ..Written::default()
        })
    }
}

/// 读取要发表的 Markdown 文件，`-` 表示标准输入。同时返回文件所在的目录。
pub fn read_article(file: &str) -> Result<(String, PathBuf)> {
    if file == "-" {
        return Ok((written(file)?, PathBuf::new()));
    }
    let text = std::fs::read_to_string(file)
        .map_err(|e| Error::Invalid(format!("读取不了 {file}：{e}")))?;
    let text = text.trim_start_matches('\u{feff}').trim();
    let folder = PathBuf::from(file).parent().map(PathBuf::from);
    Ok((text.into(), folder.unwrap_or_default()))
}

impl App {
    pub fn create(&self, new: NewCommand) -> Result<Output> {
        match new {
            NewCommand::Doulist {
                name,
                private,
                write,
            } => self.new_doulist(name.trim(), private, &write),
            NewCommand::Note {
                article,
                private,
                broadcast,
                draft,
                write,
            } => {
                let written = Written {
                    private,
                    broadcast,
                    draft,
                    ..Written::read(&article)?
                };
                self.publish(Place::Note, written, &write)
            }
            NewCommand::Status {
                text,
                private,
                draft,
                write,
            } => {
                let written = Written {
                    text: written(&text)?,
                    private,
                    draft,
                    ..Written::default()
                };
                self.publish(Place::Status, written, &write)
            }
            NewCommand::Topic {
                article,
                to,
                draft,
                write,
            } => {
                let written = Written {
                    draft,
                    ..Written::read(&article)?
                };
                self.publish(self.group_place(&to)?, written, &write)
            }
            NewCommand::Review {
                article,
                of,
                rating,
                spoiler,
                write,
            } => {
                let written = Written::read(&article)?;
                let (kind, id) = self.resolve(&[of])?.remove(0);
                let place = Place::Work {
                    kind,
                    id,
                    rating,
                    spoiler,
                };
                self.publish(place, written, &write)
            }
            NewCommand::Reshare {
                target,
                text,
                write,
            } => self.reshare(&target, &text, &write),
        }
    }

    fn group_place(&self, group: &str) -> Result<Place> {
        let douban = self.douban()?;
        let Object::Group(found) = self.object(&douban, group)? else {
            return invalid(format!("“{group}”不是小组"));
        };
        let group = douban.group_profile(&found.id)?;
        if !group.joined {
            return invalid(format!(
                "你还没有加入小组“{}”，不能发帖。可以先用 dou follow 加入",
                group.name
            ));
        }
        Ok(Place::Group(group.id, group.name))
    }

    fn publish(&self, mut place: Place, new: Written, write: &WriteArgs) -> Result<Output> {
        let Written {
            title,
            text: written,
            folder,
            private,
            broadcast,
            draft,
        } = new;
        let mut article = RichText::from_markdown(&written)?;
        let title = match place {
            Place::Status => String::new(),
            _ => match article.take_title(title.as_deref()) {
                Some(title) => title,
                None => return invalid("没有标题。请用 --title 写上，或在正文开头写 # 标题"),
            },
        };
        if article.is_empty() {
            return invalid("要发表的内容是空的");
        }
        if matches!(place, Place::Work { .. }) && article.length() < MIN_REVIEW {
            return invalid(format!(
                "豆瓣要求长评至少 {MIN_REVIEW} 字，现在是 {} 字。短的可以用 dou set --comment 写短评",
                article.length()
            ));
        }
        let (mut content, uploads) = prepare(&article, &folder, None)?;
        let (apply, mut notices) = self.may_write("write_publish", write)?;
        notices.extend(article.notices());
        let douban = self.douban()?;
        let (what, url) = describe_place(&douban, &place)?;
        if let Place::Work {
            kind, id, rating, ..
        } = &mut place
        {
            // 没写评分时沿用已有的，免得发表后变成没有评分。
            if rating.is_none() {
                *rating = douban.my_record(*kind, id)?.1.and_then(|r| r.state.rating);
            }
            notices.push(match rating {
                Some(_) => "豆瓣可能会用长评的评分更新你对这部作品的标记，发表后可以用 dou sync 更新本地记录".into(),
                None => "没有评分。豆瓣可能不接受，可以用 --rating 写上 1 到 5".into(),
            });
        }
        let action = if draft {
            Action::SaveDraft
        } else {
            Action::Publish
        };
        let log = ActionLog {
            action,
            url: url.clone(),
            title: title.clone(),
            text: written.clone(),
            ..ActionLog::default()
        };
        self.refuse_repeat(&log)?;

        let mut data = json!({
            "applied": apply, "action": action.as_str(), "what": what,
            "title": title, "text": written,
        });
        if !url.is_empty() {
            data["to"] = json!(url);
        }
        if !uploads.is_empty() {
            data["images"] = list_images(&uploads);
        }
        if !draft {
            data["private"] = json!(private);
            data["broadcast"] = json!(broadcast);
        }
        if let Place::Work {
            rating, spoiler, ..
        } = &place
        {
            data["rating"] = json!(rating);
            data["spoiler"] = json!(spoiler);
        }
        let mut manner = Vec::new();
        match (draft, private) {
            (true, _) => manner.push("只有你能看到".to_string()),
            (_, true) => manner.push("仅自己可见".into()),
            (_, false) => manner.push("公开".into()),
        }
        if broadcast {
            manner.push("同步到动态".into());
        }
        if let Place::Work {
            rating, spoiler, ..
        } = &place
        {
            manner.push(rating.map_or("不评分".into(), |r| format!("评分 {r} 星")));
            if *spoiler {
                manner.push("标明有剧透".into());
            }
        }
        if !uploads.is_empty() {
            manner.push(format!("上传 {} 张图片", uploads.len()));
        }
        let verb = if draft {
            format!("存成草稿：{what}")
        } else {
            format!("发表{what}")
        };
        let manner = manner.join("，");
        let shown = match title.as_str() {
            "" => written.clone(),
            title => format!("标题：{title}\n\n{written}"),
        };
        let mut text = format!("将{verb}（{manner}）\n\n{shown}");
        let mut exit = 0;
        if apply {
            let album = match &place {
                Place::Work { kind, id, .. } => Album::NewReview(*kind, id.clone()),
                _ => Album::Topic,
            };
            // 图片都传好了才发表，所以这里出错时什么都没有发出去。
            douban.upload_images(&mut content, &uploads, &album)?;
            let piece = Piece {
                place,
                title: title.clone(),
                content,
                private,
                broadcast,
            };
            let sent = self.send_out(
                log,
                || match draft {
                    true => douban.save_draft(&piece),
                    false => douban.publish(&piece).map_err(|e| match e {
                        Error::Blocked(why) if !matches!(piece.place, Place::Work { .. }) => {
                            Error::Blocked(format!(
                                "{why}（没有发表。可以改用 --draft 存成草稿，再到网页上发表）"
                            ))
                        }
                        e => e,
                    }),
                },
                |url| match PostLink::parse(url).filter(|_| !draft) {
                    None => Ok(None),
                    Some(link) => check(&douban, &link, private),
                },
            )?;
            sent.describe(&mut data);
            data["url"] = json!(sent.result);
            text = match &sent.error {
                None if draft => format!("已{verb}，可以在网页上接着写：{}", sent.result),
                None => format!("已{verb}（{manner}）：{}", sent.result),
                Some(error) => format!("{verb}：{error}\n{}", sent.result),
            };
            exit = sent.exit_code();
        }
        let mut out: Output = data.into();
        out.text = Some(text);
        out.notices = notices;
        out.exit = exit;
        Ok(out)
    }

    fn reshare(&self, target: &str, words: &str, write: &WriteArgs) -> Result<Output> {
        let Some(Target::Post(link)) = Target::parse(target) else {
            return invalid(format!(
                "“{target}”不能转发，请写文章或广播的完整链接。人、小组、作品和回复都不能转发"
            ));
        };
        let words = written(words)?;
        if words.chars().count() > MAX_RESHARE {
            return invalid(format!("转发时最多写 {MAX_RESHARE} 字"));
        }
        let (apply, notices) = self.may_write("write_publish", write)?;
        let douban = self.douban()?;
        let post = douban.article(&link)?.post;
        let title = post.heading();
        let log = ActionLog {
            action: Action::Reshare,
            url: post.url.clone(),
            title: title.clone(),
            text: words.clone(),
            ..ActionLog::default()
        };
        self.refuse_repeat(&log)?;
        let what = format!("{}“{}”", post.kind.label(), shorten(&title));
        let mut data = json!({
            "applied": apply, "action": Action::Reshare.as_str(), "text": words,
            "to": {"title": title, "url": post.url, "author": post.author},
        });
        let mut text = format!("将公开转发{what}\n\n{words}");
        let mut exit = 0;
        if apply {
            let sent = self.send_out(
                log,
                || douban.reshare(&link, &words),
                |url| match PostLink::parse(url) {
                    None => Ok(None),
                    Some(link) => check(&douban, &link, false),
                },
            )?;
            sent.describe(&mut data);
            data["url"] = json!(sent.result);
            text = match &sent.error {
                None => format!("已转发{what}：{}", sent.result),
                Some(error) => format!("转发{what}：{error}\n{}", sent.result),
            };
            exit = sent.exit_code();
        }
        let mut out: Output = data.into();
        out.text = Some(text);
        out.notices = notices;
        out.exit = exit;
        Ok(out)
    }
}

/// 预览里列出要上传的图片。
pub fn list_images(uploads: &[Upload]) -> Value {
    let images = uploads.iter().map(|upload| &upload.image);
    images
        .map(|image| json!({"source": image.source, "caption": image.caption}))
        .collect()
}

/// 要发表的是什么，以及所在的小组或作品的链接。
fn describe_place(douban: &Douban, place: &Place) -> Result<(String, String)> {
    Ok(match place {
        Place::Note => ("日记".into(), String::new()),
        Place::Status => ("广播".into(), String::new()),
        Place::Group(id, name) => (
            format!("小组“{name}”里的帖子"),
            format!("https://www.douban.com/group/{id}/"),
        ),
        Place::Work { kind, id, .. } => {
            let work = douban.work(*kind, id)?;
            let what = format!("{}《{}》的评论", kind.label(), work.title);
            (what, work_url(*kind, id))
        }
    })
}

/// 读回来看看是否真的在，可见范围是否正确。
fn check(douban: &Douban, link: &PostLink, private: bool) -> Result<Option<String>> {
    let shown = match douban.is_private(link) {
        Err(Error::Api { status: 404, .. }) => return Ok(Some(NOT_SHOWN.into())),
        shown => shown?,
    };
    Ok((private && shown != Some(true)).then(|| {
        "已经发表，但没能确认是仅自己可见。请马上打开链接查看，不合适就用 dou undo 删除".into()
    }))
}
