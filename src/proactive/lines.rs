//! 自分から話すときの台本（決まり文句）。文はキャラごとのパックの lines.toml にあり、ここは組み立てるだけ。
//!
//! AI の返事には時間がかかるので、その場で言うことは手元の決まり文句から組み立てる。
//! 1 発言目（呼びかけ）と 2 発言目（ひとこと）を別々に選んで組み合わせる:
//! 全員のモードなら 1 発言目と 2 発言目を別のキャラで分け、1 人だけのモードならその 1 人が両方言う。
//! そのため 2 発言目は、誰が 1 発言目を言っても通じる言い方にしておく。
//!
//! パックに決まり文句が無い（書いていない項目がある）ときは空の台本を返す。呼ぶ側が AI に頼む。
//! 通知だけは別で、標準の決まり文句（standard_lines.toml）で必ず読む（AI は読み上げた後にひとこと言うだけなので）。

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

use super::Event;
use crate::notify::{Kind, Notice};
use crate::pack::{Cast, ENSEMBLE};

/// 1 発言。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub speaker: String,
    pub text: String,
    pub emotion: Option<String>,
}

/// [感情, 文] の並び
pub type Pool = Vec<(String, String)>;

/// 時報のあとのひとこと（from 時〜to 時）
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HourPool {
    pub from: u8,
    pub to: u8,
    pub lines: Pool,
}

/// 掛け合いの雑談 1 本（[話者 id, 感情, 文] の並び）。出ている顔ぶれに話者が全員いるときだけ使う
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuoScript {
    pub lines: Vec<(String, String, String)>,
}

/// パックの lines.toml。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Lines {
    #[serde(default)]
    pub signal_comment: Vec<HourPool>,
    #[serde(default)]
    pub duo: Vec<DuoScript>,
    #[serde(flatten)]
    pub pools: BTreeMap<String, Pool>,
}

/// lines.toml に書ける項目（差し込みは README の表）
pub const POOLS: &[&str] = &[
    "signal_open",
    "welcome_open",
    "welcome_comment",
    "game_start_open",
    "game_start_comment",
    "game_long_open",
    "game_long_comment",
    "chatter_solo",
    "notice_direct",
    "notice_direct_many",
    "notice_group",
    "notice_channel",
    "notice_body",
    "notice_body_last",
    "notice_announce",
    "notice_other",
    "notice_other_body",
    "notice_summary",
    "notice_summary_who",
    "notice_playing",
    "notice_playing_noname",
    "notice_playing_comment",
    "notice_needs_reply",
];

impl Lines {
    /// 書き間違い（知らない項目・空の並び・時の範囲）を見つける。
    pub fn check(&self) -> Result<(), String> {
        for (k, v) in &self.pools {
            if !POOLS.contains(&k.as_str()) {
                return Err(format!(
                    "知らない項目 {k}（使えるのは {}）",
                    POOLS.join(" ")
                ));
            }
            if v.is_empty() {
                return Err(format!(
                    "{k} が空です（書かないなら項目ごと消す。AI に任せます）"
                ));
            }
        }
        for h in &self.signal_comment {
            if h.from > h.to || h.to > 23 || h.lines.is_empty() {
                return Err(format!(
                    "signal_comment の {}〜{} 時が正しくありません",
                    h.from, h.to
                ));
            }
        }
        if self.duo.iter().any(|d| d.lines.is_empty()) {
            return Err("duo に空の台本があります".into());
        }
        Ok(())
    }

    fn pool(&self, name: &str) -> Option<&Pool> {
        self.pools.get(name)
    }
}

/// 分を「2時間」「2時間半」「45分」のように。
pub fn duration_text(mins: u64) -> String {
    let (h, m) = (mins / 60, mins % 60);
    match (h, m) {
        (0, m) => format!("{}分", m.max(1)),
        (h, 0..=14) => format!("{h}時間"),
        (h, 15..=44) => format!("{h}時間半"),
        (h, _) => format!("{}時間", h + 1),
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0 | 1;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn index(&mut self, len: usize) -> usize {
        (self.next() >> 8) as usize % len
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.index(xs.len())]
    }
}

