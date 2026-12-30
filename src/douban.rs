use crate::error::{Error, Result};
use crate::html::{between, unescape};
use crate::model::{EditState, Record, Status, StatusWord, Work, WorkKind, normalize_comment};
use crate::session::Session;
use crate::tagging::Details;
use serde_json::Value;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Mobile/15E148 Safari/604.1";
const DESKTOP_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
pub const PAGE_SIZE: usize = 50;
pub const SEARCH_PAGE_SIZE: usize = 15;
const WEB_PAGE_SIZE: usize = 15;
/// 移动接口用这个编号要求填验证码。
const CAPTCHA_CODE: i64 = 1078;

/// 测试时把所有请求改发到本机；其他地址一律忽略，以免把登录信息发出去。
pub fn test_server() -> Option<String> {
    std::env::var("DOU_TEST_SERVER")
        .ok()
        .filter(|url| url.starts_with("http://127.0.0.1:"))
}

pub(crate) struct Hosts {
    mobile: String,
    accounts: String,
    pub(crate) www: String,
    book: String,
    movie: String,
    music: String,
    search: String,
    pub(crate) upload: String,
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
            movie: host("movie"),
            music: host("music"),
            search: host("search"),
            upload: host("upload"),
        }
    }

    /// 这类作品的网页所在的站点。
    pub(crate) fn of_kind(&self, kind: WorkKind) -> &str {
        match kind {
            WorkKind::Book => &self.book,
            WorkKind::Movie | WorkKind::Tv => &self.movie,
            WorkKind::Music => &self.music,
            WorkKind::Game => &self.www,
        }
    }
}

pub struct Douban {
    agent: ureq::Agent,
    pub(crate) hosts: Hosts,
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
    /// 读不懂而跳过的记录：ID 和原因。
    pub unreadable: Vec<(String, String)>,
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

