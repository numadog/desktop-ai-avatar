//! 雑談の話題の種。「自由に話して」と頼むと同じ話ばかりになるので、話題と話し方をくじで 1 つずつ選んで渡す。
//!
//! 外から取るのは次の 2 つだけで、どちらも設定したときだけ。取ったものは第三者のデータとして渡す。
//! - 天気: 気象庁の予報（`[location]` で場所を決めたとき。座標は予報区に置き換え、気象庁には予報区の番号だけが伝わる）
//! - ニュースの見出し: `[local] news_feeds` に書いた RSS

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use super::store::At;
use super::text::clean;
use crate::http::{self, Url};
use crate::location::Location;

/// 直近に使った種類を外す数
const AVOID: usize = 2;
const NEWS_REFRESH: Duration = Duration::from_secs(45 * 60);
const NEWS_KEEP: Duration = Duration::from_secs(6 * 3600);
const WEATHER_KEEP: Duration = Duration::from_secs(3600);
const TIMEOUT_MS: i32 = 6000;

/// 選んだ種
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seed {
    pub kind: &'static str,
    /// 何を話すか（システム側）
    pub task: &'static str,
    /// 中身（データの側。無ければ空）
    pub data: String,
    pub style: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Style {
    text: String,
    #[serde(default = "yes")]
    solo: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Items {
    items: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Season {
    events: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct News {
    exclude: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Lists {
    weights: HashMap<String, u32>,
    styles: Vec<Style>,
    odd: Items,
    own_day: Items,
    season: Season,
    news: News,
}

/// 同梱の一覧に、利用者のファイル（あれば）の表を上書きする。
fn lists(user: Option<&str>) -> Lists {
    let mut t: toml::Table = include_str!("seeds.toml").parse().expect("seeds.toml");
    if let Some(s) = user {
        match s.trim_start_matches('\u{feff}').parse::<toml::Table>() {
            Ok(u) => {
                let mut merged = t.clone();
                merged.extend(u);
                if Lists::deserialize(merged.clone()).is_ok() {
                    t = merged;
                } else {
                    crate::eventlog::log("[雑談] seeds.toml の形が違うので、同梱のものを使います");
                }
            }
            Err(e) => crate::eventlog::log(&format!(
                "[雑談] seeds.toml を読めないので、同梱のものを使います: {}",
                e.message()
            )),
        }
    }
    Lists::deserialize(t).expect("seeds.toml")
}

/// くじの材料
pub struct Pick<'a> {
    /// 1 人で話す
    pub solo: bool,
    /// 作り置き（いつ読まれるか分からないので、天気は使わない）
    pub prefetch: bool,
    /// 話すキャラの名前
    pub names: &'a [&'a str],
    pub location: Option<Location>,
    /// 近況に触れる友達（いなければ None）
    pub friend: Option<&'a str>,
    /// ユーザーが最近遊んだゲームの記録がある
    pub played: bool,
    pub at: At,
}

pub struct Seeds {
    lists: Lists,
    feeds: Vec<String>,
    /// 見出しと、取った時刻
    news: Mutex<(Vec<String>, Option<Instant>)>,
    fetching: AtomicBool,
    weather: Mutex<HashMap<&'static str, (Instant, String)>>,
    /// 最近使った（種類, 話し方）
    used: Mutex<VecDeque<(&'static str, String)>>,
}

impl Seeds {
    pub fn new(feeds: &[String], user_file: Option<&str>) -> Self {
        Seeds {
            lists: lists(user_file),
            feeds: feeds.to_vec(),
            news: Mutex::default(),
            fetching: AtomicBool::new(false),
            weather: Mutex::default(),
            used: Mutex::default(),
        }
    }

    /// 話題と話し方を選ぶ。`rnd(n)` は 0 以上 n 未満の乱数。
    pub fn pick(&self, p: &Pick, rnd: &mut dyn FnMut(usize) -> usize) -> Seed {
        let (avoid, last_style) = {
            let used = self.used.lock().unwrap();
            let v: Vec<&'static str> = used.iter().rev().take(AVOID).map(|u| u.0).collect();
            (v, used.back().map(|u| u.1.clone()).unwrap_or_default())
        };
        let styles: Vec<&str> = self
            .lists
            .styles
            .iter()
            .filter(|s| (!p.solo || s.solo) && s.text != last_style)
            .map(|s| s.text.as_str())
            .collect();
        let style = choose(&styles, rnd).map_or(String::new(), |s| s.to_string());
        let mut pool: Vec<(&'static str, &'static str, usize)> = KINDS
            .iter()
            .filter(|(k, _)| !avoid.contains(k))
            .filter(|(k, _)| match *k {
                "weather" => p.location.is_some() && !p.prefetch,
                "friend" => p.friend.is_some(),
                "user_recent" => p.played,
                "news" => !self.feeds.is_empty(),
                _ => true,
            })
            .map(|(k, t)| {
                (
                    *k,
                    *t,
                    self.lists.weights.get(*k).copied().unwrap_or(0) as usize,
                )
            })
            .filter(|x| x.2 > 0)
            .collect();
        let mut got = None;
        while !pool.is_empty() && got.is_none() {
            let mut n = rnd(pool.iter().map(|x| x.2).sum());
            let i = pool
                .iter()
                .position(|x| {
                    let hit = n < x.2;
                    n = n.saturating_sub(x.2);
                    hit
                })
                .unwrap_or(0);
            let (kind, task, _) = pool.remove(i);
            got = self.data(kind, p, rnd).map(|data| (kind, task, data));
        }
        let (kind, task, data) = got.unwrap_or(("free", FREE, String::new()));
        let mut used = self.used.lock().unwrap();
        used.push_back((kind, style.clone()));
        if used.len() > AVOID + 1 {
            used.pop_front();
        }
        Seed {
            kind,
            task,
            data,
            style,
        }
    }

    /// 種の中身。いま使えなければ None。
    fn data(&self, kind: &str, p: &Pick, rnd: &mut dyn FnMut(usize) -> usize) -> Option<String> {
        match kind {
            "news" => {
                let mut heads = self.headlines();
                let mut v = Vec::new();
                while !heads.is_empty() && v.len() < 3 {
                    v.push(format!("- {}", heads.swap_remove(rnd(heads.len()))));
                }
                (!v.is_empty()).then(|| {
                    format!(
                        "最近のニュースの見出し（見出ししか分からない）:\n{}",
                        v.join("\n")
                    )
                })
            }
            "weather" => self.forecast(office(p.location?)?),
            "season" => self.season(p.at).map(|s| format!("季節の話題: {s}")),
            "odd" => choose(&self.lists.odd.items, rnd).map(|s| format!("お題: {s}")),
            "own_day" => {
                let items: Vec<&String> = self
                    .lists
                    .own_day
                    .items
                    .iter()
                    .filter(|s| p.names.len() > 1 || !s.contains("{b}"))
                    .collect();
                let a = rnd(p.names.len().max(1));
                let b =
                    (a + 1 + rnd(p.names.len().saturating_sub(1).max(1))) % p.names.len().max(1);
                let name = |i: usize| p.names.get(i).copied().unwrap_or("キャラクター");
                choose(&items, rnd).map(|s| {
                    format!(
                        "今日の出来事（設定の上の日常）: {}",
                        s.replace("{a}", name(a)).replace("{b}", name(b))
                    )
                })
            }
            "friend" => Some(format!("近況に触れる友達: {}", p.friend?)),
            // 中身は「これまでの記録」・記憶にある
            _ => Some(String::new()),
        }
    }

    /// 前後の日にちの近い季節の行事（7 日前から 3 日後まで）
    fn season(&self, at: At) -> Option<String> {
        use crate::sync::{day_number, local_ymd};
        let (y, m, d) = local_ymd(at.now, at.off);
        let today = day_number(y, m, d);
        self.lists
            .season
            .events
            .iter()
            .filter_map(|(md, name)| {
                let (m, d) = md.split_once('-')?;
                let (m, d) = (m.parse().ok()?, d.parse().ok()?);
                (y - 1..=y + 1)
                    .map(|y| day_number(y, m, d) - today)
                    .find(|n| (-3..=7).contains(n))
                    .map(|n| (n, name))
            })
            .min_by_key(|(n, _)| n.abs())
            .map(|(n, name)| match n {
                0 => format!("{name}（今日）"),
                1.. => format!("{name}（{n} 日後）"),
                _ => format!("{name}（{} 日前）", -n),
            })
    }

    // ── ニュース ──

    /// 手元にある見出し
    fn headlines(&self) -> Vec<String> {
        let n = self.news.lock().unwrap();
        if n.1.is_some_and(|t| t.elapsed() < NEWS_KEEP) {
            n.0.clone()
        } else {
            Vec::new()
        }
    }

    /// 見出しが古ければ取り直す（時間がかかるので、裏のスレッドから呼ぶ）。
    pub fn refresh_news(&self) {
        let old = self
            .news
            .lock()
            .unwrap()
            .1
            .is_none_or(|t| t.elapsed() >= NEWS_REFRESH);
        if self.feeds.is_empty() || !old || self.fetching.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut heads: Vec<String> = Vec::new();
        for f in &self.feeds {
            match get(f) {
                Ok(s) => {
                    for t in titles(&s) {
                        let bad = self.lists.news.exclude.iter().any(|w| t.contains(w));
                        if !bad && !heads.contains(&t) {
                            heads.push(t);
                        }
                    }
                }
                Err(e) => {
                    crate::eventlog::log(&format!("[雑談] ニュースの見出しを取れませんでした: {e}"))
                }
            }
        }
        let mut n = self.news.lock().unwrap();
        // 取れなかったときは、次の間隔まで待つ（前の見出しは残す）
        if !heads.is_empty() {
            n.0 = heads;
        }
        n.1 = Some(Instant::now());
        self.fetching.store(false, Ordering::SeqCst);
    }

    // ── 天気 ──

    fn forecast(&self, (code, area): (&'static str, &'static str)) -> Option<String> {
        if let Some((t, s)) = self.weather.lock().unwrap().get(code)
            && t.elapsed() < WEATHER_KEEP
        {
            return Some(s.clone());
        }
        let url = format!("https://www.jma.go.jp/bosai/forecast/data/forecast/{code}.json");
        let got = get(&url).and_then(|s| {
            let v: Value = serde_json::from_str(&s).map_err(|_| "形が違います".to_string())?;
            forecast_text(area, &v).ok_or_else(|| "予報がありません".to_string())
        });
        match got {
            Ok(s) => {
                let mut w = self.weather.lock().unwrap();
                w.insert(code, (Instant::now(), s.clone()));
                Some(s)
            }
            Err(e) => {
                crate::eventlog::log(&format!("[雑談] 天気予報を取れませんでした: {e}"));
                None
            }
        }
    }
}

fn choose<'a, T>(v: &'a [T], rnd: &mut dyn FnMut(usize) -> usize) -> Option<&'a T> {
    if v.is_empty() {
        None
    } else {
        v.get(rnd(v.len()))
    }
}

fn get(url: &str) -> Result<String, String> {
    let u = Url::parse(url)?;
    let (status, body) = http::request("GET", &u, &[], &[], TIMEOUT_MS)?;
    if status != 200 {
        return Err(format!("状態 {status}"));
    }
    String::from_utf8(body).map_err(|_| "UTF-8 ではありません".into())
}

/// RSS の `<item>` の `<title>`
fn titles(xml: &str) -> Vec<String> {
    xml.split("<item")
        .skip(1)
        .filter_map(|i| {
            let i = &i[i.find("<title>")? + 7..];
            let t = i[..i.find("</title>")?].trim();
            let t = t
                .strip_prefix("<![CDATA[")
                .and_then(|t| t.strip_suffix("]]>"))
                .unwrap_or(t);
            let t = t
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .replace("&amp;", "&");
            Some(clean(&t, 60)).filter(|t| !t.is_empty())
        })
        .collect()
}

/// 気象庁の予報の JSON から、今日と明日の天気・降水確率・気温
fn forecast_text(area: &str, v: &Value) -> Option<String> {
    let ts = &v[0]["timeSeries"];
    let first = &ts[0]["areas"][0];
    let mut rows = vec![format!(
        "天気予報（気象庁）: {area}（{}）",
        clean(first["area"]["name"].as_str()?, 40)
    )];
    for (day, w) in ["今日", "明日"].iter().zip(first["weathers"].as_array()?) {
        rows.push(format!("{day}: {}", clean(w.as_str()?, 80)));
    }
    let join = |v: &Value| -> String {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .take(4)
            .map(|s| clean(s, 8))
            .collect::<Vec<_>>()
            .join("・")
    };
    let pops = join(&ts[1]["areas"][0]["pops"]);
    if !pops.is_empty() {
        rows.push(format!("降水確率: {pops}%（6 時間ごと）"));
    }
    let temps = join(&ts[2]["areas"][0]["temps"]);
    if !temps.is_empty() {
        rows.push(format!("気温: {temps}℃"));
    }
    Some(rows.join("\n"))
}

const FREE: &str = "季節・時間帯・ユーザーの記憶などから自由に選ぶ。";

/// 種類と、何を話すか
const KINDS: [(&str, &str); 8] = [
    (
        "news",
        "データの「最近のニュースの見出し」から 1 つ選んで話す。見出ししか知らないので、中身を作らない（「どうなんだろうね」くらいにとどめる）。",
    ),
    (
        "weather",
        "データの天気予報を話題にする（服装・傘・過ごし方など）。予報にないことは言わない。",
    ),
    ("season", "データの季節の話題について話す。"),
    (
        "user_recent",
        "ユーザーが最近遊んでいるゲーム（データの「これまでの記録」）を話題にする。",
    ),
    (
        "odd",
        "データのお題について、想像をふくらませて楽しく話す。",
    ),
    (
        "own_day",
        "データの「今日の出来事」を、自分たちの今日の話として話す（大げさな事件にしない）。",
    ),
    (
        "friend",
        "「友達のメモ」にいる人の近況に軽く触れる（名前を出して「〜さん、最近あのゲームやってるみたいだね」のように）。推測は推測として言う。",
    ),
    (
        "memory",
        "ユーザーの記憶・個性メモから、ユーザーに関係のある話題を 1 つ選んで話す（記憶が無ければ季節や時間帯から）。",
    ),
];

/// 気象庁の予報区（番号, 名前, おもな町の緯度・経度）
const OFFICES: [(&str, &str, f64, f64); 58] = [
    ("011000", "宗谷地方", 45.41, 141.67),
    ("012000", "上川・留萌地方", 43.77, 142.36),
    ("013000", "網走・北見・紋別地方", 43.80, 143.90),
    ("014030", "十勝地方", 42.92, 143.20),
    ("014100", "釧路・根室地方", 42.98, 144.38),
    ("015000", "胆振・日高地方", 42.63, 141.60),
    ("016000", "石狩・空知・後志地方", 43.06, 141.35),
    ("017000", "渡島・檜山地方", 41.77, 140.73),
    ("020000", "青森県", 40.82, 140.74),
    ("030000", "岩手県", 39.70, 141.15),
    ("040000", "宮城県", 38.27, 140.87),
    ("050000", "秋田県", 39.72, 140.10),
    ("060000", "山形県", 38.24, 140.36),
    ("070000", "福島県", 37.75, 140.47),
    ("080000", "茨城県", 36.34, 140.45),
    ("090000", "栃木県", 36.57, 139.88),
    ("100000", "群馬県", 36.39, 139.06),
    ("110000", "埼玉県", 35.86, 139.65),
    ("120000", "千葉県", 35.61, 140.12),
    ("130000", "東京都", 35.69, 139.69),
    ("140000", "神奈川県", 35.45, 139.64),
    ("150000", "新潟県", 37.90, 139.02),
    ("160000", "富山県", 36.70, 137.21),
    ("170000", "石川県", 36.59, 136.63),
    ("180000", "福井県", 36.07, 136.22),
    ("190000", "山梨県", 35.66, 138.57),
    ("200000", "長野県", 36.65, 138.18),
    ("210000", "岐阜県", 35.39, 136.72),
    ("220000", "静岡県", 34.98, 138.38),
    ("230000", "愛知県", 35.18, 136.91),
    ("240000", "三重県", 34.73, 136.51),
    ("250000", "滋賀県", 35.00, 135.87),
    ("260000", "京都府", 35.02, 135.76),
    ("270000", "大阪府", 34.69, 135.52),
    ("280000", "兵庫県", 34.69, 135.18),
    ("290000", "奈良県", 34.69, 135.83),
    ("300000", "和歌山県", 34.23, 135.17),
    ("310000", "鳥取県", 35.50, 134.24),
    ("320000", "島根県", 35.47, 133.05),
    ("330000", "岡山県", 34.66, 133.93),
    ("340000", "広島県", 34.40, 132.46),
    ("350000", "山口県", 34.19, 131.47),
    ("360000", "徳島県", 34.07, 134.56),
    ("370000", "香川県", 34.34, 134.04),
    ("380000", "愛媛県", 33.84, 132.77),
    ("390000", "高知県", 33.56, 133.53),
    ("400000", "福岡県", 33.61, 130.42),
    ("410000", "佐賀県", 33.25, 130.30),
    ("420000", "長崎県", 32.74, 129.87),
    ("430000", "熊本県", 32.79, 130.74),
    ("440000", "大分県", 33.24, 131.61),
    ("450000", "宮崎県", 31.91, 131.42),
    ("460040", "奄美地方", 28.38, 129.49),
    ("460100", "鹿児島県", 31.56, 130.56),
    ("471000", "沖縄本島地方", 26.21, 127.68),
    ("472000", "大東島地方", 25.85, 131.25),
    ("473000", "宮古島地方", 24.80, 125.28),
    ("474000", "八重山地方", 24.34, 124.16),
];

/// いちばん近い予報区（番号, 名前）。日本の外なら None。
fn office(l: Location) -> Option<(&'static str, &'static str)> {
    if !(20.0..=46.5).contains(&l.lat) || !(122.0..=154.5).contains(&l.lon) {
        return None;
    }
    let k = l.lat.to_radians().cos();
    let d = |o: &(&str, &str, f64, f64)| (o.2 - l.lat).powi(2) + ((o.3 - l.lon) * k).powi(2);
    OFFICES
        .iter()
        .min_by(|a, b| d(a).total_cmp(&d(b)))
        .map(|o| (o.0, o.1))
}

#[cfg(test)]
mod tests {
    use super::super::history::tests::AT;
    use super::*;
    use serde_json::json;

    fn pick<'a>(names: &'a [&'a str]) -> Pick<'a> {
        Pick {
            solo: names.len() < 2,
            prefetch: false,
            names,
            location: None,
            friend: None,
            played: false,
            // 12/17: 冬至が近い
            at: At {
                now: AT.now + 5 * 86_400,
                ..AT
            },
        }
    }

    #[test]
    fn kinds_do_not_repeat_and_unusable_ones_never_come() {
        let s = Seeds::new(&[], None);
        let mut x = 12345usize;
        let mut rnd = |n: usize| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) % n
        };
        let mut seen: Vec<Seed> = Vec::new();
        for _ in 0..200 {
            let p = s.pick(&pick(&["クロ", "シロ"]), &mut rnd);
            assert!(!["news", "weather", "friend", "user_recent"].contains(&p.kind));
            assert!(!p.data.contains('{'), "{}", p.data);
            if let Some(l) = seen.last() {
                assert!(l.kind != p.kind && l.style != p.style);
            }
            seen.push(p);
        }
        for k in ["season", "odd", "own_day", "memory"] {
            assert!(seen.iter().any(|p| p.kind == k), "{k}");
        }
        // 1 人のときは、2 人がそろう話・話し方を選ばない
        for _ in 0..100 {
            let p = s.pick(&pick(&["クロ"]), &mut rnd);
            assert!(!p.data.contains("{b}") && !p.style.contains("しりとり"));
        }
    }

    #[test]
    fn seasons_near_today() {
        let s = Seeds::new(&[], None);
        // 12/12: いちばん近いのは 12/21 だが、7 日より先
        assert_eq!(s.season(AT), None);
        let day = |d: i64| At {
            now: AT.now + d * 86_400,
            ..AT
        };
        assert_eq!(
            s.season(day(5)).unwrap(),
            "冬至（柚子湯・かぼちゃ）（4 日後）"
        );
        assert_eq!(s.season(day(13)).unwrap(), "クリスマス（今日）");
        assert_eq!(s.season(day(21)).unwrap(), "お正月（1 日前）");
    }

    #[test]
    fn user_lists_replace_whole_tables() {
        let l = lists(Some("[odd]\nitems = [\"ひとつ\"]\n[weights]\nodd = 1\n"));
        assert_eq!(l.odd.items, ["ひとつ"]);
        assert_eq!(l.weights.len(), 1);
        assert!(!l.styles.is_empty());
        // 形が違うものは使わない
        assert!(lists(Some("[odd]\nitems = 3\n")).odd.items.len() > 10);
        assert!(lists(Some("こわれた")).odd.items.len() > 10);
    }

    #[test]
    fn outside_data_is_read() {
        let xml = "<rss><channel><title>全体</title><item><title>A &amp; B</title></item>\
                   <item ><title><![CDATA[新作<<発表]]></title></item></channel></rss>";
        assert_eq!(titles(xml), ["A & B", "新作＜＜発表"]);
        let v = json!([{"timeSeries": [
            {"areas": [{"area": {"name": "大阪府"}, "weathers": ["晴れ　のち　くもり", "雨", "雨"]}]},
            {"areas": [{"pops": ["0", "10"]}]},
            {"areas": [{"temps": ["5", "12"]}]}]}]);
        assert_eq!(
            forecast_text("大阪府", &v).unwrap(),
            "天気予報（気象庁）: 大阪府（大阪府）\n今日: 晴れ のち くもり\n明日: 雨\n降水確率: 0・10%（6 時間ごと）\n気温: 5・12℃"
        );
        assert!(forecast_text("x", &json!({})).is_none());
        let at = |lat, lon| office(Location { lat, lon }).map(|o| o.1);
        assert_eq!(at(34.7, 135.5), Some("大阪府"));
        assert_eq!(at(51.5, 0.0), None);
    }

    /// 実際の気象庁の予報（`cargo test -- --ignored real_forecast --nocapture`）
    #[test]
    #[ignore]
    fn real_forecast() {
        let s = Seeds::new(&[], None);
        println!("{}", s.forecast(("130000", "東京都")).unwrap());
    }
}
