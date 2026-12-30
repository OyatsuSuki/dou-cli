use crate::error::{Error, Result};
use crate::model::{EditState, Record, Status, WorkKind, normalize_comment};
use crate::session::Session;
use crate::tagging::Details;
use serde_json::Value;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Mobile/15E148 Safari/604.1";
const DESKTOP_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
pub const PAGE_SIZE: usize = 50;
const WEB_PAGE_SIZE: usize = 15;

/// 测试时把所有请求改发到本机；其他地址一律忽略，以免把登录信息发出去。
pub fn test_server() -> Option<String> {
    std::env::var("DOU_TEST_SERVER")
        .ok()
        .filter(|url| url.starts_with("http://127.0.0.1:"))
}

struct Hosts {
    mobile: String,
    accounts: String,
    www: String,
    book: String,
}

impl Hosts {
    fn from_env() -> Self {
        let test = test_server();
        let host = |name: &str| test.clone().unwrap_or(format!("https://{name}.douban.com"));
        Self {
            mobile: host("m"),
            accounts: host("accounts"),
            www: host("www"),
            book: host("book"),
        }
    }
}

pub struct Douban {
    agent: ureq::Agent,
    hosts: Hosts,
    session: Option<Session>,
    interval: Duration,
    last_request: Cell<Option<Instant>>,
}

struct Reply {
    status: u16,
    location: String,
    cookies: BTreeMap<String, String>,
    body: String,
}

/// 一页个人记录。
pub struct Page {
    pub records: Vec<Record>,
    pub total: usize,
}

pub struct QrCode {
    pub code: String,
    pub login_url: String,
    pub image_url: Option<String>,
}

pub enum QrState {
    Waiting,
    Scanned,
    Confirmed(Session),
    Ended(String),
}

impl Douban {
    pub fn new(session: Option<Session>, interval: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into();
        Self {
            agent,
            hosts: Hosts::from_env(),
            session,
            interval,
            last_request: Cell::new(None),
        }
    }

    fn session(&self) -> Result<&Session> {
        self.session
            .as_ref()
            .ok_or_else(|| Error::Auth("还没有登录".into()))
    }

    /// 读取遇到网络错误时再试两次。写入不在这里重试：断网时不知道豆瓣有没有收到。
    fn send(
        &self,
        url: &str,
        origin: &str,
        mobile: bool,
        cookie: Option<&str>,
        form: Option<&[(&str, String)]>,
    ) -> Result<Reply> {
        for wait in [2, 5] {
            match self.send_once(url, origin, mobile, cookie, form) {
                Err(Error::Network(_)) if form.is_none() => {
                    std::thread::sleep(self.interval * wait);
                }
                other => return other,
            }
        }
        self.send_once(url, origin, mobile, cookie, form)
    }

    fn send_once(
        &self,
        url: &str,
        origin: &str,
        mobile: bool,
        cookie: Option<&str>,
        form: Option<&[(&str, String)]>,
    ) -> Result<Reply> {
        if let Some(last) = self.last_request.get() {
            std::thread::sleep(self.interval.saturating_sub(last.elapsed()));
        }
        let agent_name = if mobile { MOBILE_UA } else { DESKTOP_UA };
        let referer = format!("{origin}/");
        let network = |e: ureq::Error| Error::Network(e.to_string());
        let mut response = match form {
            None => {
                let mut request = self
                    .agent
                    .get(url)
                    .header("User-Agent", agent_name)
                    .header("Referer", &referer);
                if let Some(cookie) = cookie {
                    request = request.header("Cookie", cookie);
                }
                request.call().map_err(network)
            }
            Some(form) => {
                let mut request = self
                    .agent
                    .post(url)
                    .header("User-Agent", agent_name)
                    .header("Referer", &referer)
                    .header("Origin", origin);
                if let Some(cookie) = cookie {
                    request = request.header("Cookie", cookie);
                }
                request
                    .send_form(form.iter().map(|(k, v)| (*k, v.as_str())))
                    .map_err(network)
            }
        }?;
        self.last_request.set(Some(Instant::now()));

        let headers = response.headers();
        let location = headers
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let cookies = headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next()?.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
            .filter(|(_, v)| !v.is_empty() && v != "deleted")
            .collect();
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().map_err(network)?;
        if location.contains("sec.douban.com") || status == 429 {
            return Err(Error::Blocked(format!("HTTP {status}")));
        }
        Ok(Reply {
            status,
            location,
            cookies,
            body,
        })
    }

