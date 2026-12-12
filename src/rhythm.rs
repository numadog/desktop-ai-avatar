//! PC を使った時間の記録（`active`）と、起動のあいさつ（`trigger: "start"`）の判断
//! （protocol.rs、`features` に `friends`）。
//!
//! - 操作していたまとまり: 15 分操作がなければ区切る。続いていれば 30 分ごとに区切って送る。
//!   スリープなどで観察が 2 分以上とぎれたら、最後に操作していた時刻で区切る。
//!   何のアプリを使っていたかは持たない・送らない。
//! - 起動のあいさつ: Windows にサインインして起動したとき（`--autostart`）、
//!   または 4 時間以上操作がなかったあとに初めて操作されたとき。1 日 3 回まで（1 日は 04:00 で区切る）。
//!
//! 最後に操作した時刻・途中のまとまり・今日のあいさつの回数は
//! `%LOCALAPPDATA%\desktop-ai-avatar\rhythm.json` に控える（アプリを閉じても、次の起動で続きから数える）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// これだけ操作がなければ、まとまりを区切る
pub const IDLE_SPLIT_SECS: i64 = 15 * 60;
/// 続いているまとまりも、この長さで区切って送る
pub const CHUNK_SECS: i64 = 30 * 60;
/// 観察がこれ以上とぎれたら（スリープ・休止）、そこで区切る
pub const GAP_SECS: i64 = 120;
/// これだけ離れていたら、戻ったときに起動のあいさつ
pub const AWAY_GREET_SECS: i64 = 4 * 3600;
/// 起動のあいさつは 1 日にこれまで
pub const GREET_PER_DAY: u32 = 3;
/// 1 日の区切り（04:00。深夜は前の日）
const DAY_START_SECS: i64 = 4 * 3600;
/// 控えのファイルに書く間隔（まとまりの始まり・区切りはすぐ書く）
const SAVE_EVERY_SECS: i64 = 60;

/// 判断の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// 操作していたまとまり（始まりの UNIX 秒と分）。`history_add` の `active` にして送る
    Active { start: i64, minutes: u32 },
    /// 起動のあいさつ（`away` は前に操作してから何分たったか。分からなければ None）
    Greet { away_mins: Option<u64> },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct State {
    /// 最後に操作していた時刻（UNIX 秒）
    last_active: Option<i64>,
    /// 送っていないまとまりの始まり
    span_start: Option<i64>,
    /// あいさつを数えている日（04:00 区切りの日付）と回数
    day: String,
    greeted: u32,
}

/// 操作の時間とあいさつを数える。時刻はすべて呼ぶ側が渡す（試験しやすいように）。
pub struct Rhythm {
    st: State,
    path: Option<PathBuf>,
    /// 時差（分）。日付の区切りに使う
    off_mins: i64,
    last_tick: Option<i64>,
    saved_at: i64,
}

impl Rhythm {
    /// 控えのファイルから読む（無ければ空）。
    pub fn load(off_mins: i64) -> Self {
        let path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("desktop-ai-avatar")
            .join("rhythm.json");
        let st = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Rhythm {
            st,
            path: Some(path),
            off_mins,
            last_tick: None,
            saved_at: 0,
        }
    }

    /// ファイルに書かない（試験用）。
    pub fn in_memory(off_mins: i64) -> Self {
        Rhythm {
            st: State::default(),
            path: None,
            off_mins,
            last_tick: None,
            saved_at: 0,
        }
    }

    /// 起動したとき。前回の途中のまとまりを送り、`autostart`（サインインして起動）ならあいさつする。
    pub fn launch(&mut self, now: i64, autostart: bool) -> Vec<Out> {
        let mut out = Vec::new();
        // 前回閉じたときに途中だったまとまりは、最後に操作した時刻で区切る
        if let Some(start) = self.st.span_start.take()
            && let Some(end) = self.st.last_active
        {
            out.extend(span(start, end));
        }
        if autostart && self.can_greet(now) {
            let away_mins = self.st.last_active.map(|la| (now - la).max(0) as u64 / 60);
            out.push(Out::Greet { away_mins });
            // すぐあとの観察で「4 時間ぶり」と二重にあいさつしないよう、今を最後の操作にする
            self.st.last_active = Some(now);
        }
        self.save(now);
        out
    }

