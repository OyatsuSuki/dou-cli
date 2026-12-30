//! 正文里的图片：找到它们，再上传到豆瓣。

use crate::douban::Douban;
use crate::error::{Error, Result, invalid};
use crate::html::between;
use crate::model::WorkKind;
use crate::richtext::{Image, RichText, images_in, set_image};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// 豆瓣允许的一张图片的大小。
pub const MAX_SIZE: usize = 12 * 1024 * 1024;

/// 一张要上传的图片。
#[derive(Debug, Clone)]
pub struct Upload {
    pub image: Image,
    origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    File(PathBuf),
    Web(String),
}

/// 图片要放进哪种内容，上传的地址各不相同。
#[derive(Debug, Clone)]
pub enum Album {
    /// 新版的日记、广播和小组帖子。
    Topic,
    /// 作品的新长评。
    NewReview(WorkKind, String),
    /// 已有的长评：所在站点和 ID。
    Review(String, String),
}

/// 得到可以提交的正文和要上传的图片。原文里已有的图片沿用，不重新上传。
pub fn prepare(
    text: &RichText,
    folder: &Path,
    old: Option<&Value>,
) -> Result<(Value, Vec<Upload>)> {
    let mut content = json!(text);
    let mut uploads = Vec::new();
    let known = old.map(images_in).unwrap_or_default();
    for image in &text.images {
        match known.iter().find(|data| is_same(data, &image.source)) {
            Some(data) => set_image(&mut content, image, (*data).clone()),
            None => uploads.push(Upload {
                origin: locate(&image.source, folder)?,
                image: image.clone(),
            }),
        }
    }
    Ok((content, uploads))
}

/// 同一张图片有大小不同的几个地址，文件名里的编号相同。
fn is_same(data: &Value, source: &str) -> bool {
    if data["src"] == source {
        return true;
    }
    let id = data["id"].as_str().map(str::to_string);
    let id = id.or_else(|| data["id"].as_u64().map(|id| id.to_string()));
    let name = source.rsplit('/').next().unwrap_or_default();
    let stem = name.split('.').next().unwrap_or_default();
    source.contains(".doubanio.com/") && id.is_some_and(|id| stem == format!("p{id}"))
}

fn locate(source: &str, folder: &Path) -> Result<Origin> {
    let lower = source.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(Origin::Web(source.into()));
    }
    if lower.starts_with("data:") {
        return invalid("不支持直接写在正文里的图片数据（data:），请存成文件");
    }
    let plain = source.strip_prefix("file://").unwrap_or(source);
    // 地址里的空格常写成 %20。
    let path = [plain.to_string(), decode(plain)]
        .into_iter()
        .map(|name| folder.join(name))
        .find(|path| path.is_file());
    let Some(path) = path else {
        return invalid(format!(
            "找不到图片 {source}。图片的路径从 Markdown 文件所在的目录算起"
        ));
    };
    check(&std::fs::read(&path)?, source)?;
    Ok(Origin::File(path))
}

fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let code = tail.get(..2).filter(|_| *first == b'%');
        let code = code.and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8(bytes).unwrap_or(text.into())
}

