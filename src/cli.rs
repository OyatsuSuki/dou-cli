//! 命令行的结构。命令只表示动作，对象用参数写：`--of` 是人、作品、小组或豆列，省略时是用户自己。

use clap::{Args, Parser, Subcommand, ValueEnum};
use dou_cli::error::{Error, Result};
use dou_cli::model::WorkKind;
use dou_cli::post::PostKind;
use dou_cli::stats::Dimension;
use std::path::PathBuf;

/// 管理豆瓣上的图书、影视、音乐和游戏记录。默认输出 JSON；修改类命令默认只预览，加 --apply 才写入。
#[derive(Parser)]
#[command(name = "dou", version)]
pub struct Cli {
    /// 输出便于阅读的表格
    #[arg(long, global = true)]
    pub table: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// 在豆瓣上查找作品，或查找小组帖子、日记、评论和广播
    Search(SearchArgs),
    /// 查看一个作品的信息和你的记录，或文章的全文
    Show(ShowArgs),
    /// 列出一个对象里的东西；什么都不写时，是你自己的记录
    List(ListArgs),
    /// 统计本地记录：各年读过、看过多少，评分分布，常见的作者和导演等
    Stats {
        #[command(flatten)]
        filter: FilterArgs,
        /// 按什么统计，可重复；省略时显示概览。creator 是作者、导演、音乐人或开发商，genre 是豆瓣标注的题材，common-tag 是其他用户常用的标签
        #[arg(long, value_parser = Dimension::NAMES)]
        by: Vec<String>,
        /// 每项最多列出多少个，0 为全部
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// 只列出至少有这么多条记录的
        #[arg(long, default_value_t = 1)]
        min_count: usize,
    },
    /// 新增或修改记录，没有指定的字段保持不变
    Set {
        /// 作品 ID、ISBN 或豆瓣链接，可以写多个
        #[arg(required = true)]
        targets: Vec<String>,
        #[command(flatten)]
        edit: EditArgs,
        #[command(flatten)]
        write: WriteArgs,
        #[command(flatten)]
        effects: EffectArgs,
    },
    /// 删除记录
    Delete {
        /// 作品 ID、ISBN 或豆瓣链接，可以写多个
        #[arg(required = true)]
        targets: Vec<String>,
        #[command(flatten)]
        write: WriteArgs,
    },
    /// 新建
    #[command(subcommand)]
    New(NewCommand),
    /// 把作品或文章加进自己的豆列，不发广播。已经在里面的，只更新附言
    Add {
        #[command(flatten)]
        contents: ContentArgs,
        /// 自己的豆列：链接、ID 或名字
        #[arg(long)]
        to: String,
        /// 附言
        #[arg(long)]
        comment: Option<String>,
        #[command(flatten)]
        write: WriteArgs,
    },
    /// 从自己的豆列里移除
    Remove {
        #[command(flatten)]
        contents: ContentArgs,
        /// 自己的豆列：链接、ID 或名字
        #[arg(long)]
        from: String,
        #[command(flatten)]
        write: WriteArgs,
    },
    /// 导出 list 能列出的东西。记录和豆列里的作品存成可以填写的修改清单（.xlsx 或 .csv），记录还能备份成 .json；
    /// 文章存成表格，或每篇一个 Markdown 文件
    Export {
        #[command(flatten)]
        range: RangeArgs,
        #[command(flatten)]
        filter: FilterArgs,
        /// 文章附上回复，只用于存成 Markdown
        #[arg(long)]
        replies: bool,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// 读回填好的修改清单，预览或写入豆瓣
    Import {
        /// 清单路径；只写文件名时，也会到 plan_dir 目录里找
        file: PathBuf,
        #[command(flatten)]
        write: WriteArgs,
        #[command(flatten)]
        effects: EffectArgs,
    },
    /// 撤销一个批次
    Undo {
        batch: String,
        #[command(flatten)]
        write: WriteArgs,
    },
    /// 查看写入历史
    History {
        #[arg(long)]
        batch: Option<String>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// 管理标签表，用批准过的标签归类
    #[command(subcommand)]
    Tag(TagCommand),
    /// 把豆瓣上的全部记录同步到本地
    Sync {
        #[command(flatten)]
        kinds: KindArgs,
        /// 再收集每个作品的简介、丛书和常用标签；中断后重新运行会继续
        #[arg(long)]
        details: bool,
    },
    /// 用豆瓣 App 扫码登录
    Login {
        /// 改为从标准输入读取 Cookie，或浏览器“复制为 cURL”的内容
        #[arg(long)]
        cookie: bool,
        /// 等待扫码的秒数
        #[arg(long, default_value_t = 180)]
        timeout: u64,
    },
    /// 删除本机的登录信息
    Logout,
    /// 联网检查登录是否有效
    Whoami,
    /// 查看或修改配置
    #[command(subcommand)]
    Config(ConfigCommand),
    /// 把 dou 更新到 GitHub 上的最新正式版
    Update {
        /// 只检查有没有新版本
        #[arg(long)]
        check: bool,
        #[arg(long, hide = true)]
        background: bool,
    },
}

/// 对象里的一种东西。
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum What {
    /// 标记过的作品（人）
    #[value(name = "记录", alias = "records")]
    Records,
    /// 收着的作品和文章（豆列）
    #[value(name = "条目", alias = "items")]
    Items,
    /// 创建的和关注的豆列（人）
    #[value(name = "豆列", alias = "doulists")]
    Doulists,
    /// 用过的和批准过的标签（只限自己）
    #[value(name = "标签", alias = "tags")]
    Tags,
    /// 帖子、日记、评论和广播一起（人）
    #[value(name = "社区", alias = "community")]
    Community,
    /// 发过的小组帖子（只限自己）
    #[value(name = "帖子", alias = "topics")]
    Topics,
    /// 日记（人）
    #[value(name = "日记", alias = "notes")]
    Notes,
    /// 长篇评论（人、作品）
    #[value(name = "评论", alias = "reviews")]
    Reviews,
    /// 广播，不含标记（人）
    #[value(name = "广播", alias = "statuses")]
    Statuses,
    /// 喜欢过的小组帖子（只限自己）
    #[value(name = "喜欢过", alias = "liked")]
    Liked,
    /// 回复过的小组帖子（只限自己）
    #[value(name = "回复过", alias = "replied")]
    Replied,
}

/// 收着文章的地方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Place {
    /// 创建的和关注的全部豆列
    #[value(name = "豆列", alias = "doulists")]
    Doulists,
    /// 喜欢过的小组帖子（只限自己）
    #[value(name = "喜欢过", alias = "liked")]
    Liked,
    /// 回复过的小组帖子（只限自己）
    #[value(name = "回复过", alias = "replied")]
    Replied,
}

#[derive(Args)]
pub struct RangeArgs {
    /// 哪一种东西。省略时，人是记录，豆列是条目，作品是评论
    pub what: Option<What>,
    /// 谁的、哪个的：主页链接、作品 ID 或链接、豆列链接，或者你的豆列的名字。省略时是你自己
    #[arg(long)]
    pub of: Option<String>,
}

#[derive(Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub range: RangeArgs,
    #[command(flatten)]
    pub filter: FilterArgs,
    /// 排序。记录：marked 标记日期（默认，新的在前）、rating 评分、title 标题、pubdate 出版时间；文章：time 发表时间、likes 赞数
    #[arg(long, value_parser = ["marked", "rating", "title", "pubdate", "time", "likes"])]
    pub sort: Option<String>,
    /// 跳过前面多少条
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
    /// 最多返回多少条
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
    /// 返回全部
    #[arg(long, conflicts_with_all = ["limit", "offset"])]
    pub all: bool,
    /// 记录附上简介、丛书、常用标签和按规则匹配的标签；先用 dou sync --details 收集
    #[arg(long)]
    pub details: bool,
}

