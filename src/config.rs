use crate::error::{Error, Result, invalid};
use crate::paths::write_private;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Key {
    pub name: &'static str,
    pub default: &'static str,
    pub kind: Kind,
    pub help: &'static str,
}

pub enum Kind {
    OneOf(&'static [&'static str]),
    Integer,
    Directory,
}

impl Kind {
    fn accepts(&self, value: &str) -> bool {
        match self {
            Kind::OneOf(options) => options.contains(&value),
            Kind::Integer => value.parse::<u32>().is_ok(),
            // 相对路径会随运行位置变化，清单又会散落各处。
            Kind::Directory => Path::new(value).is_absolute(),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Kind::OneOf(options) => options.join(" / "),
            Kind::Integer => "非负整数".into(),
            Kind::Directory => "目录的绝对路径".into(),
        }
    }
}

const WRITE: Kind = Kind::OneOf(&["deny", "preview", "apply"]);

pub const KEYS: &[Key] = &[
    Key {
        name: "write_single",
        default: "preview",
        kind: WRITE,
        help: "新增或修改一条（dou set、dou new、dou add、dou follow、dou like）：deny 禁止写入，preview 只预览、加 --apply 才写入，apply 直接写入",
    },
    Key {
        name: "write_batch",
        default: "preview",
        kind: WRITE,
        help: "一次写入多条（dou import、dou undo，以及写了多个的上述命令），取值含义同上",
    },
    Key {
        name: "write_delete",
        default: "preview",
        kind: WRITE,
        help: "删除记录或自己的文章、回复、豆列（dou delete），从豆列移除（dou remove），或撤销发出的内容，取值含义同上",
    },
    Key {
        name: "write_publish",
        default: "preview",
        kind: WRITE,
        help: "以你的名义说话：回复、豆邮和发表（dou reply、dou new），取值含义同上",
    },
    Key {
        name: "broadcast",
        default: "false",
        kind: Kind::OneOf(&["true", "false"]),
        help: "修改记录时是否同时发豆瓣广播",
    },
    Key {
        name: "on_date_change",
        default: "ask",
        kind: Kind::OneOf(&["ask", "accept", "comment"]),
        help: "改状态会把豆瓣的标记日期改成当天：ask 停下询问，accept 接受新日期，comment 把原日期附在短评末尾",
    },
    Key {
        name: "comment_on_status_change",
        default: "separate",
        kind: Kind::OneOf(&["separate", "keep"]),
        help: "改状态且没有填写新短评时：separate 新状态的短评为空，旧短评留在标记历史里；keep 把旧短评带到新状态",
    },
    Key {
        name: "new_tags",
        default: "ask",
        kind: Kind::OneOf(&["ask", "allow"]),
        help: "写入会新建标签时：ask 停下，等用户批准；allow 直接新建",
    },
    Key {
        name: "doumail",
        default: "off",
        kind: Kind::OneOf(&["on", "off"]),
        help: "是否允许读和回复豆邮。读一段对话会把它标为已读",
    },
    Key {
        name: "plan_dir",
        default: "",
        kind: Kind::Directory,
        help: "修改清单的默认保存目录；没有设置时用数据目录下的 plans",
    },
    Key {
        name: "auto_update",
        default: "on",
        kind: Kind::OneOf(&["on", "notify", "off"]),
        help: "每天检查一次新版本：on 自动安装，notify 只提示，off 不检查。只对从 GitHub 下载的正式版有效",
    },
    Key {
        name: "request_interval_ms",
        default: "1000",
        kind: Kind::Integer,
        help: "两次豆瓣请求之间的最短间隔（毫秒）",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    Deny,
    Preview,
    Apply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatePolicy {
    Ask,
    Accept,
    Comment,
}

impl DatePolicy {
    pub fn parse(text: &str) -> Self {
        match text {
            "accept" => DatePolicy::Accept,
            "comment" => DatePolicy::Comment,
            _ => DatePolicy::Ask,
        }
    }
}

pub struct Config {
    path: PathBuf,
    values: BTreeMap<String, String>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let values: BTreeMap<String, String> = toml::from_str(&text)
            .map_err(|e| Error::Invalid(format!("配置文件 {} 有误：{e}", path.display())))?;
        for (name, value) in &values {
            validate(name, value)?;
        }
        Ok(Self {
            path: path.to_path_buf(),
            values,
        })
    }

    pub fn get(&self, name: &str) -> Result<&str> {
        let key = find(name)?;
        Ok(self.values.get(name).map_or(key.default, String::as_str))
    }

    pub fn is_set(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        validate(name, value)?;
        self.values.insert(name.into(), value.into());
        let text = toml::to_string(&self.values)
            .map_err(|e| Error::Invalid(format!("无法生成配置：{e}")))?;
        write_private(&self.path, &text)
    }

    pub fn write_mode(&self, name: &str) -> Result<WriteMode> {
        Ok(match self.get(name)? {
            "deny" => WriteMode::Deny,
            "apply" => WriteMode::Apply,
            _ => WriteMode::Preview,
        })
    }

    pub fn broadcast(&self) -> Result<bool> {
        Ok(self.get("broadcast")? == "true")
    }

    pub fn allow_new_tags(&self) -> Result<bool> {
        Ok(self.get("new_tags")? == "allow")
    }

    pub fn keep_comment(&self) -> Result<bool> {
        Ok(self.get("comment_on_status_change")? == "keep")
    }

    pub fn date_policy(&self) -> Result<DatePolicy> {
        Ok(DatePolicy::parse(self.get("on_date_change")?))
    }

    pub fn may_read_mail(&self) -> Result<bool> {
        Ok(self.get("doumail")? == "on")
    }

    pub fn request_interval(&self) -> Result<std::time::Duration> {
        let ms = self.get("request_interval_ms")?.parse().unwrap_or(1000);
        Ok(std::time::Duration::from_millis(ms))
    }
}

fn find(name: &str) -> Result<&'static Key> {
    KEYS.iter().find(|k| k.name == name).ok_or_else(|| {
        let names: Vec<_> = KEYS.iter().map(|k| k.name).collect();
        Error::Invalid(format!("没有配置项“{name}”，可用：{}", names.join("、")))
    })
}

fn validate(name: &str, value: &str) -> Result<()> {
    let key = find(name)?;
    if key.kind.accepts(value) {
        return Ok(());
    }
    invalid(format!(
        "配置项 {name} 不能是“{value}”，可用：{}",
        key.kind.describe()
    ))
}
