//! desktop-ai-avatar — 常駐版。タスクトレイに常駐し、デスクトップにキャラのアバター、クリックで会話窓。
//! コンソール版は desktop-ai-avatar-cli（src/bin/desktop-ai-avatar-cli.rs）。
//!
//! 引数:
//!   --autostart        Windows の起動時に起動された（会話窓を開かない）
//!   --config <パス>    設定ファイル（既定 %APPDATA%\desktop-ai-avatar\config.toml、ポータブル版は data\config.toml）
//!   --after <番号>     このプロセスが終わってから始める（設定の画面の「保存して再起動」）

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() {
    let mut autostart = false;
    let mut config: Option<PathBuf> = None;
    let mut after = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--autostart" => autostart = true,
            "--config" => config = it.next().map(PathBuf::from),
            "--after" => after = it.next().and_then(|p| p.parse::<u32>().ok()),
            _ => {}
        }
    }
    if let Some(pid) = after {
        desktop_ai_avatar::sys::wait_for_exit(pid, std::time::Duration::from_secs(20));
    }
    let cfg = match desktop_ai_avatar::config::load(config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            error_box(&e);
            std::process::exit(2);
        }
    };
    #[cfg(windows)]
    {
        let code =
            desktop_ai_avatar::gui::run(cfg, desktop_ai_avatar::gui::Options { autostart, config });
        std::process::exit(code);
    }
    #[cfg(not(windows))]
    {
        let _ = (cfg, autostart, config);
        eprintln!("常駐版は Windows 専用です。desktop-ai-avatar-cli を使ってください。");
    }
}

fn error_box(text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // SAFETY: 文字列は呼び出しの間生きている。
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                w(text).as_ptr(),
                w("desktop-ai-avatar").as_ptr(),
                MB_ICONERROR,
            )
        };
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
}
