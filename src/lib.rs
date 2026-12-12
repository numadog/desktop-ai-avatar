//! desktop-ai-avatar の部品。実行ファイルは 2 つ:
//! - `desktop-ai-avatar`（src/main.rs）: 常駐版。タスクトレイ・会話窓・アバター（コンソールなし）
//! - `desktop-ai-avatar-cli`（src/bin/desktop-ai-avatar-cli.rs）: コンソール版（対話・`--once`）。試験や不具合調べに使う

pub mod avatar;
pub mod backend;
pub mod config;
pub mod connection;
pub mod doctor;
pub mod eventlog;
pub mod friends;
pub mod hotkey;
pub mod http;
pub mod location;
pub mod media;
pub mod mic;
pub mod notify;
pub mod pack;
pub mod paths;
pub mod proactive;
pub mod protocol;
pub mod react;
pub mod reactions;
pub mod rhythm;
pub mod session;
pub mod settings;
pub mod slang;
pub mod state;
pub mod steam;
pub mod stt;
pub mod sync;
pub mod sys;
pub mod ui_bridge;
pub mod voice;
pub mod voicevox;

#[cfg(windows)]
pub mod gui;
