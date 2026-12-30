use clap::{Args, Parser, Subcommand};
use comfy_table::Table;
use dou_cli::apply::{Change, Effects, Engine, Outcome, Report, Target};
use dou_cli::config::{Config, DatePolicy, KEYS, WriteMode};
use dou_cli::douban::{Douban, PAGE_SIZE};
use dou_cli::error::{Error, Result, invalid};
use dou_cli::login::login_by_qr;
use dou_cli::model::{EditState, Patch, Record, Status, WorkKind, parse_read_date, parse_tags};
use dou_cli::paths::Paths;
use dou_cli::plan::{self, Plan, Prefill, UNSURE};
use dou_cli::session::Session;
use dou_cli::stats::{self, Dimension};
use dou_cli::store::{Filter, Store};
use dou_cli::tagging::{self, Details, Group, Tag};
use dou_cli::tagtable;
use dou_cli::update::{self, Updater};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const KIND: WorkKind = WorkKind::Book;

/// 删除和撤销按指定内容写入，不附带其他行为。
const EXACT: Effects = Effects {
    date_policy: DatePolicy::Accept,
    broadcast: false,
    keep_comment: true,
    allow_new_tags: true,
};

const NO_TAGS: &str = "你在豆瓣上还没有标签。可以申请新建：先 dou tag collect 收集线索，再 dou tag propose 导出标签表供勾选";

