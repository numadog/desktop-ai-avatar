//! 友達のメモと、記録から自動で作る記憶の項目の操作。
//!
//! 画面は会話の履歴（文字で見るもの）。コマンド:
//! - `/friends`                 覚えている友達の一覧（番号つき）
//! - `/friends forget 番号|名前` その人のメモを消す（消したあとの出来事からはまた覚える）
//! - `/friends ignore 名前`     その人を覚えない（記録からも消える）。`unignore` で外す
//! - `/friends on` / `off`      友達のことを覚える・覚えない
//! - `/friends clear`           全部消す（確かめてから）
//! - `/memory stop rhythm|games` / `/memory resume rhythm|games` 自動の項目を止める・戻す
//! - `/memory forget 番号`      一覧の番号の項目（あなたについて覚えていること）を消す
//! - `/memory clear`            会話から覚えたことを全部消す（確かめてから）
//!
//! 友達の名前・話題はログに出さない（件数だけ）。

use crate::protocol::{AutoItem, Friend};

/// 友達のメモ・自動の項目への操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    List,
    /// 番号（直前の一覧の）か名前
    Forget(String),
    Exclude {
        name: String,
        on: bool,
    },
    Enable(bool),
    Clear,
    /// 自動の項目（`kind` は rhythm / games）を止める・戻す
    Auto {
        kind: &'static str,
        on: bool,
    },
    /// 会話から覚えた項目を消す（番号。頼むときに id に置き換える）
    MemoryForget(String),
    MemoryClear,
}

const FRIENDS_USAGE: &str = "使い方: /friends（一覧）、/friends forget 番号か名前（メモを消す）、\
/friends ignore 名前（覚えない）、/friends unignore 名前、/friends on・off、/friends clear（全部消す）";

const MEMORY_USAGE: &str = "使い方: /memory（一覧）、/memory forget 番号（1 つ消す）、/memory clear（会話から覚えたことを全部消す）、\
/memory stop rhythm・games（自動の項目を止める）、/memory resume rhythm・games（戻す）";

/// `/friends …` の中身を読む。
pub fn parse_friends(arg: &str) -> Result<Op, String> {
    let arg = arg.trim();
    let (sub, rest) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
    let rest = rest.trim();
    let need = |what: &str| -> Result<String, String> {
        if rest.is_empty() {
            Err(format!("{what}を書いてください。{FRIENDS_USAGE}"))
        } else {
            Ok(rest.to_string())
        }
    };
    match sub {
        "" | "list" => Ok(Op::List),
        "forget" | "delete" | "del" => Ok(Op::Forget(need("番号か名前")?)),
        "ignore" => Ok(Op::Exclude {
            name: need("名前")?,
            on: true,
        }),
        "unignore" => Ok(Op::Exclude {
            name: need("名前")?,
            on: false,
        }),
        "on" => Ok(Op::Enable(true)),
        "off" => Ok(Op::Enable(false)),
        "clear" => Ok(Op::Clear),
        _ => Err(FRIENDS_USAGE.to_string()),
    }
}

/// `/memory …` の中身を読む（何もなければ None＝一覧）。
pub fn parse_memory(arg: &str) -> Result<Option<Op>, String> {
    let arg = arg.trim();
    if arg.is_empty() {
        return Ok(None);
    }
    let (sub, rest) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
    let on = match sub {
        "forget" | "delete" | "del" if rest.trim().parse::<usize>().is_ok() => {
            return Ok(Some(Op::MemoryForget(rest.trim().to_string())));
        }
        "clear" => return Ok(Some(Op::MemoryClear)),
        "stop" | "off" => false,
        "resume" | "on" => true,
        _ => return Err(MEMORY_USAGE.to_string()),
    };
    let kind = match rest.trim() {
        "rhythm" | "a-rhythm" | "生活リズム" => "rhythm",
        "games" | "a-games" | "ゲーム" => "games",
        _ => return Err(MEMORY_USAGE.to_string()),
    };
    Ok(Some(Op::Auto { kind, on }))
}

/// 名前の決まり（大文字・小文字と空白の違いは同じ人。サーバーと同じ）。
fn key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `forget` の対象を、直前の一覧から探す（番号か名前）。
pub fn resolve<'a>(target: &str, list: &'a [Friend]) -> Option<&'a Friend> {
    let t = target.trim();
    if let Ok(n) = t.parse::<usize>() {
        return n.checked_sub(1).and_then(|i| list.get(i));
    }
    let k = key(t);
    list.iter().find(|f| key(&f.name) == k)
}

/// 日付（YYYY-MM-DD）を「12/8」に。形が違えばそのまま。
fn short_date(d: &str) -> String {
    let parts: Vec<&str> = d.split('-').collect();
    match parts.as_slice() {
        [_, m, day] => match (m.parse::<u32>(), day.parse::<u32>()) {
            (Ok(m), Ok(day)) => format!("{m}/{day}"),
            _ => d.to_string(),
        },
        _ => d.to_string(),
    }
}

