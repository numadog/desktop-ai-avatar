//! ゲームの日本語名を Steam ストアから引く（フレンドのゲームにも、自分が遊ぶゲームにも使う）。
//!
//! Web API や appmanifest の名前は英語の表記（例 MECCHA CHAMELEON）なので、VOICEPEAK が英字で読んでしまう。
//! ストアの `appdetails?l=japanese`（鍵は要らない）で日本語名を引き、ゲームの ID ごとにアプリが動いている間だけ覚える。
//! ストアに日本語名が無いゲームは英語名のまま返ってくる（そのまま英語で読む）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{http, is_store_app, parse_store_name};

const STORE_HOST: &str = "store.steampowered.com";
/// つながらなかったゲームを引き直すまでの間（その間は英語名で言う）
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

/// Steam の機能（`[steam] enabled`）を入れているか
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

enum Entry {
    Name(String),
    Failed(Instant),
}

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// ゲームの呼び名。Steam のゲームならストアの日本語名、引けなければ `english`。
pub fn japanese_name(appid: &str, english: &str) -> String {
    if !is_store_app(appid) {
        return english.to_string();
    }
    // Steam の機能を入れていなければ、ストアにも尋ねない（PRIVACY.md）
    if !ENABLED.load(Ordering::Relaxed) {
        return english.to_string();
    }
    match cache().lock().unwrap().get(appid) {
        Some(Entry::Name(n)) => return n.clone(),
        Some(Entry::Failed(at)) if at.elapsed() < RETRY_AFTER => return english.to_string(),
        _ => {}
    }
    // 通信の間は鍵を持たない（同時に引いても害はない）
    let path = format!("/api/appdetails?appids={appid}&l=japanese&filters=basic");
    let entry = match http::get(STORE_HOST, &path) {
        // ストアに無い・形が違うときも英語名で覚える（何度も引かない）
        Ok((200, body)) => Entry::Name(
            parse_store_name(&String::from_utf8_lossy(&body), appid)
                .ok()
                .flatten()
                .unwrap_or_else(|| english.to_string()),
        ),
        // つながらない・混んでいる（429 など）ときは、しばらくしてから引き直す
        _ => Entry::Failed(Instant::now()),
    };
    let name = match &entry {
        Entry::Name(n) => n.clone(),
        Entry::Failed(_) => english.to_string(),
    };
    cache().lock().unwrap().insert(appid.to_string(), entry);
    name
}