/// 豆瓣图书记录管理。默认输出 JSON；修改类命令默认只预览，加 --apply 才写入。
#[derive(Parser)]
#[command(name = "dou", version)]
struct Cli {
    /// 输出便于阅读的表格
    #[arg(long, global = true)]
    table: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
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
    /// 把全部图书记录同步到本地
    Sync,
    /// 查询本地记录
    List {
        #[command(flatten)]
        filter: FilterArgs,
        /// 排序：标记日期（新的在前）、评分（高的在前）、书名或出版时间（新的在前）
        #[arg(long, value_parser = ["marked", "rating", "title", "pubdate"], default_value = "marked")]
        sort: String,
        /// 最多返回多少条
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// 返回全部
        #[arg(long, conflicts_with = "limit")]
        all: bool,
    },
    /// 统计本地记录：各年读过多少、评分分布、常读的作者等
    Stats {
        #[command(flatten)]
        filter: FilterArgs,
        /// 按什么统计，可重复；省略时显示概览
        #[arg(long, value_parser = Dimension::NAMES)]
        by: Vec<String>,
        /// 每项最多列出多少个，0 为全部
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// 列出标签库、使用次数和批准过的标签
    Tags,
    /// 给书归类：收集线索、批准标签、生成带标签的清单
    #[command(subcommand)]
    Tag(TagCommand),
    /// 备份本地记录到 .json 或 .csv 文件
    Export {
        #[arg(short, long)]
        output: PathBuf,
        /// 覆盖已有文件
        #[arg(long)]
        force: bool,
    },
    /// 导出和执行修改清单
    #[command(subcommand)]
    Plan(PlanCommand),
    /// 修改一本书的记录，没有指定的字段保持不变
    Set {
        id: String,
        #[command(flatten)]
        edit: EditArgs,
        #[command(flatten)]
        write: WriteArgs,
        #[command(flatten)]
        effects: EffectArgs,
    },
    /// 删除一本书的记录
    Delete {
        id: String,
        #[command(flatten)]
        write: WriteArgs,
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
    /// 诊断：查看豆瓣对一本书返回的原始记录和标记表单字段，不会修改
    Inspect { id: String },
}

#[derive(Subcommand)]
enum TagCommand {
    /// 读取每本书的简介、丛书和常用标签，存在本机；中断后重新运行会继续
    Collect,
    /// 统计其他用户给这些书打的常用标签
    Common {
        /// 只列出至少用在这么多本书上的标签
        #[arg(long, default_value_t = 5)]
        min_books: usize,
    },
    /// 导出标签表，由用户勾选批准
    Propose {
        /// 整理好的候选（CSV：name、group、aliases、note）；省略时直接用常用标签
        #[arg(long)]
        from: Option<PathBuf>,
        /// 新标签至少要适用这么多本书
        #[arg(long, default_value_t = 5)]
        min_books: usize,
        /// 保存位置；省略时存到 plan_dir 目录
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// 覆盖已有文件
        #[arg(long)]
        force: bool,
    },
    /// 读回用户勾选的标签表
    Approve { file: PathBuf },
    /// 列出每本书的线索和按规则得到的标签
    Books {
        #[command(flatten)]
        filter: FilterArgs,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// 生成填好标签的修改清单，不会写入豆瓣
    Assign {
        #[command(flatten)]
        filter: FilterArgs,
        /// 选定的标签（CSV：id、tags、unsure）；省略时用规则得到的标签
        #[arg(long)]
        from: Option<PathBuf>,
        /// 保存位置；省略时存到 plan_dir 目录
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// 覆盖已有文件
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum PlanCommand {
    /// 从本地记录导出修改清单（.xlsx 或 .csv）
    Export {
        #[command(flatten)]
        filter: FilterArgs,
        /// 保存位置；省略时存到 plan_dir 目录，按时间命名
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// 覆盖已有文件
        #[arg(long)]
        force: bool,
    },
    /// 预览或执行修改清单
    Run {
        /// 清单路径；只写文件名时，也会到 plan_dir 目录里找
        file: PathBuf,
        #[command(flatten)]
        write: WriteArgs,
        #[command(flatten)]
        effects: EffectArgs,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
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
struct FilterArgs {
    /// wish、doing、done，或 想读、在读、读过
    #[arg(long)]
    status: Option<String>,
    #[arg(long)]
    tag: Option<String>,
    /// 只要没有标签的
    #[arg(long, conflicts_with = "tag")]
    untagged: bool,
    /// 在书名、作者、出版社和短评里查找
    #[arg(long)]
    query: Option<String>,
    /// 标记日期早于某天，例如 2018-01-01
    #[arg(long)]
    marked_before: Option<String>,
    /// 标记日期不早于某天
    #[arg(long)]
    marked_after: Option<String>,
    /// 作者包含这段文字
    #[arg(long)]
    author: Option<String>,
    /// 出版社包含这段文字
    #[arg(long)]
    press: Option<String>,
    /// 评分正好是 1 到 5；- 表示没有评分
    #[arg(long, allow_hyphen_values = true, conflicts_with = "min_rating")]
    rating: Option<String>,
    /// 评分不低于
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5))]
    min_rating: Option<u8>,
    /// 只要写过短评的
    #[arg(long, conflicts_with = "uncommented")]
    commented: bool,
    /// 只要没写短评的
    #[arg(long)]
    uncommented: bool,
}

#[derive(Args)]
struct EditArgs {
    #[arg(long)]
    status: Option<String>,
    /// 1 到 5；- 表示清空
    #[arg(long, allow_hyphen_values = true)]
    rating: Option<String>,
    /// 短评；空字符串表示清空
    #[arg(long, allow_hyphen_values = true)]
    comment: Option<String>,
    /// 用空格或逗号分隔，替换全部原有标签；空字符串表示清空
    #[arg(long)]
    tags: Option<String>,
    /// 仅自己可见
    #[arg(long, conflicts_with = "public")]
    private: bool,
    #[arg(long)]
    public: bool,
    /// 读过日期，例如 2019-05；目前只存本地
    #[arg(long)]
    read_date: Option<String>,
}

#[derive(Args)]
struct WriteArgs {
    /// 实际写入豆瓣
    #[arg(long, conflicts_with = "preview")]
    apply: bool,
    /// 只预览，即使配置为直接写入
    #[arg(long)]
    preview: bool,
}

#[derive(Args)]
struct EffectArgs {
    /// 本次发豆瓣广播
    #[arg(long, conflicts_with = "no_broadcast")]
    broadcast: bool,
    /// 本次不发豆瓣广播
    #[arg(long)]
    no_broadcast: bool,
    /// 本次怎样处理标记日期变化
    #[arg(long, value_parser = ["ask", "accept", "comment"])]
    on_date_change: Option<String>,
    /// 本次改状态时，把旧短评带到新状态
    #[arg(long)]
    keep_comment: bool,
    /// 用户已同意本次新建标签
    #[arg(long)]
    allow_new_tags: bool,
}

struct Output {
    data: Value,
    table: Option<Table>,
    notices: Vec<String>,
    /// 数据照常输出，但以此错误的退出码结束。
    exit: u8,
}

impl From<Value> for Output {
    fn from(data: Value) -> Self {
        Output {
            data,
            table: None,
            notices: Vec::new(),
            exit: 0,
        }
    }
}

struct App {
    paths: Paths,
    config: Config,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let (body, code) = match run(cli.command) {
        Ok(out) => {
            if cli.table {
                for notice in &out.notices {
                    eprintln!("提示：{notice}");
                }
                if let Some(table) = out.table {
                    print_line(&table.to_string());
                    return ExitCode::from(out.exit);
                }
            }
            (
                json!({"ok": out.exit == 0, "data": out.data, "notices": out.notices}),
                out.exit,
            )
        }
        Err(e) if cli.table => {
            eprintln!("错误：{e}");
            return ExitCode::from(e.exit_code());
        }
        Err(e) => (
            json!({"ok": false, "error": {"code": e.code(), "message": e.to_string()}}),
            e.exit_code(),
        ),
    };
    print_line(&format!("{body:#}"));
    ExitCode::from(code)
}

/// 下游提前关闭管道（例如 `| head`）不算错误。
fn print_line(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn run(command: Command) -> Result<Output> {
    let paths = Paths::from_env()?;
    let config = Config::load(&paths.config)?;
    let mut app = App { paths, config };
    let updating = matches!(command, Command::Update { .. });
    let mut result = dispatch(&mut app, command);
    if updating {
        return result;
    }
    if let Ok(out) = &mut result {
        out.notices.extend(update::take_notice(&app.paths));
    }
    // 更新只是附带的事，失败不影响命令本身的结果。
    let _ = update::start_background_check(&app.paths, &app.config);
    result
}

fn dispatch(app: &mut App, command: Command) -> Result<Output> {
    match command {
        Command::Login { cookie, timeout } => app.login(cookie, timeout),
        Command::Logout => app.logout(),
        Command::Whoami => {
            let session = app.douban()?.verify()?;
            session.save(&app.paths.session)?;
            Ok(account(&session))
        }
        Command::Sync => app.sync(),
        Command::List {
            filter,
            sort,
            limit,
            all,
        } => {
            let mut records = app.select(&filter)?;
            // 本地库读出来就是按标记日期排的。
            match sort.as_str() {
                "rating" => records.sort_by_key(|r| std::cmp::Reverse(r.state.rating)),
                "title" => records.sort_by(|a, b| a.title.cmp(&b.title)),
                "pubdate" => records.sort_by_key(|r| std::cmp::Reverse(pub_order(&r.pubdate))),
                _ => {}
            }
            let total = records.len();
            let shown = &records[..if all { total } else { total.min(limit) }];
            let mut out: Output = json!({
                "total": total,
                "returned": shown.len(),
                "last_sync": app.store()?.last_sync()?,
                "records": shown,
            })
            .into();
            out.table = Some(record_table(shown));
            Ok(out)
        }
        Command::Stats { filter, by, limit } => {
            let by = by
                .iter()
                .map(|b| Dimension::parse(b))
                .collect::<Result<Vec<_>>>()?;
            app.stats(&filter, by, limit)
        }
        Command::Tags => app.tags(),
        Command::Tag(command) => app.tag(command),
        Command::Export { output, force } => {
            let records = app.store()?.records(KIND)?;
            let text = match output.extension().and_then(|e| e.to_str()) {
                Some("json") => serde_json::to_string_pretty(&records)?,
                Some("csv") => plan::write_backup_csv(&records)?,
                _ => return invalid("输出文件要以 .json 或 .csv 结尾"),
            };
            write_file(&output, text.as_bytes(), force)?;
            Ok(json!({"file": absolute(&output), "records": records.len()}).into())
        }
        Command::Plan(PlanCommand::Export {
            filter,
            output,
            force,
        }) => {
            let records = app.select(&filter)?;
            let scope = filter.status.as_deref().map(Status::parse).transpose()?;
            let output = app.output_path(output, scope.map_or("all", Status::as_str))?;
            let content = match output.extension().and_then(|e| e.to_str()) {
                Some("xlsx") => {
                    plan::write_plan_xlsx(&records, app.config.broadcast()?, &HashMap::new())?
                }
                Some("csv") => plan::write_plan(&records)?.into_bytes(),
                _ => return invalid("清单文件要以 .xlsx 或 .csv 结尾"),
            };
            write_file(&output, &content, force)?;
            Ok(json!({"file": absolute(&output), "records": records.len()}).into())
        }
        Command::Plan(PlanCommand::Run {
            file,
            write,
            effects,
        }) => app.run_plan(&file, &write, &effects),
        Command::Set {
            id,
            edit,
            write,
            effects,
        } => app.set(&id, edit, &write, &effects),
        Command::Delete { id, write } => {
            plan::check_id(&id)?;
            let change = exact_change(&id, "", None, None);
            app.write_live("write_delete", vec![change], &write, EXACT)
        }
        Command::Undo { batch, write } => app.undo(&batch, &write),
        Command::History { batch, id, limit } => {
            let mut writes = app.store()?.writes(batch.as_deref(), id.as_deref())?;
            let total = writes.len();
            writes.truncate(limit);
            let mut table = new_table(&["批次", "时间", "ID", "书名", "结果", "改动"]);
            for w in &writes {
                let change = describe(w.before.as_ref(), w.after.as_ref());
                table.add_row([&w.batch, &w.at, &w.id, &w.title, &w.outcome, &change]);
            }
            let mut out: Output = json!({"total": total, "writes": writes}).into();
            out.table = Some(table);
            Ok(out)
        }
        Command::Config(command) => app.configure(command),
        Command::Update { check, background } => app.update(check, background),
        Command::Inspect { id } => {
            plan::check_id(&id)?;
            let douban = app.douban()?;
            let interest = douban.raw_interest(KIND, &id)?;
            // 表单只是参考，读不到也不影响查看记录。
            let form = match douban.mark_form(&id) {
                Ok(html) => json!({"fields": form_fields(&html), "html": html}),
                Err(e) => json!({"error": e.to_string()}),
            };
            Ok(json!({"interest": interest, "form": form}).into())
        }
    }
}

impl App {
    fn session(&self) -> Result<Session> {
        Session::load(&self.paths.session)
    }

    fn douban(&self) -> Result<Douban> {
        Ok(Douban::new(
            Some(self.session()?),
            self.config.request_interval()?,
        ))
    }

    fn store(&self) -> Result<Store> {
        Store::open(&self.paths.database(&self.session()?.user_id))
    }

    fn login(&self, cookie: bool, timeout: u64) -> Result<Output> {
        let interval = self.config.request_interval()?;
        let session = if cookie {
            eprintln!("请粘贴 Cookie 或 cURL 命令，然后按 Ctrl+D（Windows 为 Ctrl+Z 加回车）。");
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            Session::parse(&input)?
        } else {
            login_by_qr(
                &Douban::new(None, interval),
                std::time::Duration::from_secs(timeout),
            )?
        };
        let session = Douban::new(Some(session), interval).verify()?;
        session.save(&self.paths.session)?;
        Ok(account(&session))
    }

    fn logout(&self) -> Result<Output> {
        let removed = match std::fs::remove_file(&self.paths.session) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        Ok(json!({"logged_out": removed}).into())
    }

    fn sync(&self) -> Result<Output> {
        let douban = self.douban()?;
        let mut records: BTreeMap<String, Record> = BTreeMap::new();
        let mut notices = Vec::new();
        for status in Status::ALL {
            // 翻页期间列表变化会让同一本书出现两次，所以按 ID 计数。
            let (mut start, mut ids, mut short_pages) = (0, BTreeSet::new(), Vec::new());
            let total = loop {
                let page = douban.my_records(KIND, status, start)?;
                if page.records.len() < PAGE_SIZE.min(page.total.saturating_sub(start)) {
                    short_pages.push(start);
                }
                ids.extend(page.records.iter().map(|r| r.id.clone()));
                records.extend(page.records.into_iter().map(|r| (r.id.clone(), r)));
                start += PAGE_SIZE;
                eprintln!("{}：{}/{}", status.label(), ids.len(), page.total);
                if start >= page.total {
                    break page.total;
                }
            };
            let mut got = ids.len();
            let mut problem = String::new();
            match find_omitted(&douban, status, &short_pages, &records) {
                Ok(found) => {
                    got += found.len();
                    for record in found {
                        eprintln!("{}：补上列表漏掉的《{}》", status.label(), record.title);
                        records.insert(record.id.clone(), record);
                    }
                }
                Err(e) => problem = format!("（查找时出错：{e}）"),
            }
            if got < total {
                notices.push(format!(
                    "“{}”应有 {total} 条，只取到 {got} 条{problem}；本次不更新“已移除”状态",
                    status.label()
                ));
            }
        }
        let complete = notices.is_empty();
        let records: Vec<Record> = records.into_values().collect();
        let counts = self.store()?.save_sync(KIND, &records, complete)?;
        let by_status: BTreeMap<_, _> = Status::ALL
            .iter()
            .map(|s| {
                (
                    s.as_str(),
                    records.iter().filter(|r| r.state.status == *s).count(),
                )
            })
            .collect();
        let mut out: Output = json!({
            "complete": complete,
            "records": records.len(),
            "by_status": by_status,
            "added": counts.added,
            "updated": counts.updated,
            "removed": counts.removed,
        })
        .into();
        out.notices = notices;
        Ok(out)
    }

    fn select(&self, args: &FilterArgs) -> Result<Vec<Record>> {
        for date in [&args.marked_before, &args.marked_after]
            .into_iter()
            .flatten()
        {
            if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() || date.len() != 10 {
                return invalid(format!("日期“{date}”应写成 2018-01-01 这样的格式"));
            }
        }
        let filter = Filter {
            status: args.status.as_deref().map(Status::parse).transpose()?,
            tag: args.tag.clone(),
            untagged: args.untagged,
            query: args.query.clone(),
            marked_before: args.marked_before.clone(),
            marked_after: args.marked_after.clone(),
            author: args.author.clone(),
            press: args.press.clone(),
            rating: args.rating.as_deref().map(plan::parse_rating).transpose()?,
            min_rating: args.min_rating,
            commented: (args.commented || args.uncommented).then_some(args.commented),
        };
        let store = self.store()?;
        if store.last_sync()?.is_none() && store.records(KIND)?.is_empty() {
            return invalid("本地还没有记录，请先运行 dou sync");
        }
        let mut records = store.records(KIND)?;
        records.retain(|r| filter.matches(r));
        Ok(records)
    }

    fn stats(&self, filter: &FilterArgs, by: Vec<Dimension>, limit: usize) -> Result<Output> {
        let records = self.select(filter)?;
        let store = self.store()?;
        let tags = store.tags()?;
        let by = if by.is_empty() {
            Dimension::OVERVIEW.to_vec()
        } else {
            by
        };
        let ratings: Vec<u32> = records
            .iter()
            .filter_map(|r| r.state.rating.map(u32::from))
            .collect();
        let average = (!ratings.is_empty()).then(|| {
            let average = f64::from(ratings.iter().sum::<u32>()) / ratings.len() as f64;
            (average * 100.0).round() / 100.0
        });

        let mut table = new_table(&["统计", "名称", "本数"]);
        let mut groups = serde_json::Map::new();
        for dimension in &by {
            let mut counts = stats::count(&records, *dimension, &tags);
            let distinct = counts.len();
            if limit > 0 {
                counts.truncate(limit);
            }
            for (i, c) in counts.iter().enumerate() {
                let label = if i == 0 { dimension.label() } else { "" };
                table.add_row([label, &c.name, &c.books.to_string()]);
            }
            groups.insert(
                dimension.name().into(),
                json!({"distinct": distinct, "counts": counts}),
            );
        }
        let mut out: Output = json!({
            "books": records.len(), "rated": ratings.len(), "average_rating": average,
            "groups": groups,
        })
        .into();
        out.table = Some(table);
        if by
            .iter()
            .any(|d| matches!(d, Dimension::Year | Dimension::Month))
        {
            // 用 dou 改状态会让标记日期变成当天，按它算会让那一天的数量虚高。
            let changed: BTreeSet<(String, Option<String>)> = store
                .writes(None, None)?
                .into_iter()
                .filter(|w| match (&w.before, &w.after) {
                    (Some(b), Some(a)) => a.status != b.status,
                    _ => false,
                })
                .map(|w| (w.id, w.marked_at_after))
                .collect();
            let unclear = records
                .iter()
                .filter(|r| r.read_date.is_none())
                .filter(|r| changed.contains(&(r.id.clone(), r.marked_at.clone())))
                .count();
            if unclear > 0 {
                out.notices.push(format!(
                    "年份和月份优先用“读过日期”，没填的用标记日期。其中 {unclear} 本的标记日期是用 dou 改状态那天，不一定是读完的时间；可以在清单里补填“读过日期”"
                ));
            }
        }
        Ok(out)
    }

    fn tags(&self) -> Result<Output> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut untagged = 0;
        for record in self.store()?.records(KIND)? {
            untagged += usize::from(record.state.tags.is_empty());
            for tag in record.state.tags {
                *counts.entry(tag).or_default() += 1;
            }
        }
        let mut tags: Vec<_> = counts.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut table = new_table(&["标签", "数量"]);
        for (tag, count) in &tags {
            table.add_row([tag, &count.to_string()]);
        }
        let tags: Vec<_> = tags
            .iter()
            .map(|(tag, count)| json!({"tag": tag, "count": count}))
            .collect();
        let approved = self.store()?.tags()?;
        let mut out: Output =
            json!({"tags": tags, "approved": approved, "untagged_records": untagged}).into();
        if tags.is_empty() && approved.is_empty() {
            out.notices.push(NO_TAGS.into());
        }
        out.table = Some(table);
        Ok(out)
    }

    fn plan_dir(&self) -> Result<PathBuf> {
        Ok(match self.config.get("plan_dir")? {
            "" => self.paths.default_plan_dir(),
            dir => PathBuf::from(dir),
        })
    }

    /// 没有指定保存位置时，在清单目录里按用途和时间命名。
    fn output_path(&self, output: Option<PathBuf>, name: &str) -> Result<PathBuf> {
        if let Some(path) = output {
            return Ok(path);
        }
        let dir = self.plan_dir()?;
        std::fs::create_dir_all(&dir)?;
        let time = chrono::Local::now().format("%Y%m%d-%H%M%S");
        Ok(dir.join(format!("{name}-{time}.xlsx")))
    }

    /// 只写文件名时，也到清单目录里找。
    fn find_file(&self, file: &Path) -> Result<PathBuf> {
        let in_plan_dir = self.plan_dir()?.join(file);
        Ok(if !file.exists() && in_plan_dir.exists() {
            in_plan_dir
        } else {
            file.to_path_buf()
        })
    }

    fn run_plan(&self, file: &Path, write: &WriteArgs, effects: &EffectArgs) -> Result<Output> {
        let file = &self.find_file(file)?;
        let Plan {
            mut changes,
            by_color,
        } = plan::read_plan_file(file)?;
        let store = self.store()?;
        for change in &mut changes {
            let Some(local) = store.record(KIND, &change.id)? else {
                return invalid(format!(
                    "本地没有作品 {} 的记录，请先运行 dou sync",
                    change.id
                ));
            };
            change.expect_rev.get_or_insert_with(|| local.state.rev());
        }
        let effects = self.effects(effects)?;
        let mut out = self.write("write_batch", changes, write, effects, false)?;
        if by_color > 0 {
            out.notices.push(format!(
                "有 {by_color} 本按“新状态”格子的颜色识别：绿色为读过，蓝色为在读"
            ));
        }
        Ok(out)
    }

    fn set(
        &self,
        id: &str,
        edit: EditArgs,
        write: &WriteArgs,
        effects: &EffectArgs,
    ) -> Result<Output> {
        plan::check_id(id)?;
        let patch = Patch {
            status: edit.status.as_deref().map(Status::parse).transpose()?,
            rating: edit.rating.as_deref().map(plan::parse_rating).transpose()?,
            comment: edit.comment,
            tags: edit.tags.as_deref().map(parse_tags),
            private: (edit.private || edit.public).then_some(edit.private),
        };
        let read_date = edit.read_date.as_deref().map(parse_read_date).transpose()?;
        if patch.is_empty() && read_date.is_none() {
            return invalid("没有指定要修改的内容");
        }
        let change = Change {
            kind: KIND,
            id: id.into(),
            title: String::new(),
            expect_rev: None,
            target: Target::Patch(patch),
            read_date,
            broadcast: None,
        };
        let effects = self.effects(effects)?;
        self.write_live("write_single", vec![change], write, effects)
    }

    fn tag(&self, command: TagCommand) -> Result<Output> {
        match command {
            TagCommand::Collect => self.collect(),
            TagCommand::Common { min_books } => {
                let store = self.store()?;
                let mut tags = tagtable::common_tags(&store.records(KIND)?, &store.details(KIND)?);
                tags.retain(|t| t.books >= min_books);
                Ok(json!({"tags": tags}).into())
            }
            TagCommand::Propose {
                from,
                min_books,
                output,
                force,
            } => {
                let store = self.store()?;
                let (records, details) = (store.records(KIND)?, store.details(KIND)?);
                let proposed = match &from {
                    Some(file) => tagtable::read_proposal(file)?,
                    None => tagtable::common_tags(&records, &details)
                        .into_iter()
                        .filter_map(|t| Tag::new(&t.tag, Group::Subject, "").ok())
                        .map(|t| (t, "其他用户的常用标签，未整理".into()))
                        .collect(),
                };
                let (rows, too_few) =
                    tagtable::candidates(&store.tags()?, proposed, &records, &details, min_books)?;
                if rows.is_empty() {
                    return invalid("没有候选标签。请先运行 dou tag collect 收集线索");
                }
                let output = self.output_path(output, "tags")?;
                write_file(&output, &tagtable::write_xlsx(&rows)?, force)?;
                Ok(json!({
                    "file": absolute(&output), "tags": rows, "too_few_books": too_few,
                })
                .into())
            }
            TagCommand::Approve { file } => {
                let mut store = self.store()?;
                let tags = tagtable::read_approved(&self.find_file(&file)?, &store.tags()?)?;
                store.save_tags(&tags)?;
                Ok(json!({"approved": tags}).into())
            }
            TagCommand::Books {
                filter,
                offset,
                limit,
            } => {
                let records = self.select(&filter)?;
                let store = self.store()?;
                let (tags, details) = (store.tags()?, store.details(KIND)?);
                let books: Vec<_> = records
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .map(|r| {
                        let known = details.get(&r.id);
                        let details = known.cloned().unwrap_or_default();
                        json!({
                            "id": r.id, "title": r.title, "authors": r.authors, "press": r.press,
                            "pubdate": r.pubdate, "tags": r.state.tags,
                            "suggested": tagging::suggest(&tags, r, &details),
                            "collected": known.is_some(), "details": details,
                        })
                    })
                    .collect();
                Ok(json!({"total": records.len(), "books": books}).into())
            }
            TagCommand::Assign {
                filter,
                from,
                output,
                force,
            } => self.assign(&filter, from.as_deref(), output, force),
        }
    }

    fn collect(&self) -> Result<Output> {
        let store = self.store()?;
        let known = store.details(KIND)?;
        let mut records = store.records(KIND)?;
        let total = records.len();
        records.retain(|r| !known.contains_key(&r.id));
        let douban = self.douban()?;
        let (mut collected, mut failed) = (0, Vec::new());
        for (done, record) in (1..).zip(&records) {
            match douban.details(KIND, &record.id) {
                Ok(details) => {
                    store.save_details(KIND, &record.id, &details)?;
                    collected += 1;
                }
                Err(e) if e.is_local_to_work() => {
                    failed.push(
                        json!({"id": record.id, "title": record.title, "error": e.to_string()}),
                    );
                }
                Err(e) => {
                    eprintln!("已保存 {collected} 本，重新运行会从这里继续");
                    return Err(e);
                }
            }
            if done % 20 == 0 || done == records.len() {
                eprintln!("[{done}/{}] {}", records.len(), record.title);
            }
        }
        Ok(json!({
            "books": total, "collected": collected, "already_had": known.len(), "failed": failed,
        })
        .into())
    }

    fn assign(
        &self,
        filter: &FilterArgs,
        from: Option<&Path>,
        output: Option<PathBuf>,
        force: bool,
    ) -> Result<Output> {
        let mut records = self.select(filter)?;
        let store = self.store()?;
        let (tags, details) = (store.tags()?, store.details(KIND)?);
        if tags.is_empty() {
            return invalid(
                "还没有批准过标签。请先用 dou tag propose 导出标签表，勾选后运行 dou tag approve",
            );
        }
        let picks = from.map(tagtable::read_picks).transpose()?;
        if let Some(picks) = &picks {
            let known: BTreeSet<&str> = records.iter().map(|r| r.id.as_str()).collect();
            if let Some(id) = picks.keys().find(|id| !known.contains(id.as_str())) {
                return invalid(format!("归类结果里的作品 {id} 不在所选范围内"));
            }
            records.retain(|r| picks.contains_key(&r.id));
        }

        let mut prefill = HashMap::new();
        let mut usage: BTreeMap<String, usize> = BTreeMap::new();
        let (mut unsure, mut untagged) = (0, 0);
        for record in &records {
            let empty = Details::default();
            let details = details.get(&record.id).unwrap_or(&empty);
            let clues = tagging::suggest(&tags, record, details);
            let pick = picks.as_ref().and_then(|p| p.get(&record.id));
            let picked = match pick {
                Some(pick) => pick.tags.clone(),
                None => clues.iter().map(|c| c.tag.clone()).collect(),
            };
            let merged = tagging::merge(&tags, &record.state.tags, &picked)
                .map_err(|e| Error::Invalid(format!("《{}》：{e}", record.title)))?;
            let basis: Vec<_> = clues
                .iter()
                .filter(|c| merged.contains(&c.tag))
                .map(|c| format!("{}（{}）", c.tag, c.basis))
                .collect();
            let doubt = match pick {
                _ if merged.is_empty() => "没有合适的标签",
                Some(pick) => &pick.unsure,
                None => "",
            };
            let mut note = basis.join("、");
            if !doubt.is_empty() {
                unsure += 1;
                note = format!("{UNSURE}：{doubt}。{note}");
            }
            untagged += usize::from(merged.is_empty());
            for tag in &merged {
                *usage.entry(tag.clone()).or_default() += 1;
            }
            // 没有变化的不填，执行时会跳过。
            let changed = merged != record.state.tags;
            prefill.insert(
                record.id.clone(),
                Prefill {
                    tags: if changed { merged } else { Vec::new() },
                    note,
                },
            );
        }
        let output = self.output_path(output, "tagged")?;
        let content = plan::write_plan_xlsx(&records, self.config.broadcast()?, &prefill)?;
        write_file(&output, &content, force)?;
        Ok(json!({
            "file": absolute(&output), "books": records.len(),
            "to_check": unsure, "untagged": untagged, "usage": usage,
        })
        .into())
    }

    fn update(&self, check: bool, background: bool) -> Result<Output> {
        if background {
            update::run_in_background(&self.paths, &self.config)?;
            return Ok(json!({}).into());
        }
        let updater = Updater::new();
        let latest = updater.newer_version()?;
        let install = latest.as_deref().filter(|_| !check);
        if let Some(version) = install {
            eprintln!("正在下载 dou {version}…");
            updater.install(version)?;
        }
        Ok(json!({
            "current": update::VERSION,
            "newer": latest,
            "updated": install.is_some(),
        })
        .into())
    }

    fn undo(&self, batch: &str, write: &WriteArgs) -> Result<Output> {
        let writes = self.store()?.writes(Some(batch), None)?;
        if writes.is_empty() {
            return invalid(format!("没有批次“{batch}”，可用 dou history 查看"));
        }
        // 没有确认成功的写入也包括在内：执行时会按现状判断要不要恢复。
        let changes: Vec<Change> = writes
            .into_iter()
            .filter(|w| w.outcome != "failed")
            .map(|w| {
                exact_change(
                    &w.id,
                    &w.title,
                    w.before,
                    w.after.as_ref().map(EditState::rev),
                )
            })
            .collect();
        if changes.is_empty() {
            return invalid("这个批次没有写入成功的改动");
        }
        // 撤销“新增”等于删除，不能绕过删除的权限。
        let deletes = changes
            .iter()
            .any(|c| matches!(c.target, Target::Exact(None)));
        if deletes && write.apply && self.config.write_mode("write_delete")? == WriteMode::Deny {
            return Err(Error::Denied(
                "撤销这个批次需要删除记录，而配置项 write_delete 为 deny".into(),
            ));
        }
        let mut out = self.write("write_batch", changes, write, EXACT, false)?;
        out.notices
            .push("撤销能恢复状态、评分、短评、标签和可见性，但不保证恢复豆瓣上的标记日期".into());
        Ok(out)
    }

    fn effects(&self, args: &EffectArgs) -> Result<Effects> {
        Ok(Effects {
            date_policy: match &args.on_date_change {
                Some(text) => DatePolicy::parse(text),
                None => self.config.date_policy()?,
            },
            broadcast: args.broadcast || (!args.no_broadcast && self.config.broadcast()?),
            keep_comment: args.keep_comment || self.config.keep_comment()?,
            allow_new_tags: args.allow_new_tags || self.config.allow_new_tags()?,
        })
    }

    /// 预览时读取豆瓣上的现状，用于不依赖本地库的单本命令。
    fn write_live(
        &self,
        key: &str,
        changes: Vec<Change>,
        args: &WriteArgs,
        effects: Effects,
    ) -> Result<Output> {
        self.write(key, changes, args, effects, true)
    }

    fn write(
        &self,
        key: &str,
        changes: Vec<Change>,
        args: &WriteArgs,
        effects: Effects,
        live_preview: bool,
    ) -> Result<Output> {
        let mode = self.config.write_mode(key)?;
        if mode == WriteMode::Deny && args.apply {
            return Err(Error::Denied(format!(
                "配置项 {key} 为 deny，禁止写入。需要用户自己决定是否修改这项配置"
            )));
        }
        let apply = args.apply || (mode == WriteMode::Apply && !args.preview);
        let douban = self.douban()?;
        let mut store = self.store()?;
        let mut notices = Vec::new();
        if !self.config.is_set(key) && store.first_time(key)? {
            notices.push(first_time_notice(key));
        }

        let local: BTreeMap<String, Record> = store
            .records(KIND)?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let known_tags = store.tags()?;
        let mut engine = Engine {
            douban: &douban,
            store: &mut store,
            effects,
        };
        let preview = engine.preview(&changes, |change| {
            if live_preview {
                Ok(douban.my_record(change.kind, &change.id)?.1)
            } else {
                Ok(local.get(&change.id).cloned())
            }
        })?;
        let new_tags = new_tags(&preview, &changes, &local, &known_tags);
        let new_tags = if effects.allow_new_tags || new_tags.is_empty() {
            Ok(())
        } else {
            Err(Error::NewTags(format!(
                "会新建 {} 个标签：{}。请先由用户同意，再加 --allow-new-tags；长期允许：dou config set new_tags allow",
                new_tags.len(),
                new_tags.into_iter().collect::<Vec<_>>().join("、")
            )))
        };
        if !apply {
            // 提前告知，免得到执行时才发现还要做决定。
            if let Err(e) = &new_tags {
                notices.push(e.to_string());
            }
            if let Err(e) = engine.check_date_policy(&preview, &changes) {
                notices.push(e.to_string());
            }
            return Ok(report_output(preview, notices));
        }
        new_tags?;
        engine.check_date_policy(&preview, &changes)?;
        let total = changes.len();
        let report = engine.run(&changes, |done, row| {
            eprintln!(
                "[{done}/{total}] {} {}",
                outcome_label(row.outcome),
                row.title
            );
        })?;
        Ok(report_output(report, notices))
    }

    fn configure(&mut self, command: ConfigCommand) -> Result<Output> {
        match command {
            ConfigCommand::List => {
                let mut table = new_table(&["配置项", "当前值", "默认值", "可用值", "说明"]);
                let mut items = Vec::new();
                for key in KEYS {
                    let plan_dir = self.plan_dir()?.display().to_string();
                    let value = match key.name {
                        "plan_dir" => &plan_dir,
                        name => self.config.get(name)?,
                    };
                    let accepts = key.kind.describe();
                    table.add_row([key.name, value, key.default, &accepts, key.help]);
                    items.push(json!({
                        "name": key.name, "value": value, "default": key.default,
                        "accepts": accepts, "help": key.help,
                    }));
                }
                let mut out: Output = json!({"file": self.paths.config, "settings": items}).into();
                out.table = Some(table);
                Ok(out)
            }
            ConfigCommand::Get { name } => {
                Ok(json!({"name": name, "value": self.config.get(&name)?}).into())
            }
            ConfigCommand::Set { name, value } => {
                self.config.set(&name, &value)?;
                Ok(json!({"name": name, "value": value}).into())
            }
        }
    }
}

/// 出版时间写法不一（2023-2、2023-10、2001年1月1日），取出数字才能比较先后。
fn pub_order(pubdate: &str) -> Vec<u32> {
    pubdate
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// 逐本读取网页列表里有、列表接口却漏掉的记录。
fn find_omitted(
    douban: &Douban,
    status: Status,
    short_pages: &[usize],
    known: &BTreeMap<String, Record>,
) -> Result<Vec<Record>> {
    let mut found: Vec<Record> = Vec::new();
    for start in short_pages {
        for id in douban.web_list_ids(status, *start)? {
            if known.contains_key(&id) || found.iter().any(|r| r.id == id) {
                continue;
            }
            let record = douban.my_record(KIND, &id)?.1;
            found.extend(record.filter(|r| r.state.status == status));
        }
    }
    Ok(found)
}

/// 改动会用到、而用户既没批准过也没用过的标签。撤销是恢复原样，不算新建。
fn new_tags(
    preview: &Report,
    changes: &[Change],
    local: &BTreeMap<String, Record>,
    approved: &[Tag],
) -> BTreeSet<String> {
    let known: BTreeSet<&String> = local
        .values()
        .flat_map(|r| &r.state.tags)
        .chain(approved.iter().map(|t| &t.name))
        .collect();
    let rows = preview.rows.iter().zip(changes);
    rows.filter(|(_, change)| matches!(change.target, Target::Patch(_)))
        .flat_map(|(row, _)| {
            let old = row.before.iter().flat_map(|b| &b.tags);
            let old: BTreeSet<_> = old.collect();
            let after = row.after.iter().flat_map(|a| &a.tags);
            after.filter(move |t| !old.contains(t))
        })
        .filter(|tag| !known.contains(tag))
        .cloned()
        .collect()
}

fn exact_change(
    id: &str,
    title: &str,
    target: Option<EditState>,
    expect_rev: Option<String>,
) -> Change {
    Change {
        kind: KIND,
        id: id.into(),
        title: title.into(),
        expect_rev,
        target: Target::Exact(target),
        read_date: None,
        broadcast: None,
    }
}

fn first_time_notice(key: &str) -> String {
    let what = match key {
        "write_single" => "单本修改",
        "write_batch" => "批量修改和撤销",
        _ => "删除记录",
    };
    format!(
        "首次使用{what}：默认只预览，加 --apply 才写入豆瓣。可以改成直接写入（dou config set {key} apply）\
         或完全禁止（dou config set {key} deny）。是否发广播等其他设置见 dou config list。请把这条提示告诉用户"
    )
}

fn report_output(report: Report, mut notices: Vec<String>) -> Output {
    let broadcasts = report.rows.iter().filter(|r| r.broadcast).count();
    if !report.applied && broadcasts > 0 {
        notices.push(format!("其中 {broadcasts} 本会发广播，关注你的人能看到"));
    }
    let mut table = new_table(&["ID", "书名", "结果", "改动", "说明"]);
    for row in &report.rows {
        table.add_row([
            row.id.as_str(),
            &row.title,
            outcome_label(row.outcome),
            &if row.outcome == Outcome::Unchanged {
                String::new()
            } else {
                let change = describe(row.before.as_ref(), row.after.as_ref());
                if row.broadcast {
                    format!("{change}\n发广播")
                } else {
                    change
                }
            },
            row.error.as_deref().unwrap_or_default(),
        ]);
    }
    let all = [
        Outcome::Planned,
        Outcome::Applied,
        Outcome::Unchanged,
        Outcome::Conflict,
        Outcome::Failed,
        Outcome::Unverified,
        Outcome::Pending,
    ];
    let summary: serde_json::Map<String, Value> = all
        .iter()
        .filter(|o| report.count(**o) > 0)
        .map(|o| {
            (
                json!(o).as_str().unwrap_or_default().to_string(),
                json!(report.count(*o)),
            )
        })
        .collect();
    let exit = match &report.stop_error {
        Some(e @ (Error::Auth(_) | Error::Blocked(_))) => e.exit_code(),
        _ if report.is_complete() => 0,
        _ => 5,
    };
    let mut data = json!(report);
    data["summary"] = Value::Object(summary);
    Output {
        data,
        table: Some(table),
        notices,
        exit,
    }
}

fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Planned => "将修改",
        Outcome::Applied => "已写入",
        Outcome::Unchanged => "无需修改",
        Outcome::Conflict => "有冲突",
        Outcome::Failed => "失败",
        Outcome::Unverified => "未确认",
        Outcome::Pending => "未处理",
    }
}

fn describe(before: Option<&EditState>, after: Option<&EditState>) -> String {
    let (before, after) = match (before, after) {
        (Some(b), Some(a)) => (b, a),
        (None, Some(a)) => return format!("新增：{}", a.status.label()),
        (Some(_), None) => return "删除".into(),
        (None, None) => return String::new(),
    };
    let rating = |s: &EditState| s.rating.map_or("无".into(), |r| format!("{r} 星"));
    let visible = |s: &EditState| {
        if s.private {
            "仅自己可见"
        } else {
            "公开"
        }
        .to_string()
    };
    [
        (
            "状态",
            before.status.label().to_string(),
            after.status.label().to_string(),
        ),
        ("评分", rating(before), rating(after)),
        ("短评", before.comment.clone(), after.comment.clone()),
        ("标签", before.tags.join(" "), after.tags.join(" ")),
        ("可见性", visible(before), visible(after)),
    ]
    .iter()
    .filter(|(_, b, a)| b != a)
    .map(|(name, b, a)| format!("{name}：{b} → {a}"))
    .collect::<Vec<_>>()
    .join("\n")
}

fn record_table(records: &[Record]) -> Table {
    let mut table = new_table(&["ID", "书名", "作者", "状态", "评分", "标签", "标记日期"]);
    for r in records {
        table.add_row([
            r.id.clone(),
            r.title.clone(),
            r.authors.join(" / "),
            r.state.status.label().into(),
            r.state.rating.map(|v| v.to_string()).unwrap_or_default(),
            r.state.tags.join(" "),
            r.marked_at
                .as_deref()
                .and_then(|t| t.get(..10))
                .unwrap_or_default()
                .into(),
        ]);
    }
    table
}

fn new_table(header: &[&str]) -> Table {
    let mut table = Table::new();
    table
        .load_style(comfy_table::presets::UTF8_HORIZONTAL_ONLY)
        .set_content_arrangement(comfy_table::ContentArrangement::Dynamic)
        .set_header(header);
    table
}

fn account(session: &Session) -> Output {
    json!({"user_id": session.user_id, "name": session.name}).into()
}

/// 默认不覆盖：清单里可能有用户还没执行的填写内容。
fn write_file(path: &Path, content: &[u8], force: bool) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if force {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut file = options.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            Error::Invalid(format!("{} 已存在；确定要覆盖时加 --force", path.display()))
        }
        _ => e.into(),
    })?;
    file.write_all(content)?;
    Ok(())
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 列出表单里的输入项，不需要完整的 HTML 解析。
fn form_fields(html: &str) -> Vec<String> {
    ["<input", "<textarea", "<select"]
        .iter()
        .flat_map(|tag| html.match_indices(tag))
        .filter_map(|(at, _)| html[at..].split_once('>').map(|(tag, _)| format!("{tag}>")))
        .collect()
}