impl ListArgs {
    /// 要显示的那一页。
    pub fn page<'a, T>(&self, items: &'a [T]) -> &'a [T] {
        if self.all {
            return items;
        }
        let start = self.offset.min(items.len());
        let end = start.saturating_add(self.limit).min(items.len());
        &items[start..end]
    }
}

#[derive(Subcommand)]
pub enum NewCommand {
    /// 新建豆列
    #[command(name = "豆列", alias = "doulist")]
    Doulist {
        name: String,
        /// 仅自己可见
        #[arg(long)]
        private: bool,
        #[command(flatten)]
        write: WriteArgs,
    },
}

#[derive(Args)]
pub struct ContentArgs {
    /// 作品 ID、ISBN 或链接，或者文章的完整链接，可以写多个
    #[arg(required = true)]
    pub targets: Vec<String>,
}

#[derive(Subcommand)]
pub enum TagCommand {
    /// 导出标签表，由用户勾选批准
    Export {
        /// 整理好的候选（CSV：name、group、aliases、note）；省略时直接用常用标签
        #[arg(long)]
        from: Option<PathBuf>,
        #[command(flatten)]
        kinds: KindArgs,
        /// 新标签至少要适用这么多条记录
        #[arg(long, default_value_t = 5)]
        min_count: usize,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// 读回用户勾选的标签表
    Import { file: PathBuf },
    /// 导出填好标签的修改清单，不会写入豆瓣
    Assign {
        #[command(flatten)]
        filter: FilterArgs,
        /// 选定的标签（CSV：id、tags、unsure）；省略时用规则得到的标签
        #[arg(long)]
        from: Option<PathBuf>,
        #[command(flatten)]
        output: OutputArgs,
    },
}

#[derive(Subcommand)]
pub enum ConfigCommand {
    /// 列出全部配置项
    List,
    Get {
        name: String,
    },
    Set {
        name: String,
        value: String,
    },
}

#[derive(Args)]
pub struct ShowArgs {
    /// 作品 ID、ISBN 或豆瓣链接。文章用搜索结果里的完整链接，可以写多个；链接里有问号，要加引号
    #[arg(required = true)]
    pub targets: Vec<String>,
    /// 附上豆瓣返回的原始记录和标记表单，用于排查问题
    #[arg(long)]
    pub raw: bool,
    /// 读文章时附上回复
    #[arg(long)]
    pub replies: bool,
    /// 把每篇文章存成这个目录里的一个 Markdown 文件，不再显示全文
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// 覆盖已有文件
    #[arg(long, requires = "output")]
    pub force: bool,
}

#[derive(Args)]
pub struct SearchArgs {
    /// 找作品：标题、作者、译者、导演等或它们的组合，也可以是 ISBN、IMDb 编号（tt 开头）或豆瓣链接。
    /// 找文章：空格隔开的每个词都要出现，引号里的内容要原样出现
    #[arg(required_unless_present = "from")]
    pub query: Vec<String>,
    /// 找哪一类。作品：book、movie、tv、music、game，或 图书、影视、音乐、游戏，电影和剧集总是一起找。
    /// 文章：topic、note、review、status，或 帖子、日记、评论、广播，可以选几种；community 或 社区 是全部。
    /// 省略时，写了 --of 或 --in 就找那里的全部文章，“看过”找影视，否则找图书
    #[arg(long, value_delimiter = ',')]
    pub kind: Vec<String>,
    /// 只找这个对象里的文章：小组里的帖子，某人写的（“我”是自己），作品的长篇评论，或豆列里收着的。
    /// 写链接，或者你的豆列、加入的小组的名字；作品也可以写 ID。可重复：人和小组一起写，是这个人在小组里发的
    #[arg(long, conflicts_with = "from")]
    pub of: Vec<String>,
    /// 只在收着的文章里找，可重复；和 --of <人> 一起写，是那个人的豆列
    #[arg(long, conflicts_with = "from")]
    pub r#in: Vec<Place>,
    /// 找文章时，标题和摘要里没有要找的词的，再读正文核对。最多读 30 篇，或用 --full=100 指定
    #[arg(long, conflicts_with = "from", num_args = 0..=1, require_equals = true, default_missing_value = "30")]
    pub full: Option<usize>,
    /// 文章的次序：相符程度、发表时间（新的在前）或赞数
    #[arg(long, conflicts_with = "from", value_parser = ["match", "time", "likes"])]
    pub sort: Option<String>,
    /// 批量查找：文本文件每行写一个，- 为标准输入。结果存成修改清单
    #[arg(long, conflicts_with_all = ["query", "offset"])]
    pub from: Option<PathBuf>,
    /// 批量查找时，给能确定的结果预先填上这个状态
    #[arg(long, requires = "from")]
    pub status: Option<String>,
    /// 跳过前面多少条
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
    /// 最多列出多少个结果。作品默认 10，最多 15；文章默认 20
    #[arg(long)]
    pub limit: Option<usize>,
    #[command(flatten)]
    pub output: OutputArgs,
}

#[derive(Args)]
pub struct OutputArgs {
    /// 保存位置；省略时存到 plan_dir 目录，按用途和时间命名（查找文章时省略则不保存）。导出文章时必须写：.xlsx、.csv 或一个目录
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// 覆盖已有文件
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Default, Clone, PartialEq)]
pub struct KindArgs {
    /// 只处理这些类型：book、movie、tv、music、game，或 图书、电影、剧集、影视、音乐、游戏。
    /// 豆列里的东西还可以写 帖子、日记、评论、广播、社区。可重复或用逗号分隔，省略时为全部
    #[arg(long, value_delimiter = ',')]
    pub kind: Vec<String>,
}

