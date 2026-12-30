//! 用本机的模拟豆瓣运行真正的 dou 程序，检查用户能观察到的结果。

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Site {
    works: BTreeMap<String, Value>,
    /// 收到的写入请求：路径和表单。
    posts: Vec<(String, BTreeMap<String, String>)>,
    /// 写入成功多少次后开始限流。
    block_after: Option<usize>,
    /// 模拟豆瓣忽略“仅自己可见”。
    ignore_private: bool,
    /// 列表接口隐藏最后一条，但总数不变。
    hide_last: bool,
    /// 网页列表也看不到任何书。
    web_list_empty: bool,
    login_polls: usize,
    /// 接下来几次请求的回应损坏，客户端读不到结果。
    drop_replies: Vec<Fault>,
    /// 读取这个作品时被要求验证。
    blocked_work: Option<&'static str>,
    /// 还能搜索多少次；用完后提示太频繁。
    searches_left: Option<usize>,
    /// 等待之后恢复的次数。
    searches_after_waiting: Option<usize>,
    /// 文章：种类（topic、note、review、status）、路径里的 ID 和内容。
    articles: Vec<(&'static str, &'static str, Value)>,
    /// 综合搜索还能用多少次。
    mixed_left: Option<usize>,
    /// 读过哪些文章的全文。
    articles_read: Vec<String>,
    doulists: Vec<FakeDoulist>,
    /// 小组页面上的三个列表（publish、reply、likes）里各有哪些帖子。
    my_topics: BTreeMap<&'static str, Vec<&'static str>>,
    /// 首页动态，新的在前，每页两条。
    feed: Vec<String>,
    notices_read: bool,
    /// 关注、加入或赞过的：接口里的路径，例如 user/77、note/20。
    on: BTreeSet<String>,
    /// 申请过加入的小组和理由。
    requests: BTreeMap<String, String>,
    /// 接受赞和关注，却不生效。
    ignores_actions: bool,
    /// 用户的回复：ID、内容和回复的是哪一条。
    replies: Vec<(String, String, Option<String>)>,
    /// 用户发出的豆邮。
    mails: Vec<String>,
    /// 用户发表的内容和草稿：接口里的路径，例如 group/topic/700，和提交的各项。
    published: Vec<(String, BTreeMap<String, String>)>,
    /// 读过几页粉丝。
    follower_pages: usize,
    /// GitHub 上的最新版本：版本号、程序内容、校验文件。
    release: Option<(&'static str, String, String)>,
}

struct FakeDoulist {
    id: String,
    name: String,
    own: bool,
    private: bool,
    about: String,
    /// 内容的编号、ID 和附言。编号为空表示已被删除。
    items: Vec<(String, String, String)>,
}

const COPY: &str = if cfg!(windows) { "copy.exe" } else { "copy" };

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Read,
    /// 写入没有送达。
    LostWrite,
    /// 写入已生效，只是回应丢了。
    SilentWrite,
}

struct World {
    home: tempfile::TempDir,
    url: String,
    site: Arc<Mutex<Site>>,
}

fn interest(status: &str, comment: &str, tags: &[&str], date: &str) -> Value {
    json!({
        "status": status, "rating": null, "comment": comment, "tags": tags,
        "is_private": false, "create_time": format!("{date} 08:00:00"),
    })
}

fn work(id: &str, title: &str, interest: Value) -> (String, Value) {
    let work = json!({
        "id": id, "type": "book", "title": title, "author": ["某作者"], "press": ["某出版社"],
        "pubdate": ["2010-1"], "interest": interest,
    });
    (id.to_string(), work)
}

impl World {
    /// 三本想读、一本读过，并已登录和同步。
    fn new() -> Self {
        let world = Self::logged_out();
        std::fs::write(
            world.path("session.json"),
            json!({"dbcl2": "42:secret", "ck": "CK", "bid": null, "user_id": "42", "name": "测试"})
                .to_string(),
        )
        .unwrap();
        world.ok(&["sync"]);
        world
    }

    fn logged_out() -> Self {
        let site = Arc::new(Mutex::new(Site {
            works: BTreeMap::from([
                work(
                    "1",
                    "国富论",
                    interest("mark", "", &["经济", "历史"], "2012-03-04"),
                ),
                work("2", "三体", interest("mark", "朋友推荐", &[], "2015-06-07")),
                work("3", "没读的书", interest("mark", "", &[], "2020-01-02")),
                work("4", "活着", interest("done", "好", &["小说"], "2019-01-01")),
                work("9", "没标记过的书", Value::Null),
            ]),
            ..Site::default()
        }));
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr());
        let shared = site.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                serve(request, &shared);
            }
        });
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            "request_interval_ms = \"0\"\nauto_update = \"off\"\nnew_tags = \"allow\"\n",
        )
        .unwrap();
        World { home, url, site }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn run_with_input(&self, args: &[&str], input: &str) -> (i32, Value) {
        use std::io::Write;
        use std::process::Stdio;
        // 更新测试会替换程序，所以运行的是它自己的副本。
        let copy = self.path(COPY);
        let program = if copy.exists() {
            copy
        } else {
            env!("CARGO_BIN_EXE_dou").into()
        };
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(self.home.path())
            .env("DOU_HOME", self.home.path())
            .env("DOU_TEST_SERVER", &self.url)
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // 刚复制好的程序，可能还被别的测试正要启动的子进程占着。
        let mut child = loop {
            match command.spawn() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                child => break child.unwrap(),
            }
        };
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let value = serde_json::from_str(&stdout).unwrap_or_else(|_| {
            panic!(
                "不是 JSON：{stdout}\n{}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        (out.status.code().unwrap(), value)
    }

    fn run(&self, args: &[&str]) -> (i32, Value) {
        self.run_with_input(args, "")
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, value) = self.run(args);
        assert_eq!(code, 0, "{args:?} → {value:#}");
        value["data"].clone()
    }

    fn fails(&self, args: &[&str], code: i32, error: &str) -> String {
        let (actual, value) = self.run(args);
        assert_eq!(
            (actual, value["error"]["code"].as_str()),
            (code, Some(error)),
            "{args:?} → {value:#}"
        );
        value["error"]["message"].as_str().unwrap().to_string()
    }

    fn live(&self, id: &str) -> Value {
        self.site.lock().unwrap().works[id]["interest"].clone()
    }

    fn posts(&self) -> Vec<(String, BTreeMap<String, String>)> {
        self.site.lock().unwrap().posts.clone()
    }

    fn plan(&self, text: &str) {
        std::fs::write(self.path("plan.csv"), text).unwrap();
    }
}

fn break_reply(request: tiny_http::Request) {
    use std::io::Write;
    let mut reply = request.into_writer();
    let _ = reply.write_all(b"broken\r\n\r\n");
    let _ = reply.flush();
}

fn serve(mut request: tiny_http::Request, site: &Mutex<Site>) {
    let mut body = Vec::new();
    request.as_reader().read_to_end(&mut body).unwrap();
    // 上传的图片不是文字。
    let body = String::from_utf8_lossy(&body);
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let logged_in = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("Cookie") && h.value.as_str().contains("dbcl2=\"42:secret\""));
    let header = |name: &'static str| {
        let found = request.headers().iter().find(|h| h.field.equiv(name));
        found.map(|h| h.value.to_string())
    };
    let query = parse_form(query);
    let is_delete = *request.method() == tiny_http::Method::Delete;
    let form = match serde_json::from_str::<BTreeMap<String, Value>>(&body) {
        // 新版编辑器发 JSON，ck 在请求头里。
        Ok(json) => {
            let text = |v: Value| v.as_str().map_or(v.to_string(), str::to_string);
            let form = json.into_iter().map(|(k, v)| (k, text(v)));
            form.chain(header("X-CSRF-TOKEN").map(|ck| ("ck".into(), ck)))
                .collect()
        }
        Err(_) if is_delete => query.clone(),
        Err(_) if body.starts_with("------dou") => parse_multipart(&body),
        Err(_) => parse_form(&body),
    };
    let is_post = is_delete || *request.method() == tiny_http::Method::Post;
    let dropped = {
        let mut site = site.lock().unwrap();
        let next = site.drop_replies.first().copied();
        let next = next.filter(|fault| is_post == (*fault != Fault::Read));
        if next.is_some() {
            site.drop_replies.remove(0);
        }
        next
    };
    if matches!(dropped, Some(Fault::Read | Fault::LostWrite)) {
        break_reply(request);
        return;
    }
    let (status, value, header) = respond(
        &mut site.lock().unwrap(),
        path,
        &query,
        form,
        is_post,
        logged_in,
    );
    if dropped.is_some() {
        break_reply(request);
        return;
    }
    let mut response = tiny_http::Response::from_string(match value {
        Value::String(html) => html,
        json => json.to_string(),
    })
    .with_status_code(status);
    if let Some((name, value)) = header {
        response.add_header(tiny_http::Header::from_bytes(name, value).unwrap());
    }
    let _ = request.respond(response);
}