    fn api(&self, path: &str, form: Option<&[(&str, String)]>) -> Result<Value> {
        let url = format!("{}/rexxar/api/v2/{path}", self.hosts.mobile);
        let cookie = self.session()?.cookie_header();
        let reply = self.send(&url, &self.hosts.mobile, true, Some(&cookie), form)?;
        read_json(&reply)
    }

    /// 当前账号某一状态的一页记录，包含仅自己可见的。
    pub fn my_records(&self, kind: WorkKind, status: Status, start: usize) -> Result<Page> {
        let user = &self.session()?.user_id;
        let page = self.api(
            &format!(
                "user/{user}/interests?type={}&status={}&start={start}&count={PAGE_SIZE}",
                kind.as_str(),
                status.douban_name()
            ),
            None,
        )?;
        let (Some(items), Some(total)) = (page["interests"].as_array(), page["total"].as_u64())
        else {
            return Err(Error::Parse("记录列表缺少 interests 或 total".into()));
        };
        let records = items
            .iter()
            .map(|item| parse_record(kind, &item["subject"], item))
            .collect::<Result<_>>()?;
        Ok(Page {
            records,
            total: total as usize,
        })
    }

    /// 桌面网页列表中，从 `start` 起一个接口页范围内的作品 ID。
    /// 列表接口会漏掉个别记录（总数却算上），网页列表用来找出它们。
    pub fn web_list_ids(&self, status: Status, start: usize) -> Result<Vec<String>> {
        let session = self.session()?;
        let book = &self.hosts.book;
        let name = match status {
            Status::Wish => "wish",
            Status::Doing => "do",
            Status::Done => "collect",
        };
        let mut ids = Vec::new();
        let first = start / WEB_PAGE_SIZE * WEB_PAGE_SIZE;
        for offset in (first..start + PAGE_SIZE).step_by(WEB_PAGE_SIZE) {
            let url = format!(
                "{book}/people/{}/{name}?sort=time&start={offset}&mode=grid",
                session.user_id
            );
            let reply = self.send(&url, book, false, Some(&session.cookie_header()), None)?;
            if reply.status != 200 {
                return Err(Error::Api {
                    status: reply.status,
                    message: "读取网页列表失败".into(),
                });
            }
            ids.extend(list_item_ids(&reply.body));
        }
        Ok(ids)
    }

    /// 当前账号对一个作品的记录；`None` 表示没有标记过。返回值同时带上作品标题。
    ///
    /// 不能用作品详情（`book/{id}`）里的 `interest`：网页登录下它总是 null，
    /// 会把已有记录误认成没有标记过。
    pub fn my_record(&self, kind: WorkKind, id: &str) -> Result<(String, Option<Record>)> {
        let interest = self.raw_interest(kind, id)?;
        if interest["status"] == "unmark" {
            let work = self.api(&format!("{}/{id}", kind.as_str()), None)?;
            return Ok((text(&work["title"]), None));
        }
        let record = parse_record(kind, &interest["subject"], &interest)?;
        if record.id != id {
            return Err(Error::Parse(format!(
                "请求作品 {id}，却返回了 {}",
                record.id
            )));
        }
        Ok((record.title.clone(), Some(record)))
    }

    pub fn raw_interest(&self, kind: WorkKind, id: &str) -> Result<Value> {
        let ck = self.ck()?;
        self.api(&format!("{}/{id}/interest?ck={ck}", kind.as_str()), None)
    }

    /// 归类用的线索：简介、丛书、译者，以及其他用户常用的标签。
    pub fn details(&self, kind: WorkKind, id: &str) -> Result<Details> {
        let path = format!("{}/{id}", kind.as_str());
        let work = self.api(&path, None)?;
        let common = self.api(&format!("{path}/tags"), None)?;
        Ok(Details {
            subtitle: list(&work["book_subtitle"]).join(" "),
            intro: text(&work["intro"]),
            series: text(&work["book_series"]["title"]),
            translators: list(&work["translator"]),
            common_tags: list(&common["tags"]),
        })
    }

