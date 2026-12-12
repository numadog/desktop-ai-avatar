//! 記録から自動で作る記憶の項目（AI は使わない）と、いつもの時間との比べ方。
//!
//! - 生活リズム（a-rhythm）: PC を使っていることの多い時間帯（平日・休日）
//! - 最近のゲーム（a-games）: この 30 日によく遊んだゲーム
//!
//! どちらも `/memory stop` で止められる。1 日は 04:00 で区切るので、時刻は 4〜27 時で数える。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::history::{History, What};
use super::store::{At, DAY, Store};
use super::text::{clean, key};
use crate::protocol::AutoItem;

const FILE: &str = "auto.json";
const HOUR: i64 = 3600;
/// この割合を超える日に使っていた時間帯を「いつもの」とする
const SHARE: f64 = 0.4;
/// 記録がこれだけの日数たまるまで、リズムは言わない
const MIN_DAYS: usize = 7;
const WINDOW: i64 = 28 * DAY;

/// 04:00 区切りの日（通し番号）
fn day_of(t: i64, at: At) -> i64 {
    (t + at.off * 60 - 4 * HOUR).div_euclid(DAY)
}

/// その日の何時か（4.0〜28.0）
fn hour_of(t: i64, at: At) -> f64 {
    (t + at.off * 60 - 4 * HOUR).rem_euclid(DAY) as f64 / HOUR as f64 + 4.0
}

/// 土日か（1970-01-01 は木曜）
fn off_day(d: i64) -> bool {
    matches!((d + 4).rem_euclid(7), 0 | 6)
}

#[derive(Default)]
struct Day {
    hours: BTreeSet<i64>,
    start: i64,
    minutes: u32,
}

/// PC を使っていた記録のまとめ
pub struct Rhythm {
    at: At,
    days: BTreeMap<i64, Day>,
    today: i64,
}

impl Rhythm {
    pub fn new(h: &History, at: At) -> Self {
        let mut days: BTreeMap<i64, Day> = BTreeMap::new();
        for e in h.entries.iter().filter(|e| e.t >= at.now - WINDOW) {
            let What::Active { minutes } = e.what else {
                continue;
            };
            let d = days.entry(day_of(e.t, at)).or_default();
            d.start = if d.minutes == 0 {
                e.t
            } else {
                d.start.min(e.t)
            };
            d.minutes += minutes;
            let (mut t, end) = (e.t, e.t + i64::from(minutes) * 60);
            while t < end {
                days.entry(day_of(t, at))
                    .or_default()
                    .hours
                    .insert(hour_of(t, at) as i64);
                t = (t.div_euclid(HOUR) + 1) * HOUR;
            }
        }
        Rhythm {
            at,
            days,
            today: day_of(at.now, at),
        }
    }

    /// 最初の記録から昨日までの、平日または休日の日
    fn past(&self, off: bool) -> Vec<i64> {
        let first = self.days.keys().next().copied().unwrap_or(self.today);
        (first..self.today).filter(|d| off_day(*d) == off).collect()
    }

    fn ready(&self) -> bool {
        self.past(false).len() + self.past(true).len() >= MIN_DAYS
    }

    /// 「平日は 20〜25 時、休日は 10〜12 時・20〜26 時ごろに PC を使う」。言えることが無ければ空。
    pub fn text(&self) -> String {
        if !self.ready() {
            return String::new();
        }
        let mut parts = Vec::new();
        for (off, label) in [(false, "平日"), (true, "休日")] {
            let days = self.past(off);
            if days.len() < 2 {
                continue;
            }
            let usual = |h: i64| {
                let n = days
                    .iter()
                    .filter(|d| self.days.get(d).is_some_and(|x| x.hours.contains(&h)))
                    .count();
                n as f64 / days.len() as f64 > SHARE
            };
            let (mut ranges, mut start) = (Vec::new(), None);
            for h in 4..=28 {
                match (h < 28 && usual(h), start) {
                    (true, None) => start = Some(h),
                    (false, Some(s)) => {
                        ranges.push(format!("{s}〜{h} 時"));
                        start = None;
                    }
                    _ => {}
                }
            }
            if !ranges.is_empty() {
                parts.push(format!("{label}は {}", ranges.join("・")));
            }
        }
        if parts.is_empty() {
            return String::new();
        }
        format!("{}ごろに PC を使う", parts.join("、"))
    }

