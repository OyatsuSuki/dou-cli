use crate::douban::{Douban, QrState};
use crate::error::{Error, Result};
use crate::session::Session;
use std::time::{Duration, Instant};

/// 在终端显示二维码并等待手机确认。
pub fn login_by_qr(douban: &Douban, timeout: Duration) -> Result<Session> {
    let qr = douban.qr_start()?;
    eprintln!("{}", render(&qr.login_url)?);
    eprintln!("请用豆瓣 App 扫描二维码，并在手机上确认登录。");
    if let Some(url) = &qr.image_url {
        eprintln!("终端显示不正常时，可以打开图片：{url}");
    }
    let deadline = Instant::now() + timeout;
    let mut scanned = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(2));
        match douban.qr_poll(&qr.code)? {
            QrState::Waiting => {}
            QrState::Scanned if scanned => {}
            QrState::Scanned => {
                scanned = true;
                eprintln!("已扫码，请在手机上点确认。");
            }
            QrState::Confirmed(session) => return Ok(session),
            QrState::Ended(reason) => {
                return Err(Error::Auth(reason));
            }
        }
    }
    Err(Error::Auth("等待扫码超时".into()))
}

/// 用背景色画二维码，深浅不受终端配色影响。
fn render(data: &str) -> Result<String> {
    let code = qrcode::QrCode::with_error_correction_level(data, qrcode::EcLevel::L)
        .map_err(|e| Error::Parse(format!("无法生成二维码：{e}")))?;
    let width = code.width() as isize;
    let colors = code.to_colors();
    let dark = |x: isize, y: isize| {
        (0..width).contains(&x)
            && (0..width).contains(&y)
            && colors[(y * width + x) as usize] == qrcode::Color::Dark
    };
    let mut out = String::new();
    for y in -2..width + 2 {
        for x in -2..width + 2 {
            out.push_str(if dark(x, y) {
                "\x1b[40m  "
            } else {
                "\x1b[107m  "
            });
        }
        out.push_str("\x1b[0m\n");
    }
    Ok(out)
}
