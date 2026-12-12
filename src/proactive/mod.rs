//! キャラが自分から話す（時報・ふとしたひとこと・おかえり・ゲームの始まりと遊びすぎ）。
//!
//! - `Planner`（このファイル）: 観察（時刻・操作していない時間・前面のゲーム）から「いま何を言うか」を決める。
//!   Win32 に触らないので、時計を進めながら試験できる
//! - `probe`: Windows から観察を取る（最後の操作・前面の窓の exe・ゲームの名前）
//! - `lines`: 言うことの台本（決まり文句はパックの lines.toml。無ければ AI に任せる）
//!
//! 通知（Discord・Steam など）の読み上げは notify/・steam/。

pub mod lines;
#[cfg(windows)]
pub mod probe;

use crate::config::ProactiveConfig;

/// 遊んでいるゲーム。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    /// 同じゲームかどうかの判定用（exe のフルパスを小文字にしたもの）
    pub id: String,
    /// 呼び名（Steam のライブラリの名前など）
    pub name: String,
}

/// その時の時刻（ローカル時刻）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// 日付（年月日を 1 つの数に。時報の重複よけ）
    pub day: u32,
    pub hour: u8,
    pub minute: u8,
}

/// 5 秒ごとの観察。
#[derive(Debug, Clone)]
pub struct Obs {
    /// 単調に進む秒（起動からの秒など）
    pub t: u64,
    pub clock: Clock,
    /// キーボードとマウスに最後に触ってからの秒
    pub idle_secs: u64,
    /// 前面にあるゲーム
    pub game: Option<Game>,
}

/// 言うこと。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    TimeSignal {
        hour: u8,
    },
    WelcomeBack {
        away_mins: u64,
    },
    GameStarted {
        name: String,
    },
    GameLong {
        name: String,
        mins: u64,
    },
    Chatter,
    /// 起動のあいさつ（サインインして起動・4 時間ぶり。friends のあるサーバーだけ。Planner は出さない）
    Start {
        away_mins: Option<u64>,
    },
}

struct GameSession {
    game: Game,
    start: u64,
    last_seen: u64,
    announced: bool,
    next_reminder: u64,
}

pub struct Planner {
    cfg: ProactiveConfig,
    /// 最後に時報を言った（日, 時）。言えなかった時も入れて、遅れて言わない
    last_signal: Option<(u32, u8)>,
    /// 席を外し始めた時刻（t）
    away_since: Option<u64>,
    next_chatter: u64,
    game: Option<GameSession>,
    last_spoke: Option<u64>,
    rng: u64,
}

/// 時報を言ってよい「○時ちょうど」からの幅（分）。5 秒ごとに見るので、他の発言と重なっても間に合うように
const SIGNAL_WINDOW_MIN: u8 = 5;
/// ゲームが前面にこれだけ続いたら「始めた」とみなす（ランチャーの一瞬の窓などを除く）
const GAME_START_SECS: u64 = 60;

impl Planner {
    pub fn new(cfg: ProactiveConfig, t: u64, seed: u64) -> Self {
        let mut p = Planner {
            cfg,
            last_signal: None,
            away_since: None,
            next_chatter: 0,
            game: None,
            last_spoke: None,
            rng: seed | 1,
        };
        p.next_chatter = p.schedule_chatter(t);
        p
    }

    fn rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    fn schedule_chatter(&mut self, t: u64) -> u64 {
        let lo = self.cfg.chatter_min_minutes;
        let hi = self.cfg.chatter_max_minutes.max(lo);
        if lo == 0 {
            return u64::MAX;
        }
        let span = hi - lo + 1;
        t + (lo + self.rand() % span) * 60
    }

