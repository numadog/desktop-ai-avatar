//! Windows の通知を拾って、キャラが読み上げる形にする。
//!
//! Windows は届いたトースト通知を `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`（SQLite）に
//! 置いている。これを読み取り専用で 2 秒ごとに見て、新しく届いたものを拾う（`wpn`）。
//! 公式の API（UserNotificationListener）はアプリにパッケージの身元が要るので使わない。
//!
//! Discord の通知の形（2026-12-06 実機で確認）:
//! - 1 行目: 送った人。サーバーのチャンネルなら `送った人 (#チャンネル, サーバー)`、グループ DM なら `送った人 (グループ名)`
//! - 2 行目: 本文

#[cfg(windows)]
pub mod wpn;

use std::collections::BTreeMap;

use serde::Deserialize;

/// 通知の設定（`[notify]`）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    pub enabled: bool,
    /// 本文も読み上げる（false なら「○○さんからメッセージだよ」だけ）
    pub read_body: bool,
    /// 本文を読む長さの上限（字）。超えたら「続きは画面で」
    pub max_body_chars: usize,
    /// 読み上げるアプリ（通知の送り主の ID の一部 → 呼び名）。ID は `desktop-ai-avatar-cli --notice-apps` で分かる
    pub apps: BTreeMap<String, String>,
    /// 中身がお知らせそのものの送り主（通話の参加を知らせる Bot など）。本文をそのまま知らせとして読む
    pub announcers: Vec<String>,
    /// 一度にこれ以上届いたら、1 件ずつ読まずにまとめて言う
    pub summarize_at: usize,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        NotifyConfig {
            enabled: false,
            read_body: true,
            max_body_chars: 80,
            // Claude（デスクトップアプリ）: 作業が終わった・返事を待っている知らせ。見出しがセッション名、本文が中身
            apps: BTreeMap::from([
                ("Discord".to_string(), "Discord".to_string()),
                ("Claude".to_string(), "クロード".to_string()),
            ]),
            announcers: vec!["VC Notice".to_string()],
            summarize_at: 4,
        }
    }
}

/// 拾った通知 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// アプリの呼び名（Discord など）
    pub app: String,
    pub kind: Kind,
    /// 送った人（分からなければ空）
    pub sender: String,
    /// 本文（読み上げ向けに整えたもの）
    pub body: String,
    /// 本文そのまま（AI サーバーにコメントを頼むとき用。4000 字まで。読み上げには使わない）
    pub full_body: String,
    /// 本文の中の http/https の URL（3 件まで）
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// 自分あての DM
    Direct,
    /// グループ DM
    Group { name: String },
    /// サーバーのチャンネル
    Channel { channel: String, server: String },
    /// 通話の参加などのお知らせ（announcers の送り主）
    Announce,
    /// Discord 以外のアプリ（1 行目を見出し、残りを本文として読む）。
    /// `needs_reply` はユーザーの返事を待っている知らせ（いまは Claude のアプリだけ見分ける）
    Other { title: String, needs_reply: bool },
    /// Steam のフレンドがゲームを始めた（`sender` がフレンド。`game` は空のこともある。`appid` は Steam のゲームの ID）
    Playing { game: String, appid: String },
}

/// 通知の送り主の ID（例 `com.squirrel.Discord.Discord`）から、読み上げるアプリの呼び名を引く。
pub fn app_name(cfg: &NotifyConfig, primary_id: &str) -> Option<String> {
    let id = primary_id.to_lowercase();
    cfg.apps
        .iter()
        .find(|(k, _)| id.contains(&k.to_lowercase()))
        .map(|(_, v)| v.clone())
}

/// Claude のデスクトップアプリの通知が、ユーザーの返事を待っているものか。
///
/// - 通知のタグ `ask-question-…`: 選択肢の質問で止まっている（かならず返事が要る）
/// - タグ `idle-…`: セッションが手を止めた。本文はそのセッションの最後の問いかけのことが多いので、問いかけの形のときだけ
///
/// 2026-12-06 に実物の通知 14 件で確かめた形。
pub fn claude_needs_reply(tag: &str, body: &str) -> bool {
    if tag.starts_with("ask-") || tag.contains("permission") {
        return true;
    }
    const ASKING: &[&str] = &[
        "回答",
        "返答",
        "返事",
        "教えて",
        "ください",
        "ますか",
        "ですか",
        "てよいか",
        "ていいか",
        "needs your",
        "your pick",
    ];
    let b = body.trim();
    b.ends_with('？') || b.ends_with('?') || ASKING.iter().any(|w| b.contains(w))
}

/// Claude のデスクトップアプリの通知か（送り主の ID から）。
pub fn is_claude(primary_id: &str) -> bool {
    primary_id.to_lowercase().contains("claude")
}

