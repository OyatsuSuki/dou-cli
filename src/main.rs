mod actions;
mod cli;
mod create;
mod doulists;
mod lists;
mod manage;
mod objects;
mod output;
mod posts;
mod search;

use actions::Verb;
use clap::Parser;
use cli::*;
use dou_cli::apply::{Change, Effects, Engine, Report, Target};
use dou_cli::config::{Config, DatePolicy, KEYS, WriteMode};
use dou_cli::douban::{Douban, PAGE_SIZE};
use dou_cli::error::{Error, Result, invalid};
use dou_cli::login::login_by_qr;
use dou_cli::model::{
    EditState, Patch, Record, Reference, SECTIONS, Status, StatusWord, Work, WorkKind,
    parse_done_date, parse_tags, rev_of, section_label,
};
use dou_cli::paths::Paths;
use dou_cli::plan::{self, Cells, Plan, UNSURE};
use dou_cli::post::PostLink;
use dou_cli::session::Session;
use dou_cli::stats::{self, Dimension};
use dou_cli::store::{Filter, Store};
use dou_cli::tagging::{self, Details, Group, Tag};
use dou_cli::tagtable;
use dou_cli::update::{self, Updater};
use doulists::Edit;
use lists::Works;
use objects::{Listing, Object, Person};
use output::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// 删除和撤销按指定内容写入，不附带其他行为。
const EXACT: Effects = Effects {
    date_policy: DatePolicy::Accept,
    broadcast: false,
    keep_comment: true,
    allow_new_tags: true,
};

