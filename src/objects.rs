//! `--of` 写的对象：谁的、哪个的，以及从里面能列出什么。

use crate::cli::{RangeArgs, What};
use crate::lists::{Comments, Works};
use crate::posts::Range;
use crate::{App, posts};
use dou_cli::charts::{Chart, chart_id};
use dou_cli::community::{Activity, Group, group_id, user_id};
use dou_cli::douban::Douban;
use dou_cli::doulist::doulist_id;
use dou_cli::error::{Result, invalid};
use dou_cli::model::{Reference, WorkKind};
use dou_cli::people::Relation;
use dou_cli::post::{Author, PostKind, PostLink};

#[derive(Clone)]
pub struct Person {
    pub author: Author,
    /// 有的内容豆瓣只给本人看。
    pub is_me: bool,
}

#[derive(Clone)]
pub enum Object {
    Person(Person),
    Work(WorkKind, String),
    Group(Group),
    Doulist {
        id: String,
        name: String,
    },
    /// 榜单的 ID。
    Chart(String),
    Article(PostLink),
}

/// 一种可以列出的内容。其中的作品和文章也可以导出。
pub enum Listing {
    Records(Person),
    Tags,
    Doulists(Person),
    People(Person, Relation),
    Groups(Person),
    Works(Works),
    Comments(Comments),
    Charts,
    Notifications,
    /// 对话列表，或与一个人的对话。
    Mail(Option<Person>),
    /// 一个豆列里的作品和文章。
    Items(String),
    Posts(Range, Vec<PostKind>),
}

impl App {
    pub fn me(&self) -> Result<Person> {
        let session = self.session()?;
        Ok(Person {
            author: Author {
                id: session.user_id,
                name: session.name.unwrap_or_default(),
            },
            is_me: true,
        })
    }

    pub fn object(&self, douban: &Douban, target: &str) -> Result<Object> {
        let target = target.trim();
        if matches!(target, "我" | "me") {
            return Ok(Object::Person(self.me()?));
        }
        if let Some(link) = PostLink::parse(target) {
            return Ok(Object::Article(link));
        }
        if let Some(id) = chart_id(target) {
            return Ok(Object::Chart(id.into()));
        }
        if let Some(id) = doulist_id(target) {
            return Ok(Object::Doulist {
                id: id.into(),
                name: id.into(),
            });
        }
        if target.contains("/people/") {
            let author = douban.user(user_id(target)?)?;
            let is_me = author.id == self.session()?.user_id;
            return Ok(Object::Person(Person { author, is_me }));
        }
        if let Some(id) = group_id(target) {
            return Ok(Object::Group(Group {
                id: id.into(),
                name: id.into(),
            }));
        }
        if Reference::parse(target).is_ok() {
            let (kind, id) = self.resolve(&[target.into()])?.remove(0);
            return Ok(Object::Work(kind, id));
        }
        if target.contains("douban.com/") {
            return invalid(format!(
                "无法识别“{target}”，应为人、作品、小组、豆列、榜单或文章的链接"
            ));
        }
        self.object_named(douban, target)
    }

    /// 按名字找用户的豆列和加入的小组，没有再找榜单。
    fn object_named(&self, douban: &Douban, name: &str) -> Result<Object> {
        let doulists = douban.doulists(&self.session()?.user_id)?;
        let doulists = doulists.into_iter().map(|d| {
            let label = format!("豆列“{}”（{}）", d.name, d.url);
            let (id, name) = (d.id, d.name);
            (name.clone(), label, Object::Doulist { id, name })
        });
        let groups = douban.joined_groups()?.into_iter().map(|g| {
            let url = format!("https://www.douban.com/group/{}/", g.id);
            let label = format!("小组“{}”（{url}）", g.name);
            (g.name.clone(), label, Object::Group(g))
        });
        let known: Vec<_> = doulists.chain(groups).collect();
        match &posts::named(&known, |k| &k.0, name)[..] {
            [(_, _, object)] => Ok(object.clone()),
            [] => match self.chart_named(douban, name)? {
                Some(chart) => Ok(Object::Chart(chart.id)),
                None => invalid(format!(
                    "你的豆列、加入的小组和豆瓣的榜单里没有“{name}”。人、作品和其他的小组、豆列请写链接"
                )),
            },
            several => {
                let labels: Vec<_> = several.iter().map(|k| k.1.as_str()).collect();
                let labels = labels.join("、");
                invalid(format!("“{name}”对应几个对象，请写链接：{labels}"))
            }
        }
    }

    /// 按名字找榜单，写其中一段就行。
    fn chart_named(&self, douban: &Douban, name: &str) -> Result<Option<Chart>> {
        let charts = self.charts(douban, &[])?;
        match &posts::named(&charts, |c| &c.name, name)[..] {
            [] => Ok(None),
            [chart] => Ok(Some((*chart).clone())),
            several => {
                let labels: Vec<_> = (several.iter())
                    .map(|c| format!("“{}”（{}）", c.name, c.url))
                    .collect();
                let labels = labels.join("、");
                invalid(format!("“{name}”对应几个榜单，请写链接：{labels}"))
            }
        }
    }

