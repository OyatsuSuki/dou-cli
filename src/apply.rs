use crate::config::DatePolicy;
use crate::douban::Douban;
use crate::error::{Error, Result};
use crate::model::{
    EditState, Patch, Record, Status, Work, WorkKind, check_comment_length, rev_of,
};
use crate::store::{Store, WriteLog, new_batch, now};
use serde::Serialize;

/// 对一个作品的一项期望改动。
#[derive(Debug, Clone)]
pub struct Change {
    pub kind: WorkKind,
    pub id: String,
    pub title: String,
    /// 只有现状与此版本标记一致时才写入；`NO_RECORD` 表示应当还没有记录。
    pub expect_rev: Option<String>,
    pub target: Target,
    pub done_date: Option<String>,
    /// 这一项是否发广播；`None` 按 `Effects` 处理。
    pub broadcast: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum Target {
    /// 在现状上修改部分字段。
    Patch(Patch),
    /// 恢复成指定内容，用于撤销。`None` 表示没有记录。
    Exact(Option<EditState>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// 预览：将会写入。
    Planned,
    Applied,
    /// 现状已经符合要求，包括之前执行过的。
    Unchanged,
    /// 导出清单后，豆瓣上的记录又变过。
    Conflict,
    Failed,
    /// 已提交，但没能确认结果或结果不符。
    Unverified,
    /// 因提前停下而没有处理。
    Pending,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Planned => "planned",
            Outcome::Applied => "applied",
            Outcome::Unchanged => "unchanged",
            Outcome::Conflict => "conflict",
            Outcome::Failed => "failed",
            Outcome::Unverified => "unverified",
            Outcome::Pending => "pending",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub kind: WorkKind,
    pub id: String,
    pub title: String,
    /// 新增记录时附上作品信息，用来核对版本。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    pub outcome: Outcome,
    pub before: Option<EditState>,
    pub after: Option<EditState>,
    /// 写入时是否发广播。
    pub broadcast: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_date: Option<String>,
    pub marked_at_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marked_at_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Row {
    /// 已有记录的只需要标题；新增的留下完整信息，供核对版本。
    fn set_work(&mut self, mut work: Work) {
        self.title = work.title.clone();
        work.intro.clear();
        self.work = self.before.is_none().then_some(work);
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch: Option<String>,
    pub rows: Vec<Row>,
    /// 提前停下的原因。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    #[serde(skip)]
    pub stop_error: Option<Error>,
}

impl Report {
    pub fn count(&self, outcome: Outcome) -> usize {
        self.rows.iter().filter(|r| r.outcome == outcome).count()
    }

    /// 是否每一行都已到位。
    pub fn is_complete(&self) -> bool {
        self.rows.iter().all(|r| {
            matches!(
                r.outcome,
                Outcome::Planned | Outcome::Applied | Outcome::Unchanged
            )
        })
    }
}

enum Step {
    Write(Option<EditState>),
    Skip(Outcome),
}

/// 写入时附带行为的选择。
#[derive(Debug, Clone, Copy)]
pub struct Effects {
    pub date_policy: DatePolicy,
    pub broadcast: bool,
    /// 改变状态时，是否把旧状态的短评带到新状态。
    pub keep_comment: bool,
    /// 是否允许写入时新建标签。
    pub allow_new_tags: bool,
}

pub struct Engine<'a> {
    pub douban: &'a Douban,
    pub store: &'a mut Store,
    pub effects: Effects,
}

impl Engine<'_> {
    /// 用给定的现状预览。
    pub fn preview(
        &self,
        changes: &[Change],
        current: impl Fn(&Change) -> Result<(Work, Option<Record>)>,
    ) -> Result<Report> {
        let mut rows = Vec::new();
        for change in changes {
            let (work, before) = current(change)?;
            let mut row = new_row(change, before.as_ref());
            row.set_work(work);
            match self.decide(change, before.as_ref()) {
                Ok(Step::Write(after)) => {
                    row.outcome = Outcome::Planned;
                    row.broadcast = self.broadcasts(change);
                    row.after = after;
                }
                Ok(Step::Skip(outcome)) => row.outcome = outcome,
                Err(e) => {
                    row.outcome = Outcome::Failed;
                    row.error = Some(e.to_string());
                }
            }
            rows.push(row);
        }
        Ok(Report {
            applied: false,
            batch: None,
            rows,
            stopped: None,
            stop_error: None,
        })
    }

    /// 改状态可能改变标记日期；用户还没决定怎么处理时，在写任何一条之前停下。
    pub fn check_date_policy(&self, preview: &Report, changes: &[Change]) -> Result<()> {
        if self.effects.date_policy != DatePolicy::Ask {
            return Ok(());
        }
        let affected = preview
            .rows
            .iter()
            .zip(changes)
            .filter(|(row, change)| {
                matches!(change.target, Target::Patch(_))
                    && row.outcome == Outcome::Planned
                    && matches!((&row.before, &row.after), (Some(b), Some(a)) if a.status != b.status)
            })
            .count();
        if affected == 0 {
            return Ok(());
        }
        Err(Error::DateDecision(format!(
            "有 {affected} 条记录会改变状态，豆瓣会把它们的标记日期改成今天，且无法改回；原来的状态和日期仍在豆瓣 App 的标记历史里。\
             尚未写入任何内容，请由用户选择：accept 接受新日期；comment 另外把原日期附在短评末尾。\
             只对本次生效：加 --on-date-change <选项>；长期生效：dou config set on_date_change <选项>"
        )))
    }

    pub fn run(&mut self, changes: &[Change], progress: impl Fn(usize, &Row)) -> Result<Report> {
        let batch = new_batch();
        let mut report = Report {
            applied: true,
            batch: None,
            rows: Vec::new(),
            stopped: None,
            stop_error: None,
        };
        for (index, change) in changes.iter().enumerate() {
            let mut row = new_row(change, None);
            if report.stopped.is_none() {
                if let Err(e) = self.run_one(change, &batch, &mut row) {
                    row.error = Some(e.to_string());
                    // 已提交但未确认的结果不能当作普通失败，必须停下。
                    let stop = row.outcome == Outcome::Unverified || !e.is_local_to_work();
                    if row.outcome == Outcome::Pending && !stop {
                        row.outcome = Outcome::Failed;
                    }
                    if stop {
                        report.stopped = Some(e.to_string());
                        report.stop_error = Some(e);
                    }
                }
                if matches!(row.outcome, Outcome::Applied | Outcome::Unverified) {
                    report.batch = Some(batch.clone());
                }
                progress(index + 1, &row);
            }
            report.rows.push(row);
        }
        Ok(report)
    }

    fn run_one(&mut self, change: &Change, batch: &str, row: &mut Row) -> Result<()> {
        let (kind, id) = (change.kind, change.id.as_str());
        let (work, live) = self.douban.my_record(kind, id)?;
        row.before = live.as_ref().map(|r| r.state.clone());
        row.set_work(work);
        row.marked_at_before = live.as_ref().and_then(|r| r.marked_at.clone());

        let after = match self.decide(change, live.as_ref())? {
            Step::Skip(outcome) => {
                row.outcome = outcome;
                if outcome == Outcome::Unchanged {
                    self.save_done_date(change)?;
                }
                return Ok(());
            }
            Step::Write(after) => after,
        };
        row.after = after.clone();
        row.broadcast = self.broadcasts(change);
        let seq = self.store.begin_write(&WriteLog {
            batch: batch.into(),
            at: now(),
            kind,
            id: id.into(),
            title: row.title.clone(),
            before: row.before.clone(),
            after: after.clone(),
            outcome: String::new(),
            error: None,
            marked_at_before: row.marked_at_before.clone(),
            marked_at_after: None,
        })?;

        if let Err(e) = self.submit(kind, id, row) {
            // 豆瓣明确拒绝时没有写入；断网等情况则不知道有没有写入。
            let rejected = match e {
                Error::Api { status, .. } => status < 500,
                Error::Auth(_) | Error::Blocked(_) => true,
                _ => false,
            };
            if !rejected {
                row.outcome = Outcome::Unverified;
            }
            let outcome = if rejected { "failed" } else { "unverified" };
            self.store.fail_write(seq, outcome, &e.to_string())?;
            return Err(e);
        }

        row.outcome = Outcome::Unverified;
        let checked = self.douban.my_record(kind, id).and_then(|(_, now)| {
            let actual = now.as_ref().map(|r| &r.state);
            if same(actual, after.as_ref()) {
                return Ok(now);
            }
            Err(Error::Parse(format!(
                "写入后读回的内容与预期不同。预期 {}，实际 {}",
                serde_json::to_string(&after)?,
                serde_json::to_string(&actual)?
            )))
        });
        match checked {
            Ok(now) => {
                row.outcome = Outcome::Applied;
                row.marked_at_after = now.as_ref().and_then(|r| r.marked_at.clone());
                self.store.finish_write(seq, id, now.as_ref())?;
                self.save_done_date(change)
            }
            Err(e) => {
                self.store.fail_write(seq, "unverified", &e.to_string())?;
                Err(e)
            }
        }
    }

    /// 提交一次写入。网络中断时先读回现状：已经写入就算成功，确定没写入才再试一次。
    fn submit(&self, kind: WorkKind, id: &str, row: &Row) -> Result<()> {
        let send = || match &row.after {
            Some(state) => self.douban.write(kind, id, state, row.broadcast),
            None => self.douban.delete(kind, id),
        };
        let Err(error) = send() else { return Ok(()) };
        if !matches!(error, Error::Network(_)) {
            return Err(error);
        }
        let Ok((_, live)) = self.douban.my_record(kind, id) else {
            return Err(error);
        };
        let live = live.as_ref().map(|r| &r.state);
        if same(live, row.after.as_ref()) {
            Ok(())
        } else if same(live, row.before.as_ref()) && !row.broadcast {
            send()
        } else {
            Err(error)
        }
    }

    /// 单条的选择优先于整批的设置。
    fn broadcasts(&self, change: &Change) -> bool {
        change.broadcast.unwrap_or(self.effects.broadcast)
    }

    fn save_done_date(&self, change: &Change) -> Result<()> {
        match &change.done_date {
            Some(date) => self.store.save_done_date(change.kind, &change.id, date),
            None => Ok(()),
        }
    }

    fn decide(&self, change: &Change, live: Option<&Record>) -> Result<Step> {
        let state = live.map(|r| &r.state);
        let marked_at = live.and_then(|r| r.marked_at.as_deref());
        let after = self.desired(change, state, marked_at)?;
        if same(state, after.as_ref()) || self.already_done(change, state)? {
            return Ok(Step::Skip(Outcome::Unchanged));
        }
        if (change.expect_rev.as_ref()).is_some_and(|expected| *expected != rev_of(state)) {
            return Ok(Step::Skip(Outcome::Conflict));
        }
        Ok(Step::Write(after))
    }

    /// 从给定现状出发，这项改动应得到的内容。
    fn desired(
        &self,
        change: &Change,
        before: Option<&EditState>,
        marked_at: Option<&str>,
    ) -> Result<Option<EditState>> {
        let patch = match &change.target {
            Target::Exact(exact) => return Ok(exact.clone()),
            Target::Patch(patch) => patch,
        };
        let mut after = patch.apply(change.kind, before)?;
        let done_date = change.done_date.as_deref();
        if done_date.is_some() && after.status != Status::Done {
            let done = Status::Done.label(change.kind);
            return Err(Error::Invalid(format!("只有状态是“{done}”时才能填写日期")));
        }
        let old = before.filter(|b| b.status != after.status);
        // 豆瓣的时间线里每个状态各有短评，旧短评留在旧状态下。
        if old.is_some() && patch.comment.is_none() && !self.effects.keep_comment {
            after.comment.clear();
        }
        if self.effects.date_policy == DatePolicy::Comment
            && let Some(before) = old
            && let Some(marked) = marked_at.and_then(|t| t.get(..10))
        {
            let read = done_date
                .map(|d| format!("，{}于 {d}", Status::Done.label(change.kind)))
                .unwrap_or_default();
            after.comment = format!(
                "{} （{}于 {marked}{read}）",
                after.comment,
                before.status.label(change.kind)
            )
            .trim()
            .to_string();
            check_comment_length(&after.comment)?;
        }
        Ok(Some(after))
    }

    /// 同一份清单重复执行时，认出此前已经写入的行：
    /// 上次写入正是从清单里的版本出发，得到同样的结果，而且之后没再变过。
    fn already_done(&self, change: &Change, state: Option<&EditState>) -> Result<bool> {
        let Some(expected) = &change.expect_rev else {
            return Ok(false);
        };
        let writes = self.store.writes(None, Some(&change.id))?;
        let Some(last) = writes.first() else {
            return Ok(false);
        };
        if rev_of(last.before.as_ref()) != *expected || !same(last.after.as_ref(), state) {
            return Ok(false);
        }
        let desired = self.desired(
            change,
            last.before.as_ref(),
            last.marked_at_before.as_deref(),
        )?;
        Ok(same(desired.as_ref(), state))
    }
}

fn same(a: Option<&EditState>, b: Option<&EditState>) -> bool {
    rev_of(a) == rev_of(b)
}

fn new_row(change: &Change, before: Option<&Record>) -> Row {
    Row {
        kind: change.kind,
        id: change.id.clone(),
        title: change.title.clone(),
        work: None,
        outcome: Outcome::Pending,
        before: before.map(|r| r.state.clone()),
        after: None,
        broadcast: false,
        done_date: change.done_date.clone(),
        marked_at_before: before.and_then(|r| r.marked_at.clone()),
        marked_at_after: None,
        error: None,
    }
}