    /// 観察 1 回（5 秒ごと）。`present` は席にいる（直近 1 分に操作した、またはゲーム中）、
    /// `last_input` は最後に操作した時刻（UNIX 秒。ゲーム中は今）。
    pub fn tick(&mut self, now: i64, present: bool, last_input: i64) -> Vec<Out> {
        let mut out = Vec::new();
        let mut dirty = false;
        // スリープなどで観察がとぎれたら、最後に操作していた時刻で区切る
        if self.last_tick.is_some_and(|t| now - t > GAP_SECS)
            && let Some(start) = self.st.span_start.take()
        {
            out.extend(span(start, self.st.last_active.unwrap_or(start)));
            dirty = true;
        }
        self.last_tick = Some(now);
        if let Some(start) = self.st.span_start {
            if now - last_input >= IDLE_SPLIT_SECS {
                // 15 分操作がない: 最後に操作した時刻で区切る
                self.st.span_start = None;
                out.extend(span(start, last_input.max(start)));
                dirty = true;
            } else if now - start >= CHUNK_SECS {
                // 続いている: 30 分ぶんを送って、続きを数える
                out.push(Out::Active {
                    start,
                    minutes: (CHUNK_SECS / 60) as u32,
                });
                self.st.span_start = Some(start + CHUNK_SECS);
                dirty = true;
            }
        }
        if present {
            if self
                .st
                .last_active
                .is_some_and(|la| now - la >= AWAY_GREET_SECS)
                && self.can_greet(now)
            {
                let away = self.st.last_active.map(|la| (now - la) as u64 / 60);
                out.push(Out::Greet { away_mins: away });
                dirty = true;
            }
            self.st.last_active = Some(now);
            if self.st.span_start.is_none() {
                self.st.span_start = Some(last_input.min(now));
                dirty = true;
            }
        }
        if dirty || now - self.saved_at >= SAVE_EVERY_SECS {
            self.save(now);
        }
        out
    }

    /// 今日（04:00 区切り）のあいさつの回数に余裕があれば数えて true。
    fn can_greet(&mut self, now: i64) -> bool {
        let day = crate::sync::local_date(now - DAY_START_SECS, self.off_mins);
        if self.st.day != day {
            self.st.day = day;
            self.st.greeted = 0;
        }
        if self.st.greeted >= GREET_PER_DAY {
            return false;
        }
        self.st.greeted += 1;
        true
    }

    fn save(&mut self, now: i64) {
        self.saved_at = now;
        let Some(p) = &self.path else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string(&self.st) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, p);
            }
        }
    }
}