/// 确认是豆瓣接受的图片，返回它的格式。文件的扩展名不一定可靠，所以看内容。
fn check(bytes: &[u8], source: &str) -> Result<&'static str> {
    if bytes.len() > MAX_SIZE {
        let size = bytes.len().div_ceil(1024 * 1024);
        return invalid(format!("图片 {source} 有 {size} MB，豆瓣最多接受 12 MB"));
    }
    match bytes {
        [0xff, 0xd8, 0xff, ..] => Ok("jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Ok("png"),
        [b'G', b'I', b'F', b'8', ..] => Ok("gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Ok("webp"),
        _ => invalid(format!(
            "{source} 不是豆瓣接受的图片，只能用 JPG、PNG、GIF 和 WebP"
        )),
    }
}

impl Origin {
    fn read(&self) -> Result<Vec<u8>> {
        match self {
            Origin::File(path) => Ok(std::fs::read(path)?),
            Origin::Web(url) => crate::douban::download(url, MAX_SIZE)
                .map_err(|why| Error::Invalid(format!("下载不了图片 {url}：{why}"))),
        }
    }
}

impl Douban {
    /// 上传图片，把豆瓣给的信息填进正文。有一张不成功就停下。
    pub fn upload_images(
        &self,
        content: &mut Value,
        uploads: &[Upload],
        album: &Album,
    ) -> Result<()> {
        if uploads.is_empty() {
            return Ok(());
        }
        // 先都读出来，免得传了一半才发现有一张用不了。
        let mut files: Vec<(&Upload, Vec<u8>, &str)> = Vec::new();
        for upload in uploads {
            let bytes = upload.origin.read()?;
            let format = check(&bytes, &upload.image.source)?;
            files.push((upload, bytes, format));
        }
        let www = &self.hosts.www;
        let (host, page, review) = match album {
            Album::Topic => (www.as_str(), "topic/create".to_string(), ""),
            Album::NewReview(kind, id) => {
                let page = match kind {
                    WorkKind::Game => format!("game/{id}/new_review?rtype=R"),
                    _ => format!("subject/{id}/new_review"),
                };
                (self.hosts.of_kind(*kind), page, "")
            }
            Album::Review(host, id) => (host.as_str(), format!("review/{id}/edit"), id.as_str()),
        };
        let token = upload_token(&self.web_page(host, &page)?)
            .ok_or_else(|| Error::Parse("没有找到上传图片用的凭证".into()))?;
        let mut fields = vec![
            ("ck", self.ck()?),
            ("upload_auth_token", token),
            ("primary_color", String::new()),
        ];
        let (url, name) = match album {
            Album::Topic => {
                let upload = &self.hosts.upload;
                (format!("{upload}/j/group/topic/add_photo"), "image_file")
            }
            _ => {
                fields.push(("review_id", review.into()));
                (format!("{host}/j/review/upload_image"), "picfile")
            }
        };
        let mut done: Vec<(&str, Value)> = Vec::new();
        for (at, (upload, bytes, format)) in (1..).zip(&files) {
            let source = upload.image.source.as_str();
            let known = done.iter().find(|(s, _)| *s == source);
            let data = match known {
                Some((_, data)) => data.clone(),
                None => {
                    eprintln!("[{at}/{}] 上传图片 {source}", files.len());
                    let file = (name, *format, bytes.as_slice());
                    let reply = self.post_file(&url, host, &fields, file);
                    let reply = reply.map_err(|e| match e {
                        Error::Api { status, message } => Error::Api {
                            status,
                            message: format!("图片 {source} 上传失败，{message}"),
                        },
                        e => e,
                    })?;
                    let data = photo(&reply)
                        .ok_or_else(|| Error::Parse(format!("没有拿到图片 {source} 的地址")))?;
                    done.push((source, data.clone()));
                    data
                }
            };
            set_image(content, &upload.image, data);
        }
        Ok(())
    }
}

/// 上传结果里的图片，写成正文需要的样子。
fn photo(reply: &Value) -> Option<Value> {
    let mut photo = reply["photo"].clone();
    let url = [&photo["url"], &photo["thumb"]];
    let url = url.into_iter().find_map(Value::as_str)?.to_string();
    if photo["id"].is_null() {
        return None;
    }
    photo["src"] = json!(url);
    photo["raw_src"] = json!(url);
    Some(photo)
}

/// 编辑页的脚本里写成 `upload_auth_token: '…'`，或 `name: 'upload_auth_token', value: '…'`。
fn upload_token(html: &str) -> Option<String> {
    let mut places = html.split("upload_auth_token").skip(1);
    let token = places.find_map(|rest| {
        let (before, value) = rest.split_once(':')?;
        let quote = value.trim_start().chars().next()?;
        let is_value = before.len() < 20 && matches!(quote, '\'' | '"');
        let quote = quote.to_string();
        is_value.then(|| between(value, &quote, &quote)).flatten()
    });
    token.filter(|t| !t.is_empty()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_tokens_are_found_in_both_kinds_of_pages() {
        for page in [
            "var a = {upload_auth_token: '42:abc',\n b: 1}",
            "params: [{name: 'upload_auth_token', value: '42:abc'}]",
            "f(upload_auth_token); x = {\"upload_auth_token\": \"42:abc\"}",
        ] {
            assert_eq!(upload_token(page).as_deref(), Some("42:abc"), "{page}");
        }
        assert_eq!(upload_token("<html>"), None);
    }

    #[test]
    fn images_in_the_original_are_not_uploaded_again() {
        let old = json!({
            "blocks": [{"entityRanges": [{"key": 0}]}],
            "entityMap": {"0": {"type": "IMAGE", "data": {
                "id": 77, "src": "https://img1.doubanio.com/view/a/l/public/p77.webp", "width": 5,
            }}},
        });
        let markdown = "![新说明](https://img2.doubanio.com/view/a/m/public/p77.jpg)\n\n\
            ![](https://example.com/p77.jpg)";
        let text = RichText::from_markdown(markdown).unwrap();
        let (content, uploads) = prepare(&text, Path::new("."), Some(&old)).unwrap();
        let kept = images_in(&content)[0];
        assert_eq!(
            (&kept["width"], &kept["caption"]),
            (&json!(5), &json!("新说明"))
        );
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].image.source, "https://example.com/p77.jpg");
    }

    #[test]
    fn local_images_are_checked_before_anything_is_sent() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a b.png"), b"\x89PNG...").unwrap();
        std::fs::write(folder.path().join("fake.png"), b"text").unwrap();
        let find = |source: &str| locate(source, folder.path());
        assert!(matches!(find("a%20b.png"), Ok(Origin::File(_))));
        assert!(matches!(find("a b.png"), Ok(Origin::File(_))));
        for bad in ["fake.png", "missing.png", "data:image/png;base64,AA"] {
            assert!(find(bad).is_err(), "{bad}");
        }
        assert!(check(&vec![0xff; MAX_SIZE + 1], "x").is_err());
    }
}
