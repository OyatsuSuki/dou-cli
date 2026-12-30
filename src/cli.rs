//! 命令行的结构。命令是对所有记录通用的动作；只属于某一类对象的操作收在它的子命令里。

use clap::{Args, Parser, Subcommand};
use dou_cli::error::Result;
use dou_cli::model::WorkKind;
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
    /// 在豆瓣上按标题、作者、导演或 ISBN 等查找
    Search(SearchArgs),
    /// 查看一个作品的信息和你的记录
    Show {
        /// 作品 ID、ISBN 或豆瓣链接
        target: String,
        /// 附上豆瓣返回的原始记录和标记表单，用于排查问题
        #[arg(long)]
        raw: bool,
    },
    /// 查询本地记录
    List {
        #[command(flatten)]
        filter: FilterArgs,
        /// 排序：标记日期（新的在前）、评分（高的在前）、标题或出版时间（新的在前）
        #[arg(long, value_parser = ["marked", "rating", "title", "pubdate"], default_value = "marked")]
        sort: String,
        /// 跳过前面多少条
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// 最多返回多少条
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// 返回全部
        #[arg(long, conflicts_with_all = ["limit", "offset"])]
        all: bool,
        /// 附上简介、丛书、常用标签和按规则匹配的标签；先用 dou sync --details 收集
        #[arg(long)]
        details: bool,
    },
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
    /// 把本地记录导出成可以填写的修改清单（.xlsx 或 .csv），或备份（.json）
    Export {
        #[command(flatten)]
        filter: FilterArgs,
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

#[derive(Subcommand)]
pub enum TagCommand {
    /// 列出用过的标签、使用次数，以及批准过的标签
    List {
        #[command(flatten)]
        kinds: KindArgs,
    },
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
pub struct SearchArgs {
    /// 标题、作者、译者、导演等或它们的组合，也可以是 ISBN、IMDb 编号（tt 开头）或豆瓣链接
    #[arg(required_unless_present = "from")]
    pub query: Vec<String>,
    /// 找哪一类：book、movie、tv、music、game，或 图书、影视、音乐、游戏。电影和剧集总是一起找。
    /// 省略时按 --status 的说法判断（“看过”找影视），否则找图书
    #[arg(long)]
    pub kind: Option<String>,
    /// 批量查找：文本文件每行写一个，- 为标准输入。结果存成修改清单
    #[arg(long, conflicts_with_all = ["query", "offset"])]
    pub from: Option<PathBuf>,
    /// 批量查找时，给能确定的结果预先填上这个状态
    #[arg(long, requires = "from")]
    pub status: Option<String>,
    /// 跳过前面多少条
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
    /// 每次查找最多列出多少个结果
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u8).range(1..=15))]
    pub limit: u8,
    #[command(flatten)]
    pub output: OutputArgs,
}

#[derive(Args)]
pub struct OutputArgs {
    /// 保存位置；省略时存到 plan_dir 目录，按用途和时间命名
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// 覆盖已有文件
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Default)]
pub struct KindArgs {
    /// 只处理这些类型：book、movie、tv、music、game，或 图书、电影、剧集、影视、音乐、游戏。
    /// 可重复或用逗号分隔，省略时为全部
    #[arg(long, value_delimiter = ',')]
    pub kind: Vec<String>,
}

impl KindArgs {
    /// 为空表示不限。
    pub fn parse(&self) -> Result<Vec<WorkKind>> {
        let kinds = self.kind.iter().map(|k| WorkKind::parse(k));
        Ok(kinds.collect::<Result<Vec<_>>>()?.concat())
    }
}

#[derive(Args)]
pub struct FilterArgs {
    #[command(flatten)]
    pub kinds: KindArgs,
    /// wish、doing、done 适用于所有类型；想读、看过、在玩 等只包括对应的类型
    #[arg(long)]
    pub status: Option<String>,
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