/// トースト通知の XML から `<text>` の中身を順に取り出す。
pub fn toast_texts(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<text") {
        rest = &rest[i + 5..];
        // `<textBox` などの別のタグは飛ばす
        if !rest.starts_with('>') && !rest.starts_with(' ') && !rest.starts_with('/') {
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        if rest[..gt].ends_with('/') {
            rest = &rest[gt + 1..];
            continue; // <text/>
        }
        let body = &rest[gt + 1..];
        let Some(end) = body.find("</text>") else {
            break;
        };
        let t = unescape(&body[..end]);
        if !t.trim().is_empty() {
            out.push(t.trim().to_string());
        }
        rest = &body[end..];
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // 文字の途中で切らないよう、バイトで探す（`;` は 1 バイトなので、見つかった位置では切れる）
        let Some(semi) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..semi];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16)
                .ok()
                .and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 通知 1 件を、アプリの呼び名と `<text>` の並びから組み立てる。
pub fn build(cfg: &NotifyConfig, app: &str, texts: &[String]) -> Option<Notice> {
    let title = texts.first()?.clone();
    let rest = texts[1..].join("。");
    if app != "Discord" {
        return Some(Notice {
            app: app.to_string(),
            kind: Kind::Other {
                title: speakable(&title, 40),
                // 通知のタグを見て、読む側（wpn::Watcher::poll）が付ける
                needs_reply: false,
            },
            sender: String::new(),
            body: speakable(&rest, cfg.max_body_chars),
            full_body: clip(&rest, FULL_BODY_MAX),
            urls: extract_urls(&rest),
        });
    }
    let (sender, place) = split_title(&title);
    let kind = if cfg
        .announcers
        .iter()
        .any(|a| sender.to_lowercase().contains(&a.to_lowercase()))
    {
        Kind::Announce
    } else {
        match place {
            None => Kind::Direct,
            Some(p) => match p.split_once(", ") {
                Some((ch, server)) if ch.contains('#') => Kind::Channel {
                    channel: speakable(
                        ch.trim_start_matches(|c| c != '#').trim_start_matches('#'),
                        30,
                    ),
                    server: speakable(server, 30),
                },
                _ => Kind::Group {
                    name: speakable(&p, 30),
                },
            },
        }
    };
    Some(Notice {
        app: app.to_string(),
        kind,
        sender: speakable(&sender, 30),
        body: speakable(&rest, cfg.max_body_chars),
        full_body: clip(&rest, FULL_BODY_MAX),
        urls: extract_urls(&rest),
    })
}

