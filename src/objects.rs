//! `--of` 写的对象：谁的、哪个的。

use crate::cli::{RangeArgs, What};
use crate::posts::Range;
use crate::{App, posts};
use dou_cli::community::{Activity, Group, group_id, user_id};
use dou_cli::douban::Douban;
use dou_cli::doulist::doulist_id;
use dou_cli::error::{Result, invalid};
use dou_cli::model::{Reference, WorkKind};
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
    Doulist { id: String, name: String },
}

/// 一种可以列出、也可以导出的内容。
pub enum Listing {
    Records,
    Tags,
    Doulists(Person),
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
        if PostLink::parse(target).is_some() {
            return invalid(format!("“{target}”是一篇文章，请用 dou show 查看"));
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
                "无法识别“{target}”，应为人、作品、小组或豆列的链接"
            ));
        }
        self.object_named(douban, target)
    }

    /// 按名字找用户的豆列和加入的小组。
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
            [] => invalid(format!(
                "你的豆列和加入的小组里没有“{name}”。人、作品和其他的小组、豆列请写链接"
            )),
            several => {
                let labels: Vec<_> = several.iter().map(|k| k.1.as_str()).collect();
                let labels = labels.join("、");
                invalid(format!("“{name}”对应几个对象，请写链接：{labels}"))
            }
        }
    }

    /// `list` 和 `export` 针对的内容。
    pub fn listing(&self, douban: &Douban, args: &RangeArgs) -> Result<Listing> {
        let object = match &args.of {
            Some(target) => self.object(douban, target)?,
            None => Object::Person(self.me()?),
        };
        let what = args.what.unwrap_or(match object {
            Object::Person(_) => What::Records,
            Object::Doulist { .. } => What::Items,
            Object::Work(..) => What::Reviews,
            Object::Group(_) => What::Topics,
        });
        let posts = |range: Range, kinds: &[PostKind]| Ok(Listing::Posts(range, kinds.to_vec()));
        let topics = |activity| {
            let range = Range::Collections(vec![posts::Collection::Topics(activity)]);
            posts(range, &[PostKind::Topic])
        };
        match (object, what) {
            (Object::Person(p), What::Records) if p.is_me => Ok(Listing::Records),
            (Object::Person(p), What::Tags) if p.is_me => Ok(Listing::Tags),
            (Object::Person(p), What::Doulists) => Ok(Listing::Doulists(p)),
            (Object::Person(p), What::Liked) if p.is_me => topics(Activity::Liked),
            (Object::Person(p), What::Replied) if p.is_me => topics(Activity::Replied),
            (Object::Person(p), What::Community) => posts(Range::Person(p), &PostKind::ALL),
            (Object::Person(p), What::Topics) if p.is_me => {
                posts(Range::Person(p), &[PostKind::Topic])
            }
            (Object::Person(p), What::Notes) => posts(Range::Person(p), &[PostKind::Note]),
            (Object::Person(p), What::Reviews) => posts(Range::Person(p), &[PostKind::Review]),
            (Object::Person(p), What::Statuses) => posts(Range::Person(p), &[PostKind::Status]),
            (Object::Work(kind, id), What::Reviews) => {
                posts(Range::Works(vec![(kind, id)]), &[PostKind::Review])
            }
            (Object::Doulist { id, .. }, What::Items) => Ok(Listing::Items(id)),
            (object, _) => invalid(match object {
                Object::Person(_) => {
                    "对别人可以列出 豆列、社区、日记、评论、广播；记录、标签、发过、喜欢过和回复过的帖子只能列出你自己的。条目属于豆列"
                }
                Object::Work(..) => "作品可以列出 评论",
                Object::Doulist { .. } => "豆列可以列出 条目，用 --kind 只看其中几类",
                Object::Group(_) => "小组里的帖子请用 dou search <词> --of <小组> 查找",
            }),
        }
    }
}
