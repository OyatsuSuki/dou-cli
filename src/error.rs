use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("豆瓣上没有 ID 为 {0} 的作品")]
    NotFound(String),
    #[error("需要登录：{0}。请运行 dou login")]
    Auth(String),
    #[error("豆瓣要求验证或正在限流：{0}。请稍后再试，或先在浏览器里打开豆瓣完成验证")]
    Blocked(String),
    #[error("网络错误：{0}")]
    Network(String),
    #[error("豆瓣返回错误（HTTP {status}）：{message}")]
    Api { status: u16, message: String },
    #[error("无法识别豆瓣的响应：{0}")]
    Parse(String),
    #[error("{0}")]
    DateDecision(String),
    #[error("{0}")]
    NewTags(String),
    #[error("{0}")]
    Denied(String),
    /// 用户没有打开的功能。
    #[error("{0}")]
    Disabled(String),
    #[error("更新失败：{0}")]
    Update(String),
    #[error("文件错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("本地数据库错误：{0}")]
    Db(#[from] rusqlite::Error),
    #[error("CSV 错误：{0}")]
    Csv(#[from] csv::Error),
    #[error("JSON 错误：{0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Invalid(_) => "invalid_input",
            Error::NotFound(_) => "not_found",
            Error::Auth(_) => "auth_required",
            Error::Blocked(_) => "blocked",
            Error::Network(_) => "network",
            Error::Api { .. } => "douban_api",
            Error::Parse(_) => "unexpected_response",
            Error::DateDecision(_) => "date_decision_required",
            Error::NewTags(_) => "new_tags_need_approval",
            Error::Denied(_) => "write_denied",
            Error::Disabled(_) => "disabled",
            Error::Update(_) => "update_failed",
            Error::Io(_) | Error::Db(_) | Error::Csv(_) | Error::Json(_) => "local_data",
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Invalid(_) | Error::NotFound(_) => 2,
            Error::Auth(_) => 3,
            Error::Blocked(_) => 4,
            Error::DateDecision(_) | Error::NewTags(_) | Error::Denied(_) | Error::Disabled(_) => 6,
            _ => 1,
        }
    }

    /// 是否只与当前这一个作品有关；否则继续处理后面的作品没有意义。
    pub fn is_local_to_work(&self) -> bool {
        match self {
            Error::Invalid(_) | Error::NotFound(_) => true,
            Error::Api { status, .. } => (400..500).contains(status),
            _ => false,
        }
    }
}

pub fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(message.into()))
}