const NO_TAGS: &str = "你在豆瓣上还没有标签。可以申请新建：先 dou sync --details 收集线索，再 dou tag export 导出标签表供勾选";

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
                if let Some(text) = out.text.or(out.table.map(|t| t.to_string())) {
                    print_line(&text);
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
        Command::Search(args) => app.search(args),
        Command::Show(args) => app.show(args),
        Command::List(args) => app.list(&args),
        Command::Stats {
            of,
            filter,
            by,
            limit,
            min_count,
        } => {
            let by = by
                .iter()
                .map(|b| Dimension::parse(b))
                .collect::<Result<Vec<_>>>()?;
            app.stats(of.as_deref(), &filter, by, limit, min_count)
        }
        Command::Set {
            targets,
            edit,
            write,
            effects,
        } => app.set(&targets, edit, &write, &effects),
        Command::Delete { targets, write } => {
            if let Some(own) = app.owned(&targets)? {
                return app.delete_own(own, &write);
            }
            let changes = app
                .resolve(&targets)?
                .iter()
                .map(|(kind, id)| exact_change(*kind, id, "", None, None))
                .collect();
            app.write("write_delete", changes, &write, EXACT, true)
        }
        Command::New(new) => app.create(new),
        Command::Add {
            contents,
            to,
            comment,
            write,
        } => app.edit_doulist(&to, &contents.targets, &Edit::Add(comment), &write),
        Command::Remove {
            contents,
            from,
            write,
        } => app.edit_doulist(&from, &contents.targets, &Edit::Remove, &write),
        Command::Follow {
            targets,
            cancel,
            reason,
            write,
        } => app.engage(Verb::Follow, &targets, cancel, reason.as_deref(), &write),
        Command::Like {
            targets,
            cancel,
            write,
        } => app.engage(Verb::Like, &targets, cancel, None, &write),
        Command::Reply {
            target,
            text,
            write,
        } => app.reply(&target, &text, &write),
        Command::Export {
            range,
            filter,
            replies,
            output,
        } => app.export(&range, &filter, replies, output),
        Command::Import {
            file,
            write,
            effects,
        } => app.import(&file, &write, &effects),
        Command::Undo { batch, write } => app.undo(&batch, &write),
        Command::History { batch, id, limit } => {
            app.history(batch.as_deref(), id.as_deref(), limit)
        }
        Command::Tag(command) => app.tag(command),
        Command::Sync { kinds, details } => {
            let kinds = kinds.parse()?;
            let mut out = app.sync(&kinds)?;
            if details {
                out.data["details"] = app.collect_details(&kinds)?;
            }
            Ok(out)
        }
        Command::Config(command) => app.configure(command),
        Command::Update { check, background } => app.update(check, background),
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

    /// 逐个栏目同步，每完成一个就保存，中途失败不影响已经取到的。
    fn sync(&self, kinds: &[WorkKind]) -> Result<Output> {
        let mut store = self.store()?;
        let mut notices = Vec::new();
        let mut by_kind: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
        let (mut added, mut updated, mut removed, mut count) = (0, 0, 0, 0);
        for (section, _) in sections(kinds) {
            let (records, problems) = self.fetch_section(section)?;
            let changes = store.save_sync(section, &records, problems.is_empty())?;
            added += changes.added;
            updated += changes.updated;
            removed += changes.removed;
            count += records.len();
            for r in &records {
                let by_status = by_kind.entry(r.kind.as_str()).or_default();
                *by_status.entry(r.state.status.as_str()).or_default() += 1;
            }
            notices.extend(problems);
        }
        let mut out: Output = json!({
            "complete": notices.is_empty(),
            "records": count,
            "by_kind": by_kind,
            "added": added,
            "updated": updated,
            "removed": removed,
        })
        .into();
        out.notices = notices;
        Ok(out)
    }

    /// 一个栏目的全部记录，以及没能取全的说明。
    fn fetch_section(&self, section: &str) -> Result<(Vec<Record>, Vec<String>)> {
        let (douban, user) = (self.douban()?, self.session()?.user_id);
        let mut records: BTreeMap<String, Record> = BTreeMap::new();
        let mut problems = Vec::new();
        // 影视里只有剧集有“在看”，说法与电影相同。
        let (_, kinds) = sections(&[])
            .find(|s| s.0 == section)
            .unwrap_or(SECTIONS[0]);
        for status in Status::ALL {
            let label = status.label(kinds[0]);
            // 翻页期间列表变化会让同一个作品出现两次，所以按 ID 计数。
            let (mut start, mut ids, mut short_pages) = (0, BTreeSet::new(), Vec::new());
            let mut unreadable = BTreeMap::new();
            let total = loop {
                let page = douban.records_of(&user, section, status, start)?;
                if page.records.len() < PAGE_SIZE.min(page.total.saturating_sub(start)) {
                    short_pages.push(start);
                }
                unreadable.extend(page.unreadable);
                ids.extend(page.records.iter().map(|r| r.id.clone()));
                records.extend(page.records.into_iter().map(|r| (r.id.clone(), r)));
                start += PAGE_SIZE;
                eprintln!("{label}：{}/{}", ids.len(), page.total);
                if start >= page.total {
                    break page.total;
                }
            };
            let mut found = Vec::new();
            let searched = find_omitted(
                &douban,
                section,
                status,
                &short_pages,
                &records,
                &mut found,
                &mut unreadable,
            );
            let got = ids.len() + found.len();
            for record in found {
                eprintln!("{label}：补上列表漏掉的《{}》", record.title);
                unreadable.remove(&record.id);
                records.insert(record.id.clone(), record);
            }
            let mut problem = String::new();
            if let Some((id, reason)) = unreadable.first_key_value() {
                let count = unreadable.len();
                problem = format!("，有 {count} 条读不出来（例如 ID {id}：{reason}）");
            }
            if let Err(e) = searched {
                problem += &format!("（查找时出错：{e}）");
            }
            if got < total {
                problems.push(format!(
                    "“{label}”应有 {total} 条，只取到 {got} 条{problem}；本次不更新“已移除”状态"
                ));
            }
        }
        Ok((records.into_values().collect(), problems))
    }

    /// 涉及的栏目里还没有同步过的。
    fn unsynced(&self, store: &Store, kinds: &[WorkKind]) -> Result<Vec<&'static str>> {
        let mut unsynced = Vec::new();
        for (section, _) in sections(kinds) {
            if store.last_sync(section)?.is_none() {
                unsynced.push(section_label(section));
            }
        }
        Ok(unsynced)
    }

    /// 结果缺了还没同步过的类型时说明一下；没有指明类型的，只说一次。
    fn unsynced_notice(&self, store: &Store, filter: &FilterArgs) -> Result<Option<String>> {
        let kinds = filter.kinds.parse()?;
        let unsynced = self.unsynced(store, &kinds)?;
        if unsynced.is_empty() || (kinds.is_empty() && !store.first_time("unsynced")?) {
            return Ok(None);
        }
        let unsynced = unsynced.join("、");
        Ok(Some(format!(
            "{unsynced}还没有同步过，结果里不包括。运行 dou sync 可以同步全部类型"
        )))
    }

    /// 自己的记录，从本地库读。
    fn select(&self, args: &FilterArgs) -> Result<Vec<Record>> {
        let filter = record_filter(args)?;
        let store = self.store()?;
        let mut records = store.records()?;
        if records.is_empty() && !self.unsynced(&store, &filter.kinds)?.is_empty() {
            return invalid("本地还没有记录，请先运行 dou sync");
        }
        records.retain(|r| filter.matches(r));
        Ok(records)
    }

    /// 别人的记录，新的在前，直接从豆瓣读，不存到本地。每一类够 `enough` 条符合条件的就停，返回是不是还有。
    fn records_of(
        &self,
        person: &Person,
        args: &FilterArgs,
        enough: usize,
    ) -> Result<(Vec<Record>, bool)> {
        let filter = record_filter(args)?;
        let douban = self.douban()?;
        let mut records: Vec<Record> = Vec::new();
        let mut has_more = false;
        for (section, kinds) in sections(&filter.kinds) {
            let wanted = |s: &Status| {
                filter.statuses.is_empty()
                    || filter
                        .statuses
                        .iter()
                        .any(|w| w.status == *s && kinds.iter().any(|k| w.fits(*k)))
            };
            for status in Status::ALL.into_iter().filter(wanted) {
                let (mut start, mut found) = (0, 0);
                loop {
                    let page = douban.records_of(&person.author.id, section, status, start)?;
                    for (id, reason) in &page.unreadable {
                        eprintln!("跳过读不懂的记录 ID {id}：{reason}");
                    }
                    let before = records.len();
                    records.extend(page.records.into_iter().filter(|r| filter.matches(r)));
                    found += records.len() - before;
                    start += PAGE_SIZE;
                    if page.total > 0 {
                        let read = start.min(page.total);
                        eprintln!("{}：{read}/{}", status.label(kinds[0]), page.total);
                    }
                    if start >= page.total {
                        break;
                    }
                    if found >= enough {
                        has_more = true;
                        break;
                    }
                }
            }
        }
        records.sort_by(|a, b| b.marked_at.cmp(&a.marked_at));
        Ok((records, has_more))
    }

    fn kind_of(&self, store: &Store, id: &str) -> Result<WorkKind> {
        match store.record(id)? {
            Some(record) => Ok(record.kind),
            None => self.douban()?.kind_of(id),
        }
    }

    /// 把命令行里的 ID、ISBN 和链接统一成类型和作品 ID。
    fn resolve(&self, targets: &[String]) -> Result<Vec<(WorkKind, String)>> {
        let store = self.store()?;
        let mut works: Vec<(WorkKind, String)> = Vec::new();
        for target in targets {
            let work = match Reference::parse(target)? {
                Reference::Id(id) => (self.kind_of(&store, &id)?, id),
                Reference::Isbn(isbn) => {
                    match &self.douban()?.search(WorkKind::Book, &isbn, 0)?.0[..] {
                        [work] => (work.kind, work.id.clone()),
                        [] => return invalid(format!("豆瓣上没有 ISBN 为 {target} 的书")),
                        // 例如一套书的全本和各分册。
                        works => {
                            let one = |w: &Work| {
                                format!("《{}》（{}，ID {}）", w.title, w.edition(), w.id)
                            };
                            let list: Vec<_> = works.iter().map(one).collect();
                            return invalid(format!(
                                "ISBN {target} 对应 {} 本书，请改用其中一本的 ID：{}",
                                works.len(),
                                list.join("、")
                            ));
                        }
                    }
                }
            };
            if !works.contains(&work) {
                works.push(work);
            }
        }
        Ok(works)
    }

    fn show(&self, args: ShowArgs) -> Result<Output> {
        if args.targets.iter().any(|t| PostLink::parse(t).is_some()) {
            if args.raw {
                return invalid("--raw 只用于作品");
            }
            let dir = args.output.as_deref();
            return self.read_posts(&args.targets, args.replies, dir, args.force);
        }
        if args.replies || args.output.is_some() {
            return invalid("--replies 和 -o 只用于文章，请写小组帖子、日记、评论或广播的链接");
        }
        let [target] = &args.targets[..] else {
            return invalid("除了文章，一次只能查看一个");
        };
        match self.object(&self.douban()?, target)? {
            Object::Work(kind, id) => self.show_work(kind, &id, args.raw),
            _ if args.raw => invalid("--raw 只用于作品"),
            object => self.show_profile(object),
        }
    }

    fn show_work(&self, kind: WorkKind, id: &str, raw: bool) -> Result<Output> {
        let douban = self.douban()?;
        let work = douban.work(kind, id)?;
        let mut record = douban.my_record(kind, id)?.1;
        let store = self.store()?;
        if let Some(record) = &mut record {
            record.done_date = store.record(id)?.and_then(|r| r.done_date);
        }
        let editions: Vec<Record> = store
            .records()?
            .into_iter()
            .filter(|r| r.id != id && r.work().is_edition_of(&work))
            .collect();
        let mut table = new_table(&["项目", "内容"]);
        let state = record.as_ref().map(|r| &r.state);
        let rating = work
            .douban_rating
            .map(|r| format!("{r}（{} 人）", work.rating_count));
        for (name, value) in [
            ("ID", id.into()),
            ("类型", kind.label().into()),
            ("标题", work.title.clone()),
            ("版本", work.edition()),
            ("丛书", work.series.clone()),
            ("演员", work.actors.join("、")),
            ("题材", work.genres.join("、")),
            ("平台", work.platforms.join("、")),
            ("豆瓣评分", rating.unwrap_or_default()),
            (
                "我的记录",
                state.map_or("没有标记过".into(), |s| describe_state(kind, s)),
            ),
            ("标记过的其他版本", list_records(&editions)),
            ("简介", work.intro.clone()),
        ] {
            if !value.is_empty() {
                table.add_row([name, &value]);
            }
        }
        let mut out: Output = json!({
            "work": work, "url": work_url(kind, id), "record": record, "other_editions": editions,
        })
        .into();
        out.table = Some(table);
        if raw {
            // 表单只是参考，读不到也不影响查看记录。
            let form = match douban.mark_form(kind, id) {
                Ok(html) => json!({"fields": form_fields(&html), "html": html}),
                Err(e) => json!({"error": e.to_string()}),
            };
            out.data["raw"] = json!({"interest": douban.raw_interest(kind, id)?, "form": form});
        }
        Ok(out)
    }

    fn list(&self, args: &ListArgs) -> Result<Output> {
        let kinds = &args.filter.kinds;
        let listing = self.listing(&self.douban()?, &args.range, &kinds.kind)?;
        if !matches!(listing, Listing::Records(_)) && args.filter.is_for_records() {
            return invalid("状态、标签、评分等筛选条件只用于记录");
        }
        if args.details && !matches!(&listing, Listing::Records(p) if p.is_me) {
            return invalid("--details 只用于自己的记录");
        }
        if args.sort.is_some() && !matches!(listing, Listing::Records(_) | Listing::Posts(..)) {
            return invalid("--sort 只用于记录和文章");
        }
        if args.new && !matches!(listing, Listing::Posts(..) | Listing::Notifications) {
            return invalid("--new 只用于动态、小组动态、小组的帖子和提醒");
        }
        if !matches!(
            listing,
            Listing::Records(_)
                | Listing::Tags
                | Listing::Items(_)
                | Listing::Charts
                | Listing::Works(Works::Recommended(_))
        ) {
            no_kinds(!kinds.kind.is_empty())?;
        }
        match listing {
            Listing::Records(person) if person.is_me => self.list_records(args),
            Listing::Records(person) => self.list_records_of(&person, args),
            Listing::Tags => self.list_tags(&kinds.parse()?),
            Listing::Items(id) => self.list_items(&id, args),
            Listing::Charts => self.list_charts(&kinds.parse()?, args),
            Listing::Posts(range, kinds) => self.list_posts(&range, &kinds, args),
            Listing::Works(works) => self.list_works(&works, args),
            Listing::Comments(comments) => self.list_comments(&comments, args),
            Listing::Doulists(person) => self.list_doulists(&person, args),
            Listing::People(person, relation) => self.list_people(&person, relation, args),
            Listing::Groups(person) => self.list_groups(&person, args),
            Listing::Notifications => self.list_notifications(args),
            Listing::Mail(person) => self.list_mail(person.as_ref(), args),
        }
    }

    fn list_records(&self, args: &ListArgs) -> Result<Output> {
        let filter = &args.filter;
        let mut records = self.select(filter)?;
        sort_records(&mut records, args.sort.as_deref())?;
        let shown = args.page(&records);
        let store = self.store()?;
        let mut rows = json!(shown);
        if args.details {
            let (tags, details) = (store.tags()?, store.details()?);
            for (row, record) in rows.as_array_mut().into_iter().flatten().zip(shown) {
                let known = details.get(&record.id);
                let suggested =
                    tagging::suggest(&tags, record, &known.cloned().unwrap_or_default());
                row["details"] = json!(known);
                row["suggested_tags"] = json!(suggested);
            }
        }
        let mut last_sync = BTreeMap::new();
        for (section, _) in SECTIONS {
            last_sync.insert(section, store.last_sync(section)?);
        }
        let mut out: Output = json!({
            "total": records.len(),
            "returned": shown.len(),
            "last_sync": last_sync,
            "records": rows,
        })
        .into();
        out.table = Some(record_table(shown));
        out.notices.extend(self.unsynced_notice(&store, filter)?);
        Ok(out)
    }

    fn export(
        &self,
        range: &RangeArgs,
        filter: &FilterArgs,
        replies: bool,
        output: OutputArgs,
    ) -> Result<Output> {
        let douban = self.douban()?;
        let listing = self.listing(&douban, range, &filter.kinds.kind)?;
        if !matches!(listing, Listing::Records(_)) && filter.is_for_records() {
            return invalid("状态、标签、评分等筛选条件只用于记录");
        }
        match listing {
            Listing::Records(_) | Listing::Works(_) if replies => invalid("--replies 只用于文章"),
            Listing::Records(person) => self.export_records(&person, filter, output),
            Listing::Works(works) => {
                let is_recommended = matches!(works, Works::Recommended(_));
                no_kinds(!is_recommended && !filter.kinds.kind.is_empty())?;
                self.export_works(&works, output)
            }
            Listing::Items(id) => self.export_items(&id, &filter.kinds, replies, output),
            Listing::Posts(range, kinds) => {
                no_kinds(!filter.kinds.kind.is_empty())?;
                let mut notices = Vec::new();
                let end = posts::Until::End;
                let posts = self.posts_in(&douban, &range, &kinds, "", end, &mut notices)?;
                let mut out = self.export_posts(&posts.list, replies, output)?;
                out.notices.extend(notices);
                Ok(out)
            }
            Listing::Tags => invalid("导出标签表请用 dou tag export"),
            Listing::Doulists(_) => {
                invalid("一次只能导出一个豆列里的东西，请用 dou export --of <豆列>")
            }
            _ => invalid("只能导出作品和文章，其他内容请用 dou list 查看"),
        }
    }

    fn export_records(
        &self,
        person: &Person,
        filter: &FilterArgs,
        output: OutputArgs,
    ) -> Result<Output> {
        let records = if person.is_me {
            self.select(filter)?
        } else {
            self.records_of(person, filter, usize::MAX)?.0
        };
        let is_backup =
            (output.output.as_ref()).is_some_and(|f| f.extension() == Some("json".as_ref()));
        let file = if is_backup {
            let text = serde_json::to_string_pretty(&records)?;
            self.save(output, "", |_| Ok(text.into_bytes()))?
        } else {
            let statuses: Vec<StatusWord> = filter
                .status
                .iter()
                .map(|s| StatusWord::parse(s))
                .collect::<Result<_>>()?;
            let name = match statuses.as_slice() {
                [only] => only.status.as_str(),
                _ => "all",
            };
            let rows: Vec<Cells> = if person.is_me {
                records.iter().map(plan::record_cells).collect()
            } else {
                // 清单是用来改自己的记录的，对方的记录写在备注里。
                let theirs = |r: &Record| {
                    let state = describe_state(r.kind, &r.state);
                    (r.work(), format!("{}：{state}", person.author.name))
                };
                self.plan_rows(records.iter().map(theirs))?
            };
            self.save_plan(output, name, &rows)?
        };
        Ok(json!({"file": file, "records": records.len()}).into())
    }

    /// 存成修改清单，格式由扩展名决定。
    fn save_plan(&self, output: OutputArgs, name: &str, rows: &[Cells]) -> Result<PathBuf> {
        let broadcast = self.config.broadcast()?;
        self.save(output, name, |extension| match extension {
            "xlsx" => plan::write_xlsx(rows, broadcast),
            "csv" => plan::write_csv(rows),
            _ => invalid("修改清单要以 .xlsx 或 .csv 结尾；备份用 .json"),
        })
    }

    /// 没有指定保存位置时，在清单目录里按用途和时间命名。`content` 按扩展名生成内容。
    fn save(
        &self,
        output: OutputArgs,
        name: &str,
        content: impl FnOnce(&str) -> Result<Vec<u8>>,
    ) -> Result<PathBuf> {
        let path = match output.output {
            Some(path) => path,
            None => {
                let dir = self.plan_dir()?;
                std::fs::create_dir_all(&dir)?;
                let time = chrono::Local::now().format("%Y%m%d-%H%M%S");
                dir.join(format!("{name}-{time}.xlsx"))
            }
        };
        write_file(&path, &content(extension(&path))?, output.force)?;
        Ok(absolute(&path))
    }

    fn stats(
        &self,
        of: Option<&str>,
        filter: &FilterArgs,
        by: Vec<Dimension>,
        limit: usize,
        min_count: usize,
    ) -> Result<Output> {
        let person = match of.map(|of| self.object(&self.douban()?, of)).transpose()? {
            None => self.me()?,
            Some(Object::Person(person)) => person,
            Some(_) => return invalid("只能统计一个人的记录，--of 请写主页链接"),
        };
        let records = if person.is_me {
            self.select(filter)?
        } else {
            self.records_of(&person, filter, usize::MAX)?.0
        };
        let store = self.store()?;
        let (tags, details) = (store.tags()?, store.details()?);
        if by.contains(&Dimension::CommonTag) && !person.is_me {
            return invalid("常用标签只能用来统计自己的记录");
        }
        if by.contains(&Dimension::CommonTag) && details.is_empty() {
            return invalid("还没有收集过常用标签，请先运行 dou sync --details");
        }
        let is_overview = by.is_empty();
        let by = if is_overview {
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

        let mut table = new_table(&["统计", "名称", "数量"]);
        let mut groups = serde_json::Map::new();
        for dimension in &by {
            let mut counts = stats::count(&records, *dimension, &tags, &details);
            // 概览里不列没有意义的维度，例如只有一种类型，或都没有标签。
            if is_overview
                && (counts.iter().all(|c| c.name == stats::NONE)
                    || (*dimension == Dimension::Kind && counts.len() == 1))
            {
                continue;
            }
            counts.retain(|c| c.count >= min_count);
            let distinct = counts.len();
            if limit > 0 {
                counts.truncate(limit);
            }
            for (i, c) in counts.iter().enumerate() {
                let label = if i == 0 { dimension.label() } else { "" };
                table.add_row([label, &c.name, &c.count.to_string()]);
            }
            groups.insert(
                dimension.name().into(),
                json!({"distinct": distinct, "counts": counts}),
            );
        }
        let mut out: Output = json!({
            "records": records.len(), "rated": ratings.len(), "average_rating": average,
            "groups": groups,
        })
        .into();
        out.table = Some(table);
        if !person.is_me {
            return Ok(out);
        }
        out.notices.extend(self.unsynced_notice(&store, filter)?);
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
                .filter(|r| r.done_date.is_none())
                .filter(|r| changed.contains(&(r.id.clone(), r.marked_at.clone())))
                .count();
            if unclear > 0 {
                out.notices.push(format!(
                    "年份和月份优先用填写过的完成日期，没填的用标记日期。其中 {unclear} 条的标记日期是用 dou 改状态那天，不一定是读完或看完的时间；可以在清单里补填日期"
                ));
            }
        }
        Ok(out)
    }

    fn list_tags(&self, kinds: &[WorkKind]) -> Result<Output> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut untagged = 0;
        for record in of_kinds(self.store()?.records()?, kinds) {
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

    /// 只写文件名时，也到清单目录里找。
    fn find_file(&self, file: &Path) -> Result<PathBuf> {
        let in_plan_dir = self.plan_dir()?.join(file);
        Ok(if !file.exists() && in_plan_dir.exists() {
            in_plan_dir
        } else {
            file.to_path_buf()
        })
    }

    fn import(&self, file: &Path, write: &WriteArgs, effects: &EffectArgs) -> Result<Output> {
        let file = &self.find_file(file)?;
        let store = self.store()?;
        let Plan {
            mut changes,
            by_color,
        } = plan::read_plan_file(file, |id| self.kind_of(&store, id))?;
        let kinds: Vec<WorkKind> = changes.iter().map(|c| c.kind).collect();
        if let [section, ..] = self.unsynced(&store, &kinds)?[..] {
            return invalid(format!("本地还没有{section}记录，请先运行 dou sync"));
        }
        for change in &mut changes {
            let local = store.record(&change.id)?;
            let rev = || rev_of(local.as_ref().map(|r| &r.state));
            change.expect_rev.get_or_insert_with(rev);
        }
        let effects = self.effects(effects)?;
        let mut out = self.write("write_batch", changes, write, effects, false)?;
        if by_color > 0 {
            out.notices.push(format!(
                "有 {by_color} 条按“新状态”格子的颜色识别：绿色为读过（看过、听过、玩过），蓝色为在读"
            ));
        }
        Ok(out)
    }

    fn set(
        &self,
        targets: &[String],
        edit: EditArgs,
        write: &WriteArgs,
        effects: &EffectArgs,
    ) -> Result<Output> {
        if let Some(own) = self.owned(targets)? {
            let [one] = &own[..] else {
                return invalid("自己的文章和豆列一次只能修改一个");
            };
            return self.edit_own(one, edit, effects, write);
        }
        if edit.title.is_some() || edit.about.is_some() || edit.file.is_some() {
            return invalid("--title、--about 和 --file 只用于自己的文章和豆列，不能修改作品");
        }
        let patch = Patch {
            status: edit.status.as_deref().map(StatusWord::parse).transpose()?,
            rating: edit.rating.as_deref().map(plan::parse_rating).transpose()?,
            comment: edit.comment,
            tags: edit.tags.as_deref().map(parse_tags),
            private: (edit.private || edit.public).then_some(edit.private),
        };
        let done_date = edit.done_date.as_deref().map(parse_done_date).transpose()?;
        if patch.is_empty() && done_date.is_none() {
            return invalid("没有指定要修改的内容");
        }
        let effects = self.effects(effects)?;
        let changes: Vec<Change> = self
            .resolve(targets)?
            .into_iter()
            .map(|(kind, id)| Change {
                kind,
                id,
                title: String::new(),
                expect_rev: None,
                target: Target::Patch(patch.clone()),
                done_date: done_date.clone(),
                broadcast: None,
            })
            .collect();
        let key = match changes.len() {
            1 => "write_single",
            _ => "write_batch",
        };
        self.write(key, changes, write, effects, true)
    }

    fn tag(&self, command: TagCommand) -> Result<Output> {
        match command {
            TagCommand::Export {
                from,
                kinds,
                min_count,
                output,
            } => {
                let store = self.store()?;
                let records = of_kinds(store.records()?, &kinds.parse()?);
                let details = store.details()?;
                let proposed = match &from {
                    Some(file) => tagtable::read_proposal(file)?,
                    None => tagtable::common_tags(&records, &details)
                        .into_iter()
                        .filter_map(|t| Tag::new(&t.tag, Group::Subject, "").ok())
                        .map(|t| (t, "其他用户的常用标签，未整理".into()))
                        .collect(),
                };
                let (rows, too_few) =
                    tagtable::candidates(&store.tags()?, proposed, &records, &details, min_count)?;
                if rows.is_empty() {
                    return invalid("没有候选标签。请先运行 dou sync --details 收集线索");
                }
                let file = self.save(output, "tags", |_| tagtable::write_xlsx(&rows))?;
                Ok(json!({
                    "file": file, "tags": rows, "too_few": too_few,
                })
                .into())
            }
            TagCommand::Import { file } => {
                let mut store = self.store()?;
                let tags = tagtable::read_approved(&self.find_file(&file)?, &store.tags()?)?;
                store.save_tags(&tags)?;
                Ok(json!({"approved": tags}).into())
            }
            TagCommand::Assign {
                filter,
                from,
                output,
            } => self.assign(&filter, from.as_deref(), output),
        }
    }

    fn collect_details(&self, kinds: &[WorkKind]) -> Result<Value> {
        let store = self.store()?;
        let known = store.details()?;
        let mut records = of_kinds(store.records()?, kinds);
        let total = records.len();
        records.retain(|r| !known.contains_key(&r.id));
        let already_had = total - records.len();
        let douban = self.douban()?;
        let (mut collected, mut failed) = (0, Vec::new());
        for (done, record) in (1..).zip(&records) {
            match douban.details(record.kind, &record.id) {
                Ok(details) => {
                    store.save_details(record.kind, &record.id, &details)?;
                    collected += 1;
                }
                Err(e) if e.is_local_to_work() => {
                    failed.push(
                        json!({"id": record.id, "title": record.title, "error": e.to_string()}),
                    );
                }
                Err(e) => {
                    eprintln!("已保存 {collected} 条，重新运行会从这里继续");
                    return Err(e);
                }
            }
            if done % 20 == 0 || done == records.len() {
                eprintln!("[{done}/{}] {}", records.len(), record.title);
            }
        }
        Ok(json!({
            "records": total, "collected": collected, "already_had": already_had, "failed": failed,
        }))
    }

    fn assign(
        &self,
        filter: &FilterArgs,
        from: Option<&Path>,
        output: OutputArgs,
    ) -> Result<Output> {
        let mut records = self.select(filter)?;
        let store = self.store()?;
        let (tags, details) = (store.tags()?, store.details()?);
        if tags.is_empty() {
            return invalid(
                "还没有批准过标签。请先用 dou tag export 导出标签表，勾选后运行 dou tag import",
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

        let mut rows: Vec<Cells> = Vec::new();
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
            let mut cells = plan::record_cells(record);
            cells.insert("note", note);
            cells.insert("translators", details.translators.join(" / "));
            if changed {
                cells.insert("new_tags", merged.join(" "));
            }
            rows.push(cells);
        }
        let file = self.save_plan(output, "tagged", &rows)?;
        Ok(json!({
            "file": file, "records": records.len(),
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

    fn history(&self, batch: Option<&str>, id: Option<&str>, limit: usize) -> Result<Output> {
        let store = self.store()?;
        // 每项：时间、表格里的一行、完整内容。
        let mut writes: Vec<(String, [String; 6], Value)> = Vec::new();
        for w in store.writes(batch, id)? {
            let change = describe(w.kind, w.before.as_ref(), w.after.as_ref());
            let row = [&w.batch, &w.at, &w.id, &w.title, &w.outcome, &change].map(Clone::clone);
            writes.push((w.at.clone(), row, json!(w)));
        }
        // 关注、赞、发表和修改文章等没有作品 ID。
        for a in store.actions(batch)?.iter().filter(|_| id.is_none()) {
            let mut a = a.clone();
            // 发表的内容可能很长，看单独一个批次时才给全文。
            if batch.is_none() {
                a.text = actions::shorten(&a.text);
                a.before = None;
            }
            let change = match a.text.as_str() {
                "" => a.action.label().to_string(),
                text => format!("{}：{text}", a.action.label()),
            };
            let row = [&a.batch, &a.at, "", &a.title, &a.outcome, &change].map(str::to_string);
            writes.push((a.at.clone(), row, json!(a)));
        }
        writes.sort_by(|a, b| b.0.cmp(&a.0));
        let total = writes.len();
        writes.truncate(limit);
        let mut table = new_table(&["批次", "时间", "ID", "标题", "结果", "改动"]);
        table.add_rows(writes.iter().map(|w| &w.1));
        let writes: Vec<_> = writes.into_iter().map(|w| w.2).collect();
        let mut out: Output = json!({"total": total, "writes": writes}).into();
        out.table = Some(table);
        Ok(out)
    }

    fn undo(&self, batch: &str, write: &WriteArgs) -> Result<Output> {
        let actions = self.store()?.actions(Some(batch))?;
        if !actions.is_empty() {
            return self.undo_actions(&actions, write);
        }
        let writes = self.store()?.writes(Some(batch), None)?;
        if writes.is_empty() {
            return invalid(format!("没有批次“{batch}”，可用 dou history 查看"));
        }
        // 没有确认成功的写入也包括在内：执行时会按现状判断要不要恢复。
        let changes: Vec<Change> = writes
            .into_iter()
            .filter(|w| w.outcome != "failed")
            .map(|w| {
                let written = rev_of(w.after.as_ref());
                exact_change(w.kind, &w.id, &w.title, w.before, Some(written))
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

    /// `live_preview` 为真时，预览也读取豆瓣上的现状，不依赖本地库。
    /// 这次是写入还是只预览，由参数和配置决定；第一次用到某项配置时附上说明。
    fn may_write(&self, key: &str, args: &WriteArgs) -> Result<(bool, Vec<String>)> {
        let mode = self.config.write_mode(key)?;
        if mode == WriteMode::Deny && args.apply {
            return Err(Error::Denied(format!(
                "配置项 {key} 为 deny，禁止写入。需要用户自己决定是否修改这项配置"
            )));
        }
        let mut notices = Vec::new();
        if !self.config.is_set(key) && self.store()?.first_time(key)? {
            notices.push(first_time_notice(key));
        }
        let apply = args.apply || (mode == WriteMode::Apply && !args.preview);
        Ok((apply, notices))
    }

    fn write(
        &self,
        key: &str,
        changes: Vec<Change>,
        args: &WriteArgs,
        effects: Effects,
        live_preview: bool,
    ) -> Result<Output> {
        let (apply, mut notices) = self.may_write(key, args)?;
        let douban = self.douban()?;
        let mut store = self.store()?;

        let local: BTreeMap<String, Record> = store
            .records()?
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
            if let Some(record) = local.get(&change.id).filter(|_| !live_preview) {
                return Ok((record.work(), Some(record.clone())));
            }
            douban
                .my_record(change.kind, &change.id)
                .map_err(|e| match e {
                    Error::Api { status: 404, .. } => Error::NotFound(change.id.clone()),
                    e => e,
                })
        })?;
        notices.extend(other_editions(&preview, &local));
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

/// 这一种列表已经限定了类型。
fn no_kinds(has_kinds: bool) -> Result<()> {
    if has_kinds {
        return invalid("--kind 只用于记录、标签和豆列里的条目");
    }
    Ok(())
}

fn record_filter(args: &FilterArgs) -> Result<Filter> {
    for date in [&args.marked_before, &args.marked_after]
        .into_iter()
        .flatten()
    {
        if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() || date.len() != 10 {
            return invalid(format!("日期“{date}”应写成 2018-01-01 这样的格式"));
        }
    }
    Ok(Filter {
        kinds: args.kinds.parse()?,
        statuses: args
            .status
            .iter()
            .map(|s| StatusWord::parse(s))
            .collect::<Result<_>>()?,
        tag: args.tag.clone(),
        untagged: args.untagged,
        query: args.query.clone(),
        marked_before: args.marked_before.clone(),
        marked_after: args.marked_after.clone(),
        creator: args.creator.clone(),
        publisher: args.publisher.clone(),
        rating: args.rating.as_deref().map(plan::parse_rating).transpose()?,
        min_rating: args.min_rating,
        commented: (args.commented || args.uncommented).then_some(args.commented),
    })
}

fn sort_records(records: &mut [Record], sort: Option<&str>) -> Result<()> {
    match sort {
        // 取出来时就是按标记日期排的。
        None | Some("marked") => {}
        Some("rating") => records.sort_by_key(|r| std::cmp::Reverse(r.state.rating)),
        Some("title") => records.sort_by(|a, b| a.title.cmp(&b.title)),
        Some("pubdate") => records.sort_by_key(|r| std::cmp::Reverse(pub_order(&r.pubdate))),
        Some(_) => return invalid("记录的 --sort 应为 marked、rating、title 或 pubdate"),
    }
    Ok(())
}

/// 出版时间写法不一（2023-2、2023-10、2001年1月1日），取出数字才能比较先后。
fn pub_order(pubdate: &str) -> Vec<u32> {
    pubdate
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// 命令涉及的栏目；没有指明类型时为全部。
fn sections(kinds: &[WorkKind]) -> impl Iterator<Item = (&'static str, &'static [WorkKind])> {
    (SECTIONS.into_iter())
        .filter(move |(_, all)| kinds.is_empty() || all.iter().any(|k| kinds.contains(k)))
}

fn of_kinds(mut records: Vec<Record>, kinds: &[WorkKind]) -> Vec<Record> {
    records.retain(|r| kinds.is_empty() || kinds.contains(&r.kind));
    records
}

/// 逐条读取网页列表里有、列表接口却漏掉的记录。个别读不出来的记下原因，不影响其余的；
/// 中途停下时，`found` 里仍有已经找到的。
fn find_omitted(
    douban: &Douban,
    section: &str,
    status: Status,
    short_pages: &[usize],
    known: &BTreeMap<String, Record>,
    found: &mut Vec<Record>,
    unreadable: &mut BTreeMap<String, String>,
) -> Result<()> {
    for start in short_pages {
        for id in douban.web_list_ids(section, status, *start)? {
            if known.contains_key(&id) || found.iter().any(|r| r.id == id) {
                continue;
            }
            let read = douban.kind_of(&id).and_then(|k| douban.my_record(k, &id));
            match read {
                Ok((_, record)) => found.extend(record.filter(|r| r.state.status == status)),
                Err(e @ (Error::Auth(_) | Error::Blocked(_) | Error::Network(_))) => return Err(e),
                Err(e) => {
                    unreadable.insert(id, e.to_string());
                }
            }
        }
    }
    Ok(())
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

/// 要新增的作品已经标记过别的版本时，提醒用户，但不阻止。
fn other_editions(preview: &Report, local: &BTreeMap<String, Record>) -> Vec<String> {
    let added = preview.rows.iter().filter(|r| r.after.is_some());
    added
        .filter_map(|row| {
            let work = row.work.as_ref()?;
            let marked: Vec<Record> = local
                .values()
                .filter(|r| r.id != row.id && r.work().is_edition_of(work))
                .cloned()
                .collect();
            (!marked.is_empty()).then(|| {
                format!(
                    "《{}》你已经标记过另一个版本：{}。仍然可以添加",
                    row.title,
                    list_records(&marked)
                )
            })
        })
        .collect()
}

fn exact_change(
    kind: WorkKind,
    id: &str,
    title: &str,
    target: Option<EditState>,
    expect_rev: Option<String>,
) -> Change {
    Change {
        kind,
        id: id.into(),
        title: title.into(),
        expect_rev,
        target: Target::Exact(target),
        done_date: None,
        broadcast: None,
    }
}

fn first_time_notice(key: &str) -> String {
    let what = match key {
        "write_single" => "单条修改",
        "write_batch" => "批量修改和撤销",
        "write_publish" => "回复、发表和修改文章",
        _ => "删除",
    };
    format!(
        "首次使用{what}：默认只预览，加 --apply 才写入豆瓣。可以改成直接写入（dou config set {key} apply）\
         或完全禁止（dou config set {key} deny）。是否发广播等其他设置见 dou config list。请把这条提示告诉用户"
    )
}

fn extension(path: &Path) -> &str {
    let extension = path.extension().and_then(|e| e.to_str());
    extension.unwrap_or_default()
}

fn check_overwrite(path: &Path, force: bool) -> Result<()> {
    if path.exists() && !force {
        return invalid(format!("{} 已存在；确定要覆盖时加 --force", path.display()));
    }
    Ok(())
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
    check_overwrite(path, force)?;
    let mut file = options.open(path)?;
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