    /// 使い始めた時刻を、いつも（同じ平日・休日のまん中の値）と比べた差（時間。マイナスなら早い）。2 時間未満なら None。
    fn start_diff(&self, t: i64) -> Option<i64> {
        if !self.ready() {
            return None;
        }
        let mut starts: Vec<f64> = self
            .past(off_day(day_of(t, self.at)))
            .iter()
            .filter_map(|d| self.days.get(d))
            .filter(|d| d.minutes > 0)
            .map(|d| hour_of(d.start, self.at))
            .collect();
        if starts.len() < 3 {
            return None;
        }
        starts.sort_by(f64::total_cmp);
        let diff = (hour_of(t, self.at) - starts[starts.len() / 2]).round() as i64;
        (diff.abs() >= 2).then_some(diff)
    }

    /// 雑談に添える「今日 PC を使った時間」
    pub fn today_pc(&self) -> Option<String> {
        let d = self.days.get(&self.today).filter(|d| d.minutes > 0)?;
        let mut notes = Vec::new();
        if let Some(diff) = self.start_diff(d.start) {
            let how = if diff < 0 { "早く" } else { "遅く" };
            notes.push(format!("いつもより {} 時間{how}始めた", diff.abs()));
        }
        let past: Vec<u32> = self
            .past(off_day(self.today))
            .iter()
            .filter_map(|x| self.days.get(x))
            .map(|x| x.minutes)
            .filter(|m| *m > 0)
            .collect();
        if self.ready() && past.len() >= 3 {
            let usual = f64::from(past.iter().sum::<u32>()) / past.len() as f64;
            if f64::from(d.minutes) > (usual * 1.5).max(60.0) {
                notes.push("いつもより長い".into());
            }
        }
        let note = if notes.is_empty() {
            String::new()
        } else {
            format!("（{}）", notes.join("、"))
        };
        Some(format!("- 今日 PC を使った時間: 約 {} 分{note}", d.minutes))
    }

    /// 起動のあいさつに添える「前回からどれだけたったか・いつもと比べて早いか」
    pub fn greeting(&self, away_mins: Option<u64>) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(m) = away_mins.filter(|m| *m >= 60) {
            let ago = if m < 1440 {
                format!("{} 時間ぶり", m / 60)
            } else {
                format!("{} 日ぶり", m / 1440)
            };
            v.push(format!("- 前回 PC が使われてから: {ago}"));
        }
        if let Some(d) = self.start_diff(self.at.now) {
            let how = if d < 0 { "早い" } else { "遅い" };
            v.push(format!(
                "- 使い始めた時間: いつもより {} 時間{how}",
                d.abs()
            ));
        }
        v
    }
}

/// 自動の項目の種類（`/memory stop` の名前, id）
const KINDS: [(&str, &str); 2] = [("rhythm", "a-rhythm"), ("games", "a-games")];

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    /// 作った日（04:00 区切りの通し番号）
    day: i64,
    /// 止めている項目（rhythm / games）
    off: BTreeSet<String>,
    /// 種類 → 文
    items: BTreeMap<String, String>,
}

#[derive(Default)]
pub struct Auto {
    d: Data,
    store: Store,
}

impl Auto {
    pub fn load(store: &Store) -> Self {
        Auto {
            d: store.load(FILE),
            store: store.clone(),
        }
    }

    fn save(&self) {
        self.store.save(FILE, &self.d);
    }

    /// 1 日 1 回作り直す（`force` ならいつでも）。
    pub fn refresh(&mut self, h: &History, at: At, force: bool) {
        let today = day_of(at.now, at);
        if self.d.day == today && !force {
            return;
        }
        self.d.day = today;
        let mut played: BTreeMap<String, (String, u32)> = BTreeMap::new();
        for e in &h.entries {
            if let What::UserPlayed { game, minutes } = &e.what {
                let g = played.entry(key(game)).or_default();
                g.0 = clean(game, 60);
                g.1 += minutes;
            }
        }
        let mut top: Vec<(String, u32)> = played.into_values().collect();
        top.sort_by_key(|g| std::cmp::Reverse(g.1));
        top.truncate(3);
        let games: Vec<String> = top.into_iter().map(|g| g.0).collect();
        let games = if games.is_empty() {
            String::new()
        } else {
            format!("最近よく遊ぶゲーム: {}", games.join("、"))
        };
        for (kind, text) in [("rhythm", Rhythm::new(h, at).text()), ("games", games)] {
            if text.is_empty() {
                self.d.items.remove(kind);
            } else {
                self.d.items.insert(kind.into(), text);
            }
        }
        self.save();
    }