    /// `list` 和 `export` 针对的内容。
    pub fn listing(&self, douban: &Douban, args: &RangeArgs, kinds: &[String]) -> Result<Listing> {
        let object = match &args.of {
            Some(target) => self.object(douban, target)?,
            None => Object::Person(self.me()?),
        };
        let what = args.what.unwrap_or(match object {
            Object::Person(_) => What::Records,
            Object::Doulist { .. } | Object::Chart(_) => What::Items,
            Object::Work(..) => What::Reviews,
            Object::Group(_) => What::Topics,
            Object::Article(_) => What::Replies,
        });
        let posts = |range: Range, kinds: &[PostKind]| Listing::Posts(range, kinds.to_vec());
        let topics = |activity| {
            let range = Range::Collections(vec![posts::Collection::Topics(activity)]);
            posts(range, &[PostKind::Topic])
        };
        Ok(match (object, what) {
            (Object::Person(p), What::Records) => Listing::Records(p),
            (Object::Person(p), What::Doulists) => Listing::Doulists(p),
            (Object::Person(p), What::Following) => Listing::People(p, Relation::Following),
            (Object::Person(p), What::Followers) => Listing::People(p, Relation::Followers),
            (Object::Person(p), What::Groups) => Listing::Groups(p),
            (Object::Person(p), What::Community) => posts(Range::Person(p), &PostKind::COMMUNITY),
            (Object::Person(p), What::Notes) => posts(Range::Person(p), &[PostKind::Note]),
            (Object::Person(p), What::Reviews) => posts(Range::Person(p), &[PostKind::Review]),
            (Object::Person(p), What::Annotations) => {
                posts(Range::Person(p), &[PostKind::Annotation])
            }
            (Object::Person(p), What::Statuses) => posts(Range::Person(p), &[PostKind::Status]),
            (Object::Person(p), What::Mail) => Listing::Mail((!p.is_me).then_some(p)),
            (Object::Person(p), what) if p.is_me => match what {
                What::Tags => Listing::Tags,
                What::Liked => topics(Activity::Liked),
                What::Replied => topics(Activity::Replied),
                What::Topics => posts(Range::Person(p), &[PostKind::Topic]),
                What::Feed => posts(Range::Feed, &[PostKind::Status]),
                What::GroupFeed => posts(Range::JoinedGroups, &[PostKind::Topic]),
                What::Notifications => Listing::Notifications,
                What::Charts => Listing::Charts,
                What::Recommended => Listing::Works(Works::Recommended(recommended_kind(kinds)?)),
                _ => return invalid(ME_LACKS),
            },
            (Object::Work(kind, id), What::Reviews) => {
                posts(Range::Works(vec![(kind, id)]), &[PostKind::Review])
            }
            (Object::Work(WorkKind::Book, id), What::Annotations) => posts(
                Range::Works(vec![(WorkKind::Book, id)]),
                &[PostKind::Annotation],
            ),
            (Object::Work(_, _), What::Annotations) => return invalid("只有图书有读书笔记"),
            (Object::Work(kind, id), What::ShortReviews) => {
                Listing::Comments(Comments::OfWork(kind, id))
            }
            (Object::Work(kind, id), What::Similar) => Listing::Works(Works::Similar(kind, id)),
            (Object::Group(group), What::Topics) => {
                let groups = vec![group];
                posts(Range::Groups { groups, by: None }, &[PostKind::Topic])
            }
            (Object::Doulist { id, .. }, What::Items) => Listing::Items(id),
            (Object::Chart(id), What::Items) => Listing::Works(Works::Chart(id)),
            (Object::Article(link), What::Replies) => Listing::Comments(Comments::OfPost(link)),
            (object, _) => {
                return invalid(match object {
                    Object::Person(_) => {
                        "对别人可以列出 记录、关注、粉丝、小组、豆列、社区、日记、评论、笔记、广播、豆邮；其他的豆瓣只让本人看。某人在小组里发的帖子，用 dou search <词> --of <人> --of <小组> 查找"
                    }
                    Object::Work(..) => "作品可以列出 评论、短评、相似；图书还可以列出 笔记",
                    Object::Doulist { .. } => "豆列可以列出 条目，用 --kind 只看其中几类",
                    Object::Chart(_) => "榜单可以列出 条目",
                    Object::Group(_) => {
                        "小组可以列出 帖子；要找某个词，用 dou search <词> --of <小组>"
                    }
                    Object::Article(_) => "文章可以列出 回复；全文用 dou show 查看",
                });
            }
        })
    }
}

const ME_LACKS: &str =
    "条目属于豆列和榜单，短评和相似属于作品，回复属于文章，请用 --of 写明是哪一个";

/// 每次只推荐一类，豆瓣也没有音乐和游戏的推荐。
fn recommended_kind(kinds: &[String]) -> Result<WorkKind> {
    let kinds: Vec<_> = kinds
        .iter()
        .map(|k| WorkKind::parse(k))
        .collect::<Result<_>>()?;
    match kinds.concat()[..] {
        [] => Ok(WorkKind::Book),
        [kind @ (WorkKind::Book | WorkKind::Movie | WorkKind::Tv)] => Ok(kind),
        _ => invalid("豆瓣只推荐图书、电影和剧集，--kind 一次写一种"),
    }
}