    /// 観察を 1 つ受け取って、言うことを返す（1 回に 1 つまで）。
    pub fn step(&mut self, o: &Obs) -> Option<Event> {
        let gaming = self.track_game(o);
        // ゲームのコントローラーの操作は「最後の操作」に入らないので、ゲーム中は席にいるとみなす
        let present = gaming || o.idle_secs < self.cfg.away_minutes * 60;

        // 候補を優先順に集める（言えなかったものは条件が続く限り次の回にまた出てくる）
        let mut candidates: Vec<Event> = Vec::new();

        // おかえり
        if !present {
            if self.away_since.is_none() {
                self.away_since = Some(o.t.saturating_sub(o.idle_secs));
            }
        } else if let Some(since) = self.away_since
            && o.idle_secs < 60
        {
            self.away_since = None;
            // 戻ってきたら、ふとしたひとことの予定も仕切り直す
            self.next_chatter = self.schedule_chatter(o.t);
            let away_mins = o.t.saturating_sub(o.idle_secs).saturating_sub(since) / 60;
            candidates.push(Event::WelcomeBack { away_mins });
        }

        // ゲームの始まり・遊びすぎ
        let announce_game = self.cfg.game_start;
        if let Some(g) = self.game.as_mut() {
            if !g.announced && o.t.saturating_sub(g.start) >= GAME_START_SECS {
                if announce_game {
                    candidates.push(Event::GameStarted {
                        name: g.game.name.clone(),
                    });
                } else {
                    g.announced = true;
                }
            }
            let played = g.last_seen.saturating_sub(g.start);
            if self.cfg.game_first_reminder_minutes > 0
                && played >= self.cfg.game_first_reminder_minutes * 60
                && o.t >= g.next_reminder
            {
                candidates.push(Event::GameLong {
                    name: g.game.name.clone(),
                    mins: played / 60,
                });
            }
        }

        // 時報（○時ちょうどから数分の間に 1 回。席にいないときは言わない）
        let key = (o.clock.day, o.clock.hour);
        if o.clock.minute < SIGNAL_WINDOW_MIN && self.last_signal != Some(key) {
            if !present || !self.cfg.time_signal_hours.contains(&o.clock.hour) {
                self.last_signal = Some(key);
            } else {
                candidates.push(Event::TimeSignal { hour: o.clock.hour });
            }
        } else if o.clock.minute >= SIGNAL_WINDOW_MIN && self.last_signal != Some(key) {
            // 幅を過ぎた（他の発言が続いた）ら、その時の時報はあきらめる
            self.last_signal = Some(key);
        }

        // ふとしたひとこと（席にいて、ゲーム中でないとき）
        if o.t >= self.next_chatter {
            if present && !gaming {
                candidates.push(Event::Chatter);
            } else {
                self.next_chatter = self.schedule_chatter(o.t);
            }
        }

        let ev = candidates.into_iter().next()?;
        let gap_ok = self
            .last_spoke
            .is_none_or(|l| o.t.saturating_sub(l) >= self.cfg.min_gap_secs);
        // おかえりは間を待たない（待つと戻ってから時間が経ってしまう）
        if !gap_ok && !matches!(ev, Event::WelcomeBack { .. }) {
            return None;
        }
        self.mark_spoken(&ev, o);
        Some(ev)
    }

    fn mark_spoken(&mut self, ev: &Event, o: &Obs) {
        let t = o.t;
        self.last_spoke = Some(t);
        match ev {
            Event::TimeSignal { .. } => self.last_signal = Some((o.clock.day, o.clock.hour)),
            Event::WelcomeBack { .. } | Event::Start { .. } => {}
            Event::GameStarted { .. } => {
                if let Some(g) = self.game.as_mut() {
                    g.announced = true;
                }
            }
            Event::GameLong { .. } => {
                if let Some(g) = self.game.as_mut() {
                    g.next_reminder = t + self.cfg.game_reminder_every_minutes.max(10) * 60;
                }
            }
            Event::Chatter => self.next_chatter = self.schedule_chatter(t),
        }
    }