    pub(crate) fn session(&self) -> Result<&Session> {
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
                Err(Error::Network(why)) if form.is_none() => {
                    eprintln!("网络出错，再试一次：{why}");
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
        self.pause();
        let agent_name = if mobile { MOBILE_UA } else { DESKTOP_UA };
        let referer = format!("{origin}/");
        let network = |e: ureq::Error| Error::Network(e.to_string());
        let response = match form {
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
        self.read(response)
    }

    /// 与上一次请求隔开一段时间。
    fn pause(&self) {
        if let Some(last) = self.last_request.get() {
            std::thread::sleep(self.interval.saturating_sub(last.elapsed()));
        }
    }

    fn read(&self, mut response: ureq::http::Response<ureq::Body>) -> Result<Reply> {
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
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|e| Error::Network(e.to_string()))?;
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

    pub(crate) fn api(&self, path: &str, form: Option<&[(&str, String)]>) -> Result<Value> {
        let mut url = format!("{}/rexxar/api/v2/{path}", self.hosts.mobile);
        let session = self.session()?;
        // 读取时不带 ck，豆瓣会当成没有登录：不说我关注了谁、赞过什么。
        if let (None, Some(ck)) = (form, &session.ck) {
            url += if path.contains('?') { "&ck=" } else { "?ck=" };
            url += ck;
        }
        let cookie = session.cookie_header();
        let reply = self.send(&url, &self.hosts.mobile, true, Some(&cookie), form)?;
        read_json(&reply)
    }

    /// 网页自己的写入接口。
    pub(crate) fn web_post(&self, path: &str, form: &[(&str, String)]) -> Result<Value> {
        self.post_to(&self.hosts.www, path, form)
    }

    /// 图书、电影等站点各有自己的写入接口。
    pub(crate) fn post_to(&self, host: &str, path: &str, form: &[(&str, String)]) -> Result<Value> {
        let cookie = self.session()?.cookie_header();
        let mut form = form.to_vec();
        form.push(("ck", self.ck()?));
        let url = format!("{host}/{path}");
        read_json(&self.send(&url, host, false, Some(&cookie), Some(&form))?)
    }

    /// 新版编辑器的写入接口：内容是 JSON，ck 放在请求头里。
    pub(crate) fn api_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.pause();
        let (mobile, www) = (&self.hosts.mobile, &self.hosts.www);
        let response = self
            .agent
            .post(format!("{mobile}/rexxar/api/v2/{path}"))
            .header("User-Agent", DESKTOP_UA)
            .header("Referer", format!("{www}/"))
            .header("Origin", www)
            .header("X-CSRF-TOKEN", self.ck()?)
            .header("Cookie", self.session()?.cookie_header())
            .send_json(body)
            .map_err(|e| Error::Network(e.to_string()))?;
        read_json(&self.read(response)?)
    }

    /// 上传一个文件：输入框的名字、图片格式和内容。文件原来的名字不发给豆瓣。
    /// 重复上传只会多出一张没有用到的图片，所以网络出错时可以再试。
    pub(crate) fn post_file(
        &self,
        url: &str,
        origin: &str,
        fields: &[(&str, String)],
        (name, format, bytes): (&str, &str, &[u8]),
    ) -> Result<Value> {
        const BOUNDARY: &str = "----dou-9f3b6c1e7a2d4058";
        let mut body = Vec::new();
        for (field, value) in fields {
            let head = format!("Content-Disposition: form-data; name=\"{field}\"");
            body.extend(format!("--{BOUNDARY}\r\n{head}\r\n\r\n{value}\r\n").bytes());
        }
        let head = format!(
            "Content-Disposition: form-data; name=\"{name}\"; filename=\"image.{format}\"\r\n\
             Content-Type: image/{format}"
        );
        body.extend(format!("--{BOUNDARY}\r\n{head}\r\n\r\n").bytes());
        body.extend(bytes);
        body.extend(format!("\r\n--{BOUNDARY}--\r\n").bytes());
        let cookie = self.session()?.cookie_header();
        let send = || {
            self.pause();
            let response = self
                .agent
                .post(url)
                .config()
                .timeout_global(Some(Duration::from_secs(120)))
                .build()
                .header("User-Agent", DESKTOP_UA)
                .header("Referer", format!("{origin}/"))
                .header("Origin", origin)
                .header("Cookie", &cookie)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={BOUNDARY}"),
                )
                .send(&body[..])
                .map_err(|e| Error::Network(e.to_string()))?;
            self.read(response)
        };
        read_json(&send().or_else(|e| match e {
            Error::Network(_) => send(),
            e => Err(e),
        })?)
    }

    pub(crate) fn api_delete(&self, path: &str) -> Result<()> {
        self.pause();
        let (mobile, ck) = (&self.hosts.mobile, self.ck()?);
        let response = self
            .agent
            .delete(format!("{mobile}/rexxar/api/v2/{path}?ck={ck}"))
            .header("User-Agent", MOBILE_UA)
            .header("Referer", format!("{mobile}/"))
            .header("Origin", mobile)
            .header("Cookie", self.session()?.cookie_header())
            .call()
            .map_err(|e| Error::Network(e.to_string()))?;
        read_json(&self.read(response)?).map(drop)
    }

    /// 网页上“关注”豆列的链接。
    pub(crate) fn follow_doulist(&self, id: &str) -> Result<()> {
        let (www, ck) = (&self.hosts.www, self.ck()?);
        let cookie = self.session()?.cookie_header();
        let url = format!("{www}/doulist/{id}/?collect=yes&ck={ck}");
        accepted(&self.send_once(&url, www, false, Some(&cookie), None)?)
    }

    /// 网页上“删除”之类只提交 ck 的表单。
    pub(crate) fn submit(&self, host: &str, path: &str) -> Result<()> {
        let cookie = self.session()?.cookie_header();
        let form = [("ck", self.ck()?)];
        let url = format!("{host}/{path}");
        accepted(&self.send_once(&url, host, false, Some(&cookie), Some(&form))?)
    }

