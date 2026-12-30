//! 豆瓣给出的作品：榜单、相似的作品、个人推荐，以及作品的短评。

use crate::community::{Batch, count, items, parse_author, total};
use crate::douban::{Douban, score, text};
use crate::engage::short_review_url;
use crate::error::{Error, Result};
use crate::model::{Work, WorkKind};
use crate::post::Comment;
use serde::Serialize;
use serde_json::Value;

const PAGE: usize = 50;
/// 推荐一次要得再多也只给这么多。
const RECOMMENDED_PAGE: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Chart {
    pub id: String,
    pub name: String,
    pub url: String,
    pub items: u64,
}

/// 列表里的一个作品。
#[derive(Debug, Clone, Serialize)]
pub struct Listed {
    #[serde(flatten)]
    pub work: Work,
    /// 豆瓣写的一行介绍，例如“作者 / 年份 / 出版社”。
    pub info: String,
}

impl Douban {
    /// 一类作品的频道里展示的榜单。
    pub fn charts(&self, kind: WorkKind) -> Result<Vec<Chart>> {
        let page = self.api(&format!("{}/modules", kind.as_str()), None)?;
        let mut charts = Vec::new();
        find_charts(&page["modules"], &mut charts);
        Ok(charts)
    }

    pub fn chart_works(&self, id: &str, page: usize) -> Result<Batch<Listed>> {
        let start = page * PAGE;
        let path = format!("subject_collection/{id}/items?start={start}&count={PAGE}");
        let found = self.api(&path, None).map_err(|e| match e {
            Error::Api { status: 404, .. } => Error::Invalid(format!("没有找到榜单 {id}")),
            e => e,
        })?;
        let works = items(&found, "subject_collection_items")?;
        Ok(Batch {
            items: works.iter().filter_map(parse_listed).collect(),
            more: total(&found) > start + PAGE,
            total: Some(total(&found)),
        })
    }

    /// 豆瓣认为相似的作品，游戏没有。
    pub fn similar_works(&self, kind: WorkKind, id: &str) -> Result<Vec<Listed>> {
        let path = format!("{}/{id}/recommendations", kind.as_str());
        let found = self.api(&path, None)?;
        let works = found
            .as_array()
            .ok_or_else(|| Error::Parse("返回的内容不是列表".into()))?;
        Ok(works.iter().filter_map(parse_listed).collect())
    }

    /// 豆瓣按我的记录推荐的作品，只有图书、电影和剧集。里面夹着的广告和豆列不要。
    pub fn recommended_works(&self, kind: WorkKind, page: usize) -> Result<Batch<Listed>> {
        let start = page * RECOMMENDED_PAGE;
        let path = format!(
            "{}/recommend?start={start}&count={RECOMMENDED_PAGE}",
            kind.as_str()
        );
        let found = self.api(&path, None)?;
        let all = items(&found, "items")?;
        let works = all.iter().filter(|i| i["card"] == "subject");
        Ok(Batch::new(
            works.filter_map(parse_listed).collect(),
            !all.is_empty(),
        ))
    }

    /// 热门短评。总数包括豆瓣不给看的，能翻到的只有前几百条。
    pub fn short_reviews(&self, kind: WorkKind, id: &str, page: usize) -> Result<Batch<Comment>> {
        let start = page * PAGE;
        let path = format!(
            "{}/{id}/interests?order_by=hot&start={start}&count={PAGE}",
            kind.as_str()
        );
        let found = self.api(&path, None)?;
        let reviews = items(&found, "interests")?;
        Ok(Batch {
            items: (reviews.iter())
                .map(|item| {
                    let review = parse_short_review(item);
                    let url = short_review_url(kind, id, &review.id);
                    Comment { url, ..review }
                })
                .collect(),
            more: !reviews.is_empty() && total(&found) > start + PAGE,
            total: Some(total(&found)),
        })
    }
}

/// 榜单链接里的 ID。
pub fn chart_id(url: &str) -> Option<&str> {
    let id = url.split_once("subject_collection/")?.1;
    let id = id.split(['/', '?', '#']).next()?;
    (!id.is_empty()).then_some(id)
}

/// 频道页由许多版块组成，榜单在其中的位置不固定。
fn find_charts(value: &Value, charts: &mut Vec<Chart>) {
    match value {
        Value::Array(values) => values.iter().for_each(|v| find_charts(v, charts)),
        Value::Object(fields) => {
            let link = ["uri", "url"].iter().find_map(|n| fields.get(*n)?.as_str());
            let (id, name) = (text(&value["id"]), text(&value["name"]));
            if link.and_then(chart_id) == Some(&id) && !name.is_empty() {
                if charts.iter().all(|c| c.id != id) {
                    charts.push(Chart {
                        url: format!("https://m.douban.com/subject_collection/{id}"),
                        id,
                        name,
                        items: count(&value["subject_count"]).max(count(&value["items_count"])),
                    });
                }
            } else {
                fields.values().for_each(|v| find_charts(v, charts));
            }
        }
        _ => {}
    }
}

fn parse_listed(item: &Value) -> Option<Listed> {
    let info = text(&item["card_subtitle"]);
    let kind = WorkKind::from_douban(&text(&item["type"]))?;
    let mut work = Work {
        kind,
        id: text(&item["id"]),
        title: text(&item["title"]),
        douban_rating: score(&item["rating"]),
        rating_count: count(&item["rating"]["count"]),
        ..Work::default()
    };
    // 图书和音乐的介绍以作者开头；影视的以年份开头，后面分不清哪个是导演。
    let creators = info.split_once(" / ").map_or("", |(first, _)| first);
    if matches!(kind, WorkKind::Book | WorkKind::Music)
        && !creators.is_empty()
        && !creators.starts_with(|c: char| c.is_ascii_digit())
    {
        work.creators = vec![creators.into()];
    }
    (!work.id.is_empty()).then_some(Listed { work, info })
}

fn parse_short_review(item: &Value) -> Comment {
    Comment {
        id: text(&item["id"]),
        author: parse_author(&item["user"]),
        created_at: text(&item["create_time"]),
        text: text(&item["comment"]),
        url: String::new(),
        likes: count(&item["vote_count"]),
        rating: item["rating"]["value"].as_f64().map(|v| v as u8),
        reply_to: String::new(),
    }
}
