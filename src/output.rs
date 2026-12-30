//! 把结果整理成 JSON 和表格。

use comfy_table::Table;
use dou_cli::apply::{Outcome, Report};
use dou_cli::error::Error;
use dou_cli::model::{EditState, Record, WorkKind};
use dou_cli::session::Session;
use serde_json::{Value, json};

pub struct Output {
    pub data: Value,
    pub table: Option<Table>,
    /// 给人看时直接显示的文字，用于文章这样不适合做成表格的内容。
    pub text: Option<String>,
    pub notices: Vec<String>,
    /// 数据照常输出，但以此错误的退出码结束。
    pub exit: u8,
}

impl From<Value> for Output {
    fn from(data: Value) -> Self {
        Output {
            data,
            table: None,
            text: None,
            notices: Vec::new(),
            exit: 0,
        }
    }
}

pub fn report_output(report: Report, mut notices: Vec<String>) -> Output {
    let broadcasts = report.rows.iter().filter(|r| r.broadcast).count();
    if !report.applied && broadcasts > 0 {
        notices.push(format!("其中 {broadcasts} 条会发广播，关注你的人能看到"));
    }
    let mut table = new_table(&["ID", "类型", "标题", "结果", "改动", "说明"]);
    for row in &report.rows {
        table.add_row([
            row.id.as_str(),
            row.kind.label(),
            &row.title,
            outcome_label(row.outcome),
            &if row.outcome == Outcome::Unchanged {
                String::new()
            } else {
                let mut change = describe(row.kind, row.before.as_ref(), row.after.as_ref());
                if let Some(work) = &row.work {
                    change = format!("{change}\n{}", work.edition());
                }
                if row.broadcast {
                    change += "\n发广播";
                }
                change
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
        text: None,
        notices,
        exit,
    }
}

pub fn outcome_label(outcome: Outcome) -> &'static str {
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

pub fn describe(kind: WorkKind, before: Option<&EditState>, after: Option<&EditState>) -> String {
    let (before, after) = match (before, after) {
        (Some(b), Some(a)) => (b, a),
        (None, Some(a)) => return format!("新增：{}", describe_state(kind, a)),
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
        ("状态", before.status.label(kind), after.status.label(kind)),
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

pub fn describe_state(kind: WorkKind, s: &EditState) -> String {
    let mut parts = vec![s.status.label(kind)];
    parts.extend(s.rating.map(|r| format!("{r} 星")));
    parts.extend((!s.comment.is_empty()).then(|| format!("短评“{}”", s.comment)));
    parts.extend((!s.tags.is_empty()).then(|| format!("标签 {}", s.tags.join(" "))));
    parts.extend(s.private.then(|| "仅自己可见".to_string()));
    parts.join("，")
}

/// 用一行文字列出几条记录，带上足以分辨版本的信息。
pub fn list_records(records: &[Record]) -> String {
    let one = |r: &Record| {
        format!(
            "《{}》（{}，{}，ID {}）",
            r.title,
            r.state.status.label(r.kind),
            r.work().edition(),
            r.id
        )
    };
    records.iter().map(one).collect::<Vec<_>>().join("、")
}

pub fn work_url(kind: WorkKind, id: &str) -> String {
    match kind {
        WorkKind::Game => format!("https://www.douban.com/game/{id}/"),
        _ => format!("https://{}.douban.com/subject/{id}/", kind.section()),
    }
}

pub fn record_table(records: &[Record]) -> Table {
    let mut table = new_table(&[
        "ID",
        "类型",
        "标题",
        "创作者",
        "状态",
        "评分",
        "标签",
        "标记日期",
    ]);
    for r in records {
        table.add_row([
            r.id.clone(),
            r.kind.label().into(),
            r.title.clone(),
            r.creators.join(" / "),
            r.state.status.label(r.kind),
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

pub fn new_table(header: &[&str]) -> Table {
    let mut table = Table::new();
    table
        .load_style(comfy_table::presets::UTF8_HORIZONTAL_ONLY)
        .set_content_arrangement(comfy_table::ContentArrangement::Dynamic)
        .set_header(header);
    table
}

pub fn account(session: &Session) -> Output {
    json!({"user_id": session.user_id, "name": session.name}).into()
}
