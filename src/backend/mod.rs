//! 会話の相手（バックエンド）。設定の `backend` で選ぶ:
//! - `gateway`: 自作の AI サーバーへ SSH でつなぎ、JSON Lines で話す（connection.rs、取り決めは protocol.rs）
//! - `openai`: OpenAI 互換の API（llama.cpp の llama-server・Ollama・LM Studio など。openai.rs）
//!
//! どちらも gateway の取り決め（protocol.rs の ClientMsg / ServerMsg）で話す。OpenAI 互換のほうは、
//! 手元で同じ取り決めを再現する（人格・台本の形・会話の履歴は openai.rs、記録・辞書・記憶は local/）。

pub mod local;
pub mod openai;

use std::time::Duration;

use crate::config::Config;
pub use crate::connection::Event;
use crate::protocol::{Character, ClientMsg};

/// つながった相手。
pub trait Link: Send {
    fn send(&mut self, msg: &ClientMsg) -> Result<(), String>;
    /// `d` の間に何も来なければ None。
    fn recv_timeout(&mut self, d: Duration) -> Option<Event>;
    fn is_alive(&self) -> bool;
    /// hello_ok のキャラ一覧
    fn characters(&self) -> &[Character];
    /// 受け付ける追加の依頼（例 "react"）
    fn features(&self) -> &[String];
}

impl Link for crate::connection::Connection {
    fn send(&mut self, msg: &ClientMsg) -> Result<(), String> {
        crate::connection::Connection::send(self, msg)
    }
    fn recv_timeout(&mut self, d: Duration) -> Option<Event> {
        crate::connection::Connection::recv_timeout(self, d)
    }
    fn is_alive(&self) -> bool {
        crate::connection::Connection::is_alive(self)
    }
    fn characters(&self) -> &[Character] {
        &self.characters
    }
    fn features(&self) -> &[String] {
        &self.features
    }
}

/// つなぎに行く先の一覧（表示用の名前と、つなぐ関数）。gateway は host → fallback_host の順に試す。
pub fn targets(cfg: &Config) -> Vec<String> {
    match cfg.backend.as_str() {
        "openai" => vec![openai::display_target(&cfg.openai)],
        _ => {
            let mut hosts = vec![cfg.host.clone()];
            if let Some(f) = cfg.fallback_host.clone().filter(|f| *f != cfg.host) {
                hosts.push(f);
            }
            hosts
        }
    }
}

/// `targets` の i 番目へつなぐ。
pub fn open(cfg: &Config, i: usize, mode: &str) -> Result<Box<dyn Link>, String> {
    match cfg.backend.as_str() {
        "openai" => Ok(Box::new(openai::OpenAiLink::open(cfg)?)),
        "gateway" | "" => {
            let hosts = targets(cfg);
            let host = hosts.get(i).ok_or("つなぐ先がありません")?;
            // 予備の宛先へは少し長めに待つ
            let timeout = if i == 0 { cfg.connect_timeout_secs } else { 15 };
            Ok(Box::new(crate::connection::Connection::open(
                &cfg.ssh_path,
                host,
                mode,
                timeout,
            )?))
        }
        other => Err(format!(
            "設定の backend「{other}」は知りません（gateway か openai）"
        )),
    }
}
