//! AI に「反応」を頼む（protocol.rs の `react`）。
//!
//! 通知を読み上げたあとのコメント（リンクがあればサーバーが中身を読んでコメント）、Steam のフレンドが遊び始めたときのひとこと、
//! 立ち絵をクリックしたとき・時々の雑談（長めの掛け合い）。
//!
//! - 会話（chat）とは別の 2 本目の接続で送る（会話を止めない。gateway の同時接続は 2 まで）
//! - 通知の中身は第三者のデータとしてサーバーに渡す。サーバーは記憶や会話の履歴に入れない（サーバー側の決まり）
//! - サーバーの hello_ok の `features` に "react" が無ければ送らない（`Error::Unsupported`。時々の雑談は呼ぶ側が決まり文句で代わりにする。クリックは代わりにしない）

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::backend::{self, Event, Link};
use crate::config::Config;
use crate::notify::{Kind, Notice};
use crate::proactive::lines::Line;
use crate::protocol::{ClientMsg, ServerMsg};

/// 設定（`[react]`）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ReactConfig {
    pub enabled: bool,
    /// 通知・フレンドのゲームを読み上げたあとにコメントしてもらう
    pub notices: bool,
    /// 時々のひとことの雑談を AI に頼む（false なら手元の決まり文句。立ち絵のクリックはいつも AI）
    pub chatter: bool,
    /// これより古くなった反応は言わない（秒）。会話中で待たせたときも
    pub max_age_secs: u64,
    /// 鳴っている曲・動画の名前を AI サーバーに送ってコメントしてもらう（既定はオフ。トレイで選んだ方が優先）
    pub media_titles: bool,
    /// 曲・動画へのコメントの間隔の下限（分）
    pub media_minutes: f64,
}

impl Default for ReactConfig {
    fn default() -> Self {
        ReactConfig {
            enabled: true,
            // 通知の中身（第三者のデータ）は、入れてもらうまで AI に送らない
            notices: false,
            chatter: true,
            max_age_secs: 300,
            media_titles: false,
            media_minutes: 20.0,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// サーバーが react を知らない（古い gateway）
    Unsupported,
    /// 取り消した（古くなった）
    Cancelled,
    /// ほかの PC が先に反応した（duplicate）・この PC は今使われていない（not_active）。黙って捨てる
    Skipped(String),
    /// もっと大事な仕事に譲った（preempted）・ほかの仕事中（busy）。あとで頼み直す
    Retry(String),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported => write!(f, "サーバーが react にまだ対応していません"),
            Error::Cancelled => write!(f, "取り消しました"),
            Error::Skipped(code) => write!(f, "見送りました（{code}）"),
            Error::Retry(code) => write!(f, "あとで頼み直します（{code}）"),
            Error::Other(e) => write!(f, "{e}"),
        }
    }
}

/// サーバーのエラーの code を分ける。
fn classify(code: &str, message: Option<String>) -> Error {
    match code {
        "cancelled" => Error::Cancelled,
        "duplicate" | "not_active" => Error::Skipped(code.to_string()),
        "preempted" | "busy" => Error::Retry(code.to_string()),
        _ => Error::Other(format!("{code} {}", message.unwrap_or_default())),
    }
}

/// react の答え。
#[derive(Debug, Default)]
pub struct Answer {
    pub lines: Vec<Line>,
    /// 台本の中の英語の名前の読み（表記, 読み）
    pub readings: Vec<(String, String)>,
}

/// 通知 1 件を react の event にする。コメントする中身が無い通知（本文も見出しも空・ゲーム名が空）は `None`
/// （サーバーは bad_request を返すので送らない）。重複よけの `eid` も付ける（古いサーバーは知らない項目を無視する）。
pub fn notice_event(n: &Notice) -> Option<Value> {
    let mut ev = notice_fields(n)?;
    ev["eid"] = json!(crate::sync::notice_eid(n));
    Some(ev)
}