fn line(speaker: &str, (emotion, text): &(String, String), vars: &[(&str, String)]) -> Line {
    let mut t = text.clone();
    for (k, v) in vars {
        t = t.replace(&format!("{{{k}}}"), v);
    }
    Line {
        speaker: speaker.to_string(),
        text: t,
        emotion: (emotion != "neutral").then(|| emotion.clone()),
    }
}

/// そのキャラの決まり文句の並び（無ければ None）
fn pool_of<'a>(cast: &'a Cast, who: &str, name: &str) -> Option<&'a Pool> {
    cast.get(who)?.lines.as_ref()?.pool(name)
}

/// 標準の決まり文句（どのキャラが言ってもおかしくない、短い言い方）
static STANDARD: LazyLock<Lines> = LazyLock::new(|| {
    toml::from_str(include_str!("standard_lines.toml")).expect("standard_lines.toml が読めません")
});

/// 通知の決まり文句の並び。パックに無い項目は標準の読み方
fn notice_pool<'a>(cast: &'a Cast, who: &str, name: &str) -> Option<&'a Pool> {
    pool_of(cast, who, name).or_else(|| STANDARD.pool(name))
}

/// 話す順番。1 人のモードならその人だけ、全員のモードなら 2 人を選んで交互に。
struct Speakers {
    order: Vec<String>,
    i: usize,
}

impl Speakers {
    fn new(cast: &Cast, mode: &str, rng: &mut Rng) -> Self {
        let mut ids: Vec<String> = cast
            .member_ids(mode)
            .into_iter()
            .map(str::to_string)
            .collect();
        let order = match ids.len() {
            0 => Vec::new(),
            1 => ids,
            _ => {
                let a = ids.remove(rng.index(ids.len()));
                let b = ids.remove(rng.index(ids.len()));
                vec![a, b]
            }
        };
        Speakers { order, i: 0 }
    }
    fn next(&mut self) -> Option<String> {
        if self.order.is_empty() {
            return None;
        }
        let s = self.order[self.i % self.order.len()].clone();
        self.i += 1;
        Some(s)
    }
}

/// 2 発言目（ひとこと）の決まり文句の選び方
enum Comment {
    Pool(&'static str),
    /// 時報: その時のひとこと
    Hour(u8),
}

fn comment_pool<'a>(cast: &'a Cast, who: &str, c: &Comment) -> Option<&'a Pool> {
    match c {
        Comment::Pool(name) => pool_of(cast, who, name),
        Comment::Hour(h) => cast
            .get(who)?
            .lines
            .as_ref()?
            .signal_comment
            .iter()
            .find(|r| (r.from..=r.to).contains(h))
            .map(|r| &r.lines),
    }
}

/// 呼びかけ＋ひとことの 2 発言を組み立てる。呼びかけの決まり文句が無ければ空。
fn two(
    cast: &Cast,
    rng: &mut Rng,
    mode: &str,
    open: &str,
    comment: Comment,
    vars: &[(&str, String)],
) -> Vec<Line> {
    let mut sp = Speakers::new(cast, mode, rng);
    let (Some(first), Some(second)) = (sp.next(), sp.next()) else {
        return Vec::new();
    };
    let Some(p) = pool_of(cast, &first, open) else {
        return Vec::new();
    };
    let mut out = vec![line(&first, rng.pick(p), vars)];
    if let Some(c) = comment_pool(cast, &second, &comment) {
        out.push(line(&second, rng.pick(c), vars));
    }
    out
}

type Parts = (&'static str, Comment, Vec<(&'static str, String)>);

/// 出来事 → 呼びかけの項目、ひとことの選び方、差し込む値（雑談と、離れていた長さの分からない起動のあいさつは無し）
fn parts(ev: &Event) -> Option<Parts> {
    Some(match ev {
        Event::TimeSignal { hour } => (
            "signal_open",
            Comment::Hour(*hour),
            vec![("h", hour.to_string())],
        ),
        // 起動のあいさつは AI に頼む。頼めなかったときだけ「おかえり」の決まり文句（離れていた長さが分かるときだけ）
        Event::Start {
            away_mins: Some(away_mins),
        }
        | Event::WelcomeBack { away_mins } => (
            "welcome_open",
            Comment::Pool("welcome_comment"),
            vec![("away", duration_text(*away_mins))],
        ),
        Event::GameStarted { name } => (
            "game_start_open",
            Comment::Pool("game_start_comment"),
            vec![("name", name.clone())],
        ),
        Event::GameLong { name, mins } => (
            "game_long_open",
            Comment::Pool("game_long_comment"),
            vec![("name", name.clone()), ("time", duration_text(*mins))],
        ),
        Event::Start { away_mins: None } | Event::Chatter => return None,
    })
}