    /// 登录后看到的桌面网页。
    pub(crate) fn web_page(&self, host: &str, path: &str) -> Result<String> {
        let cookie = self.session()?.cookie_header();
        let url = format!("{host}/{path}");
        let reply = self.send(&url, host, false, Some(&cookie), None)?;
        match reply.status {
            200 => Ok(reply.body),
            403 => Err(Error::Blocked("HTTP 403".into())),
            _ if reply.location.contains("/login") => Err(Error::Auth("登录已失效".into())),
            status => Err(Error::Api {
                status,
                message: "读取网页失败".into(),
            }),
        }
    }

    /// 一个人在一个栏目里某一状态的一页记录，新的在前。自己的包含仅自己可见的。
    pub fn records_of(
        &self,
        user: &str,
        section: &str,
        status: Status,
        start: usize,
    ) -> Result<Page> {
        let page = self.api(
            &format!(
                "user/{user}/interests?type={section}&status={}&start={start}&count={PAGE_SIZE}",
                status.douban_name()
            ),
            None,
        )?;
        let (Some(items), Some(total)) = (page["interests"].as_array(), page["total"].as_u64())
        else {
            return Err(Error::Parse("记录列表缺少 interests 或 total".into()));
        };
        let mut records = Vec::new();
        let mut unreadable = Vec::new();
        for item in items {
            match parse_record(&item["subject"], item) {
                Ok(record) => records.push(record),
                Err(e) => {
                    let id = &item["subject"]["id"];
                    let id = id.as_str().map_or(id.to_string(), str::to_string);
                    unreadable.push((id, e.to_string()));
                }
            }
        }
        Ok(Page {
            records,
            unreadable,
            total: total as usize,
        })
    }

    /// 桌面网页列表中，从 `start` 起一个接口页范围内的作品 ID。
    /// 列表接口会漏掉个别记录（总数却算上），网页列表用来找出它们。
    /// 游戏没有这样的列表，返回空。
    pub fn web_list_ids(&self, section: &str, status: Status, start: usize) -> Result<Vec<String>> {
        let session = self.session()?;
        let host = match section {
            "book" => &self.hosts.book,
            "movie" => &self.hosts.movie,
            "music" => &self.hosts.music,
            _ => return Ok(Vec::new()),
        };
        let name = match status {
            Status::Wish => "wish",
            Status::Doing => "do",
            Status::Done => "collect",
        };
        let mut ids = Vec::new();
        let first = start / WEB_PAGE_SIZE * WEB_PAGE_SIZE;
        for offset in (first..start + PAGE_SIZE).step_by(WEB_PAGE_SIZE) {
            let path = format!(
                "people/{}/{name}?sort=time&start={offset}&mode=grid",
                session.user_id
            );
            ids.extend(list_item_ids(&self.web_page(host, &path)?));
        }
        Ok(ids)
    }

    /// 当前账号对一个作品的记录；`None` 表示没有标记过。
    ///
    /// 不能用作品详情（`book/{id}`）里的 `interest`：网页登录下它总是 null，
    /// 会把已有记录误认成没有标记过。
    pub fn my_record(&self, kind: WorkKind, id: &str) -> Result<(Work, Option<Record>)> {
        let interest = self.raw_interest(kind, id)?;
        if interest["status"] == "unmark" {
            return Ok((self.work(kind, id)?, None));
        }
        let record = parse_record(&interest["subject"], &interest)?;
        if record.id != id {
            return Err(Error::Parse(format!(
                "请求作品 {id}，却返回了 {}",
                record.id
            )));
        }
        Ok((record.work(), Some(record)))
    }

    pub fn raw_interest(&self, kind: WorkKind, id: &str) -> Result<Value> {
        self.api(&format!("{}/{id}/interest", kind.as_str()), None)
    }

    /// 归类用的线索：简介、丛书、译者，以及其他用户常用的标签。
    pub fn details(&self, kind: WorkKind, id: &str) -> Result<Details> {
        let work = self.work(kind, id)?;
        let common = self.api(&format!("{}/{id}/tags", kind.as_str()), None)?;
        Ok(Details {
            subtitle: work.subtitle,
            intro: work.intro,
            series: work.series,
            translators: work.translators,
            common_tags: list(&common["tags"]),
        })
    }