/// 同じゲームを始めたフレンドをまとめた event（react2。1 人なら `friend`、2 人以上なら `friends`、10 人まで）。
/// `eid` は最初の 1 人のもの（ほかの PC も同じ人から数えるので、先着 1 台の判断がそろう）。
pub fn friends_event(game: &str, appid: &str, friends: &[String]) -> Option<Value> {
    let first = friends.first()?;
    if game.trim().is_empty() {
        return None;
    }
    let mut ev = json!({
        "kind": "friend_playing",
        "game": game,
        "appid": appid,
        "eid": crate::sync::eid(&["friend_playing", first, game]),
    });
    if friends.len() == 1 {
        ev["friend"] = json!(first);
    } else {
        ev["friends"] = json!(friends.iter().take(10).collect::<Vec<_>>());
    }
    Some(ev)
}

/// まとめて送る通知の 1 件の本文の上限（字）
const NOTICES_BODY_MAX: usize = 500;
/// まとめて送る通知の本文の合計の上限（字）
const NOTICES_TOTAL_MAX: usize = 4000;
/// まとめて送る通知の数の上限
pub const NOTICES_MAX: usize = 30;

/// 届いた通知をまとめた event（react2）。`items` は（届いてからの秒数, 通知）を古い順に。
/// 1 件だけなら `notice` にする。コメントする中身が無いものは除く。
pub fn notices_event(items: &[(u64, &Notice)]) -> Option<Value> {
    let mut evs: Vec<Value> = items
        .iter()
        .filter_map(|(ago, n)| {
            let mut ev = notice_event(n)?;
            ev["ago"] = json!((*ago).min(86_400));
            Some(ev)
        })
        .collect();
    if evs.len() > NOTICES_MAX {
        evs.drain(..evs.len() - NOTICES_MAX);
    }
    match evs.len() {
        0 => return None,
        1 => {
            let mut ev = evs.pop().unwrap();
            ev.as_object_mut().unwrap().remove("ago");
            return Some(ev);
        }
        _ => {}
    }
    // 本文: 1 件 500 字・合計 4000 字（新しいものから数え、超えたら古いものを切る）
    let mut left = NOTICES_TOTAL_MAX;
    // URL: 全体で 3 件（新しいものから）
    let mut urls_left = 3usize;
    for ev in evs.iter_mut().rev() {
        let body: String = ev["body"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(NOTICES_BODY_MAX.min(left))
            .collect();
        left -= body.chars().count();
        ev["body"] = json!(body);
        let urls: Vec<Value> = ev["urls"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .take(urls_left)
            .collect();
        urls_left -= urls.len();
        let o = ev.as_object_mut().unwrap();
        o.remove("kind");
        if urls.is_empty() {
            o.remove("urls");
        } else {
            o.insert("urls".into(), Value::Array(urls));
        }
    }
    // 本文を切られて中身が無くなったもの（見出しも無い）は送らない
    evs.retain(|ev| {
        !ev["body"].as_str().unwrap_or_default().trim().is_empty()
            || !ev["title"].as_str().unwrap_or_default().trim().is_empty()
    });
    match evs.len() {
        0 => None,
        1 => {
            let mut ev = evs.pop().unwrap();
            let o = ev.as_object_mut().unwrap();
            o.remove("ago");
            o.insert("kind".into(), json!("notice"));
            Some(ev)
        }
        _ => Some(json!({"kind": "notices", "items": evs})),
    }
}

/// 前の流れの 1 件の本文の上限（字）
const EARLIER_BODY_MAX: usize = 200;
/// 前の流れの本文の合計の上限（字）
const EARLIER_TOTAL_MAX: usize = 1500;
/// 前の流れの件数の上限
pub const EARLIER_MAX: usize = 10;

/// 通知の「場所」（同じ会話の流れかを見分ける。アプリ＋チャンネルとサーバー・グループ・DM の相手）。
/// 前の流れに入れない種類（フレンドの遊び始め・お知らせ・ほかのアプリの見出し）は `None`。
pub fn place_key(n: &Notice) -> Option<String> {
    let p = match &n.kind {
        Kind::Direct => format!("dm\u{1f}{}", n.sender),
        Kind::Group { name } => format!("group\u{1f}{name}"),
        Kind::Channel { channel, server } => format!("channel\u{1f}{server}\u{1f}{channel}"),
        Kind::Announce | Kind::Other { .. } | Kind::Playing { .. } => return None,
    };
    Some(format!("{}\u{1f}{p}", n.app))
}

/// 前の流れ（`earlier`、protocol.rs）: もう読み上げた通知（何秒前, 通知。古い順）を項目にする。
/// 新しい 10 件、本文は 1 件 200 字・合計 1,500 字（新しいものから数える）。`eid`・`urls`・`kind` は付けない。
pub fn earlier_items(items: &[(u64, &Notice)]) -> Vec<Value> {
    let mut evs: Vec<Value> = items
        .iter()
        .filter(|(_, n)| place_key(n).is_some())
        .filter_map(|(ago, n)| {
            let mut ev = notice_fields(n)?;
            ev["ago"] = json!((*ago).min(86_400));
            Some(ev)
        })
        .collect();
    if evs.len() > EARLIER_MAX {
        evs.drain(..evs.len() - EARLIER_MAX);
    }
    let mut left = EARLIER_TOTAL_MAX;
    for ev in evs.iter_mut().rev() {
        let body: String = ev["body"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(EARLIER_BODY_MAX.min(left))
            .collect();
        left -= body.chars().count();
        ev["body"] = json!(body);
        let o = ev.as_object_mut().unwrap();
        o.remove("kind");
        o.remove("urls");
    }
    evs.retain(|ev| !ev["body"].as_str().unwrap_or_default().trim().is_empty());
    evs
}

fn notice_fields(n: &Notice) -> Option<Value> {
    if let Kind::Playing { game, appid } = &n.kind {
        return (!game.trim().is_empty()).then(
            || json!({"kind": "friend_playing", "friend": n.sender, "game": game, "appid": appid}),
        );
    }
    let title = match &n.kind {
        Kind::Other { title, .. } => title.as_str(),
        _ => "",
    };
    if n.full_body.trim().is_empty() && title.trim().is_empty() {
        return None;
    }
    let mut ev = json!({
        "kind": "notice",
        "app": n.app,
        "sender": n.sender,
        "body": n.full_body,
        "urls": n.urls,
    });
    let place = match &n.kind {
        Kind::Direct => "dm",
        Kind::Group { name } => {
            ev["group"] = json!(name);
            "group"
        }
        Kind::Channel { channel, server } => {
            ev["channel"] = json!(channel);
            ev["server"] = json!(server);
            "channel"
        }
        Kind::Announce => "announce",
        Kind::Other { title, .. } => {
            ev["title"] = json!(title);
            "other"
        }
        Kind::Playing { .. } => unreachable!(),
    };
    ev["place"] = json!(place);
    Some(ev)
}

/// 雑談の event。`trigger` は "click"（立ち絵のクリック）か "timer"（時々のひとこと）。
pub fn chatter_event(trigger: &str, time: &str, playing: Option<&str>) -> Value {
    json!({"kind": "chatter", "trigger": trigger, "time": time, "playing": playing})
}

/// 2 本目の接続を持ち、react を 1 つずつ送る。
pub struct Reactor {
    cfg: Config,
    conn: Option<Box<dyn Link>>,
    next_id: u64,
}

impl Reactor {
    pub fn new(cfg: Config) -> Self {
        Reactor {
            cfg,
            conn: None,
            next_id: 0,
        }
    }

    fn ensure_conn(&mut self, mode: &str) -> Result<(), Error> {
        if self.conn.as_ref().is_some_and(|c| c.is_alive()) {
            return Ok(());
        }
        self.conn = None;
        let mut errors = Vec::new();
        for (i, host) in backend::targets(&self.cfg).into_iter().enumerate() {
            match backend::open(&self.cfg, i, mode) {
                Ok(c) => {
                    self.conn = Some(c);
                    return Ok(());
                }
                Err(e) => errors.push(format!("{host}: {e}")),
            }
        }
        Err(Error::Other(errors.join(" / ")))
    }

    /// つながっているか（つながっていなければ張る）。張れたら、サーバーが受け付ける追加の依頼（features）を返す。
    pub fn features(&mut self, mode: &str) -> Result<Vec<String>, Error> {
        self.ensure_conn(mode)?;
        Ok(self.conn.as_ref().expect("connected").features().to_vec())
    }

    /// いまの接続が切れていないか（張り直しはしない）。
    pub fn is_connected(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| c.is_alive())
    }

    /// 依頼の id を作る（`call` に渡す依頼用は prefix "s"）。
    pub fn new_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    /// 送る（切れていたら 1 回だけ張り直す）。
    fn send(&mut self, mode: &str, msg: &ClientMsg) -> Result<(), Error> {
        self.ensure_conn(mode)?;
        if self.conn.as_mut().expect("connected").send(msg).is_ok() {
            return Ok(());
        }
        self.conn = None;
        self.ensure_conn(mode)?;
        self.conn
            .as_mut()
            .expect("connected")
            .send(msg)
            .map_err(Error::Other)
    }

    /// 返事の無い知らせを送る（presence）。
    pub fn notify(&mut self, mode: &str, msg: &ClientMsg) -> Result<(), Error> {
        self.send(mode, msg)
    }

    /// AI を通さない依頼（記録・辞書）を送って、同じ id の返事を待つ（15 秒まで）。`id` は `new_id` で作ったもの。
    pub fn call(&mut self, mode: &str, id: &str, msg: &ClientMsg) -> Result<ServerMsg, Error> {
        self.send(mode, msg)?;
        let conn = self.conn.as_mut().expect("connected");
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Other("返事が届きませんでした".into()));
            }
            match conn.recv_timeout(left.min(Duration::from_secs(1))) {
                Some(Event::Msg(m)) => match m {
                    ServerMsg::HistoryOk { id: ref rid, .. }
                    | ServerMsg::Readings { id: ref rid, .. }
                    | ServerMsg::ReadingsOk { id: ref rid, .. }
                    | ServerMsg::Friends { id: ref rid, .. }
                    | ServerMsg::FriendsOk { id: ref rid, .. }
                    | ServerMsg::Slang { id: ref rid, .. }
                    | ServerMsg::SlangOk { id: ref rid, .. }
                    | ServerMsg::MemoryOk { id: ref rid, .. }
                        if rid.as_deref().is_none_or(|r| r == id) =>
                    {
                        return Ok(m);
                    }
                    ServerMsg::Error {
                        id: eid,
                        code,
                        message,
                    } if eid.as_deref().is_none_or(|e| e == id) => {
                        return Err(match code.as_str() {
                            "unknown_type" | "unsupported" => Error::Unsupported,
                            c => classify(c, message),
                        });
                    }
                    _ => {}
                },
                Some(Event::Closed) => {
                    self.conn = None;
                    return Err(Error::Other("返事の途中で接続が切れました".into()));
                }
                _ => {}
            }
        }
    }

    /// 英語の名前の読みを推定してもらう（features に "readings"。サーバーの裏の仕事）。
    /// 返事は（表記, 読み）。読めなかった語は入らない。`stale()` が true を返したら取り消す。
    pub fn estimate(
        &mut self,
        mode: &str,
        words: &[crate::protocol::Word],
        stale: &dyn Fn() -> bool,
    ) -> Result<Vec<(String, String)>, Error> {
        let id = self.new_id("y");
        self.send(mode, &ClientMsg::ReadingsAsk { id: &id, words })?;
        let conn = self.conn.as_mut().expect("connected");
        let timeout = Duration::from_secs(self.cfg.answer_timeout_secs);
        let mut last_event = Instant::now();
        loop {
            if stale() {
                let _ = conn.send(&ClientMsg::Cancel { id: &id });
                return Err(Error::Cancelled);
            }
            let Some(ev) = conn.recv_timeout(Duration::from_secs(1)) else {
                if last_event.elapsed() >= timeout {
                    let _ = conn.send(&ClientMsg::Cancel { id: &id });
                    return Err(Error::Other("返事が届かなかったので取り消しました".into()));
                }
                continue;
            };
            last_event = Instant::now();
            match ev {
                Event::Msg(ServerMsg::Readings { id: rid, items, .. })
                    if rid.as_deref() == Some(id.as_str()) =>
                {
                    return Ok(items
                        .into_iter()
                        .filter(|i| crate::sync::valid_reading(&i.reading))
                        .map(|i| (i.text, i.reading))
                        .collect());
                }
                Event::Msg(ServerMsg::Error {
                    id: eid,
                    code,
                    message,
                }) if eid.as_deref().is_none_or(|e| e == id) => {
                    return Err(match code.as_str() {
                        "unknown_type" | "unsupported" => Error::Unsupported,
                        c => classify(c, message),
                    });
                }
                Event::Closed => {
                    self.conn = None;
                    return Err(Error::Other("返事の途中で接続が切れました".into()));
                }
                _ => {}
            }
        }
    }

    /// 反応を頼んで、台本を受け取る。`stale()` が true を返したら取り消す。
    pub fn run(
        &mut self,
        event: &Value,
        mode: &str,
        stale: &dyn Fn() -> bool,
    ) -> Result<Answer, Error> {
        self.ensure_conn(mode)?;
        let conn = self.conn.as_mut().expect("connected");
        if !conn.features().iter().any(|f| f == "react") {
            return Err(Error::Unsupported);
        }
        let id = self.new_id("r");
        self.send(
            mode,
            &ClientMsg::React {
                id: &id,
                mode,
                event,
            },
        )?;
        let conn = self.conn.as_mut().expect("connected");
        let timeout = Duration::from_secs(self.cfg.answer_timeout_secs);
        let mut last_event = Instant::now();
        let mut lines = Vec::new();
        loop {
            if stale() {
                let _ = conn.send(&ClientMsg::Cancel { id: &id });
                return Err(Error::Cancelled);
            }
            let Some(ev) = conn.recv_timeout(Duration::from_secs(1)) else {
                if last_event.elapsed() >= timeout {
                    let _ = conn.send(&ClientMsg::Cancel { id: &id });
                    return Err(Error::Other(format!(
                        "{} 秒間なにも届かなかったので取り消しました",
                        timeout.as_secs()
                    )));
                }
                continue;
            };
            last_event = Instant::now();
            match ev {
                Event::Msg(ServerMsg::Turn {
                    id: tid,
                    speaker,
                    text,
                    emotion,
                    ..
                }) if tid == id => lines.push(Line {
                    speaker,
                    text,
                    emotion: emotion.filter(|e| e != "neutral"),
                }),
                Event::Msg(ServerMsg::Done {
                    id: did, readings, ..
                }) if did == id => {
                    return Ok(Answer {
                        lines,
                        readings: readings
                            .into_iter()
                            .filter(|r| crate::sync::valid_reading(&r.reading))
                            .map(|r| (r.text, r.reading))
                            .collect(),
                    });
                }
                Event::Msg(ServerMsg::Error {
                    id: eid,
                    code,
                    message,
                }) if eid.as_deref().is_none_or(|e| e == id) => {
                    // bad_request は「この event の形が違う」（features で対応は確かめてある）ので、
                    // 未対応扱いにはしない（通知のコメントを止めてしまわない）
                    return Err(classify(&code, message));
                }
                Event::Closed => {
                    self.conn = None;
                    return Err(Error::Other("返事の途中で接続が切れました".into()));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{NotifyConfig, build};

    #[test]
    fn events() {
        let cfg = NotifyConfig::default();
        let n = build(
            &cfg,
            "Discord",
            &[
                "たろう (#雑談, ためしの家)".into(),
                "これ見て https://example.com/a".into(),
            ],
        )
        .unwrap();
        let ev = notice_event(&n).unwrap();
        assert_eq!(ev["kind"], "notice");
        assert_eq!(ev["place"], "channel");
        assert_eq!(ev["channel"], "雑談");
        assert_eq!(ev["server"], "ためしの家");
        assert_eq!(ev["body"], "これ見て https://example.com/a");
        assert_eq!(ev["urls"][0], "https://example.com/a");
        let p = Notice {
            app: "Steam".into(),
            kind: Kind::Playing {
                game: "ほしぞらクエスト".into(),
                appid: "4704690".into(),
            },
            sender: "たろう".into(),
            body: String::new(),
            full_body: String::new(),
            urls: Vec::new(),
        };
        let ev = notice_event(&p).unwrap();
        assert_eq!(ev["kind"], "friend_playing");
        assert_eq!(ev["appid"], "4704690");
        // コメントする中身が無い通知は送らない（サーバーは bad_request）
        let empty = Notice {
            app: "Discord".into(),
            kind: Kind::Direct,
            sender: "たろう".into(),
            body: String::new(),
            full_body: " ".into(),
            urls: Vec::new(),
        };
        assert!(notice_event(&empty).is_none());
        let c = chatter_event("click", "2026-12-06T20:10", None);
        assert_eq!(c["trigger"], "click");
        assert!(c["playing"].is_null());
        // 送る形
        let s = serde_json::to_string(&ClientMsg::React {
            id: "r-1",
            mode: "duo",
            event: &c,
        })
        .unwrap();
        assert!(s.starts_with(r#"{"type":"react","id":"r-1","mode":"duo","event":{"#));
    }

    fn dm(sender: &str, body: &str) -> Notice {
        let urls = body
            .split_whitespace()
            .filter(|w| w.starts_with("https://"))
            .map(String::from)
            .collect();
        Notice {
            app: "Discord".into(),
            kind: Kind::Direct,
            sender: sender.into(),
            body: body.into(),
            full_body: body.into(),
            urls,
        }
    }

    #[test]
    fn earlier_flow() {
        let a = dm("たろう", "新作出たって https://example.com/a");
        let b = dm("たろう", &"あ".repeat(300));
        let ch = Notice {
            kind: Kind::Channel {
                channel: "雑談".into(),
                server: "ためしの家".into(),
            },
            ..dm("はなこ", "もう買った")
        };
        let ann = Notice {
            kind: Kind::Announce,
            ..dm("bot", "通話が始まりました")
        };
        // 場所: DM は相手ごと、チャンネルはサーバー＋チャンネル。お知らせは入れない
        assert_ne!(place_key(&a), place_key(&dm("はなこ", "x")));
        assert_eq!(place_key(&a), place_key(&b));
        assert!(place_key(&ann).is_none());
        let ev = earlier_items(&[(300, &a), (200, &ann), (100, &b), (50, &ch)]);
        assert_eq!(ev.len(), 3);
        assert_eq!(ev[0]["ago"], 300);
        assert!(
            ev[0].get("urls").is_none()
                && ev[0].get("eid").is_none()
                && ev[0].get("kind").is_none()
        );
        assert_eq!(ev[1]["body"].as_str().unwrap().chars().count(), 200);
        assert_eq!(ev[2]["channel"], "雑談");
        // 10 件まで（新しいものを残す）・合計 1,500 字（新しいものから）
        let many: Vec<Notice> = (0..12)
            .map(|i| dm("たろう", &format!("{i}{}", "い".repeat(199))))
            .collect();
        let refs: Vec<(u64, &Notice)> = many
            .iter()
            .enumerate()
            .map(|(i, n)| (100 - i as u64, n))
            .collect();
        let ev = earlier_items(&refs);
        let total: usize = ev
            .iter()
            .map(|e| e["body"].as_str().unwrap().chars().count())
            .sum();
        assert!(
            ev.len() <= EARLIER_MAX && total <= 1500,
            "{} {total}",
            ev.len()
        );
        assert!(
            ev.last().unwrap()["body"]
                .as_str()
                .unwrap()
                .starts_with("11")
        );
    }

    #[test]
    fn batched_notices() {
        let a = dm("たろう", "新作出たって");
        let b = dm("はなこ", "もう買った https://example.com/a");
        let empty = dm("じろう", "");
        // 1 件（中身の無いものは数えない）なら notice
        let ev = notices_event(&[(5, &a), (3, &empty)]).unwrap();
        assert_eq!(ev["kind"], "notice");
        assert!(ev.get("ago").is_none());
        assert_eq!(ev["eid"], crate::sync::notice_eid(&a));
        assert!(notices_event(&[(1, &empty)]).is_none());
        // 2 件以上は notices（古い順・ago 付き・項目に kind は無い）
        let ev = notices_event(&[(41, &a), (12, &b)]).unwrap();
        assert_eq!(ev["kind"], "notices");
        let items = ev["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["ago"], 41);
        assert_eq!(items[0]["sender"], "たろう");
        assert!(items[0].get("kind").is_none());
        assert!(items[0].get("urls").is_none());
        assert_eq!(items[1]["urls"][0], "https://example.com/a");
        // 本文は 1 件 500 字・合計 4000 字（古いものから切る）。URL は全体で 3 件（新しいものから）
        let long = "あ".repeat(900);
        let many: Vec<Notice> = (0..12)
            .map(|i| dm("たろう", &format!("{long} https://example.com/{i}")))
            .collect();
        let refs: Vec<(u64, &Notice)> = many.iter().map(|n| (1, n)).collect();
        let ev = notices_event(&refs).unwrap();
        let items = ev["items"].as_array().unwrap();
        assert_eq!(items.len(), 8);
        let total: usize = items
            .iter()
            .map(|i| i["body"].as_str().unwrap().chars().count())
            .sum();
        assert_eq!(total, 4000);
        assert!(
            items
                .iter()
                .all(|i| i["body"].as_str().unwrap().chars().count() <= 500)
        );
        let urls: usize = items
            .iter()
            .map(|i| i["urls"].as_array().map_or(0, |u| u.len()))
            .sum();
        assert_eq!(urls, 3);
        assert!(items.last().unwrap().get("urls").is_some());
        // 30 件まで（新しいものを残す）
        let lots: Vec<Notice> = (0..40).map(|i| dm(&format!("u{i}"), "やあ")).collect();
        let refs: Vec<(u64, &Notice)> = lots.iter().map(|n| (1, n)).collect();
        let ev = notices_event(&refs).unwrap();
        let items = ev["items"].as_array().unwrap();
        assert_eq!(items.len(), NOTICES_MAX);
        assert_eq!(items[0]["sender"], "u10");
    }

    #[test]
    fn grouped_friends() {
        let one = friends_event("ほしぞらクエスト", "1", &["たろう".into()]).unwrap();
        assert_eq!(one["friend"], "たろう");
        assert!(one.get("friends").is_none());
        let names: Vec<String> = (0..12).map(|i| format!("f{i}")).collect();
        let many = friends_event("ほしぞらクエスト", "1", &names).unwrap();
        assert_eq!(many["friends"].as_array().unwrap().len(), 10);
        assert_eq!(
            many["eid"],
            crate::sync::eid(&["friend_playing", "f0", "ほしぞらクエスト"])
        );
        assert!(friends_event("", "1", &names).is_none());
        assert!(friends_event("x", "1", &[]).is_none());
        assert!(matches!(classify("duplicate", None), Error::Skipped(_)));
        assert!(matches!(classify("preempted", None), Error::Retry(_)));
        assert!(matches!(classify("bad_request", None), Error::Other(_)));
    }
}
