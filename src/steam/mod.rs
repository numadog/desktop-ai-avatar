//! Steam のフレンドが遊び始めたことを知らせる。
//!
//! Steam Web API（`api.steampowered.com`）を 1 分ごとに見る:
//! - `ISteamUser/GetFriendList`: フレンドの一覧（30 分ごとに取り直す）
//! - `ISteamUser/GetPlayerSummaries`: フレンドの名前と、いま遊んでいるゲーム（100 人ずつ）
//!
//! 起動したときにすでに遊んでいた人は言わない（そこから「始めた」人だけ）。
//! 見えるのは「ゲームの詳細」を公開にしているフレンドだけ（Valve の仕様。フレンドのみ公開・非公開は API では見えない）。
//!
//! 鍵（Web API キー）はユーザーが <https://steamcommunity.com/dev/apikey> で取り、
//! `%APPDATA%\desktop-ai-avatar\steam_api_key.txt` に自分で書く（チャットや git には貼らない）。
//! 自分の SteamID は Steam の `config\loginusers.vdf` から自動で引く。

#[cfg(windows)]
pub mod http;
#[cfg(windows)]
pub mod store;
#[cfg(windows)]
pub mod watch;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use serde::Deserialize;

use crate::notify::{Kind, Notice, speakable};

/// Steam の設定（`[steam]`）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SteamConfig {
    pub enabled: bool,
    /// 自分の SteamID64（17 桁）。空なら Steam の loginusers.vdf から引く
    pub steam_id: String,
    /// Web API キーを書いたファイル。空なら `%APPDATA%\desktop-ai-avatar\steam_api_key.txt`
    pub key_file: String,
    /// 見に行く間隔（秒）。短くしすぎない（API は 1 日 10 万回まで）
    pub poll_secs: u64,
    /// 同じ人が同じゲームを始め直しても、この分数のあいだは言わない
    pub cooldown_minutes: u64,
    /// 呼び名（SteamID64 か Steam の名前 → 呼び名）。Steam のニックネームは API で取れないのでここで
    pub names: BTreeMap<String, String>,
    /// 知らせない人（SteamID64 か Steam の名前）
    pub ignore: Vec<String>,
}

impl Default for SteamConfig {
    fn default() -> Self {
        SteamConfig {
            enabled: false,
            steam_id: String::new(),
            key_file: String::new(),
            poll_secs: 60,
            cooldown_minutes: 60,
            names: BTreeMap::new(),
            ignore: Vec::new(),
        }
    }
}

impl SteamConfig {
    pub fn key_path(&self) -> PathBuf {
        if self.key_file.trim().is_empty() {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("desktop-ai-avatar")
                .join("steam_api_key.txt")
        } else {
            PathBuf::from(self.key_file.trim())
        }
    }

    /// 鍵を読む（無い・形がおかしいときは理由。鍵そのものは理由に入れない）。
    pub fn read_key(&self) -> Result<String, String> {
        let path = self.key_path();
        let text = std::fs::read_to_string(&path)
            .map_err(|_| format!("鍵のファイル {} がありません", path.display()))?;
        let key = text.trim_start_matches('\u{feff}').trim().to_string();
        if key.len() == 32 && key.chars().all(|c| c.is_ascii_hexdigit()) {
            Ok(key)
        } else {
            Err(format!(
                "鍵のファイル {} の中身が Web API キー（16 進 32 文字）の形ではありません",
                path.display()
            ))
        }
    }
}

/// フレンド 1 人のいまの様子（GetPlayerSummaries の 1 件）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Player {
    pub steamid: String,
    pub personaname: String,
    /// 遊んでいるゲームの ID（遊んでいなければ空）
    pub gameid: String,
    /// 遊んでいるゲームの名前
    pub gameextrainfo: String,
    /// 0 オフライン・1 オンライン・2 取り込み中・3 退席中・4 スヌーズ・5 取引希望・6 プレイ希望
    pub personastate: u8,
    /// 3 ならプロフィールが公開（それ以外は非公開・フレンドのみ）
    pub communityvisibilitystate: u8,
}