type Reply = (u16, Value, Option<(&'static str, String)>);

fn respond(
    site: &mut Site,
    path: &str,
    query: &BTreeMap<String, String>,
    form: BTreeMap<String, String>,
    is_post: bool,
    logged_in: bool,
) -> Reply {
    if let Some(rest) = path.strip_prefix("/OyatsuSuki/dou-cli/releases/") {
        let (version, program, sums) = site.release.clone().unwrap();
        if rest == "latest" {
            let page = format!("https://github.com/OyatsuSuki/dou-cli/releases/tag/v{version}");
            return (302, json!({}), Some(("Location", page)));
        }
        let name = rest.strip_prefix(&format!("download/v{version}/")).unwrap();
        let content = if name == "SHA256SUMS" { sums } else { program };
        return (200, Value::String(content), None);
    }
    if path == "/j/mobile/login/qrlogin_code" {
        let payload = json!({"code": "QR", "login_url": "https://example.invalid/qr", "img": "https://example.invalid/qr.png"});
        return (200, json!({"status": "success", "payload": payload}), None);
    }
    if path == "/j/mobile/login/qrlogin_status" {
        site.login_polls += 1;
        return match site.login_polls {
            1 => (
                200,
                json!({"status": "success", "payload": {"login_status": "scan"}}),
                None,
            ),
            _ => (
                200,
                json!({"status": "success", "payload": {"login_status": "login"}}),
                Some((
                    "Set-Cookie",
                    "dbcl2=\"42:secret\"; path=/; domain=.douban.com; httponly".into(),
                )),
            ),
        };
    }
    if path == "/pic.gif" {
        assert!(!logged_in, "下载图片时不带登录信息");
        return (200, json!("GIF89a"), None);
    }
    if !logged_in {
        return (
            302,
            json!({}),
            Some((
                "Location",
                "https://accounts.douban.com/passport/login".into(),
            )),
        );
    }
    if path == "/mine/" {
        return (
            302,
            json!({}),
            Some(("Location", "https://www.douban.com/people/42/".into())),
        );
    }
    if path == "/" && !query.contains_key("p") {
        return (200, json!({}), Some(("Set-Cookie", "ck=CK; path=/".into())));
    }
    if is_post {
        let written = site.posts.len();
        if site.block_after.is_some_and(|n| written >= n) {
            return (
                302,
                json!({}),
                Some(("Location", "https://sec.douban.com/c".into())),
            );
        }
        assert_eq!(form["ck"], "CK");
        site.posts.push((path.to_string(), form.clone()));
        if path == "/j/interest/remove_interest" {
            let work = site.works.get_mut(&form["subjectId"]).unwrap();
            assert_eq!(form["type"], work["type"].as_str().unwrap());
            work["interest"] = Value::Null;
            return (200, json!({"r": 0, "html": ""}), None);
        }
        if let Some(reply) = publish(site, path, &form) {
            return reply;
        }
        if let Some(reply) = change_standing(site, path, &form) {
            return reply;
        }
        if let Some(rest) = path.strip_prefix("/j/doulist/") {
            return (200, change_doulist(site, rest, &form), None);
        }
        let parts: Vec<&str> = path
            .trim_start_matches("/rexxar/api/v2/")
            .split('/')
            .collect();
        let ignore_private = site.ignore_private;
        let work = site.works.get_mut(parts[1]).unwrap();
        assert_eq!(work["type"], parts[0], "类型不对时豆瓣不会接受");
        let record = &mut work["interest"];
        let old = record["status"].clone();
        // 状态变化时，标记日期变成今天。
        let date = if old == parts[2] {
            record["create_time"].clone()
        } else {
            json!("2026-12-30 09:00:00")
        };
        let rating: u8 = form.get("rating").map_or(0, |r| r.parse().unwrap());
        *record = json!({
            "status": parts[2],
            "rating": if rating == 0 { Value::Null } else { json!({"value": rating, "max": 5}) },
            "comment": form["comment"],
            "tags": form["tags"].split(',').filter(|t| !t.is_empty()).collect::<Vec<_>>(),
            "is_private": form["is_private"] == "1" && !ignore_private,
            "create_time": date,
        });
        return (200, record.clone(), None);
    }
    if let Some(reply) = respond_edit_page(site, path) {
        return reply;
    }
    if path == "/topic/create" {
        let page = "var o = {upload_auth_token: 'TOKEN'}";
        return (200, json!(page), None);
    }
    if path == "/subject/4/new_review" {
        let page = "[{name: 'upload_auth_token', value: 'TOKEN'}]";
        return (200, json!(page), None);
    }
    if let Some(reply) = respond_published(site, path) {
        return reply;
    }
    if let Some(reply) = respond_standing(site, path, query) {
        return reply;
    }
    if let Some(reply) = respond_doulists(site, path, query) {
        return reply;
    }
    if let Some(reply) = respond_community(site, path, query) {
        return reply;
    }
    if let Some(reply) = respond_lists(site, path, query) {
        return reply;
    }
    if let Some(name) = path.strip_prefix("/people/42/") {
        let status = match name {
            "wish" => "mark",
            "do" => "doing",
            _ => "done",
        };
        let start: usize = query["start"].parse().unwrap();
        let html: String = site
            .works
            .iter()
            .filter(|(_, w)| !site.web_list_empty && w["interest"]["status"] == status)
            .filter(|(_, w)| w["type"] == "book")
            .skip(start)
            .take(15)
            .map(|(id, _)| {
                format!("<li class=\"subject-item\"><a href=\"https://book.douban.com/subject/{id}/\"></a></li>")
            })
            .collect();
        return (200, Value::String(html), None);
    }
    if path == "/rexxar/api/v2/user/42" {
        return (200, json!({"id": "42", "name": "测试"}), None);
    }
    if path == "/rexxar/api/v2/user/42/interests" {
        let start: usize = query["start"].parse().unwrap();
        let count: usize = query["count"].parse().unwrap();
        let mut items: Vec<Value> = site
            .works
            .values()
            .filter(|w| w["interest"]["status"] == query["status"].as_str())
            .filter(|w| match query["type"].as_str() {
                "movie" => w["type"] == "movie" || w["type"] == "tv",
                section => w["type"] == section,
            })
            .map(|w| {
                let mut item = w["interest"].clone();
                item["subject"] = w.clone();
                item
            })
            .collect();
        let total = items.len();
        if site.hide_last {
            items.pop();
        }
        let page: Vec<_> = items.into_iter().skip(start).take(count).collect();
        return (
            200,
            json!({"total": total, "start": start, "count": count, "interests": page}),
            None,
        );
    }
    if path == "/movie/subject_search" {
        let found: Vec<Value> = (site.works.iter())
            .filter(|(_, w)| w["type"] == "movie" || w["type"] == "tv")
            .filter(|(_, w)| w["title"].to_string().contains(&query["search_text"]))
            .map(|(id, w)| {
                let labels = if w["type"] == "tv" { json!([{"text": "剧集"}]) } else { json!([]) };
                json!({
                    "url": format!("https://movie.douban.com/subject/{id}/"),
                    "id": id.parse::<u64>().unwrap(), "labels": labels,
                    "title": format!("{} Original Title\u{200e} (2010)", w["title"].as_str().unwrap()),
                    "abstract": "美国 / 科幻 / 162分钟", "abstract_2": "某导演 / 某演员",
                })
            })
            .collect();
        let page = json!({"total": found.len(), "error_info": "", "items": found});
        return (
            200,
            Value::String(format!("window.__DATA__ = {page};")),
            None,
        );
    }
    if path == "/book/subject_search" {
        let mut blocked = "";
        if let Some(left) = &mut site.searches_left {
            if *left == 0 {
                blocked = "搜索访问太频繁。";
                if let Some(more) = site.searches_after_waiting.take() {
                    *left = more;
                }
            } else {
                *left -= 1;
            }
        }
        let found: Vec<Value> = site
            .works
            .values()
            .filter(|w| w["type"] == "book")
            .filter(|w| {
                let text = format!("{}{}{}", w["title"], w["author"], w["isbn"]);
                let mut words = query["search_text"].split_whitespace();
                blocked.is_empty() && words.all(|word| text.contains(word))
            })
            .map(|w| {
                let people = [&w["author"][0], &w["translator"][0]];
                let people: Vec<_> = people.iter().filter_map(|p| p.as_str()).collect();
                let press = w["press"][0].as_str().unwrap();
                json!({
                    "tpl_name": "search_subject",
                    "url": format!("https://book.douban.com/subject/{}/", w["id"].as_str().unwrap()),
                    "id": w["id"].as_str().unwrap().parse::<u64>().unwrap(),
                    "title": w["title"], "rating": {"value": 9.1, "count": 10},
                    "abstract": format!("{} / {press} / 2010-1 / 20.00元", people.join(" / ")),
                })
            })
            .collect();
        let more = json!({"tpl_name": "search_more", "urls": []});
        let page = json!({
            "total": found.len(), "error_info": blocked,
            "items": std::iter::once(more).chain(found).collect::<Vec<_>>(),
        });
        let html = format!("<script>window.__DATA__ = {page};\nwindow.x = {{}};</script>");
        return (200, Value::String(html), None);
    }
    if let Some(rest) = path.strip_prefix("/rexxar/api/v2/") {
        let (kind, rest) = rest.split_once('/').unwrap();
        if site.blocked_work.is_some_and(|id| rest == id) {
            let page = "https://sec.douban.com/c".into();
            return (302, json!({}), Some(("Location", page)));
        }
        if let Some(work) = rest.strip_suffix("/tags").and_then(|id| site.works.get(id)) {
            let tags = work.get("common_tags").cloned().unwrap_or(json!([]));
            return (200, json!({"tags": tags}), None);
        }
        let (id, wants_interest) = match rest.strip_suffix("/interest") {
            Some(id) => (id, true),
            None => (rest, false),
        };
        if let Some(work) = site.works.get(id)
            && (kind == "subject" || work["type"] == kind)
        {
            // 与真实豆瓣一致：作品详情里的 interest 总是 null，个人记录要单独读取。
            let mut detail = work.clone();
            detail["interest"] = Value::Null;
            if !wants_interest {
                return (200, detail, None);
            }
            if query.get("ck").map(String::as_str) != Some("CK") {
                let error = json!({"msg": "need_permission", "code": 1000});
                return (403, error, None);
            }
            let mut interest = work["interest"].clone();
            if interest.is_null() {
                return (200, json!({"status": "unmark", "popular_tags": []}), None);
            }
            interest["subject"] = detail;
            return (200, interest, None);
        }
    }
    (
        404,
        json!({"msg": "not_found", "code": 404, "localized_message": "要访问的内容不存在"}),
        None,
    )
}

/// 发表、存草稿、转发和删除。地址不认识时返回 `None`。
fn publish(site: &mut Site, path: &str, form: &BTreeMap<String, String>) -> Option<Reply> {
    let id = (700 + site.posts.len()).to_string();
    let path = path.strip_prefix("/rexxar/api/v2/").unwrap_or(&path[1..]);
    let ok = |value: Value| Some((200, value, None));
    let mut add = |section: &str| {
        site.published
            .push((format!("{section}/{id}"), form.clone()));
    };
    match path.split('/').collect::<Vec<_>>()[..] {
        ["j", "group", "topic", "add_photo"] | ["j", "review", "upload_image"] => {
            assert_eq!(form["upload_auth_token"], "TOKEN");
            let bytes = form.get("image_file").unwrap_or_else(|| &form["picfile"]);
            if bytes.contains("太花") {
                return ok(json!({"r": 1, "err": "图片不合适"}));
            }
            let url = format!("https://img1.doubanio.com/view/x/l/public/p{id}.webp");
            ok(json!({"r": 0, "photo": {"id": id, "url": url, "width": 8, "height": 6}}))
        }
        ["topic", "post"] if form["content"].contains("验证") => Some((
            403,
            json!({"code": 1078, "msg": "need_tencent", "localized_message": "请完成验证"}),
            None,
        )),
        ["topic", "post"] => {
            add("group/topic");
            ok(json!({"id": id, "url": format!("https://www.douban.com/topic/{id}/?_spm_id=TkVX")}))
        }
        ["dwarf", "drafts"] => {
            add("dwarf");
            ok(json!({"id": id.parse::<u64>().unwrap()}))
        }
        ["j", "review", "create"] if form["review[title]"].contains("不行") => {
            ok(json!({"errors": {"text": "内容不合适"}}))
        }
        ["j", "review", "create"] => {
            add("review");
            ok(json!({"errors": null, "url": format!("https://book.douban.com/review/{id}/")}))
        }
        [.., "reshare"] => {
            add("status");
            ok(json!({"id": id}))
        }
        // 修改：没有提交的项会丢掉，和真实豆瓣一样。
        ["group", "topic", id, "post"] => {
            assert_eq!(form["id"], id);
            rewrite(site, &format!("group/topic/{id}"), form.clone())
        }
        ["j", "review", id, "update"] => {
            let title = form["review[title]"].clone();
            let content = form["review[text]"].clone();
            let mut form = form.clone();
            form.extend([("title".into(), title), ("content".into(), content)]);
            rewrite(site, &format!("review/{id}"), form)
        }
        ["j", "note", "settings"] => {
            let path = format!("note/{}", form["note_id"]);
            let old = site.published.iter().find(|p| p.0 == path).unwrap();
            let mut new = old.1.clone();
            new.insert("accessible".into(), form["note_privacy"].clone());
            rewrite(site, &path, new)
        }
        ["j", "note", "publish"] => {
            assert_eq!(form["action"], "edit");
            let mut new = form.clone();
            for (to, from) in [
                ("title", "note_title"),
                ("content", "note_text"),
                ("accessible", "note_privacy"),
            ] {
                new.insert(to.into(), form[from].clone());
            }
            rewrite(site, &format!("note/{}", form["note_id"]), new)
        }
        ["doulist", id, action] => {
            let at = site.doulists.iter().position(|d| d.id == id).unwrap();
            assert!(site.doulists[at].own);
            if action == "remove" {
                site.doulists.remove(at);
                return ok(json!({}));
            }
            let list = &mut site.doulists[at];
            assert_eq!(form["dl_tags"], "读书", "原来的分类要保留");
            list.name = form["dl_title"].clone();
            list.about = form["dl_about"].clone();
            list.private = form["dl_private"] == "true";
            ok(json!({"r": 0, "data": "https://www.douban.com/doulist/"}))
        }
        ["dwarf", id] | ["group", "topic", id, "delete"] | ["review" | "note", id, "remove"] => {
            let suffix = format!("/{id}");
            site.published.retain(|p| !p.0.ends_with(&suffix));
            ok(json!({"r": 0}))
        }
        ["j", "status", "delete"] => {
            let suffix = format!("/{}", form["sid"]);
            site.published.retain(|p| !p.0.ends_with(&suffix));
            ok(json!({"r": 0}))
        }
        _ => None,
    }
}

fn rewrite(site: &mut Site, path: &str, form: BTreeMap<String, String>) -> Option<Reply> {
    let old = site.published.iter_mut().find(|p| p.0 == path).unwrap();
    if !site.ignores_actions {
        old.1 = form;
    }
    Some((200, json!({"r": 0, "errors": null}), None))
}

/// 自己的文章和豆列的编辑页。
fn respond_edit_page(site: &Site, path: &str) -> Option<Reply> {
    let path = path.strip_prefix('/')?.strip_suffix("/edit")?;
    let escape = |text: &str| text.replace('&', "&amp;").replace('"', "&#34;");
    let input = |(name, value): (&str, &str)| {
        format!(
            "<input type=\"hidden\" name=\"{name}\" value=\"{}\">",
            escape(value)
        )
    };
    if let Some(id) = path.strip_prefix("doulist/") {
        let list = site.doulists.iter().find(|d| d.id == id && d.own)?;
        let checked = |on: bool| if on { "checked" } else { "" };
        let page = format!(
            "<form id=\"doulist-form\">{}<textarea name=\"dl_about\" rows=\"5\">{}</textarea>\
             <input value=\"读书\" checked name=\"dl_tags\" /><input value=\"电影\" name=\"dl_tags\" />\
             <input type=\"radio\" name=\"dl_private\" value=\"false\" {}>\
             <input type=\"radio\" name=\"dl_private\" value=\"true\" {}></form>",
            input(("dl_title", &list.name)),
            escape(&list.about),
            checked(!list.private),
            checked(list.private),
        );
        return Some((200, Value::String(page), None));
    }
    // 新版日记和广播的网址是 /topic/。
    let key = match path.strip_prefix("topic/") {
        Some(id) => format!("group/topic/{id}"),
        None => path.to_string(),
    };
    let (_, form) = site.published.iter().find(|p| p.0 == key)?;
    let get = |name: &str| form.get(name).map_or("", String::as_str);
    let id = key.rsplit('/').next().unwrap();
    let form = |name: &str, inputs: &[(&str, &str)]| {
        let inputs: String = inputs.iter().copied().map(input).collect();
        format!("<form id=\"{name}\"><input name=\"ck\" value=\"CK\">{inputs}</form>")
    };
    let page = if key.starts_with("note/") {
        form(
            "note-editor-form",
            &[
                ("note_id", id),
                ("note_title", get("title")),
                ("note_text", get("content")),
                ("note_privacy", get("accessible")),
                ("author_tags", "哲学"),
                ("cannot_reply", "1"),
                ("is_original", "0"),
            ],
        )
    } else if key.starts_with("review/") {
        form(
            "review-editor-form",
            &[
                ("review[subject_id]", "4"),
                ("review[title]", get("review[title]")),
                ("review[text]", get("review[text]")),
                ("review[rating]", get("review[rating]")),
                ("review[spoiler]", "1"),
            ],
        )
    } else {
        let topic = json!({
            "id": id, "title": get("title"), "text": get("content"), "subtype": get("subtype"),
            "accessible": if get("accessible").is_empty() { "public" } else { get("accessible") },
            "reply_limit": "A", "is_original": false, "explanation_types": [],
            "topic_tag_ids": [7], "interest_tags": [{"name": "哲学"}, {"name": "读书"}],
            "video_info": null,
        });
        let photos: Vec<Value> = (get("image_ids").split(','))
            .filter_map(|image| image.split_once('_'))
            .map(|(at, id)| json!({"id": id, "seq_id": at}))
            .collect();
        let photos = json!(photos);
        format!(
            "<script>var __INIT_STATE__ = {{}}\n__INIT_STATE__.topic = {topic}\n\
             __INIT_STATE__.topic.photos = {photos}\n</script>"
        )
    };
    Some((200, Value::String(page), None))
}

/// 读回自己发表的内容。
fn respond_published(site: &Site, path: &str) -> Option<Reply> {
    let path = path.strip_prefix("/rexxar/api/v2/")?;
    let (_, form) = site.published.iter().find(|p| p.0 == path)?;
    let get = |name: &str| form.get(name).cloned().unwrap_or_default();
    let is_private = get("accessible") == "private" && !site.ignore_private;
    let id = path.rsplit('/').next().unwrap();
    let value = json!({
        "id": id, "title": get("title"), "is_private": is_private, "subtype": get("subtype"),
        "url": format!("https://www.douban.com/{path}/"), "subject": {"type": "book"},
        "author": {"id": "42", "name": "测试"}, "comments_count": 3,
        "content": format!("<p>{}</p>", block_texts(&get("content"))),
        "draft_props": get("draft_props"),
    });
    Some((200, value, None))
}

fn block_texts(content: &str) -> String {
    let content: Value = serde_json::from_str(content).unwrap_or_default();
    let blocks = content["blocks"].as_array().into_iter().flatten();
    blocks.map(|b| b["text"].as_str().unwrap()).collect()
}

/// 关注、赞、回复和豆邮。地址不认识时返回 `None`。
fn change_standing(site: &mut Site, path: &str, form: &BTreeMap<String, String>) -> Option<Reply> {
    let ok = Some((200, json!({"r": 0, "result": true}), None));
    let mut turn = |key: String, on: bool| {
        if site.ignores_actions {
        } else if on {
            site.on.insert(key);
        } else {
            site.on.remove(&key);
        }
    };
    let get = |name: &str| form.get(name).cloned().unwrap_or_default();
    match path {
        "/j/contact/addcontact" => turn(format!("user/{}", get("people")), true),
        "/j/contact/removecontact" => turn(format!("user/{}", get("people")), false),
        "/j/doulist/decollect" => turn(format!("doulist/{}", get("dl_id")), false),
        "/j/comment/1/vote" => turn("vote/1".into(), true),
        "/j/doumail/send" => {
            assert_eq!(form["to"], "77");
            if form["m_text"].contains("广告") {
                return Some((200, json!({"error": "内容不合适"}), None));
            }
            site.mails.push(form["m_text"].clone());
        }
        _ => {
            let rest = path.strip_prefix("/rexxar/api/v2/")?;
            let (key, action) = rest.rsplit_once('/')?;
            match action {
                "react" => turn(key.into(), form["reaction_type"] == "1"),
                "join" if form["type"] == "request_join" => {
                    site.requests.insert(key.into(), get("reason"));
                }
                "join" => turn(key.into(), form["type"] == "join"),
                "create_comment" => {
                    let id = (900 + site.replies.len()).to_string();
                    let to = form.get("ref_cid").cloned();
                    site.replies.push((id.clone(), form["text"].clone(), to));
                    return Some((200, json!({"id": id}), None));
                }
                "delete_comment" => site.replies.retain(|r| r.0 != form["comment_id"]),
                _ => return None,
            }
        }
    }
    ok
}

/// 我和人、小组、豆列、回复的关系。不带 ck 读取时，豆瓣当作没有登录。
fn respond_standing(
    site: &mut Site,
    path: &str,
    query: &BTreeMap<String, String>,
) -> Option<Reply> {
    let json = |value: Value| Some((200, value, None));
    if let Some(id) = path.strip_prefix("/doulist/")
        && query.get("collect").is_some_and(|c| c == "yes")
    {
        assert_eq!(query["ck"], "CK");
        site.on
            .insert(format!("doulist/{}", id.trim_end_matches('/')));
        return Some((
            302,
            json!({}),
            Some(("Location", "https://www.douban.com/doulist/".into())),
        ));
    }
    let rest = path.strip_prefix("/rexxar/api/v2/")?;
    let is_known = query.get("ck").is_some_and(|ck| ck == "CK");
    let is_on = |key: &str| is_known && site.on.contains(key);
    match rest.split('/').collect::<Vec<_>>()[..] {
        ["user", "77" | "someone"] => {
            json(json!({"id": "77", "name": "某人", "followed": is_on("user/77")}))
        }
        ["group", id @ ("97" | "98")] => {
            let role = match () {
                () if is_on(rest) => 1001,
                () if site.requests.contains_key(rest) => 1005,
                () => 1000,
            };
            let (name, join_type) = if id == "97" {
                ("要审核的小组", "R")
            } else {
                ("别的小组", "A")
            };
            json(
                json!({"id": id, "name": name, "desc": "介绍", "member_count": 12, "member_role": role,
                "join_type": join_type, "owner": {"id": "77", "name": "某人"}}),
            )
        }
        ["group", _, "allow_join"] => json(json!({"approve_join_apply": ""})),
        ["doulist", "50003"] => json(
            json!({"title": "某人的书单", "owner": {"id": "77", "name": "某人"},
            "is_follow": is_on(rest)}),
        ),
        [.., id, "allow_comment"] => json(json!({"allow_comment": id != "21"})),
        [kind, "comment", "501"] => {
            let is_liked = is_on(&format!("{kind}/comment/501"));
            json(
                json!({"comment": {"id": "501", "text": "说得好", "author": {"id": "5", "name": "读者"},
                "reaction_type": u8::from(is_liked)}}),
            )
        }
        [.., "comment", id] => match site.replies.iter().find(|r| r.0 == id) {
            Some((id, text, _)) => json(
                json!({"comment": {"id": id, "text": text, "author": {"id": "42", "name": "测试"}}}),
            ),
            None => Some((404, json!({"msg": "comment_not_found"}), None)),
        },
        _ => None,
    }
}

fn change_doulist(site: &mut Site, path: &str, form: &BTreeMap<String, String>) -> Value {
    if path == "add" {
        site.doulists.push(FakeDoulist {
            id: "50009".into(),
            name: form["title"].clone(),
            own: true,
            private: form["is_private"] == "true",
            about: String::new(),
            items: Vec::new(),
        });
        return json!({"r": 0, "err": "", "id": "50009"});
    }
    let (id, action) = path.split_once('/').unwrap();
    let list = site.doulists.iter_mut().find(|d| d.id == id).unwrap();
    assert!(list.own);
    if action == "removeitem" {
        list.items
            .retain(|(cate, id, _)| (cate, id) != (&form["tkind"], &form["tid"]));
        return json!({"r": 0});
    }
    assert_eq!((action, form["sync_to_mb"].as_str()), ("additem", ""));
    let (cate, id, comment) = (&form["skind"], &form["sid"], &form["comment"]);
    match list.items.iter_mut().find(|i| (&i.0, &i.1) == (cate, id)) {
        Some(item) => item.2 = comment.clone(),
        None => list
            .items
            .insert(0, (cate.clone(), id.clone(), comment.clone())),
    }
    json!({"r": 0})
}

/// 豆列和自己的小组帖子，都是网页。
fn respond_doulists(site: &Site, path: &str, query: &BTreeMap<String, String>) -> Option<Reply> {
    let start: usize = query.get("start").map_or(0, |s| s.parse().unwrap());
    let html = |text: String| Some((200, Value::String(text), None));
    if let Some(section) = path.strip_prefix("/people/42/doulists/") {
        let lists = site.doulists.iter().filter(|d| d.own == (section == "all"));
        let lists = lists.map(|d| {
            let lock = if d.private {
                "<i class=\"is-private\"></i>"
            } else {
                ""
            };
            format!(
                "<li><h3><a href=\"https://www.douban.com/doulist/{}/\">{}</a>{lock}</h3>\
                 <div class=\"meta\">2026-01-02 03:04:05&nbsp;更新 · 标记过0/{}</div></li>",
                d.id,
                d.name,
                d.items.len(),
            )
        });
        return html(format!(
            "<ul class=\"doulist-list\">{}</ul>",
            lists.collect::<String>()
        ));
    }
    if let Some(section) = path.strip_prefix("/group/people/42/")
        && let Some(topics) = site.my_topics.get(section)
    {
        let rows = topics.iter().map(|id| {
            let topic = &site.articles.iter().find(|a| a.1 == *id).unwrap().2;
            format!(
                "<tr><td class=\"title\"><a href=\"{}\" title=\"{}\">…</a></td>\
                 <td class=\"td-reply\">2回复</td><td class=\"td-time\">今天10:58</td>\
                 <td class=\"td-group\"><a href=\"x\">{}</a></td></tr>",
                topic["url"].as_str().unwrap(),
                topic["title"].as_str().unwrap(),
                topic["group"]["name"].as_str().unwrap(),
            )
        });
        return html(rows.collect());
    }
    let id = path.strip_prefix("/doulist/")?.trim_end_matches('/');
    let list = site.doulists.iter().find(|d| d.id == id)?;
    let is_work = |cate: &str| ["1001", "1002", "1003", "3114"].contains(&cate);
    let only_posts = query.get("sub_type").is_some_and(|t| t == "10");
    let items: Vec<_> = (list.items.iter())
        .filter(|(cate, ..)| !only_posts || !is_work(cate))
        .collect();
    let mut page = format!(
        "<h1><span>{}</span>{}</h1>{}",
        list.name,
        if list.private {
            "<i class=\"is-private\"></i>"
        } else {
            ""
        },
        if list.own {
            "<div class=\"doulist-admin\"></div>"
        } else {
            ""
        },
    );
    for (cate, id, comment) in items.iter().skip(start).take(25) {
        page += "<div class=\"doulist-item\">";
        if cate.is_empty() {
            page += "该内容你没有权限查看或已被作者删除。</div>";
            continue;
        }
        let (title, url, about) = if is_work(cate) {
            let work = &site.works[id];
            let url = format!("https://book.douban.com/subject/{id}/");
            (
                work["title"].clone(),
                json!(url),
                json!("作者: 某作者<br />出版社: 某出版社"),
            )
        } else {
            let article = &site.articles.iter().find(|a| a.1 == id).unwrap().2;
            let page = format!("https://www.douban.com/review/{id}/");
            let url = article.get("url").cloned().unwrap_or(json!(page));
            (article["title"].clone(), url, article["abstract"].clone())
        };
        let str = |v: Value| v.as_str().unwrap().to_string();
        page += &format!(
            "<a data-id=\"{id}\" data-cate=\"{cate}\" data-url=\"{}\" data-title=\"{}\"></a>\
             <div class=\"abstract\">{}</div>",
            str(url),
            str(title),
            str(about),
        );
        if !comment.is_empty() {
            page +=
                &format!("<blockquote class=\"comment\"><span>评语：</span>{comment}</blockquote>");
        }
        page += "<time class=\"time\">2026-01-02 03:04:05</time></div>";
    }
    if items.len() > start + 25 {
        page += &format!("<link rel=\"next\" href=\"?start={}\"/>", start + 25);
    }
    html(page)
}

/// 小组、日记、评论和广播。各入口给出的字段和格式与真实豆瓣一致。
fn respond_community(
    site: &mut Site,
    path: &str,
    query: &BTreeMap<String, String>,
) -> Option<Reply> {
    let words = query.get("q").cloned().unwrap_or_default();
    let is_first = query.get("start").is_none_or(|s| s == "0");
    let json = |value: Value| Some((200, value, None));
    let html = |text: String| Some((200, Value::String(text), None));
    let str = |v: &Value| v.as_str().unwrap_or_default().to_string();
    // 豆瓣的搜索只要沾边就给出来：这里有一个字相同就算。
    let of = |kind: &str, by: Option<&str>| -> Vec<Value> {
        (site.articles.iter())
            .filter(|(k, _, a)| *k == kind && by.is_none_or(|by| a["user"]["id"] == by))
            .filter(|(_, _, a)| {
                let text = a.to_string();
                is_first && (words.is_empty() || words.chars().any(|c| text.contains(c)))
            })
            .map(|(_, _, a)| {
                let mut a = a.clone();
                a.as_object_mut().unwrap().remove("content");
                a
            })
            .collect()
    };
    // 网页的日记列表里还有地址是 /topic/ 的新式日记，接口里没有。
    if let ["", "people", user, "notes"] = path.split('/').collect::<Vec<_>>()[..] {
        let notes = site.articles.iter().map(|a| &a.2).filter(|a| {
            let is_note = a["subtype"] == "note" || str(&a["url"]).contains("/note/");
            is_first && is_note && a["user"]["id"] == user
        });
        let items = notes.map(|a| {
            let (url, title) = (str(&a["url"]), str(&a["title"]));
            format!(
                "<div class=\"note-item\"><h3 class=\"note-title\"><a title=\"{title}\" href=\"{url}\">{title}</a></h3>\
                 <span class=\"note-date\">{}</span><div class=\"note-body\"> {} <a href=\"{url}#comments\">(17回应)</a></div></div>",
                str(&a["create_time"]),
                str(&a["abstract"]),
            )
        });
        return html(items.collect());
    }
    if let ["", "people", user, "annotation", ""] = path.split('/').collect::<Vec<_>>()[..] {
        let notes: Vec<_> = site
            .articles
            .iter()
            .filter(|(kind, _, a)| is_first && *kind == "annotation" && a["user"]["id"] == user)
            .map(|(_, _, a)| a)
            .collect();
        let items: String = notes
            .iter()
            .map(|a| {
                let (url, title, book) = (str(&a["url"]), str(&a["title"]), str(&a["about"]));
                format!(
                    "<div class=\"annotations-item\"><div class=\"annotations-context\">\
                     <h3><a href=\"https://book.douban.com/people/{user}/annotation/4/\" title=\"{book}\">{book} (1)</a></h3>\
                     <ul class=\"rnotes\"><li class=\"item \"><h5><a href=\"{url}\">{title}</a></h5>\
                     <div class=\"reading-note\"><div class=\"abstract\">{}</div></div></li></ul></div></div>",
                    str(&a["abstract"]),
                )
            })
            .collect();
        return html(format!("<h1>笔记({})</h1>{items}", notes.len()));
    }
    let rest = path.strip_prefix("/rexxar/api/v2/").unwrap_or_default();
    match rest.split('/').collect::<Vec<_>>()[..] {
        ["search"] => {
            if let Some(left) = &mut site.mixed_left {
                if *left == 0 {
                    return Some((403, json!({"msg": "need_login", "code": 1001}), None));
                }
                *left -= 1;
            }
            let all = ["topic", "note", "review", "status"].map(|k| of(k, None)).concat();
            let items: Vec<_> = (all.into_iter())
                .map(|mut a| {
                    let group = a["group"].clone();
                    a["owner"] = if group.is_object() { group } else { a["user"].take() };
                    a["card_subtitle"] = json!("觅 7赞 · 2回复");
                    json!({"target_type": "any", "target": a})
                })
                .collect();
            let podcast = json!({"target_type": "podcast_episode", "target": {
                "title": "播客", "uri": "douban://douban.com/podcast/1/episode/2"}});
            let items: Vec<_> = std::iter::once(podcast).chain(items).collect();
            json(json!({"contents": {"items": items, "total": 11, "start": 0}}))
        }
        ["group", group, "search", "topic"] => {
            let mut topics = of("topic", None);
            topics.retain(|t| t["group"]["id"] == group);
            for topic in &mut topics {
                // 组内搜索没有摘要。
                topic["author"] = topic["user"].take();
                topic.as_object_mut().unwrap().remove("abstract");
            }
            json(json!({"topics": topics, "total": topics.len()}))
        }
        ["user", user, "notes"] if query["ck"] == "CK" => {
            let notes = of("note", Some(user));
            json(json!({"notes": notes, "total": notes.len()}))
        }
        ["user", user, "reviews"] => {
            let reviews = of("review", Some(user));
            json(json!({"reviews": reviews, "total": reviews.len()}))
        }
        [.., id, "comments"] if site.articles.iter().any(|a| a.1 == id) => json(json!({
            "total": 2,
            "comments": [{
                "id": "501", "text": "说得好", "author": {"id": "5", "name": "读者"}, "create_time": "2026-02-01 00:00:00",
                "vote_count": 3, "ref_comment": null, "total_replies": 1,
                "replies": [{"text": "谢谢", "author": {"id": "77", "name": "某人"}, "ref_comment": null}],
            }],
        })),
        [.., kind, id] if site.articles.iter().any(|a| a.0 == kind && a.1 == id) => {
            let mut article = site.articles.iter().find(|a| a.1 == id)?.2.clone();
            let is_liked = site.on.iter().any(|on| on.ends_with(&format!("{kind}/{id}")));
            article["reaction_type"] = json!(u8::from(is_liked));
            // 较新的帖子只有带着来源标记才能打开。
            let source = str(&article["url"]).split_once("_spm_id=").map(|s| s.1.to_string());
            if source.as_ref() != query.get("_spm_id") {
                let error = json!({"msg": "content_view_permission", "code": 4030});
                return Some((403, error, None));
            }
            site.articles_read.push(id.to_string());
            json(article)
        }
        _ => match path {
            "/group/people/42/joins" => html(
                "<div class=\"title\"> <a title=\"读书&amp;写作\" href=\"https://www.douban.com/group/99/\">读书…</a></div>".into(),
            ),
            "/group/search" => html(
                of("topic", None)
                    .iter()
                    .map(|t| {
                        format!(
                            "<tr class=\"pl\"><td><a class=\"\" href=\"{}\" title=\"{}\">…</a></td>\
                             <td class=\"td-time\" title=\"{}\"></td><td class=\"td-reply\"><span>2回复</span></td>\
                             <td><a href=\"x\">{}</a></td></tr>",
                            str(&t["url"]), str(&t["title"]), str(&t["create_time"]), str(&t["group"]["name"]),
                        )
                    })
                    .collect(),
            ),
            "/search" => html(
                of("note", None)
                    .iter()
                    .map(|n| {
                        format!(
                            "<div class=\"result\"><h3><a onclick=\"sid: {},\">{}</a></h3>\
                             <div class=\"info\"> 9 人喜欢 <span>/</span> {} </div><p>{}</p></div>",
                            str(&n["id"]), str(&n["title"]), str(&n["user"]["name"]), str(&n["abstract"]),
                        )
                    })
                    .collect(),
            ),
            "/subject/4/reviews" => html(
                std::iter::once("<h1> 活着的书评 (1) </h1>".to_string())
                    .chain(of("review", None).iter().map(|r| {
                        format!(
                            "<div data-cid=\"1\"><h2><a href=\"https://book.douban.com/review/{}/\">{}</a></h2>\
                             <div class=\"short-content\">{}&nbsp;(<a>展开</a>)</div></div>",
                            str(&r["id"]), str(&r["title"]), str(&r["abstract"]),
                        )
                    }))
                    .collect(),
            ),
            "/subject/4/annotation" => html(
                std::iter::once("<h1>活着的笔记(1)</h1>".to_string())
                    .chain(of("annotation", None).iter().map(|n| {
                        format!(
                            "<li class=\"ctsh clearfix\" data-cid=\"{}\"><div class=\"con\">\
                             <div class=\"nlst\"><h3><div class=\"note-toggle rr\"><a href=\"{}\">展开</a></div>\
                             <a href=\"{}\">{}</a></h3></div>\
                             <div class=\"clst\"><p class=\"user\"><a href=\"https://www.douban.com/people/{}/\" title=\"{}\">{}</a></p>\
                             <div class=\"reading-note\"><div class=\"short\"><span>{}</span>\
                             <p class=\"pl\"><span>{}</span>&nbsp;&nbsp;<span>5人喜欢</span></p></div></div></div></div></li>",
                            str(&n["id"]), str(&n["url"]), str(&n["url"]), str(&n["title"]),
                            str(&n["user"]["id"]), str(&n["user"]["name"]), str(&n["user"]["name"]),
                            str(&n["abstract"]), str(&n["create_time"]),
                        )
                    }))
                    .collect(),
            ),
            "/j/search" => json(json!({"items": [], "total": 1, "more": false})),
            "/people/77/statuses" if query["p"] == "1" => html(
                "<div class=\"new-status status-wrapper\" data-atype=\"topic\"><div class=\"title\">\
                 <a href=\"https://www.douban.com/topic/40/?_spm_id=QUJD\"}>今天重读译本</a></div>\
                 <span class=\"created_at\" title=\"2026-03-01 00:00:00\"></span></div>"
                    .into(),
            ),
            "/people/77/statuses" | "/people/42/statuses" => html(String::new()),
            _ => None,
        },
    }
}

/// 人、小组、榜单、动态、提醒和豆邮。
fn respond_lists(site: &mut Site, path: &str, query: &BTreeMap<String, String>) -> Option<Reply> {
    let start: usize = query.get("start").map_or(0, |s| s.parse().unwrap());
    let json = |value: Value| Some((200, value, None));
    let html = |text: String| Some((200, Value::String(text), None));
    let contact = |id: usize| {
        format!(
            "<dl class=\"obu\" ><dt><a href=\"https://www.douban.com/people/u{id}/\"><img></a></dt>\
             <dd><a href=\"https://www.douban.com/people/u{id}/\">用户{id}</a></dd></dl>"
        )
    };
    let listed = |id: &str, kind: &str, title: &str| {
        json!({
            "id": id, "type": kind, "title": title, "card": "subject",
            "card_subtitle": "某作者 / 2010 / 某出版社", "rating": {"value": 9.0, "count": 5},
        })
    };
    let topic = |id: &str, active: &str| {
        json!({
            "url": format!("https://www.douban.com/group/topic/{id}/?_spm_id=QUJD"), "title": format!("帖子{id}"),
            "author": {"id": "77", "name": "某人"}, "create_time": "2026-01-01 00:00:00",
            "update_time": format!("{active}.063634"), "comments_count": 3, "is_ad": id == "66",
        })
    };
    match path {
        "/" => {
            let page: usize = query["p"].parse().unwrap();
            let blocks = site.feed.iter().skip((page - 1) * 2).take(2);
            html(blocks.cloned().collect())
        }
        "/people/77/rev_contacts" => {
            site.follower_pages += 1;
            let next = format!("<link rel=\"next\" href=\"?start={}\"/>", start + 45);
            let people: String = (start..start + 45).map(contact).collect();
            html(format!("<h1>关注某人的人(9000)</h1>{next}{people}"))
        }
        "/contacts/list" => html(
            "<h1>我关注的人(1)</h1><li id=\"u77\"><a href=\"https://www.douban.com/people/someone/\"></a>\
             <h3><a href=\"https://www.douban.com/people/someone/\">某人</a></h3><span class=\"loc\">常居：合肥</span></li>"
                .into(),
        ),
        "/group/people/77/joins" => html(
            "<div class=\"title\"> <a title=\"别的小组\" href=\"https://www.douban.com/group/98/\">…</a></div>".into(),
        ),
        "/group/" => html(
            "<table><tr class=\"pl\"><td><a href=\"https://www.douban.com/group/topic/61/?_spm_id=QUJD\" title=\"新帖\">…</a></td>\
             <td class=\"td-reply\">5回复</td><td class=\"td-time\" title=\"2026-12-30 16:45:20.06\"></td>\
             <td class=\"td-group\"><a href=\"x\">读书&amp;写作</a></td></tr></table>"
                .into(),
        ),
        "/notification/" => {
            let class = if site.notices_read { "" } else { "unread" };
            site.notices_read = true;
            html(format!(
                "<div id=\"reply_notify_2\" class=\"item-req {class}\"><div class=\"content\">\
                 <a href=\"https://www.douban.com/people/77/\">某人</a> 赞了 <a href=\"https://www.douban.com/note/20/\">日记</a></div></div>\
                 <div id=\"reply_notify_1\" class=\"item-req \"><div class=\"content\">旧的</div></div>"
            ))
        }
        "/doumail/" => html(
            "<div class=\"doumail-list\"><li><div class=\"title\"><span class=\"time\">2026-12-17</span>\
             <span class=\"from\">某人</span><p><a href=\"https://www.douban.com/doumail/77/\">你好…</a></p></div></li></div>"
                .into(),
        ),
        "/doumail/77/" => html(
            (["你好", "在吗"].iter().copied())
                .chain(site.mails.iter().map(String::as_str))
                .map(|text| {
                    format!(
                        "<div class=\"split-line\"><i>2026-12-17</i></div><div class=\"chat\"><span class=\"time\">16:05</span>\
                         <div class=\"content\"><div class=\"sender\"><a href=\"https://www.douban.com/people/77/\">某人</a></div>\
                         <p>{text}</p></div><div class=\"operations\"></div></div>"
                    )
                })
                .collect(),
        ),
        _ => {
            let rest = path.strip_prefix("/rexxar/api/v2/")?;
            match rest.split('/').collect::<Vec<_>>()[..] {
                ["group", "98", "topics"] => json(json!({
                    "total": 900,
                    "topics": [topic("63", "2026-12-30 10:00:00"), topic("66", "2026-12-30 09:00:00"),
                        topic("62", "2026-12-29 10:00:00")],
                })),
                ["doulist", "50001"] => Some((403, json!({"msg": "doulist_owner_permission"}), None)),
                ["user", "77", "interests"] => {
                    let is_wanted = |kind: &str, status: &str| query["type"] == kind && query["status"] == status;
                    let theirs = |id: &str, title: &str, date: &str, rating: Value| {
                        json!({
                            "comment": "对方的短评", "create_time": format!("{date} 08:00:00"), "tags": [],
                            "rating": rating, "is_private": false, "status": query["status"],
                            "subject": {"id": id, "type": query["type"], "title": title, "author": ["某作者"]},
                        })
                    };
                    let found = if is_wanted("book", "done") {
                        vec![
                            theirs("9", "没标记过的书", "2026-02-02", json!({"value": 3})),
                            theirs("4", "活着", "2026-01-01", json!({"value": 5})),
                        ]
                    } else if is_wanted("music", "mark") {
                        vec![theirs("800", "某专辑", "2026-01-15", Value::Null)]
                    } else {
                        Vec::new()
                    };
                    json(json!({"total": found.len(), "interests": found}))
                }
                ["movie", "modules"] => json(json!({"modules": [{"data": {"boards": [{"collection": {
                    "id": "movie_top250", "name": "豆瓣电影 Top250", "subject_count": 250,
                    "uri": "douban://douban.com/subject_collection/movie_top250",
                }}]}}]})),
                [_, "modules"] => json(json!({"modules": []})),
                ["subject_collection", "movie_top250", "items"] => json(json!({
                    "total": 2,
                    "subject_collection_items": [listed("9", "book", "没标记过的书"), listed("4", "book", "活着")],
                })),
                ["book", "4", "recommendations"] => json(json!([listed("9", "book", "没标记过的书")])),
                ["book", "recommend"] if start > 0 => json(json!({"items": []})),
                ["book", "recommend"] => json(json!({"items": [
                    {"card": "ad", "type": "ad", "id": "0"}, listed("9", "book", "没标记过的书"),
                    {"card": "playlist", "type": "playlist", "id": "5", "title": "豆列"},
                ]})),
                ["book", "4", "interests"] => json(json!({
                    "total": 70,
                    "interests": if start > 0 { vec![] } else { vec![json!({
                        "id": "1", "comment": "写得真好", "create_time": "2020-01-01 00:00:00", "vote_count": 8, "is_voted": site.on.contains("vote/1"),
                        "rating": {"value": 4}, "user": {"id": "77", "name": "某人"},
                    })] },
                })),
                _ => None,
            }
        }
    }
}

fn parse_form(text: &str) -> BTreeMap<String, String> {
    text.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

fn parse_multipart(body: &str) -> BTreeMap<String, String> {
    let mark = body.lines().next().unwrap();
    let parts = body.split(mark).filter_map(|part| {
        let (head, value) = part.split_once("\r\n\r\n")?;
        let name = head.split_once("name=\"")?.1.split('"').next()?;
        Some((name.to_string(), value.strip_suffix("\r\n")?.to_string()))
    });
    parts.collect()
}

fn decode(text: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = [bytes.next().unwrap(), bytes.next().unwrap()];
                out.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
            }
            _ => out.push(b),
        }
    }
    String::from_utf8(out).unwrap()
}

