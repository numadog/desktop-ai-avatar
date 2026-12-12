//! Steam Web API を見に行く部分。

use std::time::{Duration, Instant};

use super::{
    Player, SteamConfig, Tracker, http, my_steam_id, parse_friends, parse_summaries, store,
};
use crate::notify::Notice;

const HOST: &str = "api.steampowered.com";
/// フレンドの一覧を取り直す間隔
const FRIENDS_REFRESH: Duration = Duration::from_secs(30 * 60);
/// GetPlayerSummaries に一度に渡せる人数
const BATCH: usize = 100;

pub struct Watcher {
    key: String,
    me: String,
    friends: Vec<String>,
    friends_at: Option<Instant>,
    tracker: Tracker,
    /// 最後に見た様子（コンソール版の表示用）
    pub last: Vec<Player>,
}

impl Watcher {
    /// 鍵と自分の SteamID を用意する（まだ通信はしない）。返す文字列は SteamID をどこで知ったか。
    pub fn open(cfg: SteamConfig) -> Result<(Self, &'static str), String> {
        let key = cfg.read_key()?;
        let (me, from) = my_steam_id(&cfg)?;
        Ok((
            Watcher {
                key,
                me,
                friends: Vec::new(),
                friends_at: None,
                tracker: Tracker::new(cfg),
                last: Vec::new(),
            },
            from,
        ))
    }

    pub fn friend_count(&self) -> usize {
        self.friends.len()
    }

    /// 1 回見に行き、新しく遊び始めた人を返す（1 回目は覚えるだけ）。`t` は秒。
    pub fn poll(&mut self, t: u64) -> Result<Vec<Notice>, String> {
        if self
            .friends_at
            .is_none_or(|at| at.elapsed() >= FRIENDS_REFRESH)
        {
            self.friends = self.fetch_friends()?;
            self.friends_at = Some(Instant::now());
        }
        let mut players = Vec::new();
        for chunk in self.friends.chunks(BATCH) {
            let path = format!(
                "/ISteamUser/GetPlayerSummaries/v2/?key={}&steamids={}",
                self.key,
                chunk.join(",")
            );
            players.extend(parse_summaries(&self.call(&path)?)?);
        }
        // ゲーム名はストアの日本語名で（API の名前は英語の表記）
        let got = self.tracker.update_with(t, &players, store::japanese_name);
        self.last = players;
        Ok(got)
    }

    fn fetch_friends(&self) -> Result<Vec<String>, String> {
        let path = format!(
            "/ISteamUser/GetFriendList/v1/?key={}&steamid={}&relationship=friend",
            self.key, self.me
        );
        match self.call(&path) {
            Ok(body) => parse_friends(&body),
            Err(e) if e.contains("断られました") => {
                // 鍵が違うのか、フレンドリストが見えないのかを、自分の様子を取って見分ける
                let me = format!(
                    "/ISteamUser/GetPlayerSummaries/v2/?key={}&steamids={}",
                    self.key, self.me
                );
                Err(match self.call(&me) {
                    Ok(_) => "鍵は使えますが、フレンドの一覧を Steam が見せてくれません。\
                              Steam のプロフィールの編集 → プライバシー設定で「フレンドリスト」を「公開」にしてください"
                        .into(),
                    Err(_) => "Steam が鍵を受け付けません。鍵のファイルの中身が、\
                               https://steamcommunity.com/dev/apikey に出ている鍵と同じか確かめてください"
                        .into(),
                })
            }
            Err(e) => Err(e),
        }
    }

    fn call(&self, path: &str) -> Result<String, String> {
        let (status, body) = http::get(HOST, path)?;
        match status {
            200 => Ok(String::from_utf8_lossy(&body).into_owned()),
            401 | 403 => Err(format!(
                "Steam に断られました（{status}）。鍵が正しいか、自分のプロフィールの「フレンドリスト」が公開かを確かめてください"
            )),
            429 => Err("Steam から「呼びすぎ」と言われました（429）。しばらく待ちます".into()),
            s => Err(format!("Steam の返事が {s} でした")),
        }
    }
}