#[derive(Deserialize)]
struct SummariesBody {
    response: SummariesInner,
}
#[derive(Deserialize)]
struct SummariesInner {
    #[serde(default)]
    players: Vec<Player>,
}

pub fn parse_summaries(json: &str) -> Result<Vec<Player>, String> {
    serde_json::from_str::<SummariesBody>(json)
        .map(|b| b.response.players)
        .map_err(|e| format!("Steam の返事を読めません: {e}"))
}

#[derive(Deserialize)]
struct FriendsBody {
    friendslist: FriendsInner,
}
#[derive(Deserialize)]
struct FriendsInner {
    #[serde(default)]
    friends: Vec<Friend>,
}
#[derive(Deserialize)]
struct Friend {
    steamid: String,
}

pub fn parse_friends(json: &str) -> Result<Vec<String>, String> {
    serde_json::from_str::<FriendsBody>(json)
        .map(|b| {
            b.friendslist
                .friends
                .into_iter()
                .map(|f| f.steamid)
                .collect()
        })
        .map_err(|e| format!("Steam の返事を読めません: {e}"))
}

/// 遊び始めたかを見分ける。時刻 `t`（秒）は外から渡す（試験しやすいように）。
pub struct Tracker {
    cfg: SteamConfig,
    /// SteamID → いま遊んでいるゲームの ID（遊んでいなければ無し）
    playing: HashMap<String, String>,
    /// (SteamID, ゲームの ID) → 最後に言った時刻
    told: HashMap<(String, String), u64>,
    started: bool,
}

impl Tracker {
    pub fn new(cfg: SteamConfig) -> Self {
        Tracker {
            cfg,
            playing: HashMap::new(),
            told: HashMap::new(),
            started: false,
        }
    }

    /// 1 回分の様子を受け取り、新しく遊び始めた人の知らせを返す。1 回目は覚えるだけ。
    pub fn update(&mut self, t: u64, players: &[Player]) -> Vec<Notice> {
        self.update_with(t, players, |_, name| name.to_string())
    }

    /// `update` と同じ。ゲームの呼び名を `game_name(ゲームの ID, API の英語名)` で決める（日本語名に引き直す用）。
    pub fn update_with(
        &mut self,
        t: u64,
        players: &[Player],
        mut game_name: impl FnMut(&str, &str) -> String,
    ) -> Vec<Notice> {
        let first = !self.started;
        self.started = true;
        let cooldown = self.cfg.cooldown_minutes * 60;
        let mut out = Vec::new();
        for p in players {
            let before = if p.gameid.is_empty() {
                self.playing.remove(&p.steamid)
            } else {
                self.playing.insert(p.steamid.clone(), p.gameid.clone())
            };
            if first || p.gameid.is_empty() || before.as_deref() == Some(p.gameid.as_str()) {
                continue;
            }
            if self.ignored(p) {
                continue;
            }
            let key = (p.steamid.clone(), p.gameid.clone());
            if self
                .told
                .get(&key)
                .is_some_and(|&at| t.saturating_sub(at) < cooldown)
            {
                continue;
            }
            self.told.insert(key, t);
            out.push(Notice {
                app: "Steam".into(),
                kind: Kind::Playing {
                    game: speakable(&game_name(&p.gameid, &p.gameextrainfo), 40),
                    appid: p.gameid.clone(),
                },
                sender: self.call_name(p),
                body: String::new(),
                full_body: String::new(),
                urls: Vec::new(),
            });
        }
        // 古い記録は捨てる
        self.told
            .retain(|_, at| t.saturating_sub(*at) < cooldown.max(1));
        out
    }

    fn ignored(&self, p: &Player) -> bool {
        self.cfg
            .ignore
            .iter()
            .any(|w| w == &p.steamid || w == &p.personaname)
    }