    /// 前面のゲームを追いかける。ゲーム中（遊んでいる途中で、少し他の窓にいるのも含む）なら true。
    fn track_game(&mut self, o: &Obs) -> bool {
        let grace = self.cfg.game_grace_minutes * 60;
        match (&o.game, self.game.as_mut()) {
            (Some(g), Some(s)) if s.game.id == g.id => s.last_seen = o.t,
            (Some(g), _) => {
                self.game = Some(GameSession {
                    game: g.clone(),
                    start: o.t,
                    last_seen: o.t,
                    announced: false,
                    next_reminder: 0,
                });
            }
            (None, Some(s)) if o.t.saturating_sub(s.last_seen) > grace => self.game = None,
            (None, _) => {}
        }
        // 始めたばかり（まだ「始めた」とみなしていない）で前面から消えたら、数えない
        if o.game.is_none()
            && self
                .game
                .as_ref()
                .is_some_and(|s| !s.announced && o.t.saturating_sub(s.start) < GAME_START_SECS)
        {
            self.game = None;
        }
        self.game.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ProactiveConfig {
        ProactiveConfig {
            chatter_min_minutes: 60,
            chatter_max_minutes: 60,
            ..Default::default()
        }
    }

    struct Sim {
        p: Planner,
        t: u64,
        /// 0 時 0 分からの秒
        wall: u64,
        idle: u64,
        game: Option<Game>,
        said: Vec<(u64, Event)>,
    }

    impl Sim {
        fn new(c: ProactiveConfig, start_wall: u64) -> Self {
            Sim {
                p: Planner::new(c, 0, 42),
                t: 0,
                wall: start_wall,
                idle: 0,
                game: None,
                said: Vec::new(),
            }
        }
        /// `secs` 秒進める（5 秒刻み）。`active` なら操作し続けている
        fn run(&mut self, secs: u64, active: bool) {
            for _ in 0..secs / 5 {
                self.t += 5;
                self.wall += 5;
                self.idle = if active { 0 } else { self.idle + 5 };
                let clock = Clock {
                    day: (self.wall / 86400) as u32,
                    hour: ((self.wall / 3600) % 24) as u8,
                    minute: ((self.wall / 60) % 60) as u8,
                };
                let o = Obs {
                    t: self.t,
                    clock,
                    idle_secs: self.idle,
                    game: self.game.clone(),
                };
                if let Some(e) = self.p.step(&o) {
                    self.said.push((self.t, e));
                }
            }
        }
        fn kinds(&self) -> Vec<&Event> {
            self.said.iter().map(|(_, e)| e).collect()
        }
    }

    fn game(name: &str) -> Option<Game> {
        Some(Game {
            id: format!("c:\\games\\{name}.exe"),
            name: name.into(),
        })
    }

    #[test]
    fn time_signal_once_per_hour_when_present() {
        let mut s = Sim::new(cfg(), 9 * 3600 + 50 * 60); // 9:50
        s.run(30 * 60, true); // 10:20 まで
        let signals: Vec<_> = s
            .kinds()
            .into_iter()
            .filter(|e| matches!(e, Event::TimeSignal { .. }))
            .cloned()
            .collect();
        assert_eq!(signals, vec![Event::TimeSignal { hour: 10 }]);
    }

    #[test]
    fn no_time_signal_when_away_and_welcome_back_after() {
        let mut s = Sim::new(cfg(), 9 * 3600 + 30 * 60); // 9:30
        s.run(60, true);
        s.run(45 * 60, false); // 10:15 まで席を外す（10 時の時報は言わない）
        assert!(
            !s.kinds()
                .iter()
                .any(|e| matches!(e, Event::TimeSignal { .. }))
        );
        s.run(10, true);
        let last = s.said.last().map(|(_, e)| e.clone());
        assert_eq!(last, Some(Event::WelcomeBack { away_mins: 45 }));
    }

    #[test]
    fn game_start_then_long_play_reminders() {
        let mut s = Sim::new(
            ProactiveConfig {
                chatter_min_minutes: 0,
                time_signal_hours: vec![],
                ..Default::default()
            },
            8 * 3600,
        );
        s.game = game("elden");
        s.run(3 * 3600 + 30 * 60, false); // コントローラーで 3 時間半（キーボードは触らない）
        let k = s.kinds();
        assert_eq!(
            k[0],
            &Event::GameStarted {
                name: "elden".into()
            }
        );
        let longs: Vec<u64> = k
            .iter()
            .filter_map(|e| match e {
                Event::GameLong { mins, .. } => Some(*mins),
                _ => None,
            })
            .collect();
        assert_eq!(longs, vec![120, 180]);
        // ゲーム中は席を外した扱いにしない
        assert!(!k.iter().any(|e| matches!(e, Event::WelcomeBack { .. })));
    }

    #[test]
    fn short_alt_tab_keeps_the_session_but_long_break_resets() {
        let mut s = Sim::new(
            ProactiveConfig {
                chatter_min_minutes: 0,
                time_signal_hours: vec![],
                game_first_reminder_minutes: 60,
                ..Default::default()
            },
            8 * 3600,
        );
        s.game = game("apex");
        s.run(40 * 60, true);
        s.game = None;
        s.run(5 * 60, true); // Discord を 5 分見ていた
        s.game = game("apex");
        s.run(20 * 60, true); // 抜けていた 5 分も入れて通算 60 分で休憩のすすめ
        assert!(
            s.kinds()
                .iter()
                .any(|e| matches!(e, Event::GameLong { mins: 60, .. }))
        );
        s.game = None;
        s.run(15 * 60, true); // 15 分離れた → 区切り
        s.game = game("apex");
        s.run(5 * 60, true);
        let starts = s
            .kinds()
            .iter()
            .filter(|e| matches!(e, Event::GameStarted { .. }))
            .count();
        assert_eq!(starts, 2);
    }

    #[test]
    fn launcher_blip_is_not_a_game_start() {
        let mut s = Sim::new(
            ProactiveConfig {
                chatter_min_minutes: 0,
                time_signal_hours: vec![],
                ..Default::default()
            },
            8 * 3600,
        );
        s.game = game("launcher");
        s.run(20, true);
        s.game = None;
        s.run(5 * 60, true);
        assert!(s.said.is_empty());
    }

    #[test]
    fn chatter_waits_for_the_gap_and_not_while_gaming() {
        let mut s = Sim::new(
            ProactiveConfig {
                time_signal_hours: vec![],
                ..cfg()
            },
            8 * 3600,
        );
        s.run(61 * 60, true);
        let chats: Vec<u64> = s
            .said
            .iter()
            .filter(|(_, e)| matches!(e, Event::Chatter))
            .map(|(t, _)| *t)
            .collect();
        assert_eq!(chats, vec![3600]);
        s.game = game("tetris");
        s.run(2 * 3600, true);
        assert!(
            !s.said
                .iter()
                .any(|(t, e)| *t > 3700 && matches!(e, Event::Chatter))
        );
    }

    #[test]
    fn gap_between_events() {
        let mut s = Sim::new(
            ProactiveConfig {
                chatter_min_minutes: 0,
                ..Default::default()
            },
            9 * 3600 + 58 * 60, // 9:58 にゲームを始める → 「始めた」の直後に 10:00 の時報
        );
        s.game = game("x");
        s.run(10 * 60, true);
        let ts: Vec<u64> = s.said.iter().map(|(t, _)| *t).collect();
        for w in ts.windows(2) {
            assert!(w[1] - w[0] >= 120, "{ts:?}");
        }
        // 始めた → 時報（窓の 5 分以内に間に合う）
        assert!(matches!(s.said[0].1, Event::GameStarted { .. }));
        assert!(matches!(s.said[1].1, Event::TimeSignal { hour: 10 }));
    }
}
