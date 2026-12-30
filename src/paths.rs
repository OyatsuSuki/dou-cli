use crate::error::{Result, invalid};
use std::path::{Path, PathBuf};

/// 配置、登录信息和数据库的位置。`DOU_HOME` 可把它们集中到一个目录。
pub struct Paths {
    pub config: PathBuf,
    pub session: PathBuf,
    data: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        if let Some(home) = std::env::var_os("DOU_HOME").filter(|v| !v.is_empty()) {
            let home = PathBuf::from(home);
            return Ok(Self::new(&home, &home));
        }
        match directories::ProjectDirs::from("", "", "dou") {
            Some(dirs) => Ok(Self::new(dirs.config_dir(), dirs.data_dir())),
            None => invalid("找不到用户目录，请设置环境变量 DOU_HOME"),
        }
    }

    fn new(config: &Path, data: &Path) -> Self {
        Self {
            config: config.join("config.toml"),
            session: config.join("session.json"),
            data: data.to_path_buf(),
        }
    }

    pub fn update_state(&self) -> PathBuf {
        self.data.join("update.json")
    }

    pub fn default_plan_dir(&self) -> PathBuf {
        self.data.join("plans")
    }

    /// 每个豆瓣账号一个数据库，避免切换账号后记录混在一起。
    pub fn database(&self, user_id: &str) -> PathBuf {
        self.data.join(format!("{user_id}.db"))
    }
}

/// 写入仅本人可读的文件：先写临时文件再改名，中断时不会留下半个文件。
pub fn write_private(path: &Path, content: &str) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temp, path)?;
    Ok(())
}
