//! 語録の辞書（ネットミーム・ゲームの内輪の言葉の意味）の `/imi` コマンド。
//! 中身はサーバーにだけある（クライアントは写しを持たない）。

use crate::protocol::SlangEntry;

/// 語の長さの上限（サーバーと同じ）
const TEXT_MAX: usize = 40;
/// 意味の長さの上限（サーバーと同じ）
const MEANING_MAX: usize = 200;

/// `/imi` でする操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// 一覧（`word` があれば、その語を含むものだけ）
    List(Option<String>),
    /// 教える（上書き）
    Set { text: String, meaning: String },
    /// 消す
    Forget(String),
}

pub const USAGE: &str = "使い方: /imi 言葉 意味（教える）、/imi 言葉（その言葉を探す）、/imi（一覧）、/imi forget 言葉（消す）\n\
     空白を含む言葉は「」でくくります（例: /imi 「〇〇 構文」 ○○の言い回しをまねたネタ）";

/// `/imi` の引数を読む。
pub fn parse(arg: &str) -> Result<Op, String> {
    let arg = arg.trim();
    if arg.is_empty() {
        return Ok(Op::List(None));
    }
    if let Some(rest) = arg
        .strip_prefix("forget ")
        .or_else(|| arg.strip_prefix("delete "))
        .or_else(|| arg.strip_prefix("消す "))
    {
        let (text, _) = split_word(rest.trim());
        return check_text(&text).map(|_| Op::Forget(text));
    }
    let (text, rest) = split_word(arg);
    check_text(&text)?;
    let meaning = rest.trim().to_string();
    if meaning.is_empty() {
        return Ok(Op::List(Some(text)));
    }
    if meaning.chars().count() > MEANING_MAX {
        return Err(format!("意味は {MEANING_MAX} 字までです"));
    }
    Ok(Op::Set { text, meaning })
}

/// 先頭の語（「」でくくれば空白を含められる）と残り。
fn split_word(s: &str) -> (String, &str) {
    if let Some(inner) = s.strip_prefix('「')
        && let Some(end) = inner.find('」')
    {
        return (
            inner[..end].trim().to_string(),
            &inner[end + '」'.len_utf8()..],
        );
    }
    match s.split_once(char::is_whitespace) {
        Some((w, rest)) => (w.to_string(), rest),
        None => (s.to_string(), ""),
    }
}

fn check_text(text: &str) -> Result<(), String> {
    let n = text.chars().count();
    if n == 0 {
        return Err(USAGE.into());
    }
    if n > TEXT_MAX {
        return Err(format!("言葉は {TEXT_MAX} 字までです"));
    }
    Ok(())
}

/// 語をそろえる（全角・半角、大文字・小文字、空白の違いを同じとみなす。サーバーと同じ）。
pub fn key(text: &str) -> String {
    crate::voice::halfwidth(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// 一覧を文にする（`filter` があれば、その語を含むものだけ）。
pub fn format_list(items: &[SlangEntry], filter: Option<&str>) -> String {
    let f = filter.map(key);
    let shown: Vec<&SlangEntry> = items
        .iter()
        .filter(|i| f.as_deref().is_none_or(|f| key(&i.text).contains(f)))
        .collect();
    if shown.is_empty() {
        return match filter {
            Some(w) => format!("「{w}」はまだ語録にありません。/imi {w} 意味 で教えられます"),
            None => {
                "語録はまだ空です。/imi 言葉 意味 で、ネットミームや内輪の言葉の意味を教えられます"
                    .into()
            }
        };
    }
    let mut out = format!("■ 語録（{} 語）", shown.len());
    for i in shown {
        let by = if i.source == "search" {
            "（AI が調べた）"
        } else {
            ""
        };
        out.push_str(&format!("\n・{}: {}{by}", i.text, i.meaning));
    }
    out.push_str("\n直すときは /imi 言葉 意味、消すときは /imi forget 言葉");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_imi() {
        assert_eq!(parse(""), Ok(Op::List(None)));
        assert_eq!(parse("草"), Ok(Op::List(Some("草".into()))));
        assert_eq!(
            parse("わこつ 配信の始まりの あいさつ"),
            Ok(Op::Set {
                text: "わこつ".into(),
                meaning: "配信の始まりの あいさつ".into()
            })
        );
        assert_eq!(
            parse("「〇〇 構文」 言い回しをまねたネタ"),
            Ok(Op::Set {
                text: "〇〇 構文".into(),
                meaning: "言い回しをまねたネタ".into()
            })
        );
        assert_eq!(parse("forget わこつ"), Ok(Op::Forget("わこつ".into())));
        assert_eq!(
            parse("forget 「〇〇 構文」"),
            Ok(Op::Forget("〇〇 構文".into()))
        );
        assert!(parse(&"あ".repeat(41)).is_err());
        assert!(parse(&format!("草 {}", "あ".repeat(201))).is_err());
    }

    #[test]
    fn list_text() {
        let items = vec![
            SlangEntry {
                text: "ＷＡＫＯ".into(),
                meaning: "あいさつ".into(),
                source: "user".into(),
            },
            SlangEntry {
                text: "草".into(),
                meaning: "笑い".into(),
                source: "search".into(),
            },
        ];
        let all = format_list(&items, None);
        assert!(all.contains("2 語") && all.contains("・草: 笑い（AI が調べた）"));
        assert!(format_list(&items, Some("wako")).contains("ＷＡＫＯ"));
        assert!(format_list(&items, Some("なし")).contains("まだ語録にありません"));
        assert!(format_list(&[], None).contains("空です"));
    }
}