impl KindArgs {
    /// 为空表示不限。
    pub fn parse(&self) -> Result<Vec<WorkKind>> {
        let kinds = self.kind.iter().map(|k| WorkKind::parse(k));
        Ok(kinds.collect::<Result<Vec<_>>>()?.concat())
    }

    /// 作品和文章的类型分开，两者都为空表示不限。
    pub fn split(kinds: &[String]) -> Result<(Vec<WorkKind>, Vec<PostKind>)> {
        let (mut works, mut posts) = (Vec::new(), Vec::new());
        for text in kinds {
            match PostKind::parse(text) {
                Some(kinds) => posts.extend(kinds),
                None => works.extend(WorkKind::parse(text).map_err(|e| {
                    Error::Invalid(format!(
                        "{e}；文章用 topic、note、review、status、community，或 帖子、日记、评论、广播、社区"
                    ))
                })?),
            }
        }
        posts.sort();
        posts.dedup();
        Ok((works, posts))
    }
}

#[derive(Args, Default, Clone, PartialEq)]
pub struct FilterArgs {
    #[command(flatten)]
    pub kinds: KindArgs,
    /// wish、doing、done 适用于所有类型；想读、看过、在玩 等只包括对应的类型
    #[arg(long)]
    pub status: Option<String>,
    /// 有这个标签的
    #[arg(long)]
    pub tag: Option<String>,
    /// 只要没有标签的
    #[arg(long, conflicts_with = "tag")]
    pub untagged: bool,
    /// 在标题、创作者、演员、出版方、题材和短评里查找
    #[arg(long)]
    pub query: Option<String>,
    /// 标记日期早于某天，例如 2018-01-01
    #[arg(long)]
    pub marked_before: Option<String>,
    /// 标记日期不早于某天
    #[arg(long)]
    pub marked_after: Option<String>,
    /// 作者、导演、音乐人或开发商包含这段文字
    #[arg(long, visible_alias = "author")]
    pub creator: Option<String>,
    /// 出版社、唱片公司或发行商包含这段文字
    #[arg(long, visible_alias = "press")]
    pub publisher: Option<String>,
    /// 评分正好是 1 到 5；- 表示没有评分
    #[arg(long, allow_hyphen_values = true, conflicts_with = "min_rating")]
    pub rating: Option<String>,
    /// 评分不低于
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5))]
    pub min_rating: Option<u8>,
    /// 只要写过短评的
    #[arg(long, conflicts_with = "uncommented")]
    pub commented: bool,
    /// 只要没写短评的
    #[arg(long)]
    pub uncommented: bool,
}