    fn call_name(&self, p: &Player) -> String {
        let name = self
            .cfg
            .names
            .get(&p.steamid)
            .or_else(|| self.cfg.names.get(&p.personaname))
            .cloned()
            .unwrap_or_else(|| p.personaname.clone());
        let s = speakable(&name, 30);
        if s.is_empty() {
            "フレンド".into()
        } else {
            s
        }
    }
}

/// Steam ストアの appdetails の返事から、ゲームの名前を取り出す。
/// `Ok(Some)` 名前あり、`Ok(None)` ストアに無い（非公開・地域外など）、`Err` 返事の形が違う。
pub fn parse_store_name(json: &str, appid: &str) -> Result<Option<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("ストアの返事を読めません: {e}"))?;
    let app = v.get(appid).ok_or("ストアの返事にゲームがありません")?;
    if app.get("success").and_then(|s| s.as_bool()) != Some(true) {
        return Ok(None);
    }
    Ok(app
        .get("data")
        .and_then(|d| d.get("name"))
        .and_then(|n| n.as_str())
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty()))
}

/// ストアで引けるゲームの ID か（Steam 以外のゲームを足したものは 64 ビットの大きな ID になる）
pub fn is_store_app(gameid: &str) -> bool {
    !gameid.is_empty()
        && gameid.chars().all(|c| c.is_ascii_digit())
        && gameid.parse::<u32>().is_ok()
}

// ── 自分の SteamID を探す ──

/// Steam の入っている場所（レジストリの SteamPath、無ければ既定の場所）。
#[cfg(windows)]
pub fn steam_dir() -> PathBuf {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Valve\Steam");
    let name = wide("SteamPath");
    let mut buf = vec![0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: 決まった大きさのバッファに文字列の値を読む。
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut size,
        )
    };
    if r == 0 {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let p = String::from_utf16_lossy(&buf[..end]);
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(r"C:\Program Files (x86)\Steam")
}

/// 使う SteamID64 と、どこで知ったか。
#[cfg(windows)]
pub fn my_steam_id(cfg: &SteamConfig) -> Result<(String, &'static str), String> {
    let id = cfg.steam_id.trim();
    if !id.is_empty() {
        return if is_steam_id(id) {
            Ok((id.to_string(), "設定"))
        } else {
            Err("設定の steam_id が SteamID64（7656 で始まる 17 桁）の形ではありません".into())
        };
    }
    let path = steam_dir().join(r"config\loginusers.vdf");
    let text = std::fs::read_to_string(&path).map_err(|_| {
        format!(
            "{} が読めません（設定の steam_id に自分の SteamID64 を書いてください）",
            path.display()
        )
    })?;
    pick_login_user(&text)
        .map(|id| (id, "Steam のログイン情報"))
        .ok_or_else(|| {
            "Steam にログインした記録が見つかりません（設定の steam_id に自分の SteamID64 を書いてください）"
                .into()
        })
}

fn is_steam_id(s: &str) -> bool {
    s.len() == 17 && s.starts_with("7656") && s.chars().all(|c| c.is_ascii_digit())
}

/// loginusers.vdf から、いちばん最近ログインした人の SteamID64 を選ぶ
/// （MostRecent が 1 の人 → 無ければ Timestamp がいちばん新しい人）。
pub fn pick_login_user(text: &str) -> Option<String> {
    let root = vdf::parse(text);
    let users = root.iter().find(|(k, _)| k.eq_ignore_ascii_case("users"))?;
    let vdf::Value::Dict(users) = &users.1 else {
        return None;
    };
    let mut best: Option<(bool, u64, &str)> = None;
    for (id, v) in users {
        let vdf::Value::Dict(fields) = v else {
            continue;
        };
        if !is_steam_id(id) {
            continue;
        }
        let get = |name: &str| {
            fields.iter().find_map(|(k, v)| match v {
                vdf::Value::Str(s) if k.eq_ignore_ascii_case(name) => Some(s.as_str()),
                _ => None,
            })
        };
        let rank = (
            get("MostRecent") == Some("1"),
            get("Timestamp").and_then(|s| s.parse().ok()).unwrap_or(0),
            id.as_str(),
        );
        if best.is_none_or(|b| (rank.0, rank.1) > (b.0, b.1)) {
            best = Some(rank);
        }
    }
    best.map(|b| b.2.to_string())
}

