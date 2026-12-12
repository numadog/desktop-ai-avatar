//! 出来事の記録（フレンドが遊び始めた・自分が遊んだ・通知が来た・PC を使っていた・話した話題）。
//!
//! 通知の本文は持たない。30 日で捨てる。反応（react）の材料を数えるのと、友達のメモ・自動の項目を作るのに使う。

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::react::{Event, Kind as React};
use super::store::{At, DAY, Store};
use super::text::{LONG, SHORT, clean, key};

const FILE: &str = "history.json";
pub const KEEP: i64 = 30 * DAY;
const MAX: usize = 20_000;
/// 反応に添える「これまでの記録」の上限（うち、前に話したこと）
const CONTEXT_MAX: usize = 24;
const TOPICS_MAX: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum What {
    FriendPlaying {
        friend: String,
        game: String,
        app: String,
    },
    UserPlayed {
        game: String,
        minutes: u32,
    },
    Active {
        minutes: u32,
    },
    Notice {
        app: String,
        /// dm / group / channel / announce / other
        place: String,
        sender: String,
        channel: String,
        group: String,
    },
    Topic {
        kind: String,
        about: String,
        topic: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub eid: String,
    pub t: i64,
    #[serde(flatten)]
    pub what: What,
}

/// 反応に添える事実と、前に話したこと
#[derive(Debug, Default, Clone)]
pub struct Context {
    pub facts: Vec<String>,
    /// ユーザー自身が遊んだゲーム（雑談では、それが話題のときだけ使う）
    pub user_games: Vec<String>,
    pub topics: Vec<String>,
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<Entry>,
    /// 変わるたびに増える（友達のメモを作り直す目印）
    pub version: u64,
    /// 覚えない人（キー）
    pub excluded: HashSet<String>,
    store: Store,
}

fn text(v: &Value, name: &str, max: usize) -> String {
    clean(v[name].as_str().unwrap_or(""), max)
}

/// 分（1〜1440）。0・数でないものは None。
fn minutes(v: &Value) -> Option<u32> {
    let n = v["minutes"].as_f64()?.round().clamp(0.0, 1440.0) as u32;
    (n > 0).then_some(n)
}

impl Entry {
    /// 画面側から届いた 1 件（`history_add`）。形が違う・30 日より古いものは None。
    fn parse(v: &Value, at: At) -> Option<Entry> {
        let eid = v["eid"].as_str().filter(|e| {
            (1..=64).contains(&e.len())
                && e.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        })?;
        let t = crate::sync::parse_iso(v["t"].as_str()?)?;
        if t < at.now - KEEP {
            return None;
        }
        let game = || Some(text(v, "game", LONG)).filter(|g| !g.is_empty());
        let what = match v["k"].as_str()? {
            "friend_playing" => What::FriendPlaying {
                friend: text(v, "friend", SHORT),
                game: game()?,
                app: text(v, "app", 40),
            },
            "user_played" => What::UserPlayed {
                game: game()?,
                minutes: minutes(v)?,
            },
            "active" => What::Active {
                minutes: minutes(v)?,
            },
            "notice" => What::Notice {
                app: text(v, "app", 40),
                place: match v["place"].as_str().unwrap_or("") {
                    p @ ("dm" | "group" | "channel" | "announce") => p.to_string(),
                    _ => "other".into(),
                },
                sender: text(v, "sender", SHORT),
                channel: text(v, "channel", SHORT),
                group: text(v, "group", SHORT),
            },
            _ => return None,
        };
        Some(Entry {
            eid: eid.to_string(),
            t: t.min(at.now),
            what,
        })
    }

    /// 誰についての記録か（キー。覚えない人を除くため）
    fn who(&self) -> String {
        match &self.what {
            What::FriendPlaying { friend, .. } => key(friend),
            What::Notice { sender, .. } => key(sender),
            What::Topic { about, .. } => key(about),
            _ => String::new(),
        }
    }
}

impl History {
    pub fn load(store: &Store, at: At) -> Self {
        let mut h = History {
            entries: store.load(FILE),
            store: store.clone(),
            ..Default::default()
        };
        h.expire(at);
        h
    }

    fn expire(&mut self, at: At) {
        self.entries.retain(|e| e.t >= at.now - KEEP);
        let over = self.entries.len().saturating_sub(MAX);
        self.entries.drain(..over);
    }

    fn changed(&mut self) {
        self.version += 1;
        self.store.save(FILE, &self.entries);
    }

    /// 足す。（新しく足した・重複・不正）の件数を返す。
    pub fn add(&mut self, events: &[Value], at: At) -> (u32, u32, u32) {
        let (mut added, mut dup, mut bad) = (0, 0, 0);
        for v in events.iter().take(crate::sync::HISTORY_BATCH) {
            let Some(e) = Entry::parse(v, at) else {
                bad += 1;
                continue;
            };
            let who = e.who();
            if !who.is_empty() && self.excluded.contains(&who) {
                continue;
            }
            let window = if matches!(e.what, What::FriendPlaying { .. }) {
                300
            } else {
                120
            };
            if self
                .entries
                .iter()
                .rev()
                .take(2000)
                .any(|o| o.eid == e.eid && (o.t - e.t).abs() <= window)
            {
                dup += 1;
                continue;
            }
            self.entries.push(e);
            added += 1;
        }
        if added > 0 {
            self.entries.sort_by_key(|e| e.t);
            self.expire(at);
            self.changed();
        }
        (added, dup, bad)
    }

    /// 話した話題のラベルを控える。
    pub fn add_topic(&mut self, kind: &str, about: &str, topic: &str, at: At) {
        let topic = clean(topic, 40);
        if topic.is_empty() || self.excluded.contains(&key(about)) {
            return;
        }
        self.entries.push(Entry {
            eid: String::new(),
            t: at.now,
            what: What::Topic {
                kind: kind.to_string(),
                about: clean(about, LONG),
                topic,
            },
        });
        self.expire(at);
        self.changed();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.changed();
    }

    /// その人の記録を全部消す。
    pub fn forget(&mut self, who: &str) {
        let n = self.entries.len();
        self.entries.retain(|e| e.who() != who);
        if self.entries.len() != n {
            self.changed();
        }
    }

    /// この 7 日にユーザーがそのゲームを遊んだ時間の行
    fn played(&self, game: &str, at: At) -> Option<String> {
        let k = key(game);
        let ms: Vec<(i64, u32)> = self
            .week(at)
            .filter_map(|e| match &e.what {
                What::UserPlayed { game, minutes } if key(game) == k => Some((e.t, *minutes)),
                _ => None,
            })
            .collect();
        let last = ms.last()?.0;
        let sum: u32 = ms.iter().map(|m| m.1).sum();
        Some(format!(
            "- ユーザー自身が「{game}」を遊んだ時間: 7 日で {sum} 分（最後は{}）",
            at.ago(last)
        ))
    }

    fn week(&self, at: At) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.t >= at.now - 7 * DAY)
    }

    /// 前に話したこと。`about` が空なら雑談の話題、そうでなければそれについて話したこと。
    fn topics(&self, about: &[String], at: At) -> Vec<String> {
        self.entries
            .iter()
            .rev()
            .filter_map(|e| {
                let What::Topic {
                    kind,
                    about: a,
                    topic,
                } = &e.what
                else {
                    return None;
                };
                if about.is_empty() {
                    (kind == "chatter").then(|| format!("- 雑談（{}）: {topic}", at.ago(e.t)))
                } else {
                    (kind != "chatter" && about.contains(&key(a)))
                        .then(|| format!("- {a} について（{}）: {topic}", at.ago(e.t)))
                }
            })
            .take(TOPICS_MAX)
            .collect()
    }

    /// 反応に添える事実を数える（AI は使わない）。
    pub fn context(&self, ev: &Event, at: At) -> Context {
        let mut c = Context::default();
        match &ev.kind {
            // 曲・動画のことは何も記録しないので、数えるものも無い
            React::Media { .. } | React::Other(_) => {}
            React::Friend { friends, game } => {
                // 反応しているその出来事は、たいてい記録に入ったばかり。「前」には数えない
                let before = at.now - 600;
                for f in friends.iter().take(3) {
                    let prev: Vec<i64> = self
                        .week(at)
                        .filter(|e| {
                            e.t < before
                                && matches!(&e.what, What::FriendPlaying { friend, game: g, .. }
                                    if friend == f && key(g) == key(game))
                        })
                        .map(|e| e.t)
                        .collect();
                    if let Some(last) = prev.last() {
                        c.facts.push(format!(
                            "- フレンド {f} が「{game}」を始めた回数: 7 日で {} 回（最後は{}）",
                            prev.len(),
                            at.ago(*last)
                        ));
                    }
                }
                let mut others: Vec<&str> = Vec::new();
                for e in self.week(at).rev().filter(|e| e.t >= at.now - 3 * 3600) {
                    if let What::FriendPlaying {
                        friend, game: g, ..
                    } = &e.what
                        && key(g) == key(game)
                        && !friend.is_empty()
                        && !friends.contains(friend)
                        && !others.contains(&friend.as_str())
                    {
                        others.push(friend);
                    }
                }
                if !others.is_empty() {
                    others.truncate(10);
                    c.facts.push(format!(
                        "- 「{game}」をこの 3 時間に始めたほかのフレンド: {}",
                        others.join("、")
                    ));
                }
                c.facts.extend(self.played(game, at));
                c.topics = self.topics(&[key(game)], at);
            }
            React::Notices { items, .. } => {
                let mut senders: Vec<(&str, usize)> = Vec::new();
                for it in items.iter().filter(|i| !i.sender.is_empty()) {
                    match senders.iter_mut().find(|s| s.0 == it.sender) {
                        Some(s) => s.1 += 1,
                        None => senders.push((&it.sender, 1)),
                    }
                }
                let mut abouts: Vec<String> = senders.iter().map(|s| key(s.0)).collect();
                abouts.push(key(&ev.about()));
                c.topics = self.topics(&abouts, at);
                senders.sort_by_key(|s| std::cmp::Reverse(s.1));
                for (s, _) in senders.iter().take(3) {
                    let n = self
                        .week(at)
                        .filter(|e| matches!(&e.what, What::Notice { sender, .. } if sender == s))
                        .count();
                    if n > 0 {
                        c.facts
                            .push(format!("- 送り主 {s} から届いた通知: 7 日で {n} 件"));
                    }
                }
            }
            React::Chatter { playing, .. } => {
                let mut games: BTreeMap<String, (String, u32)> = BTreeMap::new();
                for e in self.week(at) {
                    if let What::UserPlayed { game, minutes } = &e.what {
                        let g = games.entry(key(game)).or_default();
                        g.0 = game.clone();
                        g.1 += minutes;
                    }
                }
                let mut games: Vec<(String, u32)> = games.into_values().collect();
                games.sort_by_key(|g| std::cmp::Reverse(g.1));
                c.user_games.extend(self.played(playing, at));
                for (g, _) in games.iter().take(3).filter(|g| key(&g.0) != key(playing)) {
                    c.user_games.extend(self.played(g, at));
                }
                c.topics = self.topics(&[], at);
            }
        }
        c.facts.truncate(CONTEXT_MAX - c.topics.len());
        c
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// 2026-12-12（土）21:00 の日本
    pub const AT: At = At {
        now: 1_797_076_800,
        off: 540,
    };

    /// 今から `mins` 分前の記録
    pub fn ev(mins: i64, mut v: Value) -> Value {
        v["t"] = json!(crate::sync::iso_at(AT.now - mins * 60, AT.off));
        if v["eid"].is_null() {
            v["eid"] = json!(format!("e{mins}"));
        }
        v
    }

    #[test]
    fn clock_is_what_the_tests_say() {
        assert_eq!(
            crate::sync::iso_at(AT.now, AT.off),
            "2026-12-12T21:00:00+09:00"
        );
        assert_eq!(
            crate::sync::parse_iso("2026-12-12T21:00:00+09:00"),
            Some(AT.now)
        );
        assert_eq!(crate::sync::parse_iso("2026-12-12T12:00:00Z"), Some(AT.now));
        assert_eq!(crate::sync::parse_iso("2026-12-12T21:00:00"), None);
        assert_eq!(crate::sync::parse_iso("きょう"), None);
    }

    #[test]
    fn events_are_checked_counted_and_expire() {
        let dir = std::env::temp_dir().join(format!("daa-history-{}", std::process::id()));
        let store = Store(Some(dir.clone()));
        let mut h = History::load(&store, AT);
        h.excluded.insert("はなこ".into());
        let notice = json!({"k": "notice", "app": "Discord", "place": "dm", "sender": "たろう", "body": "ひみつ"});
        let got = h.add(
            &[
                ev(3, notice.clone()),
                ev(2, json!({"eid": "e3", "k": "notice", "app": "Discord", "place": "dm", "sender": "たろう"})),
                ev(60 * 24 * 31, notice.clone()),
                ev(5, json!({"k": "notice", "place": "dm", "sender": "はなこ"})),
                ev(6, json!({"k": "user_played", "game": "ほしぞらクエスト", "minutes": 30})),
                ev(7, json!({"k": "user_played", "game": "", "minutes": 30})),
                json!({"k": "active"}),
            ],
            AT,
        );
        assert_eq!(got, (2, 1, 3));
        // 本文は残さない・読み直しても同じ
        let saved = std::fs::read_to_string(dir.join("history.json")).unwrap();
        assert!(!saved.contains("ひみつ"));
        assert_eq!(History::load(&store, AT).entries, h.entries);
        let later = At {
            now: AT.now + KEEP,
            ..AT
        };
        assert!(History::load(&store, later).entries.is_empty());
        h.forget("たろう");
        assert_eq!(h.entries.len(), 1);
        std::fs::write(dir.join("history.json"), "{こわれた").unwrap();
        assert!(History::load(&store, AT).entries.is_empty());
        assert!(dir.join("history.json.broken").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn context_counts_what_happened_before() {
        let mut h = History::default();
        let play = |m, who: &str| {
            ev(
                m,
                json!({"k": "friend_playing", "friend": who, "game": "ほしぞらクエスト", "app": "Steam"}),
            )
        };
        h.add(
            &[
                play(60 * 24 * 2, "たろう"),
                play(60 * 24 + 1, "たろう"),
                play(1, "たろう"),
                play(90, "じろう"),
                ev(
                    300,
                    json!({"k": "user_played", "game": "ほしぞらクエスト", "minutes": 45}),
                ),
            ],
            AT,
        );
        h.add_topic("friend_playing", "ほしぞらクエスト", "新章の話", AT);
        h.add_topic("chatter", "雑談", "雲の使い道", AT);
        let ev = Event::parse(
            &json!({"kind": "friend_playing", "friend": "たろう", "game": "ほしぞらクエスト"}),
        )
        .unwrap();
        let c = h.context(&ev, AT);
        assert_eq!(c.facts.len(), 3, "{:?}", c.facts);
        assert!(c.facts[0].contains("たろう") && c.facts[0].contains("7 日で 2 回（最後は昨日）"));
        assert!(c.facts[1].ends_with("じろう") && c.facts[2].contains("45 分"));
        assert_eq!(c.topics, ["- ほしぞらクエスト について（今日）: 新章の話"]);
        let ev = Event::parse(&json!({"kind": "chatter", "trigger": "timer"})).unwrap();
        let c = h.context(&ev, AT);
        assert!(c.facts.is_empty() && c.user_games.len() == 1);
        assert_eq!(c.topics, ["- 雑談（今日）: 雲の使い道"]);
    }
}
