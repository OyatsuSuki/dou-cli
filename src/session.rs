// Cookie 解析和扫码登录流程移植自 MrCroxx/douban-cli（MIT），见 THIRD_PARTY_NOTICES.md。
use crate::error::{Error, Result, invalid};
use crate::paths::write_private;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// 登录会话。只保留访问豆瓣所必需的三个 Cookie。
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    dbcl2: String,
    pub ck: Option<String>,
    bid: Option<String>,
    pub user_id: String,
    pub name: Option<String>,
}

impl Session {
    pub fn from_cookies(mut cookies: BTreeMap<String, String>) -> Result<Self> {
        let Some(dbcl2) = cookies.remove("dbcl2") else {
            return invalid("没有找到 dbcl2 Cookie，请确认复制时已经登录豆瓣");
        };
        let user_id = dbcl2.split(':').next().unwrap_or_default().to_string();
        if user_id.is_empty() || !user_id.bytes().all(|b| b.is_ascii_digit()) {
            return invalid("dbcl2 Cookie 的格式不对");
        }
        Ok(Self {
            dbcl2,
            ck: cookies.remove("ck"),
            bid: cookies.remove("bid"),
            user_id,
            name: None,
        })
    }

    /// 接受 `Cookie:` 请求头，或浏览器“复制为 cURL”的整段命令。
    pub fn parse(input: &str) -> Result<Self> {
        let text = input.trim();
        let header = if text.starts_with("curl") {
            match cookie_from_curl(text) {
                Some(header) => header,
                None => return invalid("这段 cURL 命令里没有 Cookie"),
            }
        } else {
            text
        };
        Self::from_cookies(parse_cookie_header(
            strip_cookie_prefix(header).unwrap_or(header),
        ))
    }

    pub fn cookie_header(&self) -> String {
        let mut header = format!("dbcl2=\"{}\"", self.dbcl2);
        for (name, value) in [("ck", &self.ck), ("bid", &self.bid)] {
            if let Some(value) = value {
                header.push_str(&format!("; {name}={value}"));
            }
        }
        header
    }

    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|_| Error::Auth("登录文件已损坏".into()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(Error::Auth("还没有登录".into()))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_private(path, &serde_json::to_string_pretty(self)?)
    }
}

fn parse_cookie_header(header: &str) -> BTreeMap<String, String> {
    header
        .split(';')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

fn strip_cookie_prefix(text: &str) -> Option<&str> {
    let prefix = text.get(..7)?;
    prefix.eq_ignore_ascii_case("cookie:").then(|| &text[7..])
}

fn cookie_from_curl(command: &str) -> Option<&str> {
    // 浏览器生成的参数都带引号；内容里的双引号在单引号参数中不转义。
    for (flag, is_header) in [
        ("-H ", true),
        ("--header ", true),
        ("-b ", false),
        ("--cookie ", false),
    ] {
        for (at, _) in command.match_indices(flag) {
            let rest = command[at + flag.len()..].trim_start();
            let Some(quote @ ('\'' | '"')) = rest.chars().next() else {
                continue;
            };
            let Some(end) = rest[1..].find(quote) else {
                continue;
            };
            let value = &rest[1..=end];
            if !is_header {
                return Some(value);
            }
            if let Some(cookies) = strip_cookie_prefix(value) {
                return Some(cookies);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_header_and_curl() {
        let expected = "dbcl2=\"42:abc\"; ck=XyZ; bid=b1";
        for input in [
            "bid=b1; dbcl2=\"42:abc\"; ck=XyZ; other=1",
            "Cookie: dbcl2=42:abc; ck=XyZ; bid=b1",
            "curl 'https://www.douban.com/' \\\n  -H 'accept: */*' \\\n  -b 'bid=b1; dbcl2=\"42:abc\"; ck=XyZ'",
            "curl 'https://www.douban.com/' -H 'cookie: bid=b1; dbcl2=\"42:abc\"; ck=XyZ' -H 'x: y'",
        ] {
            let session = Session::parse(input).unwrap();
            assert_eq!(session.cookie_header(), expected, "{input}");
            assert_eq!(session.user_id, "42");
        }
    }

    #[test]
    fn rejects_input_without_login() {
        for input in [
            "",
            "bid=b1",
            "dbcl2=nonsense",
            "curl 'https://www.douban.com/'",
        ] {
            assert!(Session::parse(input).is_err(), "{input}");
        }
    }
}
