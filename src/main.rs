//! desktop-ai-avatar — 常駐版。タスクトレイに常駐し、デスクトップにキャラのアバター、クリックで会話窓。
//! コンソール版は desktop-ai-avatar-cli（src/bin/desktop-ai-avatar-cli.rs）。
//!
//! 引数:
//!   --autostart        Windows の起動時に起動された（会話窓を開かない）
//!   --config <パス>    設定ファイル（既定 %APPDATA%\desktop-ai-avatar\config.toml、ポータブル版は data\config.toml）

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() {
    let mut autostart = false;
    let mut config: Option<PathBuf> = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--autostart" => autostart = true,
            "--config" => config = it.next().map(PathBuf::from),
            _ => {}
        }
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
        let code = desktop_ai_avatar::gui::run(cfg, desktop_ai_avatar::gui::Options { autostart });
        std::process::exit(code);
    }
    #[cfg(not(windows))]
    {
        let _ = (cfg, autostart);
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