/// Valve の KeyValues（.vdf / .acf）の小さな読み手。
mod vdf {
    #[derive(Debug)]
    pub enum Value {
        Str(String),
        Dict(Vec<(String, Value)>),
    }

    pub fn parse(text: &str) -> Vec<(String, Value)> {
        let tokens = tokenize(text);
        let mut i = 0;
        dict(&tokens, &mut i)
    }

    #[derive(Debug, PartialEq)]
    enum Tok {
        S(String),
        Open,
        Close,
    }

    fn tokenize(text: &str) -> Vec<Tok> {
        let mut out = Vec::new();
        let mut it = text.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '{' => out.push(Tok::Open),
                '}' => out.push(Tok::Close),
                '"' => {
                    let mut s = String::new();
                    while let Some(c) = it.next() {
                        match c {
                            '"' => break,
                            '\\' => {
                                if let Some(n) = it.next() {
                                    s.push(match n {
                                        'n' => '\n',
                                        't' => '\t',
                                        other => other,
                                    });
                                }
                            }
                            _ => s.push(c),
                        }
                    }
                    out.push(Tok::S(s));
                }
                '/' if it.peek() == Some(&'/') => {
                    for c in it.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn dict(t: &[Tok], i: &mut usize) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        while *i < t.len() {
            match &t[*i] {
                Tok::Close => {
                    *i += 1;
                    break;
                }
                Tok::Open => *i += 1, // 鍵のない { は読み飛ばす
                Tok::S(k) => {
                    let k = k.clone();
                    *i += 1;
                    match t.get(*i) {
                        Some(Tok::S(v)) => {
                            out.push((k, Value::Str(v.clone())));
                            *i += 1;
                        }
                        Some(Tok::Open) => {
                            *i += 1;
                            out.push((k, Value::Dict(dict(t, i))));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: &str, name: &str, game: &str, title: &str) -> Player {
        Player {
            steamid: id.into(),
            personaname: name.into(),
            gameid: game.into(),
            gameextrainfo: title.into(),
            ..Default::default()
        }
    }

    fn game_of(n: &Notice) -> &str {
        match &n.kind {
            Kind::Playing { game, .. } => game,
            _ => panic!("not playing"),
        }
    }

    #[test]
    fn first_poll_is_baseline() {
        let mut t = Tracker::new(SteamConfig::default());
        assert!(t.update(0, &[p("1", "たろう", "10", "Portal")]).is_empty());
        // 遊び続けているだけなら言わない
        assert!(t.update(60, &[p("1", "たろう", "10", "Portal")]).is_empty());
    }

    #[test]
    fn start_and_switch() {
        let mut t = Tracker::new(SteamConfig::default());
        t.update(
            0,
            &[p("1", "たろう", "", ""), p("2", "はなこ", "10", "Portal")],
        );
        let got = t.update(
            60,
            &[
                p("1", "たろう", "20", "ELDEN RING"),
                p("2", "はなこ", "10", "Portal"),
            ],
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].sender, "たろう");
        assert_eq!(got[0].app, "Steam");
        assert_eq!(game_of(&got[0]), "ELDEN RING");
        // 別のゲームに切り替えたら言う
        let got = t.update(
            120,
            &[
                p("1", "たろう", "20", "ELDEN RING"),
                p("2", "はなこ", "30", "Hades"),
            ],
        );
        assert_eq!(got.len(), 1);
        assert_eq!(game_of(&got[0]), "Hades");
    }

    #[test]
    fn cooldown_on_restart() {
        let cfg = SteamConfig {
            cooldown_minutes: 60,
            ..Default::default()
        };
        let mut t = Tracker::new(cfg);
        t.update(0, &[p("1", "たろう", "", "")]);
        assert_eq!(t.update(60, &[p("1", "たろう", "20", "X")]).len(), 1);
        // 一度やめて、すぐ始め直した → 言わない
        assert!(t.update(120, &[p("1", "たろう", "", "")]).is_empty());
        assert!(t.update(180, &[p("1", "たろう", "20", "X")]).is_empty());
        // 1 時間以上たってから始め直した → 言う
        t.update(240, &[p("1", "たろう", "", "")]);
        assert_eq!(t.update(60 + 3600, &[p("1", "たろう", "20", "X")]).len(), 1);
    }

    #[test]
    fn names_and_ignore() {
        let cfg = SteamConfig {
            names: BTreeMap::from([("76561190000000001".into(), "たろちゃん".into())]),
            ignore: vec!["うるさい人".into()],
            ..Default::default()
        };
        let mut t = Tracker::new(cfg);
        t.update(0, &[]);
        let got = t.update(
            60,
            &[
                p("76561190000000001", "Taro_X🎮", "1", "A"),
                p("76561190000000002", "うるさい人", "1", "A"),
            ],
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].sender, "たろちゃん");
    }

    #[test]
    fn parse_api() {
        let s = r#"{"response":{"players":[{"steamid":"7656","personaname":"たろう","personastate":1,"gameid":"570","gameextrainfo":"Dota 2"},{"steamid":"7657","personaname":"はなこ","personastate":0}]}}"#;
        let v = parse_summaries(s).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].gameextrainfo, "Dota 2");
        assert!(v[1].gameid.is_empty());
        let f = r#"{"friendslist":{"friends":[{"steamid":"1","relationship":"friend","friend_since":0},{"steamid":"2","relationship":"friend","friend_since":0}]}}"#;
        assert_eq!(parse_friends(f).unwrap(), vec!["1", "2"]);
    }

    #[test]
    fn store_name() {
        let s = r#"{"4704690":{"success":true,"data":{"type":"game","name":"ほしぞらクエスト","steam_appid":4704690}}}"#;
        assert_eq!(
            parse_store_name(s, "4704690").unwrap().as_deref(),
            Some("ほしぞらクエスト")
        );
        assert_eq!(
            parse_store_name(r#"{"1":{"success":false}}"#, "1").unwrap(),
            None
        );
        assert!(parse_store_name("[]", "1").is_err());
        assert!(is_store_app("570"));
        assert!(!is_store_app("13563483837419036672"));
        assert!(!is_store_app(""));
        // 呼び名を差し替えられる
        let mut t = Tracker::new(SteamConfig::default());
        t.update(0, &[]);
        let got = t.update_with(60, &[p("1", "たろう", "570", "Dota 2")], |id, en| {
            assert_eq!((id, en), ("570", "Dota 2"));
            "ドータ".into()
        });
        assert_eq!(game_of(&got[0]), "ドータ");
    }

    #[test]
    fn login_users() {
        let text = r#"
"users"
{
	"76561190000000001"
	{
		"AccountName"		"old"
		"MostRecent"		"0"
		"Timestamp"		"1700000000"
	}
	"76561190000000002"
	{
		"AccountName"		"new"
		"PersonaName"		"x \"y\""
		"Timestamp"		"1800000000"
	}
}
"#;
        assert_eq!(pick_login_user(text).as_deref(), Some("76561190000000002"));
        let recent = text.replace(r#""MostRecent"		"0""#, r#""MostRecent"		"1""#);
        assert_eq!(
            pick_login_user(&recent).as_deref(),
            Some("76561190000000001")
        );
        assert_eq!(pick_login_user("\"users\" { }"), None);
    }
}
