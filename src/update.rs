use crate::config::Config;
use crate::douban::test_server;
use crate::error::{Error, Result};
use crate::paths::{Paths, write_private};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = "OyatsuSuki/dou-cli";
const CHECK_EVERY: u64 = 24 * 60 * 60;
const MAX_BINARY_BYTES: u64 = 100 * 1024 * 1024;

/// 只有发布流程编译的程序才自动更新；自己编译的不会被替换掉。
fn is_release_build() -> bool {
    option_env!("DOU_RELEASE").is_some() || test_server().is_some()
}

/// 后台检查留下的状态。
#[derive(Default, Serialize, Deserialize)]
struct State {
    checked_at: u64,
    /// 下次运行时告诉用户的话。
    notice: Option<String>,
}

impl State {
    /// 状态文件丢失或损坏时，按从未检查过处理。
    fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> Result<()> {
        write_private(path, &serde_json::to_string(self)?)
    }
}

/// 取出后台更新留下的提示，只显示一次。
pub fn take_notice(paths: &Paths) -> Option<String> {
    let path = paths.update_state();
    let mut state = State::load(&path);
    let notice = state.notice.take()?;
    state.save(&path).ok()?;
    Some(notice)
}

/// 每天启动一次后台更新，不拖慢当前命令。更新出问题也不影响正常使用。
pub fn start_background_check(paths: &Paths, config: &Config) -> Result<()> {
    if !is_release_build() || config.get("auto_update")? == "off" {
        return Ok(());
    }
    let path = paths.update_state();
    let mut state = State::load(&path);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if now.saturating_sub(state.checked_at) < CHECK_EVERY {
        return Ok(());
    }
    state.checked_at = now;
    state.save(&path)?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["update", "--background"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0008); // CREATE_NO_WINDOW | DETACHED_PROCESS
    command.spawn()?;
    Ok(())
}

/// 后台更新：按配置安装或只提示，结果留给下次运行显示。
pub fn run_in_background(paths: &Paths, config: &Config) -> Result<()> {
    let updater = Updater::new();
    let Some(version) = updater.newer_version()? else {
        return Ok(());
    };
    let notice = if config.get("auto_update")? == "on" {
        match updater.install(&version) {
            Ok(()) => format!(
                "dou 已从 {VERSION} 自动更新到 {version}。不想自动更新：dou config set auto_update off"
            ),
            Err(e) => {
                format!("dou {version} 已发布，但自动更新没有成功（{e}）。可以运行 dou update 重试")
            }
        }
    } else {
        format!("dou {version} 已发布，当前是 {VERSION}。运行 dou update 更新")
    };
    let path = paths.update_state();
    let mut state = State::load(&path);
    state.notice = Some(notice);
    state.save(&path)
}

pub struct Updater {
    agent: ureq::Agent,
    base: String,
}

impl Updater {
    pub fn new() -> Self {
        let site = test_server().unwrap_or("https://github.com".into());
        Self {
            agent: ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_global(Some(Duration::from_secs(300)))
                .http_status_as_error(false)
                .user_agent(format!("dou-cli/{VERSION}"))
                .build()
                .into(),
            base: format!("{site}/{REPOSITORY}/releases"),
        }
    }

    /// 比当前更新的正式版本；没有则为 `None`。
    pub fn newer_version(&self) -> Result<Option<String>> {
        // 用网页跳转得到最新版本号，不受 GitHub API 的匿名次数限制。
        let response = self
            .agent
            .get(format!("{}/latest", self.base))
            .config()
            .max_redirects(0)
            .build()
            .call()
            .map_err(|e| Error::Network(e.to_string()))?;
        let latest = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .and_then(|url| url.split_once("/releases/tag/v"))
            .map(|(_, version)| version.to_string());
        let Some(latest) = latest else {
            return Ok(None);
        };
        let parsed = parse_version(&latest)
            .ok_or_else(|| Error::Update(format!("无法识别版本号 {latest}")))?;
        Ok((Some(parsed) > parse_version(VERSION)).then_some(latest))
    }

    /// 下载、核对并替换当前程序。
    pub fn install(&self, version: &str) -> Result<()> {
        if !is_release_build() {
            return Err(Error::Update(
                "这是自己编译的版本，请用 git pull 和 cargo install --path . 更新".into(),
            ));
        }
        let asset = asset_name();
        let sums = String::from_utf8_lossy(&self.download(version, "SHA256SUMS")?).into_owned();
        let expected = sums
            .lines()
            .filter_map(|line| line.split_once("  "))
            .find(|(_, name)| *name == asset)
            .map(|(sum, _)| sum.to_string())
            .ok_or_else(|| Error::Update(format!("这个版本没有适用于本机的程序 {asset}")))?;
        let binary = self.download(version, &asset)?;
        let actual: String = Sha256::digest(&binary)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if actual != expected {
            return Err(Error::Update("下载的文件校验值不符，没有安装".into()));
        }
        replace_program(&binary, version)
    }

    fn download(&self, version: &str, name: &str) -> Result<Vec<u8>> {
        let url = format!("{}/download/v{version}/{name}", self.base);
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|e| Error::Network(e.to_string()))?;
        if response.status() != 200 {
            return Err(Error::Update(format!(
                "下载 {name} 失败（HTTP {}）",
                response.status()
            )));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_BINARY_BYTES)
            .read_to_vec()
            .map_err(|e| Error::Network(e.to_string()))
    }
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

fn asset_name() -> String {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    format!("dou-{os}-{arch}{}", std::env::consts::EXE_SUFFIX)
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = text.split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

/// 先在同一目录写好并试运行新程序，再改名换上，任何一步失败都不影响旧程序。
fn replace_program(binary: &[u8], version: &str) -> Result<()> {
    // 通过符号链接运行时，替换真正的文件。
    let current = std::env::current_exe()?.canonicalize()?;
    let sibling = |suffix: &str| -> PathBuf {
        let mut name = std::ffi::OsString::from(format!(".dou-{}-{suffix}", std::process::id()));
        name.push(std::env::consts::EXE_SUFFIX);
        current.with_file_name(name)
    };
    let new = sibling("new");
    let result = (|| {
        std::fs::write(&new, binary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
        }
        let output = Command::new(&new).arg("--version").output()?;
        if String::from_utf8_lossy(&output.stdout).trim() != format!("dou {version}") {
            return Err(Error::Update("新程序无法在本机运行".into()));
        }
        // Windows 不能覆盖正在运行的程序，但可以给它改名。
        #[cfg(windows)]
        {
            let old = current.with_extension("old");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&current, &old)?;
            if let Err(e) = std::fs::rename(&new, &current) {
                std::fs::rename(&old, &current)?;
                return Err(e.into());
            }
        }
        #[cfg(not(windows))]
        std::fs::rename(&new, &current)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::parse_version;

    #[test]
    fn versions_compare_by_number() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("1.0"), None);
        assert_eq!(parse_version("1.0.0-beta"), None);
    }
}