    pub fn work(&self, kind: WorkKind, id: &str) -> Result<Work> {
        let work = self.api(&format!("{}/{id}", kind.as_str()), None)?;
        parse_work(&work)
    }

    /// 只凭 ID 查出类型。
    pub fn kind_of(&self, id: &str) -> Result<WorkKind> {
        let work = self
            .api(&format!("subject/{id}"), None)
            .map_err(|e| match e {
                Error::Api { status: 404, .. } => Error::NotFound(id.into()),
                e => e,
            })?;
        read_kind(&work)
    }

    /// 按标题、作者等搜索一种类型。返回从 `start` 起的一页，以及总数。
    ///
    /// 用的是网页搜索。移动接口 `search/subjects` 查几次就会被拦，而且没有译者。
    pub fn search(&self, kind: WorkKind, query: &str, start: usize) -> Result<(Vec<Work>, usize)> {
        let query = encode(query);
        let (host, url) = match kind {
            // 游戏没有单独的搜索页，只能用全站搜索，结果是一段段 HTML。
            WorkKind::Game => {
                let www = &self.hosts.www;
                (
                    www,
                    format!("{www}/j/search?q={query}&start={start}&cat=3114"),
                )
            }
            _ => {
                let host = &self.hosts.search;
                let (section, category) = match kind {
                    WorkKind::Book => ("book", 1001),
                    WorkKind::Music => ("music", 1003),
                    _ => ("movie", 1002),
                };
                (
                    host,
                    format!(
                        "{host}/{section}/subject_search?search_text={query}&cat={category}&start={start}"
                    ),
                )
            }
        };
        let cookie = self.session()?.cookie_header();
        let reply = self.send(&url, host, false, Some(&cookie), None)?;
        if reply.status == 403 {
            return Err(Error::Blocked("HTTP 403".into()));
        }
        let unexpected = || Error::Parse(format!("搜索（HTTP {}）没有返回结果数据", reply.status));
        // 结果是嵌在网页脚本里的 JSON，后面还有别的代码；游戏的结果直接就是 JSON。
        let data = match kind {
            WorkKind::Game => &reply.body,
            _ => {
                (reply.body.split_once("window.__DATA__ = "))
                    .ok_or_else(unexpected)?
                    .1
            }
        };
        let mut values = serde_json::Deserializer::from_str(data).into_iter::<Value>();
        let page = values.next().and_then(|v| v.ok()).ok_or_else(unexpected)?;
        if let Some(message) = page["error_info"].as_str().filter(|m| !m.is_empty()) {
            return Err(Error::Blocked(message.into()));
        }
        let (Some(items), Some(total)) = (page["items"].as_array(), page["total"].as_u64()) else {
            return Err(unexpected());
        };
        let works = items
            .iter()
            .filter_map(|item| match item {
                Value::String(html) => parse_found_game(html),
                item => parse_found(kind, item),
            })
            .collect();
        Ok((works, total as usize))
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

    pub(crate) fn ck(&self) -> Result<String> {
        let ck = self.session()?.ck.clone();
        ck.ok_or_else(|| Error::Auth("登录信息缺少写入所需的 ck".into()))
    }

    /// 桌面网页的标记表单（HTML），只用于诊断。
    pub fn mark_form(&self, kind: WorkKind, id: &str) -> Result<String> {
        let host = self.hosts.of_kind(kind);
        let url = format!("{host}/j/subject/{id}/interest?interest=collect");
        let cookie = self.session()?.cookie_header();
        let form = read_json(&self.send(&url, host, false, Some(&cookie), None)?)?;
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

/// 图书列表的每一项是 `subject-item`，影视和音乐是 `item`。
fn list_item_ids(html: &str) -> impl Iterator<Item = String> {
    let marker = ["class=\"subject-item", "class=\"item"]
        .into_iter()
        .find(|m| html.contains(m))
        .unwrap_or("class=\"item");
    html.split(marker).skip(1).filter_map(|item| {
        let rest = item.split_once("/subject/")?.1;
        let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
        (!id.is_empty()).then_some(id)
    })
}

/// 网页表单成功时跳转，或返回一个网页。
/// 下载网上的图片，不带登录信息。
pub(crate) fn download(url: &str, limit: usize) -> std::result::Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent.get(url).header("User-Agent", DESKTOP_UA);
    // 豆瓣的图片只给从豆瓣网页来的请求。
    if url.contains(".doubanio.com/") {
        request = request.header("Referer", "https://www.douban.com/");
    }
    let mut response = request.call().map_err(|e| e.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let body = response.body_mut().with_config().limit(limit as u64 + 1);
    body.read_to_vec().map_err(|e| match e {
        ureq::Error::BodyExceedsLimit(_) => format!("超过 {} MB", limit / 1024 / 1024),
        e => e.to_string(),
    })
}

fn accepted(reply: &Reply) -> Result<()> {
    match reply.status {
        _ if reply.location.contains("/login") => Err(Error::Auth("登录已失效".into())),
        200..=399 => Ok(()),
        403 => Err(Error::Blocked("HTTP 403".into())),
        status => Err(Error::Api {
            status,
            message: "豆瓣没有接受".into(),
        }),
    }
}

fn read_json(reply: &Reply) -> Result<Value> {
    if reply.location.contains("/login") || reply.location.contains("accounts.douban.com") {
        return Err(Error::Auth("登录已失效".into()));
    }
    let json: Option<Value> = serde_json::from_str(&reply.body).ok();
    let message = json
        .as_ref()
        .and_then(|v| {
            ["localized_message", "description", "msg", "message", "err"]
                .iter()
                .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
        })
        .unwrap_or_default()
        .to_string();
    let hint = format!(
        "{message} {}",
        json.as_ref().map(|v| text(&v["msg"])).unwrap_or_default()
    );
    let needs_captcha = (json.as_ref()).is_some_and(|v| v["code"] == CAPTCHA_CODE);
    if needs_captcha || hint.contains("captcha") || hint.contains("验证码") {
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

/// 一条搜索结果；作者、出品方等不是作品的条目返回 `None`。
fn parse_found(kind: WorkKind, item: &Value) -> Option<Work> {
    item["url"].as_str().filter(|u| u.contains("/subject/"))?;
    let title = text(&item["title"]);
    let info = text(&item["abstract"]);
    let mut work = Work {
        kind,
        id: item["id"].as_u64()?.to_string(),
        douban_rating: score(&item["rating"]),
        rating_count: item["rating"]["count"].as_u64().unwrap_or_default(),
        ..Work::default()
    };
    match kind {
        WorkKind::Movie | WorkKind::Tv => {
            let labels = item["labels"].as_array();
            let is_tv = labels.is_some_and(|l| l.iter().any(|l| l["text"] == "剧集"));
            work.kind = if is_tv { WorkKind::Tv } else { WorkKind::Movie };
            (work.title, work.pubdate) = split_year(&title);
            // 第二行是导演和演员，没有标明谁是谁；几乎总是导演在最前面。
            let mut people = split(&text(&item["abstract_2"]), " / ").into_iter();
            work.creators = people.next().into_iter().collect();
            work.actors = people.collect();
            work.countries = split(&info, " / ").into_iter().take(1).collect();
        }
        WorkKind::Music => {
            let (name, original) = title.split_once(" / ").unwrap_or((&title, ""));
            (work.title, work.subtitle) = (name.trim().into(), original.trim().into());
            let mut parts = split(&info, " / ").into_iter();
            work.creators = parts.next().map(|p| split(&p, ",")).unwrap_or_default();
            work.pubdate = parts.next().filter(|p| is_date(p)).unwrap_or_default();
        }
        _ => {
            let (name, subtitle) = title.split_once(" : ").unwrap_or((&title, ""));
            (work.title, work.subtitle) = (name.trim().into(), subtitle.trim().into());
            (work.creators, work.publishers, work.pubdate) = split_abstract(&info);
        }
    }
    Some(work)
}

/// 影视标题形如“阿凡达 Avatar‎ (2009)”，年份前有一个看不见的方向符。
fn split_year(title: &str) -> (String, String) {
    let title = title.replace('\u{200e}', "");
    match title
        .trim_end()
        .strip_suffix(')')
        .and_then(|t| t.rsplit_once('('))
    {
        Some((name, year)) if is_date(year) => (name.trim().into(), year.into()),
        _ => (title.trim().into(), String::new()),
    }
}

/// 全站搜索里的一个游戏。
fn parse_found_game(html: &str) -> Option<Work> {
    let between = |start: &str, end: &str| Some(unescape(between(html, start, end)?.trim()));
    let id = html.split_once("sid: ")?.1;
    let id: String = id.chars().take_while(char::is_ascii_digit).collect();
    // “游戏 / 动作 / 冒险 PC / Mac”：类型和平台之间没有可靠的分界，合在一起。
    let info = between("class=\"subject-cast\">", "</span>").unwrap_or_default();
    let info = info.strip_prefix("游戏 / ").unwrap_or(&info);
    let count = between("<span>(", "人评价)").and_then(|n| n.parse().ok());
    Some(Work {
        kind: WorkKind::Game,
        id,
        title: between("title=\"", "\"")?,
        platforms: split(info, " / "),
        douban_rating: between("class=\"rating_nums\">", "<").and_then(|r| r.parse().ok()),
        rating_count: count.unwrap_or_default(),
        ..Work::default()
    })
}

fn split(text: &str, separator: &str) -> Vec<String> {
    let parts = text.split(separator).map(|p| p.trim().to_string());
    parts.filter(|p| !p.is_empty()).collect()
}

fn is_date(text: &str) -> bool {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    digits == 4 && matches!(text[4..].chars().next(), None | Some('-' | '/' | '年'))
}

/// 说明形如“[德] 康德 / 邓晓芒 译 / 人民出版社 / 2017-3 / 69.00”，价格可能没有。
/// 作者和译者没有可靠的区分，一起放在作者里。
fn split_abstract(info: &str) -> (Vec<String>, Vec<String>, String) {
    let mut parts = split(info, " / ");
    let Some(at) = parts.iter().rposition(|p| is_date(p)) else {
        return (parts, Vec::new(), String::new());
    };
    let pubdate = parts[at].clone();
    parts.truncate(at);
    let publishers = parts.pop().into_iter().collect();
    (parts, publishers, pubdate)
}

/// 豆瓣评分；人数不足时豆瓣返回 0。
pub(crate) fn score(rating: &Value) -> Option<f64> {
    rating["value"].as_f64().filter(|v| *v > 0.0)
}

pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub(crate) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_string()
}

pub(crate) fn list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().map(text).filter(|s| !s.is_empty()).collect(),
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

/// 人名、平台等有时是字符串，有时是带 `name` 的对象。
fn names(value: &Value) -> Vec<String> {
    let items = value.as_array().into_iter().flatten();
    items
        .map(|item| match item {
            Value::Object(_) => text(&item["name"]),
            item => text(item),
        })
        .filter(|name| !name.is_empty())
        .collect()
}

fn read_kind(work: &Value) -> Result<WorkKind> {
    let name = text(&work["type"]);
    WorkKind::from_douban(&name).ok_or_else(|| {
        let title = text(&work["title"]);
        Error::Invalid(format!("《{title}》的类型是 {name}，dou 还不支持"))
    })
}

/// 作品详情，或记录里附带的作品信息；后者的字段少一些。
fn parse_work(work: &Value) -> Result<Work> {
    let missing = |name: &str| Error::Parse(format!("作品信息缺少字段 {name}"));
    let id = match &work["id"] {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => return Err(missing("id")),
    };
    // 个别条目没有标题，例如被豆瓣下架的，用 ID 代替，不能因此丢掉用户的记录。
    let title = match text(&work["title"]) {
        title if title.is_empty() => format!("无标题（{id}）"),
        title => title,
    };
    let kind = read_kind(work)?;
    let mut parsed = Work {
        kind,
        id,
        title,
        intro: text(&work["intro"]),
        genres: names(&work["genres"]),
        countries: names(&work["countries"]),
        actors: names(&work["actors"]),
        platforms: names(&work["platforms"]),
        douban_rating: score(&work["rating"]),
        rating_count: work["rating"]["count"].as_u64().unwrap_or_default(),
        ..Work::default()
    };
    match kind {
        WorkKind::Book => {
            parsed.subtitle = list(&work["book_subtitle"]).join(" ");
            parsed.creators = list(&work["author"]);
            parsed.translators = list(&work["translator"]);
            parsed.publishers = list(&work["press"]);
            parsed.pubdate = list(&work["pubdate"]).join(" ");
            parsed.series = text(&work["book_series"]["title"]);
        }
        WorkKind::Movie | WorkKind::Tv => {
            parsed.creators = names(&work["directors"]);
            // 各地的上映日期只取最早的一个，去掉“(中国大陆)”这样的说明。豆瓣不一定按时间列出。
            let released = list(&work["pubdate"]).into_iter();
            let released = released.filter_map(|d| Some(d.split('(').next()?.trim().to_string()));
            let released = released.filter(|d| d.starts_with(|c: char| c.is_ascii_digit()));
            parsed.pubdate = released.min().unwrap_or_else(|| text(&work["year"]));
        }
        WorkKind::Music => {
            parsed.creators = names(&work["singer"]);
            parsed.publishers = list(&work["publisher"]);
            parsed.pubdate = list(&work["pubdate"])
                .into_iter()
                .next()
                .unwrap_or_default();
        }
        WorkKind::Game => {
            parsed.creators = names(&work["developers"]);
            parsed.publishers = names(&work["publishers"]);
            parsed.pubdate = text(&work["release_date"]);
            if parsed.creators.is_empty() {
                parsed.creators.extend(developer_in_card(work, &parsed));
            }
        }
    }
    Ok(parsed)
}

/// 记录列表里的游戏不带开发商字段，只在说明的末尾写着：“…/PC/Steam Deck/Team Cherry/2025-09-04”。
fn developer_in_card(work: &Value, game: &Work) -> Option<String> {
    let card = text(&work["card_subtitle"]);
    let rest = card.strip_suffix(&game.pubdate)?.strip_suffix('/')?;
    let last = rest.rsplit('/').next()?.trim();
    let is_platform = ["PlayStation", "Xbox", "Nintendo"]
        .iter()
        .any(|p| last.starts_with(p))
        || last == "S"
        || game.platforms.iter().chain(&game.genres).any(|p| p == last);
    (!is_platform && !last.is_empty()).then(|| last.to_string())
}

/// 可编辑字段缺失时报错而不是当作空值：把缺失当成空会在写回时抹掉原内容。
fn parse_record(work: &Value, interest: &Value) -> Result<Record> {
    let missing = |name: &str| Error::Parse(format!("记录缺少字段 {name}"));
    let work = parse_work(work)?;
    let status = interest["status"].as_str();
    let status = StatusWord::parse(status.ok_or_else(|| missing("status"))?)?.status;
    let tags = interest["tags"].as_array().ok_or_else(|| missing("tags"))?;
    let rating = match interest.get("rating") {
        None => return Err(missing("rating")),
        Some(rating) => rating["value"]
            .as_f64()
            .map(|v| v.round() as u8)
            .filter(|v| *v > 0),
    };
    Ok(Record {
        kind: work.kind,
        id: work.id,
        title: work.title,
        creators: work.creators,
        publishers: work.publishers,
        pubdate: work.pubdate,
        actors: work.actors,
        genres: work.genres,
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
        done_date: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_results_are_split_into_people_press_and_date() {
        let strings = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (info, people, publishers, date) in [
            (
                "[德] 康德 / 邓晓芒 译 / 人民出版社 / 2017-3 / 69.00",
                strings(&["[德] 康德", "邓晓芒 译"]),
                strings(&["人民出版社"]),
                "2017-3",
            ),
            (
                "馬丁・海德格 / 臺北 : 桂冠圖書 / 1994",
                strings(&["馬丁・海德格"]),
                strings(&["臺北 : 桂冠圖書"]),
                "1994",
            ),
            ("佚名", strings(&["佚名"]), Vec::new(), ""),
        ] {
            assert_eq!(split_abstract(info), (people, publishers, date.to_string()));
        }
        let maker = json!({"id": 1, "url": "https://book.douban.com/producers/1/"});
        assert_eq!(parse_found(WorkKind::Book, &maker), None);
    }

    #[test]
    fn each_kind_of_search_result_is_understood() {
        let film = json!({
            "id": 1652587, "url": "https://movie.douban.com/subject/1652587/",
            "title": "阿凡达 Avatar\u{200e} (2009)", "labels": [{"text": "可播放"}],
            "abstract": "美国 / 动作 / 科幻 / 162分钟",
            "abstract_2": "詹姆斯·卡梅隆 / 萨姆·沃辛顿 / 佐伊·索尔达娜",
        });
        let film = parse_found(WorkKind::Movie, &film).unwrap();
        assert_eq!(
            (film.kind, film.title.as_str()),
            (WorkKind::Movie, "阿凡达 Avatar")
        );
        assert_eq!(film.edition(), "詹姆斯·卡梅隆 / 美国 / 2009");
        let series = json!({
            "id": 1, "url": "https://movie.douban.com/subject/1/", "title": "漫长的季节\u{200e} (2023)",
            "labels": [{"text": "剧集"}], "abstract": "中国大陆", "abstract_2": "辛爽",
        });
        assert_eq!(
            parse_found(WorkKind::Movie, &series).unwrap().kind,
            WorkKind::Tv
        );

        let album = json!({
            "id": 2299596, "url": "https://music.douban.com/subject/2299596/",
            "title": "范特西 / Fantasy", "abstract": "周杰伦,某人 / 2001-09-14 / 专辑 / CD / 流行",
        });
        let album = parse_found(WorkKind::Music, &album).unwrap();
        assert_eq!(
            (album.title.as_str(), album.subtitle.as_str()),
            ("范特西", "Fantasy")
        );
        assert_eq!(
            (album.creators.len(), album.pubdate.as_str()),
            (2, "2001-09-14")
        );

        let game = parse_found_game(
            r#"<a onclick="x(this,{i: '0', sid: 26973112, qcat: '3114'})" title="空洞骑士 &amp; Knight" ><img></a>
               <span class="rating_nums">9.3</span> <span>(19414人评价)</span>
               <span class="subject-cast">游戏 / 动作 / 冒险 PC / Mac</span>"#,
        )
        .unwrap();
        assert_eq!(
            (game.id.as_str(), game.title.as_str()),
            ("26973112", "空洞骑士 & Knight")
        );
        assert_eq!((game.douban_rating, game.rating_count), (Some(9.3), 19414));
        assert_eq!(game.platforms, ["动作", "冒险 PC", "Mac"]);
    }

    #[test]
    fn a_games_developer_is_found_in_its_card() {
        let game = |card: &str| {
            let game = json!({
                "id": "1", "type": "game", "title": "某游戏", "release_date": "2025-09-04",
                "platforms": [{"name": "Steam Deck"}], "card_subtitle": card,
            });
            parse_work(&game).unwrap().creators
        };
        assert_eq!(
            game("别名/动作/PC/Steam Deck/Team Cherry/2025-09-04"),
            ["Team Cherry"]
        );
        assert_eq!(game("别名/动作/PC/Steam Deck/2025-09-04"), [""; 0]);
    }
}