const EDITED: &str = "id,new_status,new_rating,new_comment,new_tags,read_date\n\
    1,读过,5,\"重读仍有收获, 推荐\",,2013-05\n\
    2,done,,,科幻 小说,\n\
    3,,,,,\n";

#[test]
fn wish_books_become_read_with_their_own_edits() {
    let w = World::new();
    w.plan(EDITED);
    let report = w.ok(&[
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ]);
    assert_eq!(report["summary"], json!({"applied": 2}));

    let first = w.live("1");
    assert_eq!(first["status"], "done");
    assert_eq!(first["rating"]["value"], 5);
    assert_eq!(first["comment"], "重读仍有收获, 推荐");
    assert_eq!(first["tags"], json!(["经济", "历史"]), "没改的标签要保留");
    let second = w.live("2");
    assert_eq!(
        (&second["comment"], &second["tags"]),
        (&json!(""), &json!(["科幻", "小说"])),
        "想读时的短评留在时间线里，不带到读过"
    );
    assert_eq!(w.live("3")["status"], "mark");
    assert!(
        w.posts().iter().all(|(_, form)| form["sync_douban"] == "0"),
        "默认不发广播"
    );

    let read = w.ok(&["list", "--status", "读过", "--query", "国富论"]);
    assert_eq!(read["records"][0]["done_date"], "2013-05");
    let history = w.ok(&["history", "--id", "1"]);
    assert_eq!(
        history["writes"][0]["marked_at_before"], "2012-03-04 08:00:00",
        "原日期可查"
    );
}

#[test]
fn preview_is_the_default_and_writes_nothing() {
    let w = World::new();
    w.plan(EDITED);
    let report = w.ok(&["import", "plan.csv"]);
    assert_eq!(report["summary"], json!({"planned": 2}));
    let set = w.ok(&["set", "4", "--rating", "4"]);
    assert_eq!(set["rows"][0]["after"]["rating"], 4);
    let delete = w.ok(&["delete", "4"]);
    assert_eq!(delete["rows"][0]["outcome"], "planned");
    assert!(w.posts().is_empty());
}

#[test]
fn first_use_of_each_write_command_explains_its_setting_once() {
    let w = World::new();
    for (args, key) in [
        (["set", "4", "--rating=4"].as_slice(), "write_single"),
        (&["delete", "4"], "write_delete"),
    ] {
        let notices = |v: &Value| v["notices"].to_string();
        assert!(notices(&w.run(args).1).contains(key));
        assert!(!notices(&w.run(args).1).contains(key));
    }
}

#[test]
fn status_changes_stop_until_the_user_decides_about_dates() {
    let w = World::new();
    w.plan(EDITED);
    let message = w.fails(
        &["import", "plan.csv", "--apply"],
        6,
        "date_decision_required",
    );
    assert!(message.contains("2 条"));
    assert!(w.posts().is_empty());

    w.ok(&["config", "set", "on_date_change", "comment"]);
    w.ok(&["import", "plan.csv", "--apply"]);
    assert_eq!(
        w.live("1")["comment"],
        "重读仍有收获, 推荐 （想读于 2012-03-04，读过于 2013-05）"
    );
    assert_eq!(w.live("2")["comment"], "（想读于 2015-06-07）");

    // 没有改变状态的修改不需要做决定。
    w.ok(&["config", "set", "on_date_change", "ask"]);
    w.ok(&["set", "4", "--rating", "4", "--apply"]);
}

#[test]
fn interrupted_plan_resumes_without_repeating_writes() {
    for policy in ["accept", "comment"] {
        let w = World::new();
        w.ok(&["config", "set", "on_date_change", policy]);
        w.ok(&["export", "-o", "full.csv"]);
        let csv = std::fs::read_to_string(w.path("full.csv")).unwrap();
        w.plan(&fill_status(&csv, &["1", "2", "3"]));

        w.site.lock().unwrap().block_after = Some(1);
        let (code, out) = w.run(&["import", "plan.csv", "--apply"]);
        assert_eq!(code, 4);
        assert_eq!(out["data"]["summary"], json!({"applied": 1, "pending": 2}));

        w.site.lock().unwrap().block_after = None;
        let resumed = w.ok(&["import", "plan.csv", "--apply"]);
        assert_eq!(
            resumed["summary"],
            json!({"applied": 2, "unchanged": 1}),
            "{policy}"
        );
        assert_eq!(w.posts().len(), 3);
    }
}

/// 像用户在表格软件里那样，在导出的清单里把几本书改为读过。
fn fill_status(csv: &str, ids: &[&str]) -> String {
    let mut reader = csv::Reader::from_reader(csv.trim_start_matches('\u{feff}').as_bytes());
    let header = reader.headers().unwrap().clone();
    let column = |name| header.iter().position(|h| h == name).unwrap();
    let (id, status) = (column("id"), column("new_status"));
    let mut out = csv::Writer::from_writer(Vec::new());
    out.write_record(&header).unwrap();
    for row in reader.records() {
        let mut row: Vec<String> = row.unwrap().iter().map(str::to_string).collect();
        if ids.contains(&row[id].as_str()) {
            row[status] = "读过".into();
        }
        out.write_record(&row).unwrap();
    }
    String::from_utf8(out.into_inner().unwrap()).unwrap()
}

#[test]
fn records_changed_elsewhere_after_export_are_not_overwritten() {
    let w = World::new();
    w.plan("id,new_status\n1,done\n2,done\n");
    w.site.lock().unwrap().works.get_mut("1").unwrap()["interest"]["comment"] =
        json!("手机上新写的");
    let (code, out) = w.run(&[
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ]);
    assert_eq!(code, 5);
    assert_eq!(out["data"]["summary"], json!({"applied": 1, "conflict": 1}));
    assert_eq!(w.live("1")["status"], "mark");
    assert_eq!(w.live("1")["comment"], "手机上新写的");
}

#[test]
fn reusing_an_applied_plan_with_new_content_is_a_conflict_not_a_silent_skip() {
    let w = World::new();
    w.ok(&["export", "-o", "plan.csv"]);
    let csv = std::fs::read_to_string(w.path("plan.csv")).unwrap();
    let filled = fill_status(&csv, &["1"]);
    w.plan(&filled);
    let run = [
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ];
    w.ok(&run);
    w.plan(&filled.replace(",读过,,,,", ",读过,,后来想补的短评,,"));
    let (code, out) = w.run(&run);
    assert_eq!(
        (code, &out["data"]["summary"]),
        (5, &json!({"conflict": 1}))
    );
}

#[test]
fn undo_restores_a_batch() {
    let w = World::new();
    w.plan(EDITED);
    let report = w.ok(&[
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ]);
    let batch = report["batch"].as_str().unwrap();
    w.ok(&["undo", batch]);
    assert_eq!(w.live("1")["status"], "done", "撤销默认也只预览");
    w.ok(&["undo", batch, "--apply"]);
    for (id, comment, tags) in [
        ("1", "", json!(["经济", "历史"])),
        ("2", "朋友推荐", json!([])),
    ] {
        let live = w.live(id);
        assert_eq!(
            (&live["status"], &live["comment"], &live["tags"]),
            (&json!("mark"), &json!(comment), &tags)
        );
    }
}

#[test]
fn deleted_and_created_records_can_be_undone() {
    let w = World::new();
    let deleted = w.ok(&["delete", "4", "--apply"]);
    assert!(w.live("4").is_null());
    assert_eq!(w.ok(&["list", "--query", "活着"])["total"], 0);
    w.ok(&["undo", deleted["batch"].as_str().unwrap(), "--apply"]);
    assert_eq!(w.live("4")["comment"], "好");

    let created = w.ok(&["set", "9", "--status", "wish", "--apply"]);
    let batch = created["batch"].as_str().unwrap();
    w.ok(&["config", "set", "write_delete", "deny"]);
    w.fails(&["undo", batch, "--apply"], 6, "write_denied");
    w.ok(&["config", "set", "write_delete", "preview"]);
    w.ok(&["undo", batch, "--apply"]);
    assert!(w.live("9").is_null());
}