/// AI に頼めなかったときの台本: パックの決まり文句、無ければ標準の決まり文句（雑談は標準に無いので空）。
pub fn fallback(cast: &Cast, ev: &Event, mode: &str, seed: u64) -> Vec<Line> {
    let own = render(cast, ev, mode, seed);
    if !own.is_empty() {
        return own;
    }
    let mut rng = Rng(seed);
    let mut sp = Speakers::new(cast, mode, &mut rng);
    let (Some((open, comment, vars)), Some(first), Some(second)) =
        (parts(ev), sp.next(), sp.next())
    else {
        return Vec::new();
    };
    let comment = match comment {
        Comment::Pool(name) => STANDARD.pool(name),
        Comment::Hour(_) => None,
    };
    [(first, STANDARD.pool(open)), (second, comment)]
        .into_iter()
        .filter_map(|(who, p)| Some(line(&who, rng.pick(p?), &vars)))
        .collect()
}

/// 出来事を台本にする。`mode` は全員（duo）かキャラの id。決まり文句が無ければ空（AI に頼む）。
pub fn render(cast: &Cast, ev: &Event, mode: &str, seed: u64) -> Vec<Line> {
    let mut rng = Rng(seed);
    if let Some((open, comment, vars)) = parts(ev) {
        return two(cast, &mut rng, mode, open, comment, &vars);
    }
    match ev {
        Event::Chatter => {
            let members = cast.member_ids(mode);
            // 出ている顔ぶれで言える掛け合い（話者が 2 人以上で、全員そろっているもの）
            let scripts: Vec<&DuoScript> = if mode == ENSEMBLE && members.len() > 1 {
                cast.packs
                    .iter()
                    .filter_map(|p| p.lines.as_ref())
                    .flat_map(|l| l.duo.iter())
                    .filter(|d| {
                        d.lines
                            .iter()
                            .all(|(s, _, _)| members.contains(&s.as_str()))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            if !scripts.is_empty() && !rng.next().is_multiple_of(3) {
                return rng
                    .pick(&scripts)
                    .lines
                    .iter()
                    .map(|(s, e, t)| line(s, &(e.clone(), t.clone()), &[]))
                    .collect();
            }
            let Some(who) = Speakers::new(cast, mode, &mut rng).next() else {
                return Vec::new();
            };
            match pool_of(cast, &who, "chatter_solo") {
                Some(p) => vec![line(&who, rng.pick(p), &[])],
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

/// 名前に「さん」を付ける（すでに敬称で終わっていれば付けない）。
fn with_san(name: &str) -> String {
    const HONORIFICS: &[&str] = &[
        "さん",
        "様",
        "さま",
        "ちゃん",
        "くん",
        "君",
        "氏",
        "先生",
        "せんせい",
    ];
    if HONORIFICS.iter().any(|h| name.ends_with(h)) {
        name.to_string()
    } else {
        format!("{name}さん")
    }
}

/// 本文の読み方（切れていたら「続きは画面で」）
fn body_var(body: &str) -> String {
    match body.strip_suffix('…') {
        Some(b) => format!("{b}…。続きは画面で"),
        None => body.to_string(),
    }
}

/// 通知の送り主の呼び方（「たろうさん」「Discord」）
fn who_label(n: &Notice) -> String {
    match &n.kind {
        Kind::Other { .. } | Kind::Announce => n.app.clone(),
        _ if n.sender.is_empty() => n.app.clone(),
        _ => with_san(&n.sender),
    }
}

/// 届いた通知をまとめて台本にする。同じ人から続けて来たものは 1 つにまとめ、`summarize_at` 件以上なら件数と送り主だけ言う。
/// パックに決まり文句が無ければ標準の読み方で読む。読む文が無い（話すキャラがいない・お知らせの本文が空）なら空。
pub fn render_notices(
    cast: &Cast,
    notices: &[Notice],
    mode: &str,
    seed: u64,
    read_body: bool,
    summarize_at: usize,
) -> Vec<Line> {
    render_notices_inner(cast, notices, mode, seed, read_body, summarize_at).unwrap_or_default()
}

fn render_notices_inner(
    cast: &Cast,
    notices: &[Notice],
    mode: &str,
    seed: u64,
    read_body: bool,
    summarize_at: usize,
) -> Option<Vec<Line>> {
    let mut rng = Rng(seed);
    let mut speakers = Speakers::new(cast, mode, &mut rng);
    if notices.is_empty() {
        return Some(Vec::new());
    }
    // 決まり文句を 1 つ選ぶ
    let say = |rng: &mut Rng, who: &str, name: &str, vars: &[(&str, String)]| {
        notice_pool(cast, who, name).map(|p| line(who, rng.pick(p), vars))
    };
    if notices.len() >= summarize_at.max(2) {
        let mut names: Vec<String> = Vec::new();
        for n in notices {
            let w = who_label(n);
            if !names.contains(&w) {
                names.push(w);
            }
        }
        let more = names.len() > 3;
        names.truncate(3);
        let mut names = names.join("と、");
        if more {
            names.push_str("たち");
        }
        let vars = [("n", notices.len().to_string()), ("names", names)];
        let a = speakers.next()?;
        let b = speakers.next()?;
        return Some(vec![
            say(&mut rng, &a, "notice_summary", &vars)?,
            say(&mut rng, &b, "notice_summary_who", &vars)?,
        ]);
    }
    // 同じ送り主・同じ場所が続くものをまとめる（ゲームは、同じゲームを始めた人たちをまとめる）
    let mut groups: Vec<Vec<&Notice>> = Vec::new();
    for n in notices {
        match groups.last_mut() {
            Some(g) if matches!(n.kind, Kind::Playing { .. }) && g[0].kind == n.kind => g.push(n),
            Some(g)
                if g[0].sender == n.sender
                    && g[0].kind == n.kind
                    && !matches!(n.kind, Kind::Announce | Kind::Other { .. }) =>
            {
                g.push(n)
            }
            _ => groups.push(vec![n]),
        }
    }
    let mut out = Vec::new();
    for g in groups {
        let last = g[g.len() - 1];
        let a = speakers.next()?;
        let b = speakers.next()?;
        if let Kind::Playing { game, .. } = &last.kind {
            let mut names: Vec<String> = Vec::new();
            for n in &g {
                let w = with_san(&n.sender);
                if !names.contains(&w) {
                    names.push(w);
                }
            }
            let vars = [("game", game.clone()), ("sender", names.join("と、"))];
            let open = if game.is_empty() {
                "notice_playing_noname"
            } else {
                "notice_playing"
            };
            out.push(say(&mut rng, &a, open, &vars)?);
            // ときどき、もう 1 人がひとこと（無ければ言わない）
            if rng.next().is_multiple_of(3)
                && let Some(l) = say(&mut rng, &b, "notice_playing_comment", &vars)
            {
                out.push(l);
            }
            continue;
        }
        let mut vars = vec![
            ("sender", with_san(&last.sender)),
            ("app", last.app.clone()),
            ("n", g.len().to_string()),
        ];
        match &last.kind {
            Kind::Group { name } => vars.push(("group", name.clone())),
            Kind::Channel { channel, server } => {
                vars.push(("channel", channel.clone()));
                vars.push(("server", server.clone()));
            }
            Kind::Other { title, .. } => vars.push(("title", title.clone())),
            _ => {}
        }
        // 本文は最後に差し込む（本文の中の {…} を置き換えないように）
        vars.push(("body", body_var(&last.body)));
        let has_body = read_body && !last.body.is_empty();
        match &last.kind {
            Kind::Announce => {
                // 埋め込み（カード）だけで書き込む Bot は、Windows の通知に本文が載らない。
                // 黙ると届いたことも分からないので、送り主だけ言う
                if last.body.is_empty() {
                    vars.retain(|(k, _)| *k != "body");
                    vars.push(("body", format!("{}からお知らせ。", last.sender)));
                }
                out.push(say(&mut rng, &a, "notice_announce", &vars)?);
            }
            Kind::Other { needs_reply, .. } => {
                out.push(say(&mut rng, &a, "notice_other", &vars)?);
                if has_body {
                    out.push(say(&mut rng, &b, "notice_other_body", &vars)?);
                }
                // 返事を待っている知らせ（Claude のセッションの質問など）は、ひとこと添える
                if *needs_reply && let Some(l) = say(&mut rng, &a, "notice_needs_reply", &vars) {
                    out.push(l);
                }
            }
            kind => {
                let open = match kind {
                    _ if g.len() > 1 => "notice_direct_many",
                    Kind::Group { .. } => "notice_group",
                    Kind::Channel { .. } => "notice_channel",
                    _ => "notice_direct",
                };
                out.push(say(&mut rng, &a, open, &vars)?);
                if has_body {
                    let body = if g.len() > 1 {
                        "notice_body_last"
                    } else {
                        "notice_body"
                    };
                    out.push(say(&mut rng, &b, body, &vars)?);
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 決まり文句の無いパックでも、AI に頼めないときは標準の短い言い方で言う
    #[test]
    fn standard_lines_fill_in_when_the_ai_is_away() {
        let mut c = crate::pack::tests::test_cast();
        c.packs.iter_mut().for_each(|p| p.lines = None);
        let say = |ev: Event| -> Vec<String> {
            fallback(&c, &ev, "duo", 7)
                .into_iter()
                .map(|l| l.text)
                .collect()
        };
        assert_eq!(say(Event::TimeSignal { hour: 9 }), ["いま、9時。"]);
        assert_eq!(say(Event::WelcomeBack { away_mins: 30 }), ["おかえり。"]);
        let long = Event::GameLong {
            name: "ゲーム".into(),
            mins: 120,
        };
        assert_eq!(say(long.clone()), ["ゲーム、もう2時間。", "そろそろ休憩。"]);
        assert!(say(Event::Chatter).is_empty());
        // パックにあれば、パックのもの
        let own = crate::pack::tests::test_cast();
        assert_eq!(
            fallback(&own, &long, "duo", 7).len(),
            render(&own, &long, "duo", 7).len()
        );
    }
    use crate::pack::tests::test_cast;

    fn notice(kind: Kind, sender: &str, body: &str) -> Notice {
        Notice {
            app: "Discord".into(),
            kind,
            sender: sender.into(),
            body: body.into(),
            full_body: body.into(),
            urls: Vec::new(),
        }
    }

    #[test]
    fn other_app_needs_reply() {
        let c = test_cast();
        let claude = |needs_reply: bool| Notice {
            app: "クロード".into(),
            kind: Kind::Other {
                title: "ためしのセッション".into(),
                needs_reply,
            },
            sender: String::new(),
            body: "push してよいですか？".into(),
            full_body: "push してよいですか？".into(),
            urls: Vec::new(),
        };
        let r = render_notices(&c, &[claude(true)], "duo", 7, true, 4);
        assert_eq!(r.len(), 3, "{r:?}");
        assert!(r[1].text.contains("ためしのセッション"));
        assert!(r[2].text.contains("返事"));
        let r = render_notices(&c, &[claude(false)], "duo", 7, true, 4);
        assert_eq!(r.len(), 2, "{r:?}");
        // 本文を読まない設定でも、返事待ちは言う
        let r = render_notices(&c, &[claude(true)], "duo", 7, false, 4);
        assert_eq!(r.len(), 2, "{r:?}");
        assert!(r[1].text.contains("返事"));
    }

    #[test]
    fn notices_read_naturally() {
        let c = test_cast();
        let one = render_notices(
            &c,
            &[notice(Kind::Direct, "たろう", "今夜あそべる？")],
            "duo",
            7,
            true,
            4,
        );
        assert_eq!(one.len(), 2);
        assert!(one[0].text.contains("たろうさん"));
        let san = render_notices(
            &c,
            &[notice(Kind::Direct, "テストさん", "x")],
            "kuro",
            7,
            true,
            4,
        );
        assert!(!san[0].text.contains("さんさん"), "{san:?}");
        assert!(one[1].text.contains("今夜あそべる？"));
        assert_ne!(one[0].speaker, one[1].speaker);

        // 同じ人から 3 件 → まとめて最後の 1 件だけ読む
        let burst: Vec<Notice> = ["a", "b", "c"]
            .iter()
            .map(|b| notice(Kind::Direct, "たろう", b))
            .collect();
        let r = render_notices(&c, &burst, "shiro", 7, true, 4);
        assert_eq!(r.len(), 2);
        assert!(r[0].text.contains("3件"));
        assert!(r[1].text.contains("「c」"));
        assert!(r.iter().all(|l| l.speaker == "shiro"));

        // 本文を読まない設定
        let r = render_notices(
            &c,
            &[notice(Kind::Direct, "たろう", "ひみつ")],
            "duo",
            7,
            false,
            4,
        );
        assert_eq!(r.len(), 1);
        assert!(!r[0].text.contains("ひみつ"));

        // たくさん → 件数と送り主
        let many: Vec<Notice> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|s| notice(Kind::Direct, s, "x"))
            .collect();
        let r = render_notices(&c, &many, "duo", 7, true, 4);
        assert!(r[0].text.contains("5件"));
        assert!(r[1].text.contains("aさんと、bさんと、cさんたち"));

        // お知らせ（通話の参加など）は本文そのもの
        let r = render_notices(
            &c,
            &[notice(
                Kind::Announce,
                "VC Notice",
                "はなこ が 雑談 に参加しました",
            )],
            "duo",
            7,
            true,
            4,
        );
        assert_eq!(r.len(), 1);
        assert!(r[0].text.ends_with("はなこ が 雑談 に参加しました"));
        // 本文の無い（埋め込みだけの）お知らせも黙らない。決まり文句の無いパックでも同じ
        let mut plain = c.clone();
        plain.packs.iter_mut().for_each(|p| p.lines = None);
        for cast in [&c, &plain] {
            let r = render_notices(
                cast,
                &[notice(Kind::Announce, "VC Notice", "")],
                "duo",
                7,
                true,
                4,
            );
            assert_eq!(r.len(), 1);
            assert!(r[0].text.ends_with("VC Noticeからお知らせ。"));
        }

        // 長い本文は「続きは画面で」
        let r = render_notices(
            &c,
            &[notice(
                Kind::Channel {
                    channel: "雑談".into(),
                    server: "テストの家".into(),
                },
                "たろう",
                "ながいながい…",
            )],
            "kuro",
            7,
            true,
            4,
        );
        assert!(r[0].text.contains("テストの家の雑談"));
        assert!(r[1].text.contains("続きは画面で"));
        // 本文の中の {sender} は置き換えない
        let r = render_notices(
            &c,
            &[notice(Kind::Direct, "たろう", "{sender} です")],
            "kuro",
            7,
            true,
            4,
        );
        assert!(r[1].text.contains("{sender} です"));
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration_text(0), "1分");
        assert_eq!(duration_text(45), "45分");
        assert_eq!(duration_text(120), "2時間");
        assert_eq!(duration_text(150), "2時間半");
        assert_eq!(duration_text(170), "3時間");
    }

    #[test]
    fn duo_splits_speakers_and_solo_keeps_one() {
        let c = test_cast();
        for seed in 1..50 {
            let ev = Event::TimeSignal { hour: 12 };
            let duo = render(&c, &ev, "duo", seed);
            assert_eq!(duo.len(), 2);
            assert_ne!(duo[0].speaker, duo[1].speaker);
            assert!(duo[0].text.contains("12時"), "{:?}", duo[0]);
            for who in ["kuro", "shiro"] {
                let solo = render(&c, &ev, who, seed);
                assert!(solo.iter().all(|l| l.speaker == who));
            }
        }
    }

    #[test]
    fn every_event_fills_its_placeholders() {
        let c = test_cast();
        let events = [
            Event::TimeSignal { hour: 3 },
            Event::WelcomeBack { away_mins: 35 },
            Event::GameStarted {
                name: "テトリス".into(),
            },
            Event::GameLong {
                name: "テトリス".into(),
                mins: 125,
            },
            Event::Chatter,
        ];
        for p in &c.packs {
            let l = p.lines.as_ref().unwrap();
            for h in 0..24 {
                assert!(
                    l.signal_comment
                        .iter()
                        .any(|r| (r.from..=r.to).contains(&h)),
                    "{}: {h} 時のひとことが無い",
                    p.id
                );
            }
        }
        let mut duo_seen = false;
        for ev in &events {
            for mode in ["duo", "kuro", "shiro"] {
                for seed in 1..40 {
                    let script = render(&c, ev, mode, seed);
                    assert!(!script.is_empty(), "{ev:?} {mode}");
                    duo_seen |= script.len() > 2;
                    for l in script {
                        assert!(!l.text.contains('{'), "{ev:?} {l:?}");
                        assert!(l.text.chars().count() <= 60, "{l:?}");
                        assert!(["kuro", "shiro"].contains(&l.speaker.as_str()));
                    }
                }
            }
        }
        assert!(duo_seen, "掛け合いの雑談が一度も選ばれない");
    }

    #[test]
    fn friends_playing() {
        let c = test_cast();
        let play = |who: &str, game: &str| Notice {
            app: "Steam".into(),
            kind: Kind::Playing {
                game: game.into(),
                appid: "1".into(),
            },
            sender: who.into(),
            body: String::new(),
            full_body: String::new(),
            urls: Vec::new(),
        };
        for seed in 1..30 {
            let v = render_notices(&c, &[play("たろう", "ELDEN RING")], "duo", seed, true, 4);
            assert!(
                v[0].text.contains("たろうさん") && v[0].text.contains("ELDEN RING"),
                "{v:?}"
            );
            // 同じゲームを始めた 2 人はまとめて
            let v = render_notices(
                &c,
                &[play("たろう", "Portal"), play("はなこちゃん", "Portal")],
                "kuro",
                seed,
                true,
                4,
            );
            assert!(v[0].text.contains("たろうさんと、はなこちゃん"), "{v:?}");
            assert!(v.iter().all(|l| l.speaker == "kuro"));
            // 名前の分からないゲーム
            let v = render_notices(&c, &[play("たろう", "")], "shiro", seed, true, 4);
            assert!(v[0].text.contains("ゲームを始めた"), "{v:?}");
            assert!(v.iter().all(|l| !l.text.contains('{')));
        }
    }

    /// 決まり文句の無いパックでも、通知は標準の読み方で必ず読む（どの種類も、差し込みが残らない）
    #[test]
    fn notices_are_read_without_pack_lines() {
        let mut c = test_cast();
        for p in &mut c.packs {
            p.lines = None;
        }
        let kinds = [
            Kind::Direct,
            Kind::Group {
                name: "なかま".into(),
            },
            Kind::Channel {
                channel: "雑談".into(),
                server: "テストの家".into(),
            },
            Kind::Announce,
            Kind::Other {
                title: "ためし".into(),
                needs_reply: true,
            },
            Kind::Playing {
                game: "Portal".into(),
                appid: "1".into(),
            },
            Kind::Playing {
                game: String::new(),
                appid: "1".into(),
            },
        ];
        for mode in ["duo", "kuro"] {
            for k in &kinds {
                for n in [1, 2, 5] {
                    let got = vec![notice(k.clone(), "たろう", "こんばんは"); n];
                    let v = render_notices(&c, &got, mode, 7, true, 4);
                    assert!(!v.is_empty(), "{k:?} {n} 件");
                    assert!(
                        v.iter()
                            .all(|l| !l.text.is_empty() && !l.text.contains('{')),
                        "{v:?}"
                    );
                }
            }
        }
        // 標準の読み方は、知っている項目だけ
        let l: Lines = toml::from_str(include_str!("standard_lines.toml")).unwrap();
        l.check().unwrap();
        // 本文の無い通知で、空の発言をしない
        let other = notice(kinds[4].clone(), "", "");
        let v = render_notices(&c, &[other], "duo", 7, true, 4);
        assert!(v.iter().all(|l| l.text != "「」"), "{v:?}");
    }

    /// 決まり文句の無いパックでは、自分から話す分は空（AI に任せる）
    #[test]
    fn no_lines_means_empty_script() {
        let mut c = test_cast();
        for p in &mut c.packs {
            p.lines = None;
        }
        assert!(render(&c, &Event::TimeSignal { hour: 9 }, "duo", 1).is_empty());
        assert!(render(&c, &Event::Chatter, "duo", 1).is_empty());
        // 知らない項目は読み込みで断る
        let bad: Lines = toml::from_str("signal_opne = [[\"neutral\", \"x\"]]").unwrap();
        assert!(bad.check().is_err());
    }
}