    /// 参数以豆瓣移动网页自己的标记脚本为准（`talion/js/card/interest.js`）：
    /// 标签用逗号连接，未评分传 0，“想读”不传评分。
    /// 脚本里没有 `is_private`，它是否生效靠写入后的读回核对来发现。
    pub fn write(
        &self,
        kind: WorkKind,
        id: &str,
        state: &EditState,
        broadcast: bool,
    ) -> Result<()> {
        let flag = |on: bool| if on { "1" } else { "0" }.to_string();
        let mut form = vec![
            ("ck", self.ck()?),
            ("comment", state.comment.clone()),
            ("tags", state.tags.join(",")),
            ("is_private", flag(state.private)),
            ("sync_douban", flag(broadcast)),
        ];
        if state.status != Status::Wish {
            form.push(("rating", state.rating.unwrap_or(0).to_string()));
        }
        let path = format!("{}/{id}/{}", kind.as_str(), state.status.douban_name());
        self.api(&path, Some(&form)).map(drop)
    }

    pub fn delete(&self, kind: WorkKind, id: &str) -> Result<()> {
        let form = [
            ("ck", self.ck()?),
            ("subjectId", id.to_string()),
            ("type", kind.as_str().to_string()),
        ];
        let mobile = &self.hosts.mobile;
        let cookie = self.session()?.cookie_header();
        let url = format!("{mobile}/j/interest/remove_interest");
        read_json(&self.send(&url, mobile, true, Some(&cookie), Some(&form))?).map(drop)
    }

    fn ck(&self) -> Result<String> {
        let ck = self.session()?.ck.clone();
        ck.ok_or_else(|| Error::Auth("登录信息缺少写入所需的 ck".into()))
    }

    /// 桌面网页的标记表单（HTML），只用于诊断。
    pub fn mark_form(&self, id: &str) -> Result<String> {
        let url = format!(
            "{}/j/subject/{id}/interest?interest=collect",
            self.hosts.book
        );
        let cookie = self.session()?.cookie_header();
        let reply = self.send(&url, &self.hosts.book, false, Some(&cookie), None)?;
        let form = read_json(&reply)?;
        form["html"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Parse("标记表单里没有 html".into()))
    }

    /// 确认会话有效，并补全 ck 和昵称。
    pub fn verify(&self) -> Result<Session> {
        let mut session = self.session()?.clone();
        let www = &self.hosts.www;
        let reply = self.send(
            &format!("{www}/mine/"),
            www,
            false,
            Some(&session.cookie_header()),
            None,
        )?;
        if !reply.location.contains("/people/") {
            return Err(Error::Auth("豆瓣没有接受这份登录信息".into()));
        }
        if let Some(ck) = reply.cookies.get("ck") {
            session.ck = Some(ck.clone());
        }
        if session.ck.is_none() {
            let mobile = &self.hosts.mobile;
            let reply = self.send(
                &format!("{mobile}/"),
                mobile,
                true,
                Some(&session.cookie_header()),
                None,
            )?;
            session.ck = reply.cookies.get("ck").cloned();
        }
        let user = self.api(&format!("user/{}", session.user_id), None)?;
        session.name = Some(text(&user["name"])).filter(|n| !n.is_empty());
        Ok(session)
    }

    pub fn qr_start(&self) -> Result<QrCode> {
        let accounts = &self.hosts.accounts;
        let url = format!("{accounts}/j/mobile/login/qrlogin_code");
        let reply = self.send(&url, accounts, false, None, Some(&[]))?;
        let payload = &read_json(&reply)?["payload"];
        let (Some(code), Some(login_url)) =
            (payload["code"].as_str(), payload["login_url"].as_str())
        else {
            return Err(Error::Parse("没有拿到登录二维码".into()));
        };
        Ok(QrCode {
            code: code.into(),
            login_url: login_url.into(),
            image_url: payload["img"].as_str().map(str::to_string),
        })
    }

