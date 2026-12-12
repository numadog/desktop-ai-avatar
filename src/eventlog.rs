//! 常駐版が「自分から話す」かどうかを決めた記録（`%LOCALAPPDATA%\desktop-ai-avatar\events.log`）。
//!
//! 「どうして読んでくれなかったのか」をあとで確かめるためのもの。通知の本文は書かない。
//! 人の名前・ゲームの名前・AI の相手のエラー文も書かない（種類と件数だけ）。512KB を超えたら events.old.log に回す。

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_BYTES: u64 = 512 * 1024;

static LOCK: Mutex<()> = Mutex::new(());

pub fn path() -> PathBuf {
    // 試験の記録を、実物の記録に混ぜない
    if cfg!(test) {
        return std::env::temp_dir().join("desktop-ai-avatar-test-events.log");
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("desktop-ai-avatar")
        .join("events.log")
}

/// 失敗の理由から、相手の AI が書いた文を除く（状態コードまで）。何が書かれているか分からないので残さない。
pub fn brief(e: &str) -> &str {
    const END: &str = "を返しました";
    e.find(END).map_or(e, |i| &e[..i + END.len()])
}

/// 1 行書く（失敗しても何もしない）。
pub fn log(what: &str) {
    let _g = LOCK.lock();
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&p, p.with_file_name("events.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
    {
        let _ = writeln!(f, "{} {what}", stamp());
    }
}

#[cfg(windows)]
fn stamp() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: SYSTEMTIME に今の時刻を書いてもらうだけ。
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

#[cfg(not(windows))]
fn stamp() -> String {
    String::new()
}
