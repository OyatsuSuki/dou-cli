//! 只有本人能看的提醒和豆邮。

use crate::community::{Batch, next_start};
use crate::douban::Douban;
use crate::error::Result;
use crate::html::{between, plain, to_markdown, unescape};
use crate::people::person_url;
use crate::post::Author;
use serde::Serialize;

const MAIL_PAGE: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub id: String,
    pub text: String,
    /// 说的是哪篇文章，或哪个页面。
    pub url: String,
    pub new: bool,
}

/// 与一个人的对话，或对话里的一封豆邮。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mail {
    /// 对话的另一方，或这封的发件人。
    pub from: Author,
    /// 这个人的主页。
    pub url: String,
    /// 对话列表里只有日期。
    pub time: String,
    /// 对话列表里是最近一封的开头。
    pub text: String,
}

impl Douban {
    /// 最近的提醒，新的在前。豆瓣会在打开这一页时把提醒都标为已读。
    pub fn notifications(&self) -> Result<Vec<Notice>> {
        let html = self.web_page(&self.hosts.www, "notification/")?;
        let blocks = html.split("<div id=\"reply_notify_").skip(1);
        Ok(blocks.filter_map(parse_notice).collect())
    }

    pub fn conversations(&self, page: usize) -> Result<Batch<Mail>> {
        let start = page * MAIL_PAGE;
        let html = self.web_page(&self.hosts.www, &format!("doumail/?start={start}"))?;
        let list = (html.split_once("class=\"doumail-list\"")).map_or("", |(_, rest)| rest);
        let mails = list.split("<div class=\"title\">").skip(1);
        Ok(Batch::new(
            mails.filter_map(parse_conversation).collect(),
            next_start(&html, start).is_some(),
        ))
    }

    /// 与一个人的对话，新的在前。豆瓣会把它标为已读。
    pub fn conversation(&self, user: &str) -> Result<Vec<Mail>> {
        let html = self.web_page(&self.hosts.www, &format!("doumail/{user}/"))?;
        let mut mails = parse_mails(&html);
        mails.reverse();
        Ok(mails)
    }
}

fn parse_notice(html: &str) -> Option<Notice> {
    let (id, rest) = html.split_once('"')?;
    let class = between(rest, "class=\"", "\"")?;
    let content = between(rest, "class=\"content\">", "</div>")?;
    // “某人赞了你的……”，前面的链接是人，最后一个才是内容。
    let link = content.rsplit_once("href=\"");
    let url = link.and_then(|(_, rest)| rest.split_once('"')).map(|l| l.0);
    Some(Notice {
        id: id.into(),
        text: plain(content),
        url: unescape(url.unwrap_or_default()),
        new: class.split_whitespace().any(|c| c == "unread"),
    })
}

fn parse_conversation(html: &str) -> Option<Mail> {
    let id = between(html, "/doumail/", "/")?;
    Some(Mail {
        url: person_url(id),
        from: Author {
            id: id.into(),
            name: plain(between(html, "class=\"from\">", "</span>")?),
        },
        time: plain(between(html, "class=\"time\">", "</span>")?),
        text: plain(between(html, "<p>", "</p>")?),
    })
}

/// 日期单独占一行，后面的每封只写几点几分。
fn parse_mails(html: &str) -> Vec<Mail> {
    let mut mails = Vec::new();
    for day in html.split("class=\"split-line\">").skip(1) {
        let date = plain(day.split_once("</div>").map_or("", |(date, _)| date));
        for chat in day.split("<div class=\"chat").skip(1) {
            let time = plain(between(chat, "class=\"time\">", "</span>").unwrap_or_default());
            let sender = between(chat, "class=\"sender\">", "</div>").unwrap_or_default();
            let content = between(chat, "class=\"content\">", "class=\"operations\"");
            let content = content.unwrap_or_default();
            let content = match content.split_once("class=\"sender\">") {
                Some((_, rest)) => rest.split_once("</div>").map_or("", |(_, text)| text),
                None => content,
            };
            // 末尾是“删除”那一栏没有写完的标签。
            let content = content.rsplit_once('<').map_or(content, |(text, _)| text);
            let id = between(sender, "/people/", "/").unwrap_or_default();
            mails.push(Mail {
                url: person_url(id),
                from: Author {
                    id: id.into(),
                    name: plain(sender),
                },
                time: format!("{date} {time}").trim().into(),
                text: to_markdown(content),
            });
        }
    }
    mails
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_and_mails_are_read() {
        let notice = r##"15" class="item-req unread"><div class="content"><a href="https://www.douban.com/people/9/">甲</a>
            赞了 <a href="https://www.douban.com/topic/5/?_spm_id=QQ&amp;type=like#sep">某篇</a></div><div class="ops">"##;
        assert_eq!(
            parse_notice(notice).unwrap(),
            Notice {
                id: "15".into(),
                text: "甲 赞了 某篇".into(),
                url: "https://www.douban.com/topic/5/?_spm_id=QQ&type=like#sep".into(),
                new: true,
            }
        );
        let chat = r##"<div class="split-line"><i>2026-01-02</i></div>
            <div class="chat" data="1"><div class="info"><span class="time">16:05</span></div>
            <div class="content"><div class="sender"><a href="https://www.douban.com/people/9/">甲</a></div>
            <span><a href="https://a.b/"><img src="https://i/1.jpg"/></a></span></div><div class="operations"><a>删除</a></div></div>
            <div class="chat" data="2"><div class="info"><span class="time">16:06</span></div>
            <div class="content"><div class="sender"><a href="https://www.douban.com/people/9/">甲</a></div><p>你好</p></div>
            <div class="operations"></div></div>"##;
        let mails = parse_mails(chat);
        assert_eq!(mails[0].text, "[![](https://i/1.jpg)](https://a.b/)");
        assert_eq!(mails[1].time, "2026-01-02 16:06");
        assert_eq!(
            (mails[1].from.id.as_str(), mails[1].text.as_str()),
            ("9", "你好")
        );
    }
}