    pub fn qr_poll(&self, code: &str) -> Result<QrState> {
        let accounts = &self.hosts.accounts;
        let url = format!("{accounts}/j/mobile/login/qrlogin_status?code={code}");
        let reply = self.send(&url, accounts, false, None, None)?;
        Ok(
            match read_json(&reply)?["payload"]["login_status"].as_str() {
                Some("login") => QrState::Confirmed(Session::from_cookies(reply.cookies)?),
                Some("scan") => QrState::Scanned,
                Some("invalid" | "expired") => QrState::Ended("二维码已过期".into()),
                Some("cancel") => QrState::Ended("已在手机上取消登录".into()),
                _ => QrState::Waiting,
            },
        )
    }
}

fn list_item_ids(html: &str) -> impl Iterator<Item = String> {
    html.split("class=\"subject-item\"")
        .skip(1)
        .filter_map(|item| {
            let rest = item.split_once("/subject/")?.1;
            let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
            (!id.is_empty()).then_some(id)
        })
}

fn read_json(reply: &Reply) -> Result<Value> {
    if reply.location.contains("/login") || reply.location.contains("accounts.douban.com") {
        return Err(Error::Auth("登录已失效".into()));
    }
    let json: Option<Value> = serde_json::from_str(&reply.body).ok();
    let message = json
        .as_ref()
        .and_then(|v| {
            ["localized_message", "description", "msg", "message"]
                .iter()
                .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
        })
        .unwrap_or_default()
        .to_string();
    let hint = format!(
        "{message} {}",
        json.as_ref().map(|v| text(&v["msg"])).unwrap_or_default()
    );
    if hint.contains("captcha") || hint.contains("验证码") {
        return Err(Error::Blocked(message));
    }
    match reply.status {
        200..=299 => {}
        401 => return Err(Error::Auth(message)),
        _ if hint.contains("need_login")
            || hint.contains("need_permission")
            || hint.contains("access_token") =>
        {
            return Err(Error::Auth(message));
        }
        // 没有 JSON 说明的 403 来自风控网关，不是接口本身。
        403 if json.is_none() => return Err(Error::Blocked("HTTP 403".into())),
        status => return Err(Error::Api { status, message }),
    }
    let json = json.ok_or_else(|| Error::Parse(reply.body.trim().chars().take(120).collect()))?;
    // 网页接口会用 200 返回失败。
    if json["r"].as_i64().is_some_and(|r| r != 0) || json["status"] == "failed" {
        return Err(Error::Api {
            status: reply.status,
            message,
        });
    }
    Ok(json)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_string()
}

fn list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().map(text).filter(|s| !s.is_empty()).collect(),
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

/// 可编辑字段缺失时报错而不是当作空值：把缺失当成空会在写回时抹掉原内容。
fn parse_record(kind: WorkKind, work: &Value, interest: &Value) -> Result<Record> {
    let missing = |name: &str| Error::Parse(format!("记录缺少字段 {name}"));
    let id = match &work["id"] {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => return Err(missing("id")),
    };
    let status = Status::parse(
        interest["status"]
            .as_str()
            .ok_or_else(|| missing("status"))?,
    )?;
    let tags = interest["tags"].as_array().ok_or_else(|| missing("tags"))?;
    let rating = match interest.get("rating") {
        None => return Err(missing("rating")),
        Some(rating) => rating["value"]
            .as_f64()
            .map(|v| v.round() as u8)
            .filter(|v| *v > 0),
    };
    Ok(Record {
        kind,
        id,
        title: text(&work["title"]),
        authors: list(&work["author"]),
        press: list(&work["press"]),
        pubdate: list(&work["pubdate"]).join(" "),
        state: EditState {
            status,
            rating,
            comment: normalize_comment(
                interest["comment"]
                    .as_str()
                    .ok_or_else(|| missing("comment"))?,
            ),
            tags: tags.iter().map(text).filter(|t| !t.is_empty()).collect(),
            private: interest["is_private"]
                .as_bool()
                .ok_or_else(|| missing("is_private"))?,
        },
        marked_at: Some(text(&interest["create_time"])).filter(|t| !t.is_empty()),
        read_date: None,
    })
}