impl FilterArgs {
    /// 除了 `--kind`，还写了别的筛选条件。
    pub fn is_for_records(&self) -> bool {
        let others = FilterArgs {
            kinds: KindArgs::default(),
            ..self.clone()
        };
        others != FilterArgs::default()
    }
}

#[derive(Args)]
pub struct EditArgs {
    /// wish、doing、done，或与类型相符的说法，例如 读过、想看、在玩
    #[arg(long)]
    pub status: Option<String>,
    /// 1 到 5；- 表示清空
    #[arg(long, allow_hyphen_values = true)]
    pub rating: Option<String>,
    /// 短评；空字符串表示清空
    #[arg(long, allow_hyphen_values = true)]
    pub comment: Option<String>,
    /// 用空格或逗号分隔，替换全部原有标签；空字符串表示清空
    #[arg(long)]
    pub tags: Option<String>,
    /// 仅自己可见
    #[arg(long, conflicts_with = "public")]
    pub private: bool,
    #[arg(long)]
    pub public: bool,
    /// 读完、看完、听完或玩过的日期，例如 2019-05；目前只存本地
    #[arg(long, visible_alias = "read-date")]
    pub done_date: Option<String>,
}

#[derive(Args)]
pub struct WriteArgs {
    /// 实际写入豆瓣
    #[arg(long, conflicts_with = "preview")]
    pub apply: bool,
    /// 只预览，即使配置为直接写入
    #[arg(long)]
    pub preview: bool,
}

#[derive(Args)]
pub struct EffectArgs {
    /// 本次发豆瓣广播
    #[arg(long, conflicts_with = "no_broadcast")]
    pub broadcast: bool,
    /// 本次不发豆瓣广播
    #[arg(long)]
    pub no_broadcast: bool,
    /// 本次怎样处理标记日期变化
    #[arg(long, value_parser = ["ask", "accept", "comment"])]
    pub on_date_change: Option<String>,
    /// 本次改状态时，把旧短评带到新状态
    #[arg(long)]
    pub keep_comment: bool,
    /// 用户已同意本次新建标签
    #[arg(long)]
    pub allow_new_tags: bool,
}