/// AI サーバーに渡す本文の上限（gateway の text_chars と同じ）
const FULL_BODY_MAX: usize = 4000;

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 本文から http/https の URL を抜き出す（最大 3 件。後ろに付いた句読点・かっこは外す）。
pub fn extract_urls(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in s.split(|c: char| c.is_whitespace() || "<>「」『』（）\"".contains(c)) {
        let Some(i) = w.find("http://").or_else(|| w.find("https://")) else {
            continue;
        };
        // URL は ASCII だけ。日本語の句読点などが続いたらそこで切る
        let end = w[i..]
            .find(|c: char| !c.is_ascii_graphic())
            .map_or(w.len(), |e| i + e);
        let u = w[i..end].trim_end_matches(|c: char| "。、，．,.!?！？)）]】'".contains(c));
        if u.len() > "https://".len() && !out.iter().any(|x| x == u) {
            out.push(u.to_string());
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// `送った人 (場所)` を分ける。場所の中にかっこがあってもよいよう、最後の `)` までを場所とする。
fn split_title(t: &str) -> (String, Option<String>) {
    if let Some(open) = t.find(" (")
        && t.ends_with(')')
    {
        let sender = t[..open].trim().to_string();
        let place = t[open + 2..t.len() - 1].trim().to_string();
        return (sender, Some(place));
    }
    (t.trim().to_string(), None)
}

/// 読み上げ・吹き出し向けに整える: URL は「リンク」、絵文字や記号は落とし、長ければ切る。
pub fn speakable(s: &str, max: usize) -> String {
    let mut words: Vec<String> = Vec::new();
    for w in s.split_whitespace() {
        if w.starts_with("http://") || w.starts_with("https://") {
            words.push("リンク".into());
        } else if w.starts_with('<') && w.ends_with('>') {
            continue; // Discord のカスタム絵文字 <:name:id>
        } else {
            words.push(w.to_string());
        }
    }
    let joined = words.join(" ");
    let cleaned: String = joined
        .chars()
        .filter(|c| {
            c.is_alphanumeric()
                || c.is_whitespace()
                || "、。，．・ー〜～!?！？「」『』（）()ー-_.,:'\"%&+=/#@".contains(*c)
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() > max {
        let mut t: String = cleaned.chars().take(max).collect();
        t.push('…');
        t
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn urls_and_full_body() {
        assert_eq!(
            extract_urls(
                "見て https://example.com/a?b=1 と「https://x.jp/y」。http://z.net/、https://example.com/a?b=1 https://4.th"
            ),
            vec![
                "https://example.com/a?b=1",
                "https://x.jp/y",
                "http://z.net/"
            ]
        );
        assert!(extract_urls("リンクなし https:// だけ").is_empty());
        let cfg = NotifyConfig::default();
        let n = build(
            &cfg,
            "Discord",
            &["たろう".into(), "これ https://example.com/p".into()],
        )
        .unwrap();
        assert_eq!(n.body, "これ リンク");
        assert_eq!(n.full_body, "これ https://example.com/p");
        assert_eq!(n.urls, vec!["https://example.com/p"]);
    }

    #[test]
    fn unescape_does_not_cut_characters() {
        assert_eq!(unescape("ロミオ&amp;ジュリエット"), "ロミオ&ジュリエット");
        assert_eq!(unescape("a &lt;あああああ"), "a <あああああ");
        assert_eq!(unescape("a&あああああ;"), "a&あああああ;");
        assert_eq!(unescape("&"), "&");
    }

    #[test]
    fn toast_xml() {
        let xml = r#"<toast><visual><binding template="ToastGeneric"><text>たろう (#雑談, テストの家)</text><text>今夜 &amp; 明日&#x21;</text><image src="x"/></binding></visual><audio silent="true"/></toast>"#;
        assert_eq!(
            toast_texts(xml),
            vec![
                "たろう (#雑談, テストの家)".to_string(),
                "今夜 & 明日!".to_string()
            ]
        );
        assert_eq!(
            toast_texts("<toast><text/><text>a</text></toast>"),
            vec!["a"]
        );
    }

    #[test]
    fn discord_kinds() {
        let c = NotifyConfig::default();
        let n = build(&c, "Discord", &texts(&["たろう", "やあ"])).unwrap();
        assert_eq!(n.kind, Kind::Direct);
        assert_eq!(n.sender, "たろう");
        let n = build(
            &c,
            "Discord",
            &texts(&["たろう (🎮#ゲーム, サーバー(仮)!)", "今からやる？"]),
        )
        .unwrap();
        assert_eq!(
            n.kind,
            Kind::Channel {
                channel: "ゲーム".into(),
                server: "サーバー(仮)!".into()
            }
        );
        let n = build(&c, "Discord", &texts(&["たろう (いつもの3人)", "おつ"])).unwrap();
        assert_eq!(
            n.kind,
            Kind::Group {
                name: "いつもの3人".into()
            }
        );
        let n = build(
            &c,
            "Discord",
            &texts(&[
                "VC Notice (#通知, テストの家)",
                "はなこ が 雑談 に参加しました",
            ]),
        )
        .unwrap();
        assert_eq!(n.kind, Kind::Announce);
        assert_eq!(n.body, "はなこ が 雑談 に参加しました");
        // 埋め込みだけの Bot: 本文の行が無く、名前が向きの制御文字（U+2068・U+2069）で囲まれて届く
        let n = build(
            &c,
            "Discord",
            &texts(&[
                "\u{2068}VC Notice\u{2069} (\u{2068}#通知\u{2069}, \u{2068}テストの家\u{2069})",
            ]),
        )
        .unwrap();
        assert_eq!(n.kind, Kind::Announce);
        assert_eq!(n.sender, "VC Notice");
        assert_eq!(n.body, "");
    }

    #[test]
    fn speech_cleanup() {
        assert_eq!(
            speakable("見て https://example.com/a 😀 <:pog:123> すごい", 80),
            "見て リンク すごい"
        );
        assert_eq!(speakable("あいうえおかきくけこ", 5), "あいうえお…");
    }

    #[test]
    fn app_lookup() {
        let c = NotifyConfig::default();
        assert_eq!(
            app_name(&c, "com.squirrel.Discord.Discord").as_deref(),
            Some("Discord")
        );
        // Claude のデスクトップアプリ（MSIX 版の ID）。呼び名はカタカナ（英字のままだと読み上げが怪しい）
        assert_eq!(
            app_name(&c, "Claude_pzs8sxrjxfjjc!Claude").as_deref(),
            Some("クロード")
        );
        assert_eq!(app_name(&c, "Windows.Defender.SecurityCenter"), None);
    }

    #[test]
    fn claude_reply_needed() {
        assert!(is_claude("Claude_pzs8sxrjxfjjc!Claude"));
        assert!(!is_claude("com.squirrel.Discord.Discord"));
        // 選択肢の質問で止まっている → 本文によらず返事が要る
        assert!(claude_needs_reply(
            "ask-question-5d5fab5b",
            "どちらにしますか（下の選択肢）"
        ));
        // 手を止めた知らせ: 問いかけの形のときだけ（実物の通知の本文の形）
        assert!(claude_needs_reply(
            "idle-local_x",
            "両方の repo を push してよいか（そのセッションを開いて返答）"
        ));
        assert!(claude_needs_reply(
            "idle-local_x",
            "PR #8 merged; OSS code-signing route needs your pick"
        ));
        assert!(claude_needs_reply("idle-local_x", "名前は何にしますか？"));
        assert!(!claude_needs_reply(
            "idle-local_x",
            "テストが通り、PR を作りました"
        ));
        assert!(!claude_needs_reply("", "ビルドが終わりました"));
    }
}