/// 区切ったまとまり（1 分に満たないものは送らない）。
fn span(start: i64, end: i64) -> Option<Out> {
    let secs = end - start;
    (secs >= 60).then(|| Out::Active {
        start,
        minutes: (secs / 60).min(1440) as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-09（水）10:00 JST
    const T0: i64 = 1_796_778_000;
    const JST: i64 = 540;

    /// `from` から `to` まで 5 秒ごとに、ずっと操作している観察を流す
    fn busy(r: &mut Rhythm, from: i64, to: i64) -> Vec<Out> {
        let mut out = Vec::new();
        let mut t = from;
        while t <= to {
            out.extend(r.tick(t, true, t));
            t += 5;
        }
        out
    }

    /// `from` から `to` まで、`last` を最後に操作がない観察を流す
    fn quiet(r: &mut Rhythm, from: i64, to: i64, last: i64) -> Vec<Out> {
        let mut out = Vec::new();
        let mut t = from;
        while t <= to {
            out.extend(r.tick(t, t - last < 60, last));
            t += 5;
        }
        out
    }

    #[test]
    fn splits_after_15_idle_minutes() {
        assert_eq!(sync_date(T0), "2026-12-09");
        let mut r = Rhythm::in_memory(JST);
        assert!(busy(&mut r, T0, T0 + 600).is_empty());
        // 10 分使って離れる。15 分たったら区切る
        let out = quiet(&mut r, T0 + 605, T0 + 600 + 15 * 60 + 5, T0 + 600);
        assert_eq!(
            out,
            vec![Out::Active {
                start: T0,
                minutes: 10
            }]
        );
        // 戻ってきたら新しいまとまり（4 時間たっていないのであいさつなし）
        let back = T0 + 3600;
        assert!(busy(&mut r, back, back + 60).is_empty());
    }

    #[test]
    fn long_use_is_sent_every_30_minutes() {
        let mut r = Rhythm::in_memory(JST);
        let out = busy(&mut r, T0, T0 + 65 * 60);
        assert_eq!(
            out,
            vec![
                Out::Active {
                    start: T0,
                    minutes: 30
                },
                Out::Active {
                    start: T0 + 1800,
                    minutes: 30
                },
            ]
        );
    }

    #[test]
    fn sleep_closes_the_span_at_the_last_input() {
        let mut r = Rhythm::in_memory(JST);
        busy(&mut r, T0, T0 + 300);
        // 2 時間のスリープ（観察がとぎれる）から戻る
        let out = r.tick(T0 + 300 + 7200, true, T0 + 300 + 7200);
        assert_eq!(
            out,
            vec![Out::Active {
                start: T0,
                minutes: 5
            }]
        );
    }

    #[test]
    fn greets_after_4_hours_away_up_to_3_times_a_day() {
        let mut r = Rhythm::in_memory(JST);
        busy(&mut r, T0, T0 + 60);
        let mut greets = 0;
        let mut t = T0 + 60;
        for _ in 0..5 {
            t += 4 * 3600 + 60;
            let out = r.tick(t, true, t);
            greets += out
                .iter()
                .filter(|o| matches!(o, Out::Greet { away_mins: Some(m) } if *m >= 240))
                .count();
        }
        // 10:01 → 14:02 → 18:03 → 22:04（3 回）→ 翌 02:05（まだ 12/9 の 04:00 区切りの日）→ 06:06（新しい日）
        assert_eq!(greets, 4);
    }

    #[test]
    fn autostart_greets_once_and_closes_the_previous_span() {
        let mut r = Rhythm::in_memory(JST);
        busy(&mut r, T0, T0 + 600);
        // アプリを閉じた（途中のまとまりが残る）→ 翌朝サインインして起動
        let next = T0 + 20 * 3600;
        let mut r2 = Rhythm {
            st: r.st.clone(),
            ..Rhythm::in_memory(JST)
        };
        let out = r2.launch(next, true);
        assert_eq!(
            out,
            vec![
                Out::Active {
                    start: T0,
                    minutes: 10
                },
                Out::Greet {
                    away_mins: Some(20 * 60 - 10)
                },
            ]
        );
        // 起動直後の操作で二重にあいさつしない
        assert!(
            busy(&mut r2, next + 5, next + 60)
                .iter()
                .all(|o| !matches!(o, Out::Greet { .. }))
        );
        // 手で起動し直したときはあいさつしない
        let mut r3 = Rhythm {
            st: r2.st.clone(),
            ..Rhythm::in_memory(JST)
        };
        assert!(
            r3.launch(next + 120, false)
                .iter()
                .all(|o| !matches!(o, Out::Greet { .. }))
        );
    }

    #[test]
    fn first_launch_without_history_greets_without_away() {
        let mut r = Rhythm::in_memory(JST);
        assert_eq!(r.launch(T0, true), vec![Out::Greet { away_mins: None }]);
    }

    fn sync_date(t: i64) -> String {
        crate::sync::local_date(t, JST)
    }
}