#[test]
fn editing_one_field_of_one_book_keeps_the_rest() {
    let w = World::new();
    w.ok(&["set", "4", "--rating", "4", "--apply"]);
    let live = w.live("4");
    assert_eq!(
        (&live["comment"], &live["tags"]),
        (&json!("好"), &json!(["小说"]))
    );
}

#[test]
fn old_comment_follows_a_status_change_only_when_asked() {
    let args = ["set", "2", "--status", "done", "--on-date-change", "accept"];
    let comment = |w: &World, extra: &[&str]| {
        w.ok(&[&args, extra].concat())["rows"][0]["after"]["comment"].clone()
    };
    let w = World::new();
    assert_eq!(comment(&w, &[]), "");
    assert_eq!(comment(&w, &["--keep-comment"]), "朋友推荐");
    assert_eq!(comment(&w, &["--comment", "读完了"]), "读完了");
    w.ok(&["config", "set", "comment_on_status_change", "keep"]);
    assert_eq!(comment(&w, &[]), "朋友推荐");
}

#[test]
fn write_settings_apply_to_their_own_commands() {
    let w = World::new();
    w.ok(&["config", "set", "write_single", "apply"]);
    w.ok(&["set", "4", "--rating", "4"]);
    assert_eq!(w.live("4")["rating"]["value"], 4);
    w.ok(&["set", "4", "--rating", "2", "--preview"]);
    w.ok(&["delete", "4"]);
    assert_eq!(w.live("4")["rating"]["value"], 4);

    w.ok(&["config", "set", "write_delete", "deny"]);
    w.fails(&["delete", "4", "--apply"], 6, "write_denied");
    w.ok(&["config", "set", "broadcast", "true"]);
    w.ok(&["set", "4", "--rating", "3"]);
    w.ok(&["set", "4", "--rating", "5", "--no-broadcast"]);
    let shared: Vec<_> = w
        .posts()
        .iter()
        .map(|(_, form)| form["sync_douban"].clone())
        .collect();
    assert_eq!(shared, ["0", "1", "0"]);
    w.fails(&["config", "set", "write_batch", "yes"], 2, "invalid_input");
}

#[test]
fn a_write_that_reads_back_differently_stops_the_batch() {
    let w = World::new();
    {
        let mut site = w.site.lock().unwrap();
        site.ignore_private = true;
        site.works.get_mut("1").unwrap()["interest"]["is_private"] = json!(true);
    }
    w.ok(&["sync"]);
    w.plan("id,new_status\n1,done\n2,done\n");
    let (code, out) = w.run(&[
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ]);
    assert_eq!(code, 5);
    assert_eq!(
        out["data"]["summary"],
        json!({"unverified": 1, "pending": 1})
    );
    assert_eq!(w.posts().len(), 1);
}

#[test]
fn a_plan_with_any_bad_row_is_rejected_whole() {
    let w = World::new();
    for (bad, hint) in [
        ("id,new_status,new_rating\n1,done,\n2,done,6\n", "第 3 行"),
        ("id,new_status\n1,看完\n", "第 2 行"),
        ("id,new_status\n1,done\n1,wish\n", "重复"),
        ("id,new_tag\n1,经济\n", "new_tag"),
        ("title,new_status\n三体,done\n", "id"),
        ("id,new_status\n1,\n", "没有填写"),
    ] {
        w.plan(bad);
        let message = w.fails(
            &[
                "import",
                "plan.csv",
                "--apply",
                "--on-date-change",
                "accept",
            ],
            2,
            "invalid_input",
        );
        assert!(message.contains(hint), "{message}");
    }
    w.plan("id,new_status\n1,done\n777,done\n");
    let missing = w.fails(&["import", "plan.csv", "--apply"], 2, "not_found");
    assert!(missing.contains("777"));
    assert!(w.posts().is_empty());
}