/// 友達のメモの一覧を読みやすく。
pub fn format_list(enabled: bool, items: &[Friend], excluded: &[String]) -> String {
    let mut s = format!(
        "■ 覚えている友達（{} 人。友達のことを覚える: {}）\n",
        items.len(),
        if enabled { "オン" } else { "オフ" }
    );
    if items.is_empty() {
        s.push_str(if enabled {
            "（まだいません。DM・グループの通知や、Steam のフレンドが遊び始めると覚えます）\n"
        } else {
            "（/friends on にすると、DM・グループの通知や、Steam のフレンドが遊び始めたことから覚えます）\n"
        });
    }
    for (i, f) in items.iter().enumerate() {
        let apps = if f.apps.is_empty() {
            String::new()
        } else {
            format!("（{}）", f.apps.join("・"))
        };
        let mut head = format!("{}. {}{apps}", i + 1, f.name);
        if !f.contact.is_empty() {
            head.push_str(&format!(" {}", f.contact));
        }
        if !f.last_contact.is_empty() {
            head.push_str(&format!("・最後 {}", short_date(&f.last_contact)));
        }
        s.push_str(&head);
        s.push('\n');
        if !f.games.is_empty() {
            let g: Vec<String> = f
                .games
                .iter()
                .map(|g| format!("{}（{} 回）", g.game, g.times))
                .collect();
            s.push_str(&format!("   よく遊ぶ: {}\n", g.join("、")));
        }
        if !f.topics.is_empty() {
            let t: Vec<String> = f
                .topics
                .iter()
                .map(|t| format!("{}（{}）", t.topic, short_date(&t.date)))
                .collect();
            s.push_str(&format!("   最近の話題: {}\n", t.join("、")));
        }
        if !f.impression.is_empty() {
            s.push_str(&format!("   印象: {}\n", f.impression));
        }
    }
    if !excluded.is_empty() {
        s.push_str(&format!("■ 覚えない人: {}\n", excluded.join("、")));
    }
    s.push_str(FRIENDS_USAGE);
    s
}

/// 記録から自動で作る項目を、記憶の一覧の終わりに足す文。
pub fn format_auto(auto: &[AutoItem]) -> String {
    if auto.is_empty() {
        return String::new();
    }
    let mut s = String::from("■ 記録から自動で覚えていること\n");
    for a in auto {
        let kind = a.id.trim_start_matches("a-");
        let label = match kind {
            "rhythm" => "生活リズム",
            "games" => "最近のゲーム",
            _ => kind,
        };
        match (a.on, a.text.is_empty()) {
            (false, _) => s.push_str(&format!(
                "・{label}: 止めています（戻す: /memory resume {kind}）\n"
            )),
            (true, true) => s.push_str(&format!("・{label}: （記録がたまったら作ります）\n")),
            (true, false) => s.push_str(&format!("・{}（止める: /memory stop {kind}）\n", a.text)),
        }
    }
    s.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{FriendGame, FriendTopic};

    fn taro() -> Friend {
        Friend {
            id: "p12".into(),
            name: "Taro  Yamada".into(),
            apps: vec!["Discord".into(), "Steam".into()],
            contact: "週に数回".into(),
            contacts_30d: 11,
            last_contact: "2026-12-08".into(),
            games: vec![FriendGame {
                game: "ほしぞらクエスト".into(),
                times: 6,
                last: "2026-12-08".into(),
            }],
            topics: vec![FriendTopic {
                topic: "新作ゲームの発売日".into(),
                date: "2026-12-08".into(),
            }],
            impression: "新作にいつも一番乗りの人".into(),
        }
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_friends(""), Ok(Op::List));
        assert_eq!(parse_friends("forget 2"), Ok(Op::Forget("2".into())));
        assert_eq!(
            parse_friends("ignore  はなこ さん"),
            Ok(Op::Exclude {
                name: "はなこ さん".into(),
                on: true
            })
        );
        assert_eq!(parse_friends("off"), Ok(Op::Enable(false)));
        assert!(parse_friends("forget").is_err());
        assert!(parse_friends("what").is_err());
        assert_eq!(parse_memory(""), Ok(None));
        assert_eq!(
            parse_memory("stop rhythm"),
            Ok(Some(Op::Auto {
                kind: "rhythm",
                on: false
            }))
        );
        assert_eq!(
            parse_memory("resume ゲーム"),
            Ok(Some(Op::Auto {
                kind: "games",
                on: true
            }))
        );
        assert!(parse_memory("stop all").is_err());
        assert_eq!(
            parse_memory("forget 2"),
            Ok(Some(Op::MemoryForget("2".into())))
        );
        assert!(parse_memory("forget 猫").is_err());
        assert_eq!(parse_memory("clear"), Ok(Some(Op::MemoryClear)));
    }

    #[test]
    fn resolves_by_number_or_name() {
        let list = vec![taro()];
        assert_eq!(resolve("1", &list).map(|f| f.id.as_str()), Some("p12"));
        assert!(resolve("0", &list).is_none());
        assert!(resolve("2", &list).is_none());
        assert_eq!(
            resolve("taro yamada", &list).map(|f| f.id.as_str()),
            Some("p12")
        );
        assert!(resolve("はなこ", &list).is_none());
    }

    #[test]
    fn formats_the_list() {
        let s = format_list(true, &[taro()], &["はなこ".into()]);
        assert!(
            s.contains("1. Taro  Yamada（Discord・Steam） 週に数回・最後 12/8"),
            "{s}"
        );
        assert!(s.contains("よく遊ぶ: ほしぞらクエスト（6 回）"));
        assert!(s.contains("最近の話題: 新作ゲームの発売日（12/8）"));
        assert!(s.contains("■ 覚えない人: はなこ"));
        let empty = format_list(false, &[], &[]);
        assert!(empty.contains("0 人。友達のことを覚える: オフ"));
        let auto = format_auto(&[
            AutoItem {
                id: "a-rhythm".into(),
                text: "平日は 20〜25 時".into(),
                on: true,
            },
            AutoItem {
                id: "a-games".into(),
                text: String::new(),
                on: false,
            },
        ]);
        assert!(auto.contains("平日は 20〜25 時（止める: /memory stop rhythm）"));
        assert!(auto.contains("最近のゲーム: 止めています（戻す: /memory resume games）"));
        assert!(format_auto(&[]).is_empty());
    }
}