    /// 一覧（まだ作れていない項目も、止めていれば見せる）
    pub fn listing(&self) -> Vec<AutoItem> {
        KINDS
            .iter()
            .filter_map(|(kind, id)| {
                let text = self.d.items.get(*kind).cloned().unwrap_or_default();
                let on = !self.d.off.contains(*kind);
                (!text.is_empty() || !on).then(|| AutoItem {
                    id: id.to_string(),
                    text,
                    on,
                })
            })
            .collect()
    }

    /// プロンプトに入れる行（止めていないもの）
    pub fn lines(&self) -> Vec<String> {
        KINDS
            .iter()
            .filter(|(kind, _)| !self.d.off.contains(*kind))
            .filter_map(|(kind, _)| self.d.items.get(*kind).cloned())
            .collect()
    }

    pub fn is_on(&self, kind: &str) -> bool {
        !self.d.off.contains(kind)
    }

    /// 止める・戻す（`kind` は rhythm / games か、その id）。知らない種類は何もしない。
    pub fn set(&mut self, kind: &str, on: bool) {
        let Some((kind, _)) = KINDS.iter().find(|(k, id)| *k == kind || *id == kind) else {
            return;
        };
        if on {
            self.d.off.remove(*kind);
        } else {
            self.d.off.insert(kind.to_string());
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::super::history::tests::{AT, ev};
    use super::*;
    use serde_json::{Value, json};

    /// 20 日分、毎晩 20 時から 3 時間使った記録（AT は土曜の 21 時）
    fn evenings() -> History {
        let mut h = History::default();
        let evs: Vec<Value> = (1..=20)
            .map(|d| ev(d * 1440 + 60, json!({"k": "active", "minutes": 180})))
            .collect();
        h.add(&evs, AT);
        h
    }

    #[test]
    fn usual_hours_and_differences() {
        let h = evenings();
        assert_eq!(
            Rhythm::new(&h, AT).text(),
            "平日は 20〜23 時、休日は 20〜23 時ごろに PC を使う"
        );
        // いつもどおりの時間なら、時間のことは何も渡さない
        assert!(Rhythm::new(&h, AT).greeting(Some(30)).is_empty());
        let morning = At {
            now: AT.now - 11 * HOUR,
            ..AT
        };
        assert_eq!(
            Rhythm::new(&h, morning).greeting(Some(3 * 1440)),
            [
                "- 前回 PC が使われてから: 3 日ぶり",
                "- 使い始めた時間: いつもより 10 時間早い"
            ]
        );
        // 記録が 1 週間に足りないうちは、リズムを言わない
        let mut few = History::default();
        few.add(&[ev(1440, json!({"k": "active", "minutes": 60}))], AT);
        assert!(Rhythm::new(&few, AT).text().is_empty());
        assert!(Rhythm::new(&few, AT).today_pc().is_none());
        few.add(&[ev(60, json!({"k": "active", "minutes": 50}))], AT);
        assert_eq!(
            Rhythm::new(&few, AT).today_pc().unwrap(),
            "- 今日 PC を使った時間: 約 50 分"
        );
    }

    #[test]
    fn auto_items_can_be_stopped() {
        let mut h = evenings();
        h.add(
            &[ev(
                3,
                json!({"k": "user_played", "game": "ほしぞらクエスト", "minutes": 30}),
            )],
            AT,
        );
        let mut a = Auto::default();
        a.refresh(&h, AT, false);
        assert_eq!(a.lines().len(), 2);
        a.set("a-rhythm", false);
        assert_eq!(a.lines(), ["最近よく遊ぶゲーム: ほしぞらクエスト"]);
        assert!(a.listing().iter().any(|i| i.id == "a-rhythm" && !i.on));
        a.set("rhythm", true);
        assert_eq!(a.lines().len(), 2);
    }
}