#[test]
fn sync_keeps_everything_and_reports_the_tag_library() {
    let w = World::new();
    let list = w.ok(&["list", "--status", "wish", "--marked-before", "2016-01-01"]);
    assert_eq!(list["total"], 2);
    let first = list["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "1")
        .unwrap();
    assert_eq!(
        (&first["creators"], &first["publishers"]),
        (&json!(["某作者"]), &json!(["某出版社"]))
    );
    let tags = w.ok(&["list", "标签"]);
    assert_eq!(tags["tags"].as_array().unwrap().len(), 3);
    assert_eq!(tags["untagged_records"], 2);

    // 列表接口漏掉的记录从网页列表补上；补不上时，不能当成已移除。
    w.site.lock().unwrap().hide_last = true;
    let filled = w.ok(&["sync"]);
    assert_eq!(
        (&filled["complete"], &filled["records"]),
        (&json!(true), &json!(4))
    );
    w.site.lock().unwrap().web_list_empty = true;
    let partial = w.ok(&["sync"]);
    assert_eq!(
        (&partial["complete"], &partial["records"]),
        (&json!(false), &json!(2))
    );
    assert_eq!(w.ok(&["list"])["total"], 4);
    {
        let mut site = w.site.lock().unwrap();
        site.hide_last = false;
        site.works.get_mut("3").unwrap()["interest"] = Value::Null;
    }
    assert_eq!(w.ok(&["sync"])["removed"], 1);
    assert_eq!(w.ok(&["list"])["total"], 3);
}

#[test]
fn one_odd_record_does_not_stop_the_sync() {
    let w = World::new();
    // 被下架的条目可能没有标题，记录照样保留。
    w.site.lock().unwrap().works.get_mut("4").unwrap()["title"] = json!("");
    let synced = w.ok(&["sync"]);
    assert_eq!(
        (&synced["complete"], &synced["records"]),
        (&json!(true), &json!(4))
    );
    let read = w.ok(&["list", "--status", "读过"]);
    assert_eq!(read["records"][0]["title"], "无标题（4）");

    // 完全读不懂的只跳过那一条，并说明是哪条；已有的不算移除。
    w.site.lock().unwrap().works.get_mut("4").unwrap()["interest"]["tags"] = Value::Null;
    let (code, synced) = w.run(&["sync"]);
    let data = &synced["data"];
    assert_eq!(
        (code, &data["complete"], &data["records"], &data["removed"]),
        (0, &json!(false), &json!(3), &json!(0))
    );
    assert!(synced["notices"].to_string().contains("ID 4"), "{synced:#}");
    assert_eq!(w.ok(&["list"])["total"], 4);
}

#[test]
fn sync_reads_every_page() {
    let w = World::new();
    for i in 1000..1120 {
        let (id, value) = work(
            &i.to_string(),
            "书",
            interest("mark", "", &[], "2020-01-01"),
        );
        w.site.lock().unwrap().works.insert(id, value);
    }
    let result = w.ok(&["sync"]);
    assert_eq!(
        (&result["by_kind"]["book"]["wish"], &result["complete"]),
        (&json!(123), &json!(true))
    );
}

#[test]
fn login_by_qr_or_cookie_enables_the_account() {
    let w = World::logged_out();
    w.fails(&["sync"], 3, "auth_required");
    let account = w.ok(&["login"]);
    assert_eq!(account, json!({"user_id": "42", "name": "测试"}));
    w.ok(&["sync"]);
    w.ok(&["set", "4", "--rating", "4", "--apply"]);
    assert_eq!(w.ok(&["logout"])["logged_out"], true);
    w.fails(&["whoami"], 3, "auth_required");

    let (code, _) = w.run_with_input(&["login", "--cookie"], "bid=x; dbcl2=\"42:secret\"");
    assert_eq!(code, 0);
    let (code, _) = w.run_with_input(&["login", "--cookie"], "dbcl2=\"42:wrong\"");
    assert_eq!(code, 3);
    w.ok(&["whoami"]);
}

#[cfg(unix)]
#[test]
fn private_files_are_only_readable_by_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::logged_out();
    w.ok(&["login"]);
    w.ok(&["sync"]);
    for name in ["session.json", "42.db"] {
        let mode = std::fs::metadata(w.path(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{name}");
    }
}

#[test]
fn plans_are_kept_in_one_place_by_default() {
    let w = World::new();
    let dir_of = |out: &Value| {
        PathBuf::from(out["file"].as_str().unwrap())
            .parent()
            .unwrap()
            .to_path_buf()
    };
    let exported = w.ok(&["export", "--status", "想读"]);
    assert_eq!(dir_of(&exported), w.path("plans"));

    let custom = w.path("elsewhere");
    w.ok(&["config", "set", "plan_dir", custom.to_str().unwrap()]);
    let exported = w.ok(&["export"]);
    assert_eq!(dir_of(&exported), custom);

    std::fs::write(custom.join("mine.csv"), "id,new_status\n1,done\n").unwrap();
    assert_eq!(
        w.ok(&["import", "mine.csv"])["summary"],
        json!({"planned": 1})
    );
    w.fails(&["import", "missing.csv"], 2, "invalid_input");
    w.fails(
        &["config", "set", "plan_dir", "relative/dir"],
        2,
        "invalid_input",
    );
}

#[test]
fn files_are_not_overwritten_without_force() {
    let w = World::new();
    w.plan("用户还没执行的内容");
    w.fails(&["export", "-o", "plan.csv"], 2, "invalid_input");
    w.ok(&["export", "-o", "plan.csv", "--force"]);
    w.ok(&["export", "-o", "backup.json"]);
    w.ok(&["export", "-o", "backup.csv"]);
    let backup: Value =
        serde_json::from_str(&std::fs::read_to_string(w.path("backup.json")).unwrap()).unwrap();
    assert_eq!(backup.as_array().unwrap().len(), 4);
}

/// 登录并准备一个可被替换的程序副本，GitHub 上有 99.0.0 版。
fn world_with_release(program: &str, sum: Option<&str>) -> World {
    use sha2::{Digest, Sha256};
    let w = World::new();
    std::fs::copy(env!("CARGO_BIN_EXE_dou"), w.path(COPY)).unwrap();
    let actual: String = Sha256::digest(program)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let asset = format!(
        "dou-{}-{}{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::consts::EXE_SUFFIX
    );
    let sums = format!("0000  dou-other\n{}  {asset}\n", sum.unwrap_or(&actual));
    w.site.lock().unwrap().release = Some(("99.0.0", program.into(), sums));
    w
}

fn copy_is_untouched(w: &World) -> bool {
    std::fs::read(w.path(COPY)).unwrap() == std::fs::read(env!("CARGO_BIN_EXE_dou")).unwrap()
}

#[test]
fn damaged_or_unusable_updates_leave_the_program_alone() {
    let w = world_with_release("损坏的内容", Some("1234"));
    assert_eq!(w.ok(&["update", "--check"])["newer"], "99.0.0");
    let message = w.fails(&["update"], 1, "update_failed");
    assert!(message.contains("校验值"), "{message}");
    assert!(copy_is_untouched(&w));

    // 校验值正确但无法运行。
    let w = world_with_release("不是程序", None);
    let (code, _) = w.run(&["update"]);
    assert_eq!(code, 1);
    assert!(copy_is_untouched(&w));
    assert_eq!(w.ok(&["update", "--check"])["updated"], false);
}

#[cfg(unix)]
#[test]
fn updates_install_themselves_and_are_announced_once() {
    let new = "#!/bin/sh\necho 'dou 99.0.0'\n";
    let w = world_with_release(new, None);
    w.ok(&["config", "set", "auto_update", "on"]);
    for _ in 0..100 {
        if !copy_is_untouched(&w) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(std::fs::read_to_string(w.path(COPY)).unwrap(), new);

    // 新程序只是个替身，用原程序看提示。
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::remove_file(w.path(COPY)).unwrap();
    let (_, first) = w.run(&["list", "标签"]);
    assert!(
        first["notices"][0].as_str().unwrap().contains("99.0.0"),
        "{first}"
    );
    let (_, second) = w.run(&["list", "标签"]);
    assert_eq!(second["notices"], json!([]));
}

#[test]
fn an_excel_plan_is_read_like_a_csv_plan() {
    let w = World::new();
    let exported = w.ok(&["export", "--status", "wish"]);
    let file = PathBuf::from(exported["file"].as_str().unwrap());
    assert_eq!(file.extension().unwrap(), "xlsx");
    let name = file.file_name().unwrap().to_str().unwrap();
    let message = w.fails(&["import", name], 2, "invalid_input");
    assert!(message.contains("颜色"), "{message}");

    // 只涂色不填文字：绿色为读过，蓝色为在读，白色不算，文字优先。
    let colored = |cells: &[(&str, u32, &str)]| {
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write_row(0, 0, ["ID", "新状态"]).unwrap();
        for (row, (id, color, text)) in (1..).zip(cells) {
            let fill = rust_xlsxwriter::Format::new().set_background_color(*color);
            sheet.write_string(row, 0, *id).unwrap();
            sheet
                .write_string_with_format(row, 1, *text, &fill)
                .unwrap();
        }
        book.save(w.path("colored.xlsx")).unwrap();
    };
    colored(&[
        ("1", 0x00B050, ""),
        ("2", 0x00B0F0, ""),
        ("3", 0xFFFFFF, ""),
        ("4", 0x00B050, "在读"),
    ]);
    let preview = w.ok(&["import", "colored.xlsx"]);
    let planned: Vec<_> = preview["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap(),
                r["after"]["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(planned, [("1", "done"), ("2", "doing"), ("4", "doing")]);
    colored(&[("1", 0x00B050, ""), ("2", 0xFF0000, "")]);
    let message = w.fails(&["import", "colored.xlsx"], 2, "invalid_input");
    assert!(message.contains("第 3 行"), "{message}");

    // 像表格软件那样保存：评分是数字，日期是日期单元格。
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    sheet
        .write_row(
            0,
            0,
            ["书名", "ID", "新状态", "新评分", "新标签", "读过日期"],
        )
        .unwrap();
    sheet.write_row(1, 0, ["国富论", "1", "读过"]).unwrap();
    sheet.write_number(1, 3, 5.0).unwrap();
    sheet.write_string(1, 4, "经济 重读").unwrap();
    let date = rust_xlsxwriter::ExcelDateTime::from_ymd(2013, 5, 6).unwrap();
    let format = rust_xlsxwriter::Format::new().set_num_format("yyyy/m/d");
    sheet
        .write_datetime_with_format(1, 5, &date, &format)
        .unwrap();
    sheet.write_row(2, 0, ["三体", "2", "在读"]).unwrap();
    book.save(w.path("mine.xlsx")).unwrap();

    let done = w.ok(&[
        "import",
        "mine.xlsx",
        "--apply",
        "--on-date-change",
        "accept",
    ]);
    assert_eq!(done["summary"], json!({"applied": 2}));
    let first = w.live("1");
    assert_eq!(first["status"], "done");
    assert_eq!(first["tags"], json!(["经济", "重读"]));
    assert_eq!(w.live("2")["status"], "doing");
}

#[test]
fn each_book_can_choose_whether_to_broadcast() {
    let w = World::new();
    w.plan("id,new_status,broadcast\n1,done,☑\n2,done,☐\n3,done,\n");
    let accept = ["--on-date-change", "accept"];
    let run = |extra: &[&str]| {
        let args = [&["import", "plan.csv"], extra, &accept].concat();
        w.ok(&args)
    };
    let flags = |data: &Value| -> Vec<bool> {
        let rows = data["rows"].as_array().unwrap();
        rows.iter()
            .map(|r| r["broadcast"].as_bool().unwrap())
            .collect()
    };
    assert_eq!(flags(&run(&[])), [true, false, false]);
    assert_eq!(flags(&run(&["--broadcast"])), [true, false, true]);

    run(&["--apply"]);
    let sent: Vec<_> = w
        .posts()
        .iter()
        .map(|(_, form)| form["sync_douban"].clone())
        .collect();
    assert_eq!(sent.len(), 3);
    assert!(sent[0] != sent[1] && sent[1] == sent[2], "{sent:?}");

    w.plan("id,new_status,broadcast\n1,wish,也许\n");
    w.fails(&["import", "plan.csv"], 2, "invalid_input");
}

#[test]
fn a_dropped_connection_does_not_stop_or_repeat_a_batch() {
    let w = World::new();
    w.plan("id,new_status\n1,done\n2,done\n3,done\n");
    w.site.lock().unwrap().drop_replies = vec![
        Fault::Read,
        Fault::Read,
        Fault::SilentWrite,
        Fault::LostWrite,
    ];
    let done = w.ok(&[
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ]);
    assert_eq!(done["summary"], json!({"applied": 3}));
    // 第一本已生效，没有重发；第二本没送达，补发了一次。
    let sent: Vec<_> = w.posts().into_iter().map(|(path, _)| path).collect();
    assert_eq!(sent.len(), 3, "{sent:?}");
}

#[test]
fn a_lost_broadcast_is_not_sent_again() {
    let w = World::new();
    w.site.lock().unwrap().drop_replies = vec![Fault::LostWrite];
    let args = ["set", "4", "--rating", "5", "--broadcast", "--apply"];
    let (code, out) = w.run(&args);
    assert_eq!(code, 5);
    assert_eq!(out["data"]["summary"], json!({"unverified": 1}));
    assert!(w.posts().is_empty());
}

#[test]
fn new_tags_wait_for_the_users_consent() {
    let w = World::new();
    w.ok(&["config", "set", "new_tags", "ask"]);
    // 已经在用的标签不算新建。
    w.ok(&["set", "2", "--tags", "小说", "--apply"]);

    let set = ["set", "2", "--tags", "小说 科幻"];
    let (_, preview) = w.run(&set);
    assert!(preview["notices"].to_string().contains("科幻"), "{preview}");
    let apply = [&set[..], &["--apply"]].concat();
    let message = w.fails(&apply, 6, "new_tags_need_approval");
    assert!(
        message.contains("科幻") && !message.contains("小说"),
        "{message}"
    );
    assert_eq!(w.live("2")["tags"], json!(["小说"]));

    w.ok(&[&apply[..], &["--allow-new-tags"]].concat());
    assert_eq!(w.live("2")["tags"], json!(["小说", "科幻"]));
}

#[test]
fn books_are_tagged_with_approved_tags_only() {
    let w = World::new();
    w.ok(&["config", "set", "new_tags", "ask"]);
    {
        let mut site = w.site.lock().unwrap();
        site.works.get_mut("1").unwrap()["common_tags"] = json!(["经济学", "赠书"]);
        site.works.get_mut("2").unwrap()["common_tags"] = json!(["科幻", "刘慈欣"]);
        site.works.get_mut("3").unwrap()["common_tags"] = json!(["科幻小说"]);
    }
    w.fails(&["tag", "assign"], 2, "invalid_input");

    // 中断后从断点继续。
    w.ok(&["sync"]);
    w.site.lock().unwrap().blocked_work = Some("2");
    let (code, _) = w.run(&["sync", "--details"]);
    assert_eq!(code, 4);
    w.site.lock().unwrap().blocked_work = None;
    let resumed = w.ok(&["sync", "--details"]);
    let (had, new) = (
        &resumed["details"]["already_had"],
        &resumed["details"]["collected"],
    );
    assert!(had.as_u64() > Some(0), "{resumed}");
    assert_eq!(had.as_u64().unwrap() + new.as_u64().unwrap(), 4);
    assert_eq!(w.ok(&["sync", "--details"])["details"]["already_had"], 4);
    let common = w.ok(&["stats", "--by", "common-tag"]);
    assert_eq!(common["groups"]["common-tag"]["distinct"], 6, "含“无”");
    let common = w.ok(&["stats", "--by", "common-tag", "--min-count", "2"]);
    assert_eq!(common["groups"]["common-tag"]["distinct"], 0);
    let listed = w.ok(&["list", "--details", "--query", "三体"]);
    assert_eq!(
        listed["records"][0]["details"]["common_tags"],
        json!(["科幻", "刘慈欣"])
    );

    std::fs::write(
        w.path("proposal.csv"),
        "name,group,aliases,note\n科幻,主题,科幻小说,\n经济学,主题,,太少\n",
    )
    .unwrap();
    let proposed = w.ok(&[
        "tag",
        "export",
        "--from",
        "proposal.csv",
        "--min-count",
        "2",
        "-o",
        "tags.xlsx",
    ]);
    assert_eq!(proposed["too_few"], json!(["经济学"]));
    let rows = proposed["tags"].as_array().unwrap();
    let find = |name: &str| rows.iter().find(|r| r["name"] == name).unwrap();
    assert_eq!(find("小说")["approved"], true, "已有的标签要复用");
    assert_eq!(find("科幻")["approved"], false);
    assert_eq!(find("科幻")["count"], 2);

    // 原样读回：只保留已有的标签。
    let approved = w.ok(&["tag", "import", "tags.xlsx"]);
    assert!(!approved.to_string().contains("科幻"));

    // 用户涂绿批准，同时改了名字。
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    let green = rust_xlsxwriter::Format::new().set_background_color(0x00B050);
    sheet
        .write_row(0, 0, ["批准", "标签", "类别", "合并的写法", "原名"])
        .unwrap();
    sheet
        .write_row(1, 0, ["☐", "幻想", "主题", "科幻小说", "科幻"])
        .unwrap();
    sheet.write_string_with_format(1, 0, "☐", &green).unwrap();
    sheet
        .write_row(2, 0, ["☐", "小说", "主题", "", "小说"])
        .unwrap();
    book.save(w.path("filled.xlsx")).unwrap();
    let approved = w.ok(&["tag", "import", "filled.xlsx"]);
    let approved = approved["approved"].as_array().unwrap();
    let mut names: Vec<_> = approved
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["历史", "幻想", "经济"]);

    let assigned = w.ok(&["tag", "assign", "-o", "tagged.xlsx"]);
    assert_eq!(assigned["usage"]["幻想"], 2);
    let done = w.ok(&["import", "tagged.xlsx", "--apply"]);
    assert_eq!(done["summary"], json!({"applied": 2}));
    assert_eq!(w.live("2")["tags"], json!(["幻想"]));
    assert_eq!(w.live("2")["comment"], "朋友推荐");
    assert_eq!(
        w.live("1")["tags"],
        json!(["经济", "历史"]),
        "没有新标签的书不动"
    );

    // agent 的判断优先，但只能用批准过的标签，并保留原有的。
    std::fs::write(w.path("picks.csv"), "id,tags,unsure\n4,科幻,内容不像\n").unwrap();
    let assigned = w.ok(&["tag", "assign", "--from", "picks.csv", "-o", "picked.xlsx"]);
    assert_eq!(
        (&assigned["records"], &assigned["to_check"]),
        (&json!(1), &json!(1))
    );
    w.ok(&["import", "picked.xlsx", "--apply"]);
    assert_eq!(w.live("4")["tags"], json!(["小说", "幻想"]));
    std::fs::write(w.path("picks.csv"), "id,tags\n4,没批准\n").unwrap();
    w.fails(
        &["tag", "assign", "--from", "picks.csv"],
        2,
        "invalid_input",
    );
}

#[test]
fn statistics_count_filtered_books_and_admit_unclear_dates() {
    let w = World::new();
    {
        let mut site = w.site.lock().unwrap();
        site.works.get_mut("2").unwrap()["author"] = json!(["[中] 某作者", "[中]某作者"]);
    }
    w.ok(&["sync"]);
    w.ok(&["set", "4", "--rating", "4", "--apply"]);
    w.plan("id,new_status,read_date\n1,done,2013-05\n2,done,\n");
    w.ok(&[
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ]);

    let counts = |data: &Value, by: &str| -> Vec<(String, u64)> {
        let counts = data["groups"][by]["counts"].as_array().unwrap();
        let pair = |c: &Value| {
            (
                c["name"].as_str().unwrap().to_string(),
                c["count"].as_u64().unwrap(),
            )
        };
        counts.iter().map(pair).collect()
    };
    let pairs = |list: &[(&str, u64)]| -> Vec<(String, u64)> {
        list.iter().map(|(n, c)| (n.to_string(), *c)).collect()
    };
    let (_, out) = w.run(&["stats", "--status", "done"]);
    let data = &out["data"];
    assert_eq!(
        (&data["records"], &data["average_rating"]),
        (&json!(3), &json!(4.0))
    );
    // 填过读过日期的按它算；只有《三体》的日期说不准。
    assert_eq!(
        counts(data, "year"),
        pairs(&[("2026", 1), ("2019", 1), ("2013", 1)])
    );
    assert!(
        out["notices"][0].as_str().unwrap().contains("其中 1 条"),
        "{out}"
    );
    assert_eq!(counts(data, "creator"), pairs(&[("某作者", 3)]));
    assert_eq!(counts(data, "rating"), pairs(&[("无", 2), ("4 星", 1)]));

    let tags = w.ok(&["stats", "--by", "tag", "--limit", "1"]);
    assert_eq!(tags["groups"]["tag"]["distinct"], 4);
    assert_eq!(counts(&tags, "tag").len(), 1);
}

#[test]
fn lists_can_be_filtered_and_sorted() {
    let w = World::new();
    w.ok(&["set", "4", "--rating", "4", "--apply"]);
    let ids = |args: &[&str]| -> Vec<String> {
        let data = w.ok(&[&["list"], args].concat());
        let records = data["records"].as_array().unwrap();
        records
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&["--min-rating", "4"]), ["4"]);
    assert_eq!(ids(&["--rating", "-"]), ["3", "2", "1"]);
    assert_eq!(ids(&["--commented"]), ["4", "2"]);
    assert_eq!(ids(&["--uncommented", "--press", "出版"]), ["3", "1"]);
    assert_eq!(ids(&["--author", "没有这个人"]), [""; 0]);
    assert_eq!(ids(&["--sort", "rating"])[0], "4");
}

/// 《论自由》有两个译本，都没标记过；《活着》另有一版没标记过。
fn world_with_editions() -> World {
    let w = World::new();
    let mut site = w.site.lock().unwrap();
    for (id, title, isbn, translator) in [
        ("20", "论自由", "9787020042494", "甲"),
        ("21", "论自由（修订版）", "9787506365437", "乙"),
        ("22", "活着（精装）", "9787108009821", ""),
    ] {
        let (id, mut work) = work(id, title, Value::Null);
        work["isbn"] = json!(isbn);
        work["translator"] = json!([translator]);
        site.works.insert(id, work);
    }
    drop(site);
    w
}

#[test]
fn search_shows_editions_and_what_is_already_marked() {
    let w = world_with_editions();
    let found = w.ok(&["search", "论自由"]);
    assert_eq!(found["total"], 2);
    assert_eq!(found["works"][0]["creators"], json!(["某作者", "甲"]));
    assert_eq!(found["works"][1]["creators"], json!(["某作者", "乙"]));
    assert_eq!(found["works"][0]["record"], Value::Null);

    let found = w.ok(&["search", "活着"]);
    let marked: Vec<_> = found["works"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["record"]["status"].as_str())
        .collect();
    assert_eq!(marked, [None, Some("done")]);

    // ISBN 直接定位，并提到标记过的另一版。
    let found = w.ok(&["search", "978-7-108-00982-1"]);
    assert_eq!(found["works"][0]["id"], "22");
    assert_eq!(found["other_editions"][0]["id"], "4");
    assert_eq!(w.ok(&["search", "9787532736553"])["total"], 0);

    w.site.lock().unwrap().searches_left = Some(0);
    w.fails(&["search", "三体"], 4, "blocked");
}

#[test]
fn unmarked_books_are_added_by_id_isbn_or_link() {
    let w = world_with_editions();
    let link = "https://book.douban.com/subject/21/";
    let args = [
        "set",
        "702004249X",
        link,
        "--status",
        "读过",
        "--rating",
        "5",
    ];
    let preview = w.ok(&args);
    assert_eq!(preview["rows"][0]["work"]["translators"], json!(["甲"]));
    assert!(w.posts().is_empty());
    let added = w.ok(&[&args[..], &["--read-date", "2020", "--apply"]].concat());
    assert_eq!(added["summary"], json!({"applied": 2}));
    assert_eq!(w.live("21")["rating"]["value"], 5);
    let shown = w.ok(&["show", link]);
    assert_eq!(shown["record"]["done_date"], "2020");
    assert_eq!(shown["other_editions"][0]["id"], "20");

    // 标记过别的版本时提醒，但不阻止。
    let (code, out) = w.run(&["set", "22", "--status", "wish", "--apply"]);
    assert_eq!(code, 0);
    assert!(out["notices"].to_string().contains("另一个版本"), "{out}");
    assert_eq!(w.live("22")["status"], "mark");

    w.fails(&["set", "论自由", "--status", "done"], 2, "invalid_input");
    // 一套书的全本和分册可能共用 ISBN，不能替用户选。
    w.site.lock().unwrap().works.get_mut("20").unwrap()["isbn"] = json!("9787506365437");
    let message = w.fails(
        &["set", "9787506365437", "--status", "done"],
        2,
        "invalid_input",
    );
    assert!(
        message.contains("ID 20") && message.contains("ID 21"),
        "{message}"
    );
    w.fails(
        &["set", "9787532736553", "--status", "done"],
        2,
        "invalid_input",
    );
    w.fails(&["set", "777", "--status", "done"], 2, "not_found");
    let (code, _) = w.run(&["set", "9", "--rating", "5"]);
    assert_eq!(code, 5, "新增时要指定状态");
    w.ok(&["config", "set", "write_batch", "deny"]);
    w.fails(
        &["set", "20", "21", "--rating", "4", "--apply"],
        6,
        "write_denied",
    );
}

#[test]
fn a_list_of_titles_becomes_a_plan_for_adding_books() {
    let w = world_with_editions();
    std::fs::write(
        w.path("books.txt"),
        "《论自由》\n\n9787108009821\n没标记过的书 某作者\n三体\n查无此书\nhttps://book.douban.com/subject/22/\n",
    )
    .unwrap();
    // 次数用完后等一会儿，再从断点继续。
    {
        let mut site = w.site.lock().unwrap();
        site.searches_left = Some(1);
        site.searches_after_waiting = Some(9);
    }
    let search = ["search", "--from", "books.txt", "--status", "读过", "-o"];
    let found = w.ok(&[&search[..], &["found.csv"]].concat());
    assert_eq!(
        found["summary"],
        json!({"choose": 1, "exact": 3, "marked": 1, "not_found": 1})
    );
    w.ok(&[&search[..], &["found.xlsx"]].concat());

    // 能确定的已经填好；有两个版本的由用户选一行。
    let csv = std::fs::read_to_string(w.path("found.csv")).unwrap();
    w.plan(&fill_status(&csv, &["21"]));
    let added = w.ok(&["import", "plan.csv", "--apply"]);
    assert_eq!(added["summary"], json!({"applied": 3}));
    for (id, status) in [("9", "done"), ("21", "done"), ("22", "done"), ("2", "mark")] {
        assert_eq!(w.live(id)["status"], status, "{id}");
    }
    assert_eq!(w.live("20"), Value::Null);
    let again = w.ok(&["import", "plan.csv", "--apply"]);
    assert_eq!(again["summary"], json!({"unchanged": 3}));

    // 整批撤销就是删掉这几条新记录。
    w.ok(&["undo", added["batch"].as_str().unwrap(), "--apply"]);
    assert_eq!(w.live("21"), Value::Null);

    // 查找之后又在手机上标记过的，不覆盖。
    w.site.lock().unwrap().works.get_mut("9").unwrap()["interest"] =
        interest("doing", "手机上标的", &[], "2026-12-30");
    let (code, out) = w.run(&["import", "plan.csv", "--apply"]);
    assert_eq!(code, 5);
    assert_eq!(out["data"]["summary"]["conflict"], 1);
    assert_eq!(w.live("9")["comment"], "手机上标的");
}

#[test]
fn a_batch_search_that_stays_blocked_keeps_what_it_found() {
    let w = world_with_editions();
    w.site.lock().unwrap().searches_left = Some(1);
    let args = ["search", "--from", "-", "-o", "found.csv"];
    let blocked = |w: &World| {
        let (code, out) = w.run_with_input(&args, "没标记过的书\n论自由\n");
        (code, out["data"]["summary"].clone())
    };
    assert_eq!(blocked(&w), (4, json!({"exact": 1, "pending": 1})));
    let csv = std::fs::read_to_string(w.path("found.csv")).unwrap();
    assert!(
        csv.contains("没标记过的书") && csv.contains("还没有查"),
        "{csv}"
    );
}

/// 除了图书，还有一部电影、一部剧集、一张唱片和一个游戏，都已同步。
fn world_with_every_kind() -> World {
    let w = World::new();
    {
        let mut site = w.site.lock().unwrap();
        let mut add = |id: &str, kind: &str, title: &str, interest: Value, fields: Value| {
            let mut work = json!({"id": id, "type": kind, "title": title, "interest": interest});
            let fields = fields.as_object().unwrap().clone();
            work.as_object_mut().unwrap().extend(fields);
            site.works.insert(id.into(), work);
        };
        let film = json!({
            "directors": [{"name": "某导演"}], "actors": [{"name": "某演员"}],
            "genres": ["科幻"], "countries": ["美国"], "pubdate": ["2010-07-16(美国)"],
        });
        add(
            "51",
            "movie",
            "盗梦空间",
            interest("mark", "", &[], "2016-01-01"),
            film.clone(),
        );
        add(
            "52",
            "tv",
            "某剧集",
            interest("doing", "", &[], "2017-01-01"),
            film.clone(),
        );
        add("53", "movie", "没标记过的电影", Value::Null, film);
        add(
            "61",
            "music",
            "范特西",
            interest("done", "", &["流行"], "2018-01-01"),
            json!({"singer": [{"name": "周杰伦"}], "publisher": ["BMG"], "genres": ["流行"]}),
        );
        add(
            "71",
            "game",
            "空洞骑士",
            interest("mark", "", &[], "2018-01-02"),
            json!({"developers": ["Team Cherry"], "platforms": [{"cn_name": "PC"}]}),
        );
        add("81", "drama", "某舞台剧", Value::Null, json!({}));
    }
    w.ok(&["sync"]);
    w
}

fn ids(data: &Value) -> Vec<&str> {
    ids_in(&data["records"])
}

fn ids_in(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap().iter();
    list.map(|r| r["id"].as_str().unwrap()).collect()
}

#[test]
fn every_kind_is_synced_filtered_and_counted() {
    let w = world_with_every_kind();
    let synced = w.ok(&["sync"]);
    assert_eq!(synced["complete"], true);
    assert_eq!(
        synced["by_kind"],
        json!({
            "book": {"wish": 3, "done": 1}, "movie": {"wish": 1}, "tv": {"doing": 1},
            "music": {"done": 1}, "game": {"wish": 1},
        })
    );
    assert_eq!(w.ok(&["sync", "--kind", "影视"])["records"], 2);

    assert_eq!(w.ok(&["list"])["total"], 8);
    assert_eq!(ids(&w.ok(&["list", "--kind", "影视"])), ["52", "51"]);
    assert_eq!(ids(&w.ok(&["list", "--kind", "tv,game"])), ["71", "52"]);
    assert_eq!(ids(&w.ok(&["list", "--status", "想看"])), ["51"]);
    assert_eq!(ids(&w.ok(&["list", "--status", "想看,在看"])), ["52", "51"]);
    assert_eq!(
        ids(&w.ok(&["list", "--status", "done,doing"])),
        ["4", "61", "52"]
    );
    assert_eq!(
        ids(&w.ok(&["list", "--status", "done", "--status", "doing"])),
        ["4", "61", "52"]
    );
    assert_eq!(w.ok(&["stats", "--status", "done,doing"])["records"], 3);
    assert_eq!(w.ok(&["list", "--status", "wish"])["total"], 5);
    w.fails(&["list", "--status", "done,未知"], 2, "invalid_input");
    assert_eq!(ids(&w.ok(&["list", "--creator", "team"])), ["71"]);
    assert_eq!(ids(&w.ok(&["list", "--query", "某演员"])), ["52", "51"]);
    w.fails(&["list", "--kind", "电台"], 2, "invalid_input");

    let film = &w.ok(&["show", "51"]);
    assert_eq!(film["url"], "https://movie.douban.com/subject/51/");
    assert_eq!(
        (&film["work"]["creators"], &film["work"]["pubdate"]),
        (&json!(["某导演"]), &json!("2010-07-16"))
    );

    let stats = w.ok(&["stats"]);
    let names = |by: &str| -> Vec<String> {
        let counts = stats["groups"][by]["counts"].as_array().unwrap();
        let one = |c: &Value| format!("{} {}", c["name"].as_str().unwrap(), c["count"]);
        counts.iter().map(one).collect()
    };
    assert_eq!(
        names("kind"),
        ["图书 4", "剧集 1", "游戏 1", "电影 1", "音乐 1"]
    );
    assert!(names("status").contains(&"在看 1".to_string()));
    assert_eq!(names("actor"), ["某演员 2"], "没有演员的类型不计入");
    let books = w.ok(&["stats", "--kind", "book"]);
    assert!(books["groups"]["kind"].is_null() && books["groups"]["genre"].is_null());
}

#[test]
fn each_kind_is_edited_with_its_own_words() {
    let w = world_with_every_kind();
    let accept = ["--on-date-change", "accept", "--apply"];
    let set = |args: &[&str]| w.run(&[&["set"], args, &accept].concat());
    for (id, status, path) in [
        ("51", "看过", "/rexxar/api/v2/movie/51/done"),
        ("52", "看过", "/rexxar/api/v2/tv/52/done"),
        ("53", "想看", "/rexxar/api/v2/movie/53/mark"),
        ("71", "在玩", "/rexxar/api/v2/game/71/doing"),
        ("61", "done", "/rexxar/api/v2/music/61/done"),
    ] {
        let (code, out) = set(&[id, "--status", status, "--comment", "试"]);
        assert_eq!(code, 0, "{out:#}");
        assert_eq!(w.posts().last().unwrap().0, path);
    }

    let written = w.posts().len();
    for (id, status, reason) in [
        ("51", "读过", "看过"),
        ("1", "看过", "读过"),
        ("51", "在看", "没有“在看”"),
    ] {
        let (code, out) = set(&[id, "--status", status]);
        assert_eq!(code, 5);
        let error = out["data"]["rows"][0]["error"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
    }
    assert!(
        w.fails(&["show", "81"], 2, "invalid_input")
            .contains("某舞台剧")
    );
    w.fails(&["set", "404", "--status", "done"], 2, "not_found");
    assert_eq!(w.posts().len(), written);

    w.ok(&["delete", "52", "--apply"]);
    assert_eq!(w.live("52"), Value::Null);
    let batch = w.ok(&["history", "--id", "52"])["writes"][0]["batch"].clone();
    w.ok(&["undo", batch.as_str().unwrap(), "--apply"]);
    assert_eq!(w.live("52")["status"], "done");
}

#[test]
fn a_plan_can_mix_kinds() {
    use calamine::Reader;
    let w = world_with_every_kind();
    w.ok(&["export", "-o", "all.xlsx"]);
    let mut book = calamine::open_workbook_auto(w.path("all.xlsx")).unwrap();
    let sheet = book.worksheet_range("修改清单").unwrap();
    let head: Vec<String> = sheet
        .rows()
        .next()
        .unwrap()
        .iter()
        .map(|c| c.to_string())
        .collect();
    for name in ["类型", "标题", "创作者", "完成日期"] {
        assert!(head.contains(&name.to_string()), "{head:?}");
    }
    w.ok(&["export", "--kind", "影视", "-o", "films.xlsx"]);
    let mut book = calamine::open_workbook_auto(w.path("films.xlsx")).unwrap();
    let sheet = book.worksheet_range("修改清单").unwrap();
    let head: Vec<String> = sheet
        .rows()
        .next()
        .unwrap()
        .iter()
        .map(|c| c.to_string())
        .collect();
    for name in ["导演", "看过日期"] {
        assert!(head.contains(&name.to_string()), "{head:?}");
    }

    // 没有写类型的，查出来再用；写了的直接用。
    w.plan("ID,类型,新状态,看过日期\n1,,读过,\n51,电影,看过,2016-02\n53,,想看,\n71,游戏,玩过,\n");
    let args = [
        "import",
        "plan.csv",
        "--apply",
        "--on-date-change",
        "accept",
    ];
    assert_eq!(w.ok(&args)["summary"], json!({"applied": 4}));
    assert_eq!(w.live("53")["status"], "mark");
    assert_eq!(ids(&w.ok(&["list", "--status", "看过"])), ["51"]);
    assert_eq!(w.ok(&["show", "51"])["record"]["done_date"], "2016-02");
}

#[test]
fn films_are_found_by_either_title() {
    let w = world_with_every_kind();
    let found = w.ok(&["search", "剧集", "--kind", "movie"]);
    assert_eq!(found["works"][0]["kind"], "tv");
    assert_eq!(found["works"][0]["record"]["state"], Value::Null);
    assert_eq!(found["works"][0]["record"]["status"], "doing");

    // “想看”只能是影视，不必再写 --kind。
    std::fs::write(w.path("films.txt"), "没标记过的电影\n盗梦空间\n").unwrap();
    w.ok(&[
        "search",
        "--from",
        "films.txt",
        "--status",
        "想看",
        "-o",
        "found.csv",
    ]);
    let csv = std::fs::read_to_string(w.path("found.csv")).unwrap();
    assert!(csv.contains("想看"), "{csv}");
    assert_eq!(
        w.ok(&["import", "found.csv"])["summary"],
        json!({"planned": 1})
    );
    let args = [
        "search",
        "--from",
        "films.txt",
        "--kind",
        "book",
        "--status",
        "想看",
    ];
    w.fails(&args, 2, "invalid_input");
}

#[test]
fn kinds_never_synced_are_pointed_out_once() {
    let w = World::new();
    let db = rusqlite::Connection::open(w.path("42.db")).unwrap();
    let forget = "DELETE FROM meta WHERE key LIKE 'last_sync:%'";
    assert_eq!(db.execute(forget, []).unwrap(), 3);
    let notices = |args: &[&str]| w.run(args).1["notices"].to_string();
    assert!(notices(&["list"]).contains("影视、音乐、游戏还没有同步过"));
    assert!(!notices(&["list"]).contains("还没有同步过"));
    assert!(notices(&["list", "--kind", "music"]).contains("音乐还没有同步过"));
    assert!(!notices(&["list", "--kind", "book"]).contains("还没有同步过"));
}

const OTHER_GROUP: &str = "https://www.douban.com/group/98/";

fn world_with_articles() -> World {
    let w = World::new();
    let user = json!({"type": "user", "id": "77", "name": "某人"});
    let other = json!({"type": "user", "id": "78", "name": "别人"});
    let group = |id: &str, name: &str| json!({"type": "group", "id": id, "name": name});
    w.site.lock().unwrap().articles = vec![
        (
            "topic",
            "10",
            json!({
                "id": "10", "title": "译本怎么选", "abstract": "想读康德", "user": user, "group": group("99", "读书&写作"),
                "url": "https://www.douban.com/group/topic/10/?_spm_id=QUJD", "like_count": 5,
                "create_time": "2026-01-01 00:00:00", "content": "<p>三大批判的<b>译本</b></p>",
            }),
        ),
        (
            "topic",
            "11",
            json!({
                "id": "11", "title": "求推荐译者", "abstract": "", "user": other, "group": group("98", "别的小组"),
                "url": "https://www.douban.com/group/topic/11/?_spm_id=REVG",
                "create_time": "2026-01-05 00:00:00", "content": "<p>哪个康德译本好？</p>",
            }),
        ),
        (
            "note",
            "20",
            json!({
                "id": "20", "title": "康德译本比较", "abstract": "几种", "user": user, "likers_count": 9,
                "url": "https://www.douban.com/note/20/",
                "create_time": "2025-01-01 00:00:00", "content": "<h2>甲</h2><p>正文</p>",
            }),
        ),
        (
            "note",
            "21",
            json!({
                "id": "21", "title": "译事杂记", "abstract": "无关", "user": user,
                "url": "https://www.douban.com/note/21/",
                "create_time": "2024-01-01 00:00:00", "content": "<p>也没有提到</p>",
            }),
        ),
        (
            "review",
            "30",
            json!({
                "id": "30", "title": "好书", "abstract": "康德的这个译本很好", "user": other,
                "subject": {"title": "活着"}, "uri": "douban://douban.com/review/30",
                "create_time": "2023-01-01 00:00:00", "content": "<p>正文</p>",
            }),
        ),
    ];
    w
}

/// 结果的 ID 和相符之处。
fn matches(found: &Value) -> Vec<(&str, &str)> {
    let posts = found["posts"].as_array().unwrap().iter();
    posts
        .map(|p| (p["id"].as_str().unwrap(), p["match"].as_str().unwrap()))
        .collect()
}

#[test]
fn articles_from_every_source_are_merged_and_verified() {
    let w = world_with_articles();
    let found = w.ok(&["search", "康德", "译本", "--kind", "社区"]);
    assert_eq!(
        matches(&found),
        [
            ("20", "title"),
            ("10", "text"),
            ("30", "text"),
            ("11", "unchecked"),
            ("21", "unchecked")
        ]
    );
    // 几个入口各给出一部分信息。
    let topic = &found["posts"][1];
    assert_eq!(topic["about"], "读书&写作");
    assert_eq!(topic["author"]["name"], "某人");
    assert_eq!(
        topic["url"],
        "https://www.douban.com/group/topic/10/?_spm_id=QUJD"
    );
    assert_eq!(found["by_match"]["unchecked"], 2);

    // 读正文后，相符的留下，不相符的去掉；读过的不再读。
    for _ in 0..2 {
        let found = w.ok(&["search", "康德 译本", "--kind", "社区", "--full"]);
        assert_eq!(
            matches(&found),
            [
                ("20", "title"),
                ("10", "text"),
                ("30", "text"),
                ("11", "text")
            ]
        );
        assert_eq!(found["posts"][3]["passage"], "哪个康德译本好？");
    }
    assert_eq!(w.site.lock().unwrap().articles_read, ["11", "21"]);

    let exact = w.ok(&[
        "search",
        "\"康德译本\"",
        "--kind",
        "note,review",
        "--sort",
        "time",
    ]);
    assert_eq!(matches(&exact)[0], ("20", "title"));
    assert_eq!(exact["by_match"]["unchecked"], 2);
}

#[test]
fn articles_are_searched_within_a_group_person_or_work() {
    let w = world_with_articles();
    // 小组可以写名字、ID 或链接。
    for group in ["写作", "https://www.douban.com/group/99/?ref=x"] {
        let found = w.ok(&["search", "译本", "--of", group]);
        assert_eq!(matches(&found), [("10", "title")], "{group}");
    }
    let link = "https://www.douban.com/people/someone/";
    let found = w.ok(&["search", "译本", "--of", link]);
    assert_eq!(matches(&found), [("20", "title"), ("40", "title")]);
    let found = w.ok(&["search", "译", "--of", link, "--of", OTHER_GROUP]);
    assert_eq!(found["total"], 0);
    let found = w.ok(&["search", "译", "--of", link, "--of", "写作"]);
    assert_eq!(matches(&found), [("10", "title")]);
    let found = w.ok(&["search", "译", "--of", "写作", "--of", OTHER_GROUP]);
    assert_eq!(matches(&found), [("10", "title"), ("11", "title")]);
    let found = w.ok(&["search", "译本", "--of", "4"]);
    assert_eq!(matches(&found), [("30", "text")]);
    assert_eq!(found["posts"][0]["about"], "活着");

    for args in [
        &["search", "译本", "--of", link, "--kind", "帖子"][..],
        &["search", "译本", "--of", "没加入的组"],
        &["search", "译本", "--of", "写作", "--of", "4"],
        &["search", "译本", "--of", "写作", "--kind", "日记"],
        &["search", "译本", "--kind", "图书,日记"],
        &["search", "译本", "--kind", "图书", "--of", link],
        &["search", "译本", "--full"],
        &["search", "译本", "-o", "a.xlsx"],
        &["search", "译本", "--kind", "社区", "-o", "a.txt"],
    ] {
        w.fails(args, 2, "invalid_input");
    }
}

#[test]
fn a_blocked_source_does_not_lose_the_others() {
    let w = world_with_articles();
    w.site.lock().unwrap().mixed_left = Some(0);
    let (code, body) = w.run(&["search", "康德译本", "--kind", "社区"]);
    assert_eq!(code, 0);
    assert_eq!(matches(&body["data"])[0], ("20", "title"));
    assert!(body["notices"].to_string().contains("综合搜索"), "{body}");
    // 只有这一个入口时，如实报告被限流。
    w.fails(&["search", "康德译本", "--kind", "评论"], 4, "blocked");
}

#[test]
fn articles_are_read_in_full_and_saved() {
    let w = world_with_articles();
    let (topic, note) = (
        "https://www.douban.com/group/topic/10/?_spm_id=QUJD",
        "https://www.douban.com/note/20/",
    );
    let shown = w.ok(&["show", topic]);
    assert_eq!(shown["posts"][0]["text"], "三大批判的**译本**");
    assert_eq!(shown["posts"][0]["comments"], Value::Null);
    let shown = w.ok(&["show", topic, "--replies"]);
    let comments = &shown["posts"][0]["comments"];
    assert_eq!(comments[0]["text"], "说得好");
    assert_eq!(comments[1]["reply_to"], "读者");

    let saved = w.ok(&["show", topic, note, "-o", "文章"]);
    assert_eq!(saved["posts"].as_array().unwrap().len(), 2);
    let text = std::fs::read_to_string(w.path("文章/康德译本比较 20.md")).unwrap();
    assert!(
        text.starts_with("---\ntitle: \"康德译本比较\"\n作者: \"某人\"\n"),
        "{text}"
    );
    assert!(
        text.contains(note) && text.ends_with("## 甲\n\n正文\n"),
        "{text}"
    );
    w.fails(&["show", note, "-o", "文章"], 2, "invalid_input");
    w.ok(&["show", note, "-o", "文章", "--force"]);

    // 缺少来源标记的链接打不开，一篇失败不影响其他篇。
    let bare = "https://www.douban.com/group/topic/10/";
    w.fails(&["show", bare], 2, "invalid_input");
    let (code, body) = w.run(&["show", bare, note]);
    assert_eq!(code, 5);
    assert_eq!(body["data"]["posts"][0]["id"], "20");
    assert_eq!(body["data"]["failed"][0]["url"], bare);
    w.fails(&["show", note, "4"], 2, "invalid_input");

    let found = w.ok(&[
        "search",
        "译本",
        "--kind",
        "日记",
        "-o",
        "结果.csv",
        "--limit",
        "1",
    ]);
    assert_eq!(found["posts"].as_array().unwrap().len(), 1);
    let table = std::fs::read_to_string(w.path("结果.csv")).unwrap();
    assert!(table.contains("日记,康德译本比较,某人"), "{table}");
    w.ok(&["search", "译本", "--kind", "日记", "-o", "结果.xlsx"]);
}

/// 两个自己的豆列和一个关注的。
fn world_with_doulists() -> World {
    let w = world_with_articles();
    let list = |id: &str, name: &str, own, items: &[(&str, &str, &str)]| FakeDoulist {
        id: id.into(),
        name: name.into(),
        own,
        private: id == "50001",
        about: "旧介绍".into(),
        items: (items.iter())
            .map(|(cate, id, comment)| (cate.to_string(), id.to_string(), comment.to_string()))
            .collect(),
    };
    // 第二页才有文章。
    let mut long = vec![("", "", ""); 25];
    long.push(("1012", "30", ""));
    let mut site = w.site.lock().unwrap();
    site.doulists = vec![
        list(
            "50001",
            "待读",
            true,
            &[
                ("1001", "9", "朋友提到"),
                ("1015", "20", ""),
                ("1001", "4", ""),
                ("1013", "10", "译本"),
                ("", "", ""),
            ],
        ),
        list("50002", "康德资料", true, &[("1015", "20", "")]),
        list("50003", "别人的康德", false, &long),
    ];
    site.my_topics = BTreeMap::from([
        ("publish", vec!["10"]),
        ("reply", vec!["11"]),
        ("likes", vec!["10", "11"]),
    ]);
    drop(site);
    w
}

#[test]
fn collected_articles_are_searched_and_listed() {
    let w = world_with_doulists();
    let found = w.ok(&["search", "康德", "--in", "豆列"]);
    assert_eq!(
        matches(&found),
        [("20", "title"), ("10", "text"), ("30", "text")]
    );
    // 几个豆列都收了的，只列一次。
    assert_eq!(found["posts"][0]["doulists"], json!(["待读", "康德资料"]));

    for list in ["待读", "https://www.douban.com/doulist/50001/"] {
        let found = w.ok(&["search", "译本", "--of", list]);
        assert_eq!(
            matches(&found),
            [("20", "title"), ("10", "title")],
            "{list}"
        );
    }
    let liked = w.ok(&["search", "译本", "--in", "喜欢过", "--full"]);
    assert_eq!(matches(&liked), [("10", "title"), ("11", "text")]);
    // 名字重复时要说清是哪一个。
    let several = w.fails(&["search", "译", "--of", "康德"], 2, "invalid_input");
    assert!(
        several.contains("康德资料") && several.contains("别人的康德"),
        "{several}"
    );
    for args in [
        &["search", "康德", "--of", "没有的豆列"][..],
        &["search", "康德", "--in", "豆列", "--kind", "图书"],
        &["search", "康德", "--in", "豆列", "--of", "待读"],
        &["search", "康德", "--in", "喜欢过", "--of", SOMEONE],
        &["search", "康德", "--in", "喜欢过", "--kind", "日记"],
    ] {
        w.fails(args, 2, "invalid_input");
    }
}

const SOMEONE: &str = "https://www.douban.com/people/someone/";

#[test]
fn what_an_object_holds_is_listed_and_exported_the_same_way() {
    let w = world_with_doulists();
    let replied = w.ok(&["list", "回复过"]);
    assert_eq!(ids_in(&replied["posts"]), ["11"]);
    // 页面上只有最后回复的时间，不能当成发表时间。
    assert_eq!(replied["posts"][0]["created_at"], "");
    let mine = w.ok(&["list", "帖子"]);
    assert_eq!(ids_in(&mine["posts"]), ["10"]);
    assert_eq!(mine["posts"][0]["author"]["name"], "测试");
    let same = w.ok(&["list", "topics", "--of", "我"]);
    assert_eq!(same, mine);

    let notes = w.ok(&["list", "日记", "--of", SOMEONE, "--limit", "1"]);
    assert_eq!(
        (&notes["total"], &notes["returned"]),
        (&json!(2), &json!(1))
    );
    let notes = w.ok(&["list", "日记", "--of", SOMEONE, "--sort", "time"]);
    assert_eq!(ids_in(&notes["posts"]), ["20", "21"]);
    let (_, all) = w.run(&["list", "社区", "--of", SOMEONE]);
    // 几种文章放在一起时，新的在前。
    assert_eq!(ids_in(&all["data"]["posts"]), ["40", "20", "21"]);
    assert!(all["notices"].to_string().contains("没有包括帖子"), "{all}");
    let reviews = w.ok(&["list", "--of", "4"]);
    assert_eq!(ids_in(&reviews["posts"]), ["30"]);

    let saved = w.ok(&["export", "日记", "--of", SOMEONE, "-o", "日记"]);
    assert_eq!(saved["posts"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read_dir(w.path("日记")).unwrap().count(), 2);
    w.ok(&["export", "喜欢过", "-o", "喜欢过.csv"]);
    let table = std::fs::read_to_string(w.path("喜欢过.csv")).unwrap();
    assert_eq!(table.lines().count(), 3, "{table}");

    for args in [
        &["list", "喜欢过", "--of", SOMEONE][..],
        &["list", "标签", "--of", SOMEONE],
        &["list", "帖子", "--of", SOMEONE],
        &["list", "豆列", "--of", "4"],
        &["list", "日记", "--status", "读过"],
        &["list", "日记", "--sort", "rating"],
        &["list", "--sort", "likes"],
        &["export", "日记", "--of", SOMEONE],
        &["export", "豆列"],
    ] {
        w.fails(args, 2, "invalid_input");
    }
}

#[test]
fn a_doulist_is_shown_saved_and_turned_into_a_plan() {
    let w = world_with_doulists();
    let link = "https://www.douban.com/doulist/50001/";
    let (_, body) = w.run(&["list", "--of", link]);
    let (data, notices) = (&body["data"], body["notices"].to_string());
    assert_eq!(data["doulist"]["name"], "待读");
    assert_eq!(ids_in(&data["items"]), ["9", "20", "4", "10"]);
    assert_eq!(data["items"][0]["doulist_comment"], "朋友提到");
    assert_eq!(data["items"][0]["record"], Value::Null);
    assert_eq!(data["items"][2]["record"]["status"], "done");
    assert!(notices.contains("1 条"), "{notices}");

    let books = w.ok(&["list", "--of", "待读", "--kind", "图书", "--limit", "1"]);
    assert_eq!(
        (&books["total"], ids_in(&books["items"])),
        (&json!(2), vec!["9"])
    );

    let saved = w.ok(&["export", "--of", link, "--kind", "社区", "-o", "文章"]);
    let count = saved["posts"].as_array().unwrap().len();
    let files = std::fs::read_dir(w.path("文章")).unwrap().count();
    assert_eq!((count, files), (2, 2));

    let plan = w.ok(&["export", "--of", "待读", "-o", "plan.csv"]);
    assert_eq!((&plan["works"], &plan["unmarked"]), (&json!(2), &json!(1)));
    let text = std::fs::read_to_string(w.path("plan.csv")).unwrap();
    let text = fill_status(&text, &["9"]);
    w.plan(&text);
    w.ok(&["import", "plan.csv", "--apply"]);
    assert_eq!(w.live("9")["status"], "done");
    assert_eq!(w.live("4")["comment"], "好");
    w.fails(&["export", "--of", "康德资料"], 2, "invalid_input");
    w.fails(
        &["list", "--of", "https://www.douban.com/doulist/1/"],
        2,
        "invalid_input",
    );
}

#[test]
fn own_doulists_are_changed_only_with_consent() {
    let w = world_with_doulists();
    let lists = w.ok(&["list", "豆列"]);
    assert_eq!(ids_in(&lists["doulists"]), ["50001", "50002", "50003"]);
    let items = |id: &str| {
        let site = w.site.lock().unwrap();
        let list = site.doulists.iter().find(|d| d.id == id).unwrap();
        let items = list.items.iter().map(|i| (i.1.clone(), i.2.clone()));
        items.collect::<Vec<_>>()
    };
    let entry = |id: &str, comment: &str| (id.to_string(), comment.to_string());

    let review = "https://book.douban.com/review/30/";
    let note = "https://www.douban.com/note/20/";
    let add = ["add", "9", review, note, "--to", "康德资料"];
    assert_eq!(
        outcomes(&w.ok(&add)),
        ["planned", "planned", "unchanged"],
        "默认只预览"
    );
    assert_eq!(items("50002").len(), 1);
    let done = w.ok(&[&add[..], &["--apply"]].concat());
    assert_eq!(outcomes(&done), ["applied", "applied", "unchanged"]);
    assert_eq!(
        items("50002"),
        [entry("30", ""), entry("9", ""), entry("20", "")]
    );

    // 已经在里面的只改附言；不写附言就不动它。
    let comment = ["add", "9", "--to", "50002", "--comment", "要读", "--apply"];
    assert_eq!(outcomes(&w.ok(&comment)), ["applied"]);
    let again = w.ok(&["add", "9", "--to", "50002", "--apply"]);
    assert_eq!(outcomes(&again), ["unchanged"]);
    assert_eq!(items("50002")[1], entry("9", "要读"));

    let remove = ["remove", "9", "1", "--from", "50002"];
    let preview = w.ok(&remove);
    assert_eq!(outcomes(&preview), ["planned", "unchanged"]);
    assert_eq!(preview["rows"][0]["comment_before"], "要读");
    w.ok(&[&remove[..], &["--apply"]].concat());
    assert_eq!(items("50002"), [entry("30", ""), entry("20", "")]);

    // 写入已生效但回应丢了，读回来就知道成功了。
    w.site.lock().unwrap().drop_replies = vec![Fault::SilentWrite];
    let lost = w.ok(&["add", "4", "--to", "50002", "--apply"]);
    assert_eq!(outcomes(&lost), ["applied"]);

    w.ok(&["new", "豆列", "新的", "--private"]);
    assert_eq!(w.site.lock().unwrap().doulists.len(), 3);
    let new = w.ok(&["new", "豆列", "新的", "--private", "--apply"]);
    assert_eq!(new["id"], "50009");
    assert!(w.site.lock().unwrap().doulists[3].private);

    let written = w.posts().len();
    w.fails(
        &["add", "9", "--to", "50003", "--apply"],
        2,
        "invalid_input",
    );
    w.fails(&["add", "777", "--to", "50002", "--apply"], 2, "not_found");
    w.ok(&["config", "set", "write_delete", "deny"]);
    let (code, _) = w.run(&["remove", "4", "--from", "50002", "--apply"]);
    assert_ne!(code, 0);
    assert_eq!(w.posts().len(), written);
}

/// 动态里的一条广播；`body` 是时间之前的部分。
fn update(id: &str, time: &str, action: &str, body: &str) -> String {
    format!(
        "<div class=\"new-status status-wrapper\" data-sid=\"{id}\" data-uid=\"77\">\
         <div class=\"hd\" data-status-url=\"https://www.douban.com/people/77/status/{id}/?_spm_id=QUJD\">\
         <a href=\"https://www.douban.com/people/someone/\" onclick=\"x\" class=\"lnk-people\">某人</a> {action}</div>{body}\
         <span class=\"created_at\" title=\"{time}\"></span></div>"
    )
}

#[test]
fn updates_are_listed_with_what_is_new_since_last_time() {
    let w = world_with_articles();
    let mark = "<div class=\"block-subject\"><div class=\"title\"><a>某书</a></div><span class=\"allstar35\"></span><strong>7.4</strong></div></div>";
    let rated = format!(
        "<blockquote><span class=\"rating-stars\">&#9733;&#9733;&#9733;&#9733;&#9734;</span> <p>不错</p></blockquote>{mark}"
    );
    let share =
        "<blockquote>值得看</blockquote><div class=\"title\"><a>某篇文章</a></div><p>原文</p>";
    let said = "<blockquote class=quote-clamp><p>今天很好</p></blockquote>";
    w.site.lock().unwrap().feed = vec![
        update("3", "2026-12-30 12:00:00", "读过", &rated),
        update("2", "2026-12-30 11:00:00", "转发：", share),
        update("1", "2026-12-30 10:00:00", "说：", said),
    ];
    let headings = |data: &Value| -> Vec<String> {
        let posts = data["posts"].as_array().unwrap().iter();
        let title = |p: &Value| format!("{}|{}", p["title"], p["excerpt"]).replace('"', "");
        posts.map(title).collect()
    };
    let (_, first) = w.run(&["list", "动态", "--new"]);
    assert!(first["notices"].to_string().contains("第一次"), "{first}");
    assert_eq!(
        headings(&first["data"]),
        [
            "读过《某书》，4 星|不错",
            "转发：某篇文章|值得看",
            "|今天很好"
        ]
    );
    assert_eq!(first["data"]["posts"][0]["author"]["name"], "某人");

    assert_eq!(w.ok(&["list", "动态", "--new"])["returned"], 0);
    let newer = |id, time| update(id, time, "说：", said);
    let mut feed = vec![
        newer("6", "2026-12-30 15:00:00"),
        newer("5", "2026-12-30 14:00:00"),
        newer("4", "2026-12-30 13:00:00"),
    ];
    w.site.lock().unwrap().feed.splice(0..0, feed.drain(..));
    // 新的有几条就列几条，会一直翻到上次看到的地方。
    let new = w.ok(&["list", "动态", "--new"]);
    assert_eq!(ids_in(&new["posts"]), ["6", "5", "4"]);
    let again = w.ok(&["list", "动态", "--limit", "1"]);
    assert_eq!(
        (&again["posts"][0]["new"], &again["more"]),
        (&json!(false), &json!(true))
    );

    // 小组按最后回复的时间算，广告不要。
    let topics = w.ok(&["list", "--of", OTHER_GROUP]);
    assert_eq!(ids_in(&topics["posts"]), ["63", "62"]);
    assert_eq!(topics["posts"][0]["active_at"], "2026-12-30 10:00:00");
    let topics = w.ok(&["list", "小组动态"]);
    assert_eq!(topics["posts"][0]["about"], "读书&写作");
    assert_eq!(topics["posts"][0]["created_at"], "");

    let notices = w.ok(&["list", "提醒", "--new"]);
    let notice = &notices["notifications"][0];
    assert_eq!(
        (&notice["text"], &notice["url"]),
        (
            &json!("某人 赞了 日记"),
            &json!("https://www.douban.com/note/20/")
        )
    );
    assert_eq!(w.ok(&["list", "提醒", "--new"])["returned"], 0);
    assert_eq!(w.ok(&["list", "提醒"])["returned"], 2);
    w.fails(&["list", "豆列", "--new"], 2, "invalid_input");
    w.fails(&["list", "日记", "--new"], 2, "invalid_input");
}

#[test]
fn mail_is_read_only_after_the_user_turns_it_on() {
    let w = world_with_articles();
    w.fails(&["list", "豆邮"], 6, "disabled");
    w.fails(&["list", "豆邮", "--of", SOMEONE], 6, "disabled");
    w.ok(&["config", "set", "doumail", "on"]);
    let all = w.ok(&["list", "豆邮"]);
    assert_eq!(all["conversations"][0]["from"]["name"], "某人");
    let with = all["conversations"][0]["url"].as_str().unwrap();
    let mails = w.ok(&["list", "豆邮", "--of", with]);
    assert_eq!(mails["mails"][0]["text"], "在吗");
    assert_eq!(mails["mails"][1]["time"], "2026-12-17 16:05");
}

#[test]
fn people_and_groups_are_listed_a_few_at_a_time() {
    let w = world_with_doulists();
    let followers = w.ok(&["list", "粉丝", "--of", SOMEONE]);
    assert_eq!(
        (&followers["returned"], &followers["total"]),
        (&json!(20), &json!(9000))
    );
    assert_eq!(w.site.lock().unwrap().follower_pages, 1);
    let next = w.ok(&[
        "list", "粉丝", "--of", SOMEONE, "--offset", "44", "--limit", "2",
    ]);
    assert_eq!(ids_in(&next["people"]), ["u44", "u45"]);
    let mine = w.ok(&["list", "关注"]);
    assert_eq!(mine["people"][0]["location"], "合肥");
    let groups = w.ok(&["list", "小组", "--of", SOMEONE]);
    assert_eq!(groups["groups"][0]["url"], OTHER_GROUP);
    assert_eq!(w.ok(&["list", "小组"])["groups"][0]["name"], "读书&写作");

    assert_eq!(w.ok(&["show", SOMEONE])["person"]["name"], "某人");
    assert_eq!(w.ok(&["show", OTHER_GROUP])["group"]["members"], 12);
    // 非公开的豆列只能从网页看。
    let doulist = w.ok(&["show", "待读"]);
    assert_eq!(
        (&doulist["doulist"]["private"], &doulist["doulist"]["items"]),
        (&json!(true), &json!(4))
    );
}

#[test]
fn records_of_others_are_compared_with_mine_and_never_kept() {
    let w = world_with_articles();
    let theirs = w.ok(&["list", "--of", SOMEONE]);
    assert_eq!(ids_in(&theirs["records"]), ["9", "800", "4"]);
    assert_eq!(theirs["records"][0]["comment"], "对方的短评");
    assert_eq!(theirs["records"][0]["mine"], Value::Null);
    assert_eq!(theirs["records"][2]["mine"]["comment"], "好");
    let best = w.ok(&[
        "list",
        "--of",
        SOMEONE,
        "--kind",
        "图书",
        "--min-rating",
        "5",
    ]);
    assert_eq!(ids_in(&best["records"]), ["4"]);
    let sorted = w.ok(&["list", "--of", SOMEONE, "--sort", "rating", "--limit", "1"]);
    assert_eq!(
        (ids_in(&sorted["records"]), &sorted["more"]),
        (vec!["4"], &json!(true))
    );
    let stats = w.ok(&["stats", "--of", SOMEONE, "--by", "rating"]);
    assert_eq!(
        (&stats["records"], &stats["average_rating"]),
        (&json!(3), &json!(4.0))
    );
    assert_eq!(w.ok(&["list"])["total"], 4, "别人的记录不进本地库");

    // 清单用来改自己的记录，对方怎么评的写在备注里。
    w.ok(&[
        "export", "--of", SOMEONE, "--kind", "图书", "-o", "plan.csv",
    ]);
    let text = std::fs::read_to_string(w.path("plan.csv")).unwrap();
    assert!(
        text.contains("某人：读过，3 星，短评“对方的短评”"),
        "{text}"
    );
    w.plan(&fill_status(&text, &["9"]));
    w.ok(&["import", "plan.csv", "--apply"]);
    assert_eq!(
        (
            w.live("9")["comment"].as_str(),
            w.live("4")["comment"].as_str()
        ),
        (Some(""), Some("好"))
    );
}

#[test]
fn works_and_comments_that_douban_offers_are_listed() {
    let w = world_with_articles();
    let charts = w.ok(&["list", "榜单"]);
    assert_eq!(charts["charts"][0]["items"], 250);
    let link = charts["charts"][0]["url"].as_str().unwrap();
    for name in ["电影top250", link] {
        let works = w.ok(&["list", "--of", name]);
        assert_eq!(ids_in(&works["works"]), ["9", "4"]);
        assert_eq!(works["works"][1]["record"]["status"], "done");
    }
    w.ok(&["export", "--of", "电影Top250", "-o", "plan.csv"]);
    let similar = w.ok(&["list", "相似", "--of", "4"]);
    assert_eq!(similar["works"][0]["creators"], json!(["某作者"]));
    let recommended = w.ok(&["list", "推荐", "--limit", "5"]);
    assert_eq!(ids_in(&recommended["works"]), ["9"], "广告和豆列不要");
    let reviews = w.ok(&["list", "短评", "--of", "4"]);
    assert_eq!(
        (&reviews["short_reviews"][0]["rating"], &reviews["total"]),
        (&json!(4), &json!(70))
    );
    let replies = w.ok(&["list", "--of", "https://www.douban.com/note/20/"]);
    assert_eq!(replies["replies"][1]["reply_to"], "读者");

    for args in [
        &["list", "相似"][..],
        &["list", "推荐", "--kind", "音乐"],
        &["list", "动态", "--of", SOMEONE],
        &["list", "短评", "--of", SOMEONE],
        &["list", "--of", "没有的榜单"],
        &["list", "--of", "电影Top250", "--sort", "time"],
        &["list", "粉丝", "--kind", "图书"],
        &["export", "粉丝"],
        &["show", "电影Top250"],
        &["search", "康德", "--of", "电影Top250"],
        &["stats", "--of", "4"],
    ] {
        w.fails(args, 2, "invalid_input");
    }
}

const NOTE: &str = "https://www.douban.com/note/20/";
const TOPIC: &str = "https://www.douban.com/group/topic/10/?_spm_id=QUJD";

#[test]
fn people_groups_and_doulists_can_be_followed_and_unfollowed() {
    let w = world_with_articles();
    let targets = [
        SOMEONE,
        "https://www.douban.com/group/98/",
        "https://www.douban.com/doulist/50003/",
    ];
    let follow = [&["follow"][..], &targets].concat();
    let preview = w.ok(&follow);
    assert_eq!(outcomes(&preview), ["planned"; 3]);
    assert_eq!(preview["rows"][2]["title"], "某人的书单");
    assert!(w.posts().is_empty() && w.site.lock().unwrap().on.is_empty());

    let done = w.ok(&[&follow[..], &["--apply"]].concat());
    assert_eq!(outcomes(&done), ["applied"; 3]);
    assert_eq!(w.ok(&["show", SOMEONE])["person"]["followed_by_me"], true);
    assert_eq!(w.ok(&["show", targets[1]])["group"]["joined"], true);
    assert_eq!(
        outcomes(&w.ok(&[&follow[..], &["--apply"]].concat())),
        ["unchanged"; 3]
    );

    let history = w.ok(&["history"]);
    assert_eq!(history["total"], 3);
    assert_eq!(history["writes"][0]["action"], "follow");
    let undo = w.ok(&["undo", done["batch"].as_str().unwrap(), "--apply"]);
    assert_eq!(outcomes(&undo), ["applied"; 3]);
    assert!(w.site.lock().unwrap().on.is_empty());
    let again = w.ok(&["follow", SOMEONE, "--cancel", "--apply"]);
    assert_eq!(outcomes(&again), ["unchanged"]);
}

#[test]
fn joining_a_reviewed_group_sends_a_request_with_a_reason() {
    let w = world_with_articles();
    let group = "https://www.douban.com/group/97/";
    let message = w.fails(&["follow", group, "--apply"], 2, "invalid_input");
    assert!(message.contains("--reason"), "{message}");
    let asked = w.ok(&["follow", group, "--reason", "喜欢读书", "--apply"]);
    assert_eq!(outcomes(&asked), ["applied"]);
    assert_eq!(w.site.lock().unwrap().requests["group/97"], "喜欢读书");
    let again = w.ok(&["follow", group, "--reason", "喜欢读书", "--apply"]);
    assert_eq!(outcomes(&again), ["unchanged"], "等待通过时不重复申请");
}

#[test]
fn articles_replies_and_short_reviews_can_be_liked() {
    let w = world_with_articles();
    let replies = w.ok(&["list", "回复", "--of", NOTE]);
    let reply = replies["replies"][0]["url"].as_str().unwrap();
    let reviews = w.ok(&["list", "短评", "--of", "4"]);
    let review = reviews["short_reviews"][0]["url"].as_str().unwrap();
    let all = ["like", NOTE, TOPIC, reply, review, "--apply"];
    let done = w.ok(&all);
    assert_eq!(outcomes(&done), ["applied"; 4], "{done:#}");
    let on: Vec<_> = w.site.lock().unwrap().on.iter().cloned().collect();
    assert_eq!(
        on,
        ["group/topic/10", "note/20", "note/comment/501", "vote/1"]
    );
    assert_eq!(w.ok(&["show", NOTE])["posts"][0]["liked_by_me"], true);

    w.ok(&["like", NOTE, reply, "--cancel", "--apply"]);
    assert!(!w.site.lock().unwrap().on.contains("note/20"));
    w.fails(&["like", review, "--cancel"], 2, "invalid_input");
    w.fails(&["like", SOMEONE], 2, "invalid_input");
    w.fails(&["follow", NOTE], 2, "invalid_input");
    w.fails(&["follow", "我"], 2, "invalid_input");
    let many: Vec<_> = (1..=21)
        .map(|n| format!("https://www.douban.com/note/{n}/"))
        .collect();
    let many: Vec<_> = std::iter::once("like")
        .chain(many.iter().map(String::as_str))
        .collect();
    w.fails(&many, 2, "invalid_input");
}

#[test]
fn an_action_counts_only_when_it_reads_back() {
    let w = world_with_articles();
    w.site.lock().unwrap().ignores_actions = true;
    let (code, ignored) = w.run(&["like", NOTE, "--apply"]);
    assert_eq!((code, outcomes(&ignored["data"])), (5, vec!["unverified"]));
    w.site.lock().unwrap().ignores_actions = false;

    // 回应丢了，但已经生效。
    w.site.lock().unwrap().drop_replies = vec![Fault::SilentWrite];
    assert_eq!(outcomes(&w.ok(&["like", NOTE, "--apply"])), ["applied"]);

    // 一篇读不到不影响其余的；被要求验证时停下。
    let gone = "https://www.douban.com/note/404/";
    let (code, mixed) = w.run(&["like", gone, TOPIC, "--apply"]);
    assert_eq!(code, 5);
    assert_eq!(outcomes(&mixed["data"]), ["failed", "applied"]);
    let written = w.posts().len();
    w.site.lock().unwrap().block_after = Some(written);
    let more = ["like", NOTE, TOPIC, "--cancel", "--apply"];
    let (code, blocked) = w.run(&more);
    assert_eq!(code, 4);
    assert_eq!(outcomes(&blocked["data"]), ["failed", "pending"]);
}

#[test]
fn replies_are_previewed_sent_once_and_can_be_undone() {
    let w = world_with_articles();
    let preview = w.ok(&["reply", NOTE, "写得好"]);
    assert_eq!(
        (&preview["applied"], &preview["to"]["title"]),
        (&json!(false), &json!("康德译本比较"))
    );
    assert!(w.posts().is_empty());

    let sent = w.ok(&["reply", NOTE, "写得好", "--apply"]);
    assert_eq!(sent["outcome"], "applied");
    let url = sent["reply"]["url"].as_str().unwrap();
    assert!(url.ends_with("comment_id=900"), "{url}");
    w.fails(&["reply", NOTE, "写得好", "--apply"], 2, "invalid_input");
    assert_eq!(w.site.lock().unwrap().replies.len(), 1, "不重复发");

    let undo = ["undo", sent["batch"].as_str().unwrap()];
    assert_eq!(outcomes(&w.ok(&undo)), ["planned"]);
    let undone = w.ok(&[&undo[..], &["--apply"]].concat());
    assert_eq!(outcomes(&undone), ["applied"]);
    assert!(w.site.lock().unwrap().replies.is_empty());
    w.ok(&["reply", NOTE, "写得好", "--apply"]);

    // 回复其中一条，内容从标准输入读。
    let to = "https://www.douban.com/note/20/?comment_id=501";
    let (code, nested) = w.run_with_input(&["reply", to, "-", "--apply"], "同意\n第二行\n");
    assert_eq!(code, 0, "{nested:#}");
    assert_eq!(nested["data"]["to"]["reply"], "读者：说得好");
    assert_eq!(
        w.site.lock().unwrap().replies.last().unwrap(),
        &("901".into(), "同意\n第二行".into(), Some("501".into()))
    );

    // 不知道有没有发出去时，不再发第二遍。
    w.site.lock().unwrap().drop_replies = vec![Fault::SilentWrite];
    let (code, lost) = w.run(&["reply", TOPIC, "你好", "--apply"]);
    assert_eq!((code, &lost["data"]["outcome"]), (5, &json!("unverified")));
    w.fails(&["reply", TOPIC, "你好", "--apply"], 2, "invalid_input");

    let closed = "https://www.douban.com/note/21/";
    w.fails(&["reply", closed, "你好", "--apply"], 2, "invalid_input");
    w.fails(&["reply", NOTE, "  "], 2, "invalid_input");
    w.fails(&["reply", "4", "你好"], 2, "invalid_input");
    w.ok(&["config", "set", "write_publish", "deny"]);
    let denied = ["reply", NOTE, "再说一句", "--apply"];
    w.fails(&denied, 6, "write_denied");
}

#[test]
fn mail_is_answered_only_when_allowed() {
    let w = world_with_articles();
    let mail = ["reply", "https://www.douban.com/doumail/77/", "在的"];
    let send = [&mail[..], &["--apply"]].concat();
    w.fails(&send, 6, "disabled");
    w.ok(&["config", "set", "doumail", "on"]);
    let preview = w.ok(&mail);
    assert_eq!(preview["to"]["last_mail"]["text"], "在吗");
    assert!(w.posts().is_empty());
    let sent = w.ok(&send);
    assert_eq!(sent["outcome"], "applied");
    assert_eq!(w.site.lock().unwrap().mails, ["在的"]);
    let history = w.ok(&["history"]);
    assert_eq!(history["writes"][0]["action"], "mail");
    assert!(!history.to_string().contains("在的"), "豆邮的内容不留底");
    let undo = ["undo", sent["batch"].as_str().unwrap(), "--apply"];
    w.fails(&undo, 2, "invalid_input");
    let refused = w.fails(&["reply", SOMEONE, "广告", "--apply"], 1, "douban_api");
    assert!(refused.contains("内容不合适"), "{refused}");
}

/// 写好一篇文章，返回发表它的命令。
fn article<'a>(w: &World, text: &str, args: &[&'a str]) -> Vec<&'a str> {
    std::fs::write(w.path("a.md"), text).unwrap();
    [&["new", args[0], "a.md", "--title", "标题"], &args[1..]].concat()
}

#[test]
fn articles_are_published_once_and_can_be_undone() {
    let w = world_with_articles();
    let text = "## 小节\n\n有**重点**和[链接](https://example.com/)。\n";
    let new = article(&w, text, &["日记", "--private"]);
    let preview = w.ok(&new);
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["text"], text.trim());
    assert!(w.posts().is_empty());

    let apply = [&new[..], &["--apply"]].concat();
    let sent = w.ok(&apply);
    assert_eq!(sent["outcome"], "applied");
    let (path, form) = w.posts().remove(0);
    assert_eq!(path, "/rexxar/api/v2/topic/post");
    assert_eq!(
        ["subtype", "title", "accessible", "send_status"].map(|k| form[k].as_str()),
        ["note", "标题", "private", "false"]
    );
    let content: Value = serde_json::from_str(&form["content"]).unwrap();
    assert_eq!(content["blocks"][0]["type"], "header-two");
    assert_eq!(content["blocks"][1]["text"], "有重点和链接。");
    w.fails(&apply, 2, "invalid_input");
    assert_eq!(w.posts().len(), 1, "不重复发");

    let undo = ["undo", sent["batch"].as_str().unwrap()];
    assert_eq!(outcomes(&w.ok(&undo)), ["planned"]);
    assert_eq!(w.site.lock().unwrap().published.len(), 1);
    let undone = w.ok(&[&undo[..], &["--apply"]].concat());
    assert_eq!(outcomes(&undone), ["applied"]);
    assert!(w.site.lock().unwrap().published.is_empty());
    let again = w.ok(&apply);
    assert_eq!(again["outcome"], "applied", "删掉之后可以再发");

    // 列出历史时不带出全文，单独看一个批次时才有。
    let long = format!("{}末尾", "长".repeat(200));
    let (code, broadcast) = w.run_with_input(&["new", "广播", "-", "--apply"], &long);
    assert_eq!(code, 0, "{broadcast:#}");
    let batch = broadcast["data"]["batch"].as_str().unwrap();
    assert!(!w.ok(&["history"]).to_string().contains("末尾"));
    let full = w.ok(&["history", "--batch", batch]);
    assert_eq!(full["writes"][0]["text"], long);
}

#[test]
fn drafts_and_reshares_are_undone_like_articles() {
    let w = world_with_articles();
    w.site.lock().unwrap().on.insert("group/98".into());
    let group = "https://www.douban.com/group/98/";
    let new = article(&w, "正文", &["帖子", "--to", group, "--draft", "--apply"]);
    let draft = w.ok(&new);
    let url = draft["url"].as_str().unwrap();
    assert!(url.contains("/group/98/new_topic?draft_id=701"), "{url}");
    let form = w.posts().remove(0).1;
    let props: Value = serde_json::from_str(&form["draft_props"]).unwrap();
    assert_eq!(
        (&props["subtype"], &props["group"]["id"]),
        (&json!("group"), &json!("98"))
    );
    let reshared = w.ok(&["new", "转发", NOTE, "值得读", "--apply"]);
    assert_eq!(reshared["outcome"], "applied");
    let form = w.posts().remove(1);
    assert_eq!(
        (form.0.as_str(), form.1["text"].as_str()),
        ("/rexxar/api/v2/note/20/reshare", "值得读")
    );
    for sent in [draft, reshared] {
        let undo = ["undo", sent["batch"].as_str().unwrap(), "--apply"];
        assert_eq!(outcomes(&w.ok(&undo)), ["applied"]);
    }
    assert!(w.site.lock().unwrap().published.is_empty());
    w.fails(&["new", "转发", "4"], 2, "invalid_input");
}

#[test]
fn reviews_are_long_and_keep_the_known_rating() {
    let w = world_with_articles();
    let short = article(&w, "太短了", &["评论", "--of", "4"]);
    let error = w.fails(&short, 2, "invalid_input");
    assert!(error.contains("140"), "{error}");

    w.site.lock().unwrap().works.get_mut("4").unwrap()["interest"]["rating"] =
        json!({"value": 5, "max": 5});
    let long = "很长的评论。".repeat(30);
    let new = article(&w, &long, &["评论", "--of", "4", "--spoiler", "--apply"]);
    let sent = w.ok(&new);
    assert_eq!(
        (&sent["outcome"], &sent["rating"]),
        (&json!("applied"), &json!(5))
    );
    let form = w.posts().remove(0).1;
    assert_eq!(
        ["review[subject_id]", "review[rating]", "review[spoiler]"].map(|k| form[k].as_str()),
        ["4", "5", "on"]
    );
    let undo = ["undo", sent["batch"].as_str().unwrap(), "--apply"];
    assert_eq!(outcomes(&w.ok(&undo)), ["applied"]);

    let mut refused = article(
        &w,
        &long,
        &["评论", "--of", "4", "--rating", "3", "--apply"],
    );
    refused[4] = "不行";
    let error = w.fails(&refused, 1, "douban_api");
    assert!(error.contains("内容不合适"), "{error}");
}

#[test]
fn doubtful_publishing_is_reported_and_not_repeated() {
    let w = world_with_articles();
    // 要求仅自己可见，豆瓣却公开了。
    w.site.lock().unwrap().ignore_private = true;
    let (code, shown) = w.run(&["new", "广播", "秘密", "--private", "--apply"]);
    assert_eq!((code, &shown["data"]["outcome"]), (5, &json!("unverified")));
    let undo = ["undo", shown["data"]["batch"].as_str().unwrap(), "--apply"];
    assert_eq!(outcomes(&w.ok(&undo)), ["applied"]);

    // 回应丢了，不知道有没有发出去。
    w.site.lock().unwrap().drop_replies = vec![Fault::SilentWrite];
    let (code, _) = w.run(&["new", "广播", "你好", "--apply"]);
    assert_eq!(code, 5);
    w.fails(&["new", "广播", "你好", "--apply"], 2, "invalid_input");

    // 要验证码时没有发出，可以改存草稿。
    let blocked = w.fails(&["new", "广播", "验证", "--apply"], 4, "blocked");
    assert!(blocked.contains("--draft"), "{blocked}");
    w.ok(&["new", "广播", "验证", "--draft", "--apply"]);

    let written = w.posts().len();
    w.fails(&["new", "广播", " ", "--apply"], 2, "invalid_input");
    let outside = "https://www.douban.com/group/98/";
    let stranger = article(&w, "正文", &["帖子", "--to", outside, "--apply"]);
    w.fails(&stranger, 2, "invalid_input");
    w.ok(&["config", "set", "write_publish", "deny"]);
    w.fails(&["new", "广播", "再说", "--apply"], 6, "write_denied");
    assert_eq!(w.posts().len(), written);
}

#[test]
fn diaries_at_new_addresses_are_still_diaries() {
    let w = world_with_articles();
    let mut site = w.site.lock().unwrap();
    let new = json!({
        "id": "22", "title": "新版日记", "abstract": "开头", "subtype": "note",
        "user": {"type": "user", "id": "42", "name": "测试"},
        "url": "https://www.douban.com/topic/22/?_spm_id=QUJD",
        "create_time": "2026-02-01 00:00:00", "content": "<p>正文</p>",
    });
    site.articles.push(("topic", "22", new));
    drop(site);
    let shown = w.ok(&["show", "https://www.douban.com/topic/22/?_spm_id=QUJD"]);
    assert_eq!(shown["posts"][0]["kind"], "note");
    let listed = w.ok(&["list", "日记"]);
    let post = &listed["posts"][0];
    assert_eq!(
        (&post["title"], &post["excerpt"], &post["replies"]),
        (&json!("新版日记"), &json!("开头"), &json!(17))
    );
}

#[test]
fn book_annotations_are_listed_only_when_named() {
    let w = world_with_articles();
    let mut site = w.site.lock().unwrap();
    let note = json!({
        "id": "501", "title": "先验演绎笔记", "abstract": "关于演绎的批注",
        "about": "活着",
        "user": {"type": "user", "id": "42", "name": "测试"},
        "url": "https://www.douban.com/topic/501/?_spm_id=QUJD",
        "create_time": "2026-03-02 10:00:00", "content": "<p>笔记正文</p>",
    });
    site.articles.push(("annotation", "501", note));
    site.works.insert(
        "61".into(),
        json!({"id": "61", "type": "music", "title": "某专辑"}),
    );
    drop(site);

    // 显式列出个人笔记与图书笔记
    let mine = w.ok(&["list", "笔记"]);
    assert_eq!(mine["total"], 1);
    assert_eq!(
        (
            &mine["posts"][0]["kind"],
            &mine["posts"][0]["title"],
            &mine["posts"][0]["about"]
        ),
        (&json!("annotation"), &json!("先验演绎笔记"), &json!("活着"))
    );

    let of_book = w.ok(&["list", "笔记", "--of", "4"]);
    assert_eq!(of_book["total"], 1);
    assert_eq!(
        (&of_book["posts"][0]["id"], &of_book["posts"][0]["likes"]),
        (&json!("501"), &json!(5))
    );

    // 默认“社区”不混入读书笔记
    let community = w.ok(&["list", "社区"]);
    assert!(
        community["posts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["kind"] != "annotation")
    );

    // 非图书作品没有读书笔记
    w.fails(
        &[
            "list",
            "笔记",
            "--of",
            "https://music.douban.com/subject/61/",
        ],
        2,
        "invalid_input",
    );

    // 在个人范围显式指定 --kind 笔记 可搜索
    let found = w.ok(&["search", "演绎", "--of", "我", "--kind", "笔记"]);
    assert_eq!(found["posts"][0]["id"], "501");
}

#[test]
fn own_things_are_deleted_by_link_and_kept_locally() {
    let w = world_with_doulists();
    let new = article(&w, "正文一段", &["日记", "--apply"]);
    let url = w.ok(&new)["url"].as_str().unwrap().to_string();
    let reply = w.ok(&["reply", NOTE, "写得好", "--apply"]);
    let reply = reply["reply"]["url"].as_str().unwrap();
    let list = "https://www.douban.com/doulist/50001/";
    let written = w.posts().len();

    let delete = ["delete", &url, reply, list];
    let preview = w.ok(&delete);
    assert_eq!(outcomes(&preview), ["planned"; 3]);
    let rows = &preview["rows"];
    assert_eq!(rows[0]["note"], "其中的 3 条回复会一起消失");
    assert_eq!(rows[1]["text"], "写得好");
    assert_eq!(rows[2]["title"], "待读");
    assert_eq!(w.posts().len(), written, "默认只预览");

    let done = w.ok(&[&delete[..], &["--apply"]].concat());
    assert_eq!(outcomes(&done), ["applied"; 3]);
    let site = w.site.lock().unwrap();
    assert!(site.published.is_empty() && site.replies.is_empty());
    assert!(site.doulists.iter().all(|d| d.id != "50001"));
    drop(site);
    let backup = std::fs::read(done["rows"][2]["backup"].as_str().unwrap()).unwrap();
    let backup: Value = serde_json::from_slice(&backup).unwrap();
    assert_eq!(
        (&backup["about"], &backup["items"][0]["comment"]),
        (&json!("旧介绍"), &json!("朋友提到"))
    );
    let batch = done["batch"].as_str().unwrap();
    let history = w.ok(&["history", "--batch", batch]);
    assert!(history.to_string().contains("正文一段"), "{history:#}");
    w.fails(&["undo", batch, "--apply"], 2, "invalid_input");

    // 再删一次没有东西可删；同样的内容可以重新发。
    assert_eq!(outcomes(&w.ok(&delete)), ["unchanged"; 3]);
    w.ok(&new);

    // 别人的、短评，以及和记录混在一起的，都不删。
    let written = w.posts().len();
    let others = "https://www.douban.com/doulist/50003/";
    let short = "https://www.douban.com/doubanapp/dispatch?uri=/book/4/interest/8";
    for target in [NOTE, others] {
        w.fails(&["delete", target, "--apply"], 2, "invalid_input");
    }
    w.fails(&["delete", list, "4", "--apply"], 2, "invalid_input");
    w.fails(&["delete", short, "--apply"], 2, "invalid_input");
    let many = vec![others; 21];
    w.fails(&[&["delete"][..], &many].concat(), 2, "invalid_input");
    w.ok(&["config", "set", "write_delete", "deny"]);
    let list = "https://www.douban.com/doulist/50002/";
    w.fails(&["delete", list, "--apply"], 6, "write_denied");
    assert_eq!(w.posts().len(), written);
    assert_eq!(w.live("4")["status"], "done");
}

#[test]
fn own_doulists_are_renamed_and_restored() {
    let w = world_with_doulists();
    let list = "https://www.douban.com/doulist/50001/";
    let set = ["set", list, "--title", "新名字", "--about", "", "--public"];
    let preview = w.ok(&set);
    assert_eq!(preview["changes"].as_array().unwrap().len(), 3);
    assert!(w.posts().is_empty());
    let done = w.ok(&[&set[..], &["--apply"]].concat());
    assert_eq!(done["outcome"], "applied");
    let state = || {
        let site = w.site.lock().unwrap();
        let list = &site.doulists[0];
        (list.name.clone(), list.about.clone(), list.private)
    };
    assert_eq!(state(), ("新名字".into(), String::new(), false));
    assert_eq!(w.ok(&set)["outcome"], "unchanged");
    w.ok(&["undo", done["batch"].as_str().unwrap(), "--apply"]);
    assert_eq!(state(), ("待读".into(), "旧介绍".into(), true));

    let others = "https://www.douban.com/doulist/50003/";
    for wrong in [
        vec!["set", others, "--title", "名字"],
        vec!["set", list, "--file", "a.md"],
        vec!["set", list, "--rating", "3"],
        vec!["set", "4", "--title", "名字"],
        vec!["set", list, others, "--title", "名字"],
    ] {
        w.fails(&wrong, 2, "invalid_input");
    }
}

#[test]
fn own_articles_are_edited_without_losing_the_rest() {
    let w = world_with_articles();
    let new = article(&w, "旧的**正文**", &["日记", "--private", "--apply"]);
    let url = w.ok(&new)["url"].as_str().unwrap().to_string();
    let content = || w.site.lock().unwrap().published[0].1["content"].clone();
    let old = content();

    // 只改标题和可见范围时，正文连格式都不变。
    let set = ["set", &url, "--title", "新标题", "--public", "--apply"];
    let done = w.ok(&set);
    assert_eq!(done["outcome"], "applied");
    let form = w.posts().pop().unwrap().1;
    assert_eq!(
        [
            "title",
            "accessible",
            "topic_tag_ids",
            "interest_tags",
            "subtype"
        ]
        .map(|k| form[k].as_str()),
        ["新标题", "public", "7", "哲学#读书", "note"]
    );
    let same = |a: &str, b: &str| {
        let parse = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        assert_eq!(parse(a), parse(b));
    };
    same(&content(), &old);

    let (code, edited) = w.run_with_input(&["set", &url, "--file", "-", "--apply"], "新的正文");
    assert_eq!((code, &edited["data"]["outcome"]), (0, &json!("applied")));
    assert_eq!(block_texts(&content()), "新的正文");
    let undo = ["undo", edited["data"]["batch"].as_str().unwrap(), "--apply"];
    assert_eq!(w.ok(&undo)["outcome"], "applied");
    same(&content(), &old);

    // 接受了却没有改。
    w.site.lock().unwrap().ignores_actions = true;
    let (code, ignored) = w.run(&["set", &url, "--title", "再改", "--apply"]);
    assert_eq!(
        (code, &ignored["data"]["outcome"]),
        (5, &json!("unverified"))
    );
    w.site.lock().unwrap().ignores_actions = false;

    let written = w.posts().len();
    w.fails(&["set", NOTE, "--title", "x"], 2, "invalid_input");
    w.fails(&["set", &url, "--about", "x"], 2, "invalid_input");
    w.site.lock().unwrap().published[0].1.insert(
        "content".into(),
        json!({"blocks": [{"text": "图"}], "entityMap": {"0": {"type": "IMAGE", "data": {}}}})
            .to_string(),
    );
    let error = w.fails(
        &["set", &url, "--title", "x", "--apply"],
        2,
        "invalid_input",
    );
    assert!(error.contains("图片"), "{error}");
    w.site.lock().unwrap().published[0]
        .1
        .insert("content".into(), old);
    w.ok(&["config", "set", "write_publish", "deny"]);
    w.fails(&["set", &url, "--private", "--apply"], 6, "write_denied");
    assert_eq!(w.posts().len(), written);
}

#[test]
fn old_diaries_and_reviews_keep_their_settings() {
    let w = world_with_articles();
    let picture = json!({"blocks": [{"text": "旧日记"}],
        "entityMap": {"0": {"type": "IMAGE", "data": {}}}});
    let plain = json!({"blocks": [{"text": "旧日记"}], "entityMap": {}});
    let note = |content: &Value| {
        let form = [
            ("title", "旧标题".to_string()),
            ("content", content.to_string()),
            ("accessible", "P".into()),
        ];
        let form = form.map(|(k, v)| (k.to_string(), v));
        w.site.lock().unwrap().published = vec![("note/40".into(), BTreeMap::from(form))];
    };
    let url = "https://www.douban.com/note/40/";
    // 可见范围单独设置，不会碰到图片。
    note(&picture);
    let hidden = w.ok(&["set", url, "--private", "--apply"]);
    assert_eq!(hidden["outcome"], "applied");
    let (path, form) = w.posts().pop().unwrap();
    assert_eq!(path, "/j/note/settings");
    assert_eq!(
        ["note_privacy", "author_tags", "cannot_reply", "is_original"].map(|k| form[k].as_str()),
        ["X", "哲学", "on", ""]
    );
    note(&plain);
    std::fs::write(w.path("new.gif"), "GIF89a").unwrap();
    std::fs::write(w.path("a.md"), "![](new.gif)").unwrap();
    let error = w.fails(&["set", url, "--file", "a.md"], 2, "invalid_input");
    assert!(error.contains("旧版日记"), "{error}");
    let renamed = w.ok(&["set", url, "--title", "新标题", "--apply"]);
    assert_eq!(renamed["outcome"], "applied");
    assert_eq!(w.posts().pop().unwrap().0, "/j/note/publish");

    let long = "很长的评论。".repeat(30);
    let new = article(
        &w,
        &long,
        &["评论", "--of", "4", "--rating", "4", "--apply"],
    );
    let url = w.ok(&new)["url"].as_str().unwrap().to_string();
    let done = w.ok(&["set", &url, "--title", "新标题", "--apply"]);
    assert_eq!(done["outcome"], "applied");
    let form = w.posts().pop().unwrap().1;
    assert_eq!(
        ["review[rating]", "review[spoiler]", "review[subject_id]"].map(|k| form[k].as_str()),
        ["4", "on", "4"]
    );
    w.fails(&["set", &url, "--private"], 2, "invalid_input");
    std::fs::write(w.path("a.md"), "太短").unwrap();
    w.fails(&["set", &url, "--file", "a.md"], 2, "invalid_input");
}

#[test]
fn images_are_uploaded_only_when_publishing() {
    let w = world_with_articles();
    std::fs::create_dir(w.path("稿")).unwrap();
    std::fs::write(w.path("稿/a b.png"), b"\x89PNG\xff\xfe").unwrap();
    let markdown = format!(
        "# 题目\n\n前![图一](a%20b.png)后\n\n![网图]({}/pic.gif)\n\n![](<a b.png>)",
        w.url
    );
    std::fs::write(w.path("稿/文.md"), &markdown).unwrap();
    let new = ["new", "日记", "稿/文.md", "--private"];
    let preview = w.ok(&new);
    assert_eq!(preview["title"], "题目");
    assert_eq!(preview["images"][0]["source"], "a%20b.png");
    assert_eq!(preview["images"].as_array().unwrap().len(), 3);
    assert!(w.posts().is_empty());

    let sent = w.ok(&[&new[..], &["--apply"]].concat());
    assert_eq!(sent["outcome"], "applied");
    let posts = w.posts();
    let uploads = posts.iter().filter(|p| p.0.ends_with("/add_photo"));
    assert_eq!(uploads.count(), 3);
    let form = &posts.last().unwrap().1;
    assert_eq!(form["image_ids"], "1_701,2_702,3_703");
    assert_eq!(form["image_layout"], "vertical");
    let content: Value = serde_json::from_str(&form["content"]).unwrap();
    assert_eq!(block_texts(&form["content"]), "前 后  ");
    let image = &content["entityMap"]["1"]["data"];
    assert_eq!(
        (&image["id"], &image["caption"], &image["width"]),
        (&json!("701"), &json!("图一"), &json!(8))
    );
    assert!(image["src"].as_str().unwrap().ends_with("/p701.webp"));

    // 修改时沿用原有的图片，只上传新的。
    let url = sent["url"].as_str().unwrap();
    let kept = image["src"].as_str().unwrap();
    let edited = format!(
        "---\ntitle: 新题目\n---\n![改了图注]({kept})\n\n![]({}/pic.gif)",
        w.url
    );
    std::fs::write(w.path("稿/改.md"), edited).unwrap();
    let set = ["set", url, "--file", "稿/改.md"];
    let planned = w.ok(&set);
    assert_eq!(planned["images"].as_array().unwrap().len(), 1);
    assert_eq!(w.posts().len(), posts.len());
    let done = w.ok(&[&set[..], &["--apply"]].concat());
    assert_eq!(done["outcome"], "applied");
    let form = w.posts().pop().unwrap().1;
    assert_eq!(form["title"], "新题目");
    assert_eq!(form["image_ids"], "1_701,4_705");
    let content: Value = serde_json::from_str(&form["content"]).unwrap();
    assert_eq!(content["entityMap"]["1"]["data"]["caption"], "改了图注");
    let undo = ["undo", done["batch"].as_str().unwrap(), "--apply"];
    assert_eq!(w.ok(&undo)["outcome"], "applied");
    let form = w.posts().pop().unwrap().1;
    assert_eq!(form["image_ids"], "1_701,5_702,6_703");

    // 长评的图片传到作品所在的站点。
    let long = format!("{}![]({}/pic.gif)", "很长的评论。".repeat(30), w.url);
    let review = article(&w, &long, &["评论", "--of", "4", "--apply"]);
    assert_eq!(w.ok(&review)["outcome"], "applied");
    let posts = w.posts();
    assert_eq!(posts[posts.len() - 2].0, "/j/review/upload_image");
}

#[test]
fn nothing_is_published_when_an_image_fails() {
    let w = world_with_articles();
    std::fs::write(w.path("bad.gif"), "GIF89a太花").unwrap();
    std::fs::write(w.path("fake.png"), "文字").unwrap();
    for image in ["没有.png", "fake.png"] {
        let new = article(&w, &format!("![图]({image})"), &["日记"]);
        let error = w.fails(&new, 2, "invalid_input");
        assert!(error.contains(image), "{error}");
    }
    let gone = format!("![图]({}/没有这张)", w.url);
    w.fails(
        &article(&w, &gone, &["日记", "--apply"]),
        2,
        "invalid_input",
    );
    assert!(w.posts().is_empty());
    let new = article(&w, "正文![图](bad.gif)", &["日记", "--apply"]);
    let error = w.fails(&new, 1, "douban_api");
    assert!(
        error.contains("bad.gif") && error.contains("图片不合适"),
        "{error}"
    );
    assert_eq!(w.posts().len(), 1, "只有上传，没有发表");
    assert_eq!(w.ok(&["history"])["writes"], json!([]));
}

#[test]
fn unsupported_formats_are_announced_in_the_preview() {
    let w = world_with_articles();
    std::fs::write(
        w.path("a.md"),
        "| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n$\\frac12$",
    )
    .unwrap();
    let error = w.fails(&["new", "日记", "a.md"], 2, "invalid_input");
    assert!(error.contains("--title"), "{error}");
    let (code, shown) = w.run(&["new", "日记", "a.md", "--title", "标题"]);
    assert_eq!(code, 0);
    let notices = shown["notices"].to_string();
    assert!(
        notices.contains("表格") && notices.contains("frac12"),
        "{shown:#}"
    );
}

#[test]
fn photos_in_old_diaries_have_addresses() {
    let w = world_with_articles();
    let note = json!({
        "id": "23", "title": "游记", "user": {"type": "user", "id": "77", "name": "某人"},
        "url": "https://www.douban.com/note/23/", "create_time": "2015-01-01 00:00:00",
        "content": "<p>出发</p><div class=\"image-wrapper\"><img id=\"img_9\" class=\"x\"></div>",
        "photos": [{"id": "9", "tag_name": "img_9", "description": "山\"上\"",
            "image": {"large": {"url": "https://img1.doubanio.com/view/note/l/public/p9.jpg"}}}],
    });
    w.site.lock().unwrap().articles.push(("note", "23", note));
    let shown = w.ok(&["show", "https://www.douban.com/note/23/"]);
    assert_eq!(
        shown["posts"][0]["text"],
        "出发\n\n![山\"上\"](https://img1.doubanio.com/view/note/l/public/p9.jpg)"
    );
}

fn outcomes(report: &Value) -> Vec<&str> {
    let rows = report["rows"].as_array().unwrap().iter();
    rows.map(|r| r["outcome"].as_str().unwrap()).collect()
}
