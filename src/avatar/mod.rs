//! 常駐アバター（キャラを並べた透明の窓。ふだんは最前面、切り替えられる）。顔ぶれと表情表はパック（pack.rs）から。
//!
//! - 窓と描画は専用の UI スレッド（window.rs）。ほかのスレッドとは `Shared` の状態だけでやり取りする。
//! - 会話（main.rs）は「考え中」「この発言の感情」を、読み上げ（voice.rs）は「誰がどの音量の声で話し始めた／終えた」を知らせる。
//! - UI スレッドは 33ms ごとに状態から「今の顔」を決め、変わったときだけ描き直す。

pub mod arms;
mod assets;
pub mod face;
mod frames;
pub mod legs;
pub mod music;
mod outline;
pub mod place;
pub mod rig;
pub mod size;
pub mod walk;
pub mod warp;
mod window;

/// 歩き回るモードの負荷の内訳（`desktop-ai-avatar-cli --walk` が最後に出す）。
pub mod stats {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub(crate) static TICKS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static TICK_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static STEP_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static PAINTS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static PAINT_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static FRESH: AtomicU64 = AtomicU64::new(0);
    pub(crate) static FRESH_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static MOVES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SEND_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static MOVE_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DECIDE_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static PUB_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DRAW_CY: AtomicU64 = AtomicU64::new(0);
    pub(crate) static AREA: AtomicU64 = AtomicU64::new(0);
    pub(crate) static MUSIC_CY: AtomicU64 = AtomicU64::new(0);
    /// 描き上がりを覚えている量（最後に描いた人の分、バイト）
    pub(crate) static CACHED: AtomicU64 = AtomicU64::new(0);
    /// UI スレッドが全部で使ったサイクル（数え始め・最後の tick の終わり）
    pub(crate) static UI_BASE: AtomicU64 = AtomicU64::new(0);
    pub(crate) static UI_LAST: AtomicU64 = AtomicU64::new(0);

    /// tick の終わりに、UI スレッドの合計を覚える。
    pub(crate) fn mark_ui() {
        if !ON.load(Relaxed) {
            return;
        }
        let c = cycles();
        if UI_BASE.load(Relaxed) == 0 {
            UI_BASE.store(c, Relaxed);
        }
        UI_LAST.store(c, Relaxed);
    }

    /// 数え始める・数え直す（読み込みの分を除くため）。
    pub fn reset() {
        ON.store(true, Relaxed);
        for a in [
            &TICKS, &TICK_CY, &STEP_CY, &PAINTS, &PAINT_CY, &FRESH, &FRESH_CY, &MOVES, &SEND_CY,
            &MOVE_CY, &DECIDE_CY, &PUB_CY, &DRAW_CY, &AREA, &MUSIC_CY, &UI_BASE,
        ] {
            a.store(0, Relaxed);
        }
    }

    /// 数えるか（`desktop-ai-avatar-cli --walk` が `reset` してから。ふだんは数えない）
    static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// このスレッドが使った CPU のサイクル数（待っている間は数えない）。数えていなければ 0。
    pub(crate) fn cycles() -> u64 {
        if !ON.load(Relaxed) {
            return 0;
        }
        let mut c = 0u64;
        // SAFETY: 自分のスレッドの数を読むだけ。
        unsafe {
            windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime(
                windows_sys::Win32::System::Threading::GetCurrentThread(),
                &mut c,
            )
        };
        c
    }

    /// `since` からの分を `to` に足す。
    pub(crate) fn add(to: &AtomicU64, since: u64) {
        to.fetch_add(cycles().saturating_sub(since), Relaxed);
    }

    /// ここまでの数を 1 行で（UI スレッドの CPU サイクル。百万単位）。
    pub fn report() -> String {
        let m = |a: &AtomicU64| a.load(Relaxed) as f64 / 1e6;
        let ui = UI_LAST.load(Relaxed).saturating_sub(UI_BASE.load(Relaxed)) as f64 / 1e6;
        format!(
            "UI スレッド {:.0}M、tick {} 回 {:.0}M（歩き手 {:.0}M（音量 {:.0}M）、描き直し {} 回 {:.0}M、うち新しく描いた絵 {} 枚 {:.0}M・窓へ送る {:.0}M・重ねる {:.0}M・窓の平均 {} 画素）、位置だけ動かした {} 回 {:.0}M、decide {:.0}M、publish {:.0}M、描き上がり（1 人分）{:.1} MB",
            ui,
            TICKS.load(Relaxed),
            m(&TICK_CY),
            m(&STEP_CY),
            m(&MUSIC_CY),
            PAINTS.load(Relaxed),
            m(&PAINT_CY),
            FRESH.load(Relaxed),
            m(&FRESH_CY),
            m(&SEND_CY),
            m(&DRAW_CY),
            AREA.load(Relaxed) / PAINTS.load(Relaxed).max(1),
            MOVES.load(Relaxed),
            m(&MOVE_CY),
            m(&DECIDE_CY),
            m(&PUB_CY),
            CACHED.load(Relaxed) as f64 / 1048576.0,
        )
    }
}

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::AvatarConfig;
use crate::pack::{Cast, Pack};
use assets::{Part, Sprite};
use face::{Face, FaceMap, Gaze, Mood};

/// 窓に並べるキャラ 1 人分（立ち絵・表情表。吹き出しの名前と色は pack::cast() から）。
pub(crate) struct Figure {
    pub id: String,
    pub name: String,
    pub sprite: Sprite,
    pub face: FaceMap,
    /// 脚と腕の部品（歩くときの立ち絵だけ。`use_parts`）
    pub legs: Option<legs::Legs>,
    pub arms: Vec<arms::Arm>,
    /// 腕より手前に描く物（おさげ・横髪など。`[rig] parts` の「前」）
    pub front: Option<Part>,
    /// 絵が向いている側（進む向きと違うときに左右反転する）
    pub facing: crate::pack::Facing,
    /// コマ素材（歩くときの立ち絵だけ。`frames.rs`）
    pub frames: Option<frames::Frames>,
    /// 描き直す白いふち（`[walk.outline]`。幅はこの立ち絵の画素）
    pub outline: Option<outline::Style>,
    /// 描き上がった絵の使い回し（歩くときの立ち絵だけ。`draw_figure`）
    pub drawn: Option<RefCell<Drawn>>,
}

/// 歩くときの立ち絵の描き上がり（脚・腕・表情・ふち込み）を覚えておく数（1 人分）。
/// 歩く 1 周期の脚のコマ（8）× 左右の向き、に立っているときの視線・まばたきの分を足した数。1 人 2.6 MB ほど
const DRAWN_MAX: usize = 24;

/// 描き上がりを見分ける鍵（同じ鍵なら同じ絵）。
#[derive(Clone, PartialEq)]
struct DrawKey {
    mood: String,
    mouth: usize,
    blink: bool,
    gaze: Option<Gaze>,
    frame: Option<usize>,
    mirror: bool,
    /// 脚・腕の周期の位置（`f64::to_bits`。部品が無い・コマ素材のときは None）
    stride: Option<u64>,
}

/// 描き上がった絵（透明な所を切り落としたもの）と、最後に使った順番。いっぱいになったら、いちばん古いものを捨てる。
#[derive(Default)]
pub(crate) struct Drawn {
    items: Vec<(DrawKey, Packed, u64)>,
    clock: u64,
}

/// 話し終えてから、その感情の顔を続ける時間。
const LINGER: Duration = Duration::from_secs(4);
/// 口パクの音量を区切る幅（voice.rs の envelope と同じ）。
pub const ENVELOPE_MS: u64 = 30;

struct Speaking {
    speaker: String,
    emotion: Option<String>,
    /// 0〜1 に正規化した音量（ENVELOPE_MS ごと）
    env: Vec<f32>,
    start: Instant,
}

#[derive(Default)]
struct Shared {
    /// 並んでいるキャラの id（窓の左から）
    ids: Vec<String>,
    mode: String,
    thinking: bool,
    /// マイクで聞いている（全員こちらを見る）
    listening: bool,
    speaking: Option<Speaking>,
    /// キャラごとの直近の感情と、その顔をいつまで続けるか
    recent: HashMap<String, (String, Instant)>,
    /// 右クリックメニューで選ばれたモード（コンソール版の会話側が拾う）
    mode_request: Option<String>,
    /// 隠している（タスクトレイのメニューから）
    hidden: bool,
    /// ほかの窓より常に前に出す（WS_EX_TOPMOST）
    topmost: bool,
    /// 立ち絵の右クリックで「常に前面に表示」が切り替えられた（常駐版の UI が拾って入力欄と state.json に反映）
    topmost_changed: bool,
    /// 立ち絵の今の置き場所（入力欄が見る）
    placement: Option<place::Placement>,
    /// 起動時に置く隅（タスクトレイ・立ち絵の右クリックで選び直せる）
    corner: place::Corner,
    /// 隅に置き直してほしい（隅を選んだ）
    place_request: bool,
    /// 立ち絵の右クリックで隅が選ばれた（常駐版の UI が拾って state.json に反映）
    corner_changed: bool,
    /// キャラごとの大きさ（%）。変わったら立ち絵の窓が読み直す
    sizes: size::Sizes,
    /// 立ち絵の右クリックで選ばれた分（常駐版の UI が拾って state.json に反映）
    sizes_picked: size::Sizes,
    /// 吹き出しを出すか（設定 avatar.bubble）
    bubble_on: bool,
    /// 今の吹き出し
    bubble: Option<(Bubble, Option<Instant>)>,
    /// 順番に出す吹き出し（読み上げなしのときの発言）
    bubble_queue: std::collections::VecDeque<(Bubble, Duration)>,
    /// アプリからのお知らせ（起動時の注意・声を作れないなど）。話し終わって、ほかの吹き出しが無くなったら出す
    notices: std::collections::VecDeque<(Bubble, Duration)>,
    /// 歩き回るモード（入り切り）
    walk: bool,
    /// 立ち絵の右クリックで「歩き回る」が切り替えられた（常駐版の UI が拾って state.json に反映）
    walk_changed: bool,
    /// 歩いている間に入力欄で話しかけるため、この時刻まで立ち止まって入力欄を出しておく
    hold_until: Option<Instant>,
    /// 今の読み上げ・吹き出しは自分から話しているもの（通知へのコメント・クリックの雑談・時報など）。
    /// 歩き回る間はこれを話しながらも歩き続ける（会話の返事・考え中・聞き取り中は立ち止まる）
    aside: bool,
    /// 歩き回るのをやめて、歩いておうちへ帰っている途中（着くまで入力欄は出さない）
    homing: bool,
    /// 前面でゲームを遊んでいる（歩き回る間は、窓の横で観戦する）
    gaming: bool,
    /// この時刻まで、画面の真ん中へ出てきて話す（遊びすぎの休憩のすすめ）
    forward_until: Option<Instant>,
    /// 歩き回っているキャラにさせる短い動き（跳ねて知らせる・新しい曲でくるっと回る）。UI スレッドが拾ったら消す
    cue: Option<walk::Play>,
}

/// 入力欄で話しかけられたあと、何もなくなってから歩き出すまで（会話が終わって 30 秒）
const HOLD_FOR_INPUT: Duration = Duration::from_secs(30);

/// 吹き出しの中身。`who` は話者の id。None は状態の知らせ（考え中など）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bubble {
    pub who: Option<String>,
    pub text: String,
}

/// 吹き出しに出す字数の上限（全文は会話の履歴に残る）
const BUBBLE_MAX_CHARS: usize = 110;
/// 話し終えてから吹き出しを残す時間
const BUBBLE_LINGER: Duration = Duration::from_millis(2500);

impl Shared {
    /// 今出す吹き出し（期限が来たら次の順番のものへ）。
    fn bubble_now(&mut self, now: Instant) -> Option<Bubble> {
        if !self.bubble_on {
            return None;
        }
        if let Some((_, Some(until))) = &self.bubble
            && *until <= now
        {
            self.bubble = None;
        }
        if self.bubble.is_none()
            && let Some((b, d)) = self.bubble_queue.pop_front()
        {
            self.bubble = Some((b, Some(now + d)));
        }
        if self.bubble.is_none()
            && self.speaking.is_none()
            && !self.hidden
            && let Some((b, d)) = self.notices.pop_front()
        {
            self.bubble = Some((b, Some(now + d)));
        }
        self.bubble.as_ref().map(|(b, _)| b.clone())
    }

    fn set_bubble(&mut self, who: Option<&str>, text: &str, linger: Option<Duration>) {
        let mut t: String = text.trim().chars().take(BUBBLE_MAX_CHARS).collect();
        if text.trim().chars().count() > BUBBLE_MAX_CHARS {
            t.push('…');
        }
        self.bubble_queue.clear();
        self.bubble = Some((
            Bubble {
                who: who.map(str::to_string),
                text: t,
            },
            linger.map(|d| Instant::now() + d),
        ));
    }
}

/// アイコン用の顔の絵（乗算済み BGRA、正方形）。
const ICON_SRC: u32 = 96;

#[derive(Clone)]
pub struct AvatarHandle {
    shared: Arc<Mutex<Shared>>,
    /// 先頭のキャラの顔（タスクトレイ・会話窓のアイコン用）
    head: Arc<Vec<u32>>,
}

impl AvatarHandle {
    /// 立ち絵が読めたキャラだけを出す。2 つ目の戻り値は、読めなかったキャラの理由。
    pub fn start(
        cfg: &AvatarConfig,
        cast: &Cast,
        mode: &str,
    ) -> Result<(Self, Vec<String>), String> {
        if cast.packs.is_empty() {
            return Err("キャラクターのパックがありません（packs/README.md）".into());
        }
        let (shown, problems) = load_figures(cast, mode, cfg.height, &cfg.sizes)?;
        let (packs, figures): (Vec<Pack>, Vec<Figure>) = shown.into_iter().unzip();
        let head = Arc::new(head_image(&figures[0], ICON_SRC).unwrap_or_default());
        let shared = Arc::new(Mutex::new(Shared {
            ids: figures.iter().map(|f| f.id.clone()).collect(),
            mode: mode.to_string(),
            bubble_on: cfg.bubble,
            topmost: cfg.topmost,
            corner: place::Corner::parse(&cfg.corner).unwrap_or_default(),
            walk: cfg.walk.enabled,
            sizes: cfg.sizes.clone(),
            ..Default::default()
        }));
        let s = Arc::clone(&shared);
        let walk = window::WalkSetup {
            packs,
            height: cfg.walk.height,
            activity: walk::Activity::parse(&cfg.walk.activity).unwrap_or_default(),
            music: cfg.walk.music,
            company: cfg.walk.company,
            pair: walk::PairMode::parse(&cfg.walk.pair).unwrap_or_default(),
            bench: cfg.walk.bench,
            own_look: cfg.walk.figure != "stand",
            night: (cfg.walk.night_from % 24 != cfg.walk.night_to % 24)
                .then_some((cfg.walk.night_from % 24, cfg.walk.night_to % 24)),
            ledges: cfg.walk.ledges,
            attention: (cfg.walk.attention_minutes > 0.0)
                .then(|| std::time::Duration::from_secs_f64(cfg.walk.attention_minutes * 60.0)),
        };
        let base = (cfg.height, cfg.sizes.clone());
        let overlap = cfg.overlap;
        let reserve = cfg.bottom_reserve;
        thread::Builder::new()
            .name("avatar".into())
            .spawn(move || window::run(s, figures, base, overlap, reserve, walk))
            .map_err(|e| format!("アバターの窓を作れません: {e}"))?;
        Ok((AvatarHandle { shared, head }, problems))
    }

    fn with<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> R {
        f(&mut self.shared.lock().unwrap())
    }

    pub fn set_thinking(&self, on: bool) {
        self.with(|s| s.thinking = on);
    }

    /// これから話すのが自分から話すもの（true）か、会話の返事（false）か。歩き回る間、前者なら話しながら歩く。
    pub fn set_aside(&self, on: bool) {
        self.with(|s| s.aside = on);
    }

    pub fn set_listening(&self, on: bool) {
        self.with(|s| {
            s.listening = on;
            if on {
                s.set_bubble(None, "聞いています…", None);
            } else if s
                .bubble
                .as_ref()
                .is_some_and(|(b, _)| b.text == "聞いています…")
            {
                s.bubble = None;
            }
        });
    }

    /// 吹き出しを出す。`linger` が None なら、次の吹き出しが来るか消すまで出し続ける。
    pub fn set_bubble(&self, who: Option<&str>, text: &str, linger: Option<Duration>) {
        self.with(|s| s.set_bubble(who, text, linger));
    }

    /// 吹き出しを順番に出す（前のものが消えてから）。読み上げなしのときの発言用。
    pub fn queue_bubble(&self, who: Option<&str>, text: &str) {
        let n = text.chars().count() as u64;
        let d = Duration::from_millis((2000 + n * 120).min(12_000));
        let mut t: String = text.trim().chars().take(BUBBLE_MAX_CHARS).collect();
        if text.trim().chars().count() > BUBBLE_MAX_CHARS {
            t.push('…');
        }
        self.with(|s| {
            // 状態の吹き出し（考え中など）は待たずに消す
            if s.bubble.as_ref().is_some_and(|(b, _)| b.who.is_none()) {
                s.bubble = None;
            }
            s.bubble_queue.push_back((
                Bubble {
                    who: who.map(str::to_string),
                    text: t,
                },
                d,
            ));
        });
    }

    /// アプリからのお知らせを出す（発言の邪魔をしないよう、ほかの吹き出しが無くなってから）。
    pub fn notice(&self, text: &str) {
        let mut t: String = text.trim().chars().take(BUBBLE_MAX_CHARS).collect();
        if text.trim().chars().count() > BUBBLE_MAX_CHARS {
            t.push('…');
        }
        self.with(|s| {
            s.notices
                .push_back((Bubble { who: None, text: t }, Duration::from_secs(10)));
        });
    }

    pub fn clear_bubble(&self) {
        self.with(|s| {
            s.bubble = None;
            s.bubble_queue.clear();
        });
    }

    pub fn set_mode(&self, mode: &str) {
        self.with(|s| s.mode = mode.to_string());
    }

    pub fn mode(&self) -> String {
        self.with(|s| s.mode.clone())
    }

    pub fn set_visible(&self, on: bool) {
        self.with(|s| s.hidden = !on);
    }

    pub fn is_visible(&self) -> bool {
        self.with(|s| !s.hidden)
    }

    /// 「常に前面に表示」を切り替える（吹き出しもいっしょに前に出る）。
    pub fn set_topmost(&self, on: bool) {
        self.with(|s| s.topmost = on);
    }

    pub fn is_topmost(&self) -> bool {
        self.with(|s| s.topmost)
    }

    /// 立ち絵の右クリックで切り替えられていたら、その値（1 回だけ返す）。
    pub fn take_topmost_change(&self) -> Option<bool> {
        self.with(|s| std::mem::take(&mut s.topmost_changed).then_some(s.topmost))
    }

    /// 立ち絵の今の置き場所。まだ描いていなければ None。
    pub fn placement(&self) -> Option<place::Placement> {
        self.with(|s| s.placement)
    }

    /// 起動時に置く隅。
    pub fn corner(&self) -> place::Corner {
        self.with(|s| s.corner)
    }

    /// 立ち絵の右クリックで隅が選ばれていたら、その隅（1 回だけ返す）。
    pub fn take_corner_change(&self) -> Option<place::Corner> {
        self.with(|s| std::mem::take(&mut s.corner_changed).then_some(s.corner))
    }

    /// 置く隅を変えて、すぐその隅へ動かす（ドラッグで動かしていても）。
    pub fn set_corner(&self, c: place::Corner) {
        self.with(|s| {
            s.corner = c;
            s.place_request = true;
        });
    }

    /// 今の大きさ（キャラの id の並びと、それぞれの %）。
    pub fn sizes(&self) -> (Vec<String>, size::Sizes) {
        self.with(|s| (s.ids.clone(), s.sizes.clone()))
    }

    /// 立ち絵の右クリックで選ばれた人の大きさ（1 回だけ返す。無ければ空）。
    pub fn take_sizes_change(&self) -> size::Sizes {
        self.with(|s| std::mem::take(&mut s.sizes_picked))
    }

    /// 選ばれた人の大きさを変える（立ち絵の窓が次の tick で読み直す）。
    pub fn pick_sizes(&self, picked: size::Sizes) {
        self.with(|s| s.sizes.extend(picked));
    }

    /// 歩き回るモードの入り切り。切るとおうち（選んである隅）へ戻る。
    pub fn set_walk(&self, on: bool) {
        self.with(|s| {
            if s.walk != on {
                s.walk = on;
                s.hold_until = None;
                if !on {
                    s.place_request = true;
                    // 歩いておうちへ帰る（着くまで入力欄は出さない。立ち絵の窓が着いたら下ろす）
                    s.homing = true;
                }
            }
        });
    }

    pub fn is_walking(&self) -> bool {
        self.with(|s| s.walk)
    }

    /// 立ち絵の右クリックで「歩き回る」が切り替えられていたら、その値（1 回だけ返す）。
    pub fn take_walk_change(&self) -> Option<bool> {
        self.with(|s| std::mem::take(&mut s.walk_changed).then_some(s.walk))
    }

    /// 歩いている間に入力欄で話しかける: しばらく立ち止まり、入力欄を出しておく（会話が終わって 30 秒で歩き出す）。
    pub fn hold_for_input(&self) {
        self.with(|s| {
            if s.walk {
                s.hold_until = Some(Instant::now() + HOLD_FOR_INPUT);
            }
        });
    }

    /// 前面でゲームを遊んでいる・やめた（歩き回る間は、ゲームの窓の横へ行って観戦する）。
    pub fn set_gaming(&self, on: bool) {
        self.with(|s| s.gaming = on);
    }

    /// 画面の真ん中へ出てきて話す（遊びすぎの休憩のすすめ）。`d` たったら観戦・ふだんに戻る。
    pub fn come_forward(&self, d: Duration) {
        self.with(|s| s.forward_until = Some(Instant::now() + d));
    }

    /// 跳ねて知らせる（Steam のフレンドが遊び始めた）。歩き回っていなければ何もしない。
    pub fn cue_hop(&self) {
        self.with(|s| s.cue = s.walk.then_some(walk::Play::Hop));
    }

    /// 新しい曲・動画が鳴り始めた: 歩き回っていれば、くるっと回る。
    pub fn cue_media(&self) {
        self.with(|s| s.cue = s.walk.then_some(walk::Play::Spin));
    }

    /// 入力欄を出しておくか（歩いていない、または話しかけるために立ち止まっている）。
    pub fn bar_wanted(&self) -> bool {
        self.with(|s| !(s.walk || s.homing) || s.hold_until.is_some_and(|t| t > Instant::now()))
    }

    /// 先頭のキャラの顔を `size` 四方に縮めた絵（乗算済み BGRA）。素材が無ければ None。
    pub fn icon_image(&self, size: u32) -> Option<Vec<u32>> {
        if self.head.len() != (ICON_SRC * ICON_SRC) as usize || size == 0 {
            return None;
        }
        Some(box_resize(&self.head, ICON_SRC, ICON_SRC, size, size))
    }

    /// 右クリックメニューでモードが選ばれていれば、それを受け取る。
    pub fn take_mode_request(&self) -> Option<String> {
        self.with(|s| s.mode_request.take())
    }

    /// 発言が届いた（読み上げなしのときは、これだけで感情の顔になる）。
    pub fn note_emotion(&self, speaker: &str, emotion: Option<&str>) {
        let e = emotion.unwrap_or("neutral").to_string();
        self.with(|s| {
            s.recent
                .insert(speaker.to_string(), (e, Instant::now() + LINGER));
        });
    }

    /// 読み上げの再生が始まった。`env` は ENVELOPE_MS ごとの音量（RMS、0〜1）。
    /// `text` はその発言（吹き出しに出す）。相づちのように空なら吹き出しは変えない。
    pub fn speak_start(&self, speaker: &str, emotion: Option<&str>, env: &[f32], text: &str) {
        let env = normalize(env);
        self.with(|s| {
            if !text.trim().is_empty() {
                s.set_bubble(Some(speaker), text, None);
            }
            s.speaking = Some(Speaking {
                speaker: speaker.to_string(),
                emotion: emotion.map(str::to_string),
                env,
                start: Instant::now(),
            });
        });
    }

    pub fn speak_end(&self) {
        self.with(|s| {
            if let Some(sp) = s.speaking.take() {
                // 話し終えた発言の吹き出しは少しだけ残す
                if let Some((b, until)) = s.bubble.as_mut()
                    && b.who.as_deref() == Some(sp.speaker.as_str())
                    && until.is_none()
                {
                    *until = Some(Instant::now() + BUBBLE_LINGER);
                }
                let e = sp.emotion.unwrap_or_else(|| "neutral".into());
                s.recent.insert(sp.speaker, (e, Instant::now() + LINGER));
            }
        });
    }
}

/// 画面に出すキャラ: パックと、読めた立ち絵
type Shown = (Pack, Figure);

/// 読めた立ち絵とそのパック、読めなかった理由。いまのモードで出すキャラが 1 人も読めなければ Err。
/// 使っていないキャラの立ち絵が無くても、使うキャラは出す。
fn load_figures(
    cast: &Cast,
    mode: &str,
    height: u32,
    sizes: &size::Sizes,
) -> Result<(Vec<Shown>, Vec<String>), String> {
    let used = cast.member_ids(mode);
    let (mut shown, mut problems) = (Vec::new(), Vec::new());
    for p in &cast.packs {
        match load_figure(p, height, size::factor(sizes, &p.id)) {
            Ok(f) => shown.push((p.clone(), f)),
            Err(e) if used.contains(&p.id.as_str()) => problems.push(e),
            Err(_) => {}
        }
    }
    if !shown
        .iter()
        .any(|(p, _): &Shown| used.contains(&p.id.as_str()))
    {
        return Err(problems.join("／"));
    }
    Ok((shown, problems))
}

/// いつもの立ち絵。`size` は利用者が選んだ倍率。
pub(crate) fn load_figure(p: &Pack, height: u32, size: f32) -> Result<Figure, String> {
    let path = p
        .psd
        .as_deref()
        .ok_or_else(|| format!("{} のパックに立ち絵（psd）がありません", p.id))?;
    let height = (height as f32 * p.scale * size).round().max(1.0) as u32;
    let sprite = load_sprite(path, height, &p.face)?;
    Ok(Figure {
        id: p.id.clone(),
        name: p.name.clone(),
        sprite,
        face: p.face.clone(),
        legs: None,
        arms: Vec::new(),
        front: None,
        facing: crate::pack::Facing::Left,
        frames: None,
        outline: None,
        drawn: None,
    })
}

impl Figure {
    /// 腕・脚の部品も、歩くコマ素材も無い（歩くときは体全体をゆらす）。
    pub(crate) fn waddles(&self) -> bool {
        self.legs.is_none()
            && self.arms.is_empty()
            && self
                .frames
                .as_ref()
                .is_none_or(|f| f.pick("walk", 0).is_none())
    }
}

/// 歩くときの立ち絵: パックに `[walk]`（デフォルメなど）があり `own_look` ならそれ、無ければいつもの立ち絵を縮めて使う。
/// 歩き方は 2 通り: 腕・脚の部品（`[rig] parts`）があれば振る、無ければ体全体をゆらす（`Figure::waddles`）。
/// 戻り値の 2 つ目は使ったもの（知らせる用）。
pub(crate) fn load_walk_figure(
    p: &Pack,
    height: u32,
    size: f32,
    own_look: bool,
) -> Result<(Figure, Vec<String>), String> {
    if let Some(w) = p.walk.as_ref().filter(|_| own_look) {
        let height = (w.height.unwrap_or(height) as f32 * size).round().max(1.0) as u32;
        let sprite = load_sprite(&w.psd, height, &w.face)?;
        let mut done = vec!["歩き用の立ち絵".to_string()];
        let frames = w
            .frames
            .as_deref()
            .and_then(|d| frames::Frames::load(d, &sprite));
        if let Some(f) = &frames {
            done.push(format!("コマ素材（{}）", f.acts().join("・")));
        }
        let mut face = w.face.clone();
        // 縁取りのレイヤーは描かずに、描くたびにまわりへ引き直す（読む範囲は縁取りの分も入っている）
        let outline = w.outline.as_ref().map(|o| {
            face.base.body.retain(|k| k != &o.layer);
            outline::Style {
                white: o.white * sprite.scale,
                black: o.black * sprite.scale,
                color: o.color,
            }
        });
        let mut fig = Figure {
            id: p.id.clone(),
            name: p.name.clone(),
            sprite,
            face,
            legs: None,
            arms: Vec::new(),
            front: None,
            facing: w.facing,
            frames,
            outline,
            drawn: Some(RefCell::default()),
        };
        done.extend(use_parts(&mut fig, &w.rig));
        if let Some(o) = fig.outline {
            // 振った腕・脚のふちが窓の外で切れないように
            widen_figure(&mut fig, (o.white + o.black).ceil() as u32);
            done.push("白いふち".into());
        }
        return Ok((fig, done));
    }
    let mut fig = load_figure(p, height, size)?;
    fig.drawn = Some(RefCell::default());
    let done = use_parts(&mut fig, &p.rig);
    Ok((fig, done))
}

/// パックの `[rig] parts` の部品（胴・腕・前）を読む。どれか欠けていれば何もしないで Err。
fn load_parts(fig: &mut Figure, rig: &crate::pack::Rig, key: &str) -> Result<usize, String> {
    let Some(prefix) = &rig.parts else {
        return Ok(0);
    };
    let path = |s: &str| std::path::PathBuf::from(format!("{prefix}.{s}.png"));
    let (s, (ox, oy)) = (fig.sprite.scale, fig.sprite.origin);
    let body = fig.sprite.part_from_png(key, &path("胴"))?;
    let mut arms = Vec::new();
    for (k, spec) in rig.arm.iter().enumerate() {
        let p = fig
            .sprite
            .part_from_png(key, &path(&format!("腕{}", k + 1)))?;
        arms.push(arms::Arm {
            piece: legs::Piece {
                x: p.x,
                y: p.y,
                w: p.w,
                h: p.h,
                px: p.px,
            },
            pivot: (spec.pivot[0] * s - ox as f64, spec.pivot[1] * s - oy as f64),
        });
    }
    // 前（腕より手前の髪など）は無くてもよい
    let front = path("前");
    let front = if front.exists() {
        Some(fig.sprite.part_from_png(key, &front)?)
    } else {
        None
    };
    fig.sprite.replace(key, body);
    fig.arms = arms;
    fig.front = front;
    Ok(fig.arms.len())
}

/// パックの `[rig] parts` の脚の部品（`.脚1.png`・`.脚2.png`）。無ければ None。
fn load_leg_parts(
    fig: &Figure,
    rig: &crate::pack::Rig,
    key: &str,
) -> Result<Option<[legs::Piece; 2]>, String> {
    let Some(prefix) = &rig.parts else {
        return Ok(None);
    };
    let path = |k: usize| std::path::PathBuf::from(format!("{prefix}.脚{k}.png"));
    if !path(1).exists() || !path(2).exists() {
        return Ok(None);
    }
    let piece = |k: usize| -> Result<legs::Piece, String> {
        let p = fig.sprite.part_from_png(key, &path(k))?;
        Ok(legs::Piece {
            x: p.x,
            y: p.y,
            w: p.w,
            h: p.h,
            px: p.px,
        })
    };
    Ok(Some([piece(1)?, piece(2)?]))
}

/// パックの腕・脚の部品（`[rig] parts`）を読んで、体と差し替える（歩くときに動かす）。使ったもの（「部品（腕 2）」など）を返す。
/// 部品が無い・読めないときは、体を 1 枚絵のままにする（歩くときは全体をゆらす）。
pub(crate) fn use_parts(fig: &mut Figure, rig: &crate::pack::Rig) -> Vec<String> {
    let mut done = Vec::new();
    if rig.parts.is_none() {
        return done;
    }
    let key = match &rig.layer {
        Some(k) if fig.sprite.get(k).is_some() => k.clone(),
        _ => match fig.sprite.first_of(&fig.face.base.body) {
            Some(k) => k.to_string(),
            None => return done,
        },
    };
    // 部品があればそれを使う（腕は肩まで描いてあるので、そのまま回す）
    match load_parts(fig, rig, &key) {
        Ok(n) => {
            fig.arms.sort_by(|a, b| a.pivot.0.total_cmp(&b.pivot.0));
            done.push(format!("部品（腕 {n}）"));
        }
        Err(e) => {
            eprintln!("[アバター] {e}（部品を使わず、体全体をゆらして歩きます）");
            return done;
        }
    }
    if let Some((rest, mut lg)) = fig.sprite.get(&key).and_then(legs::split) {
        // 脚の部品（AI に描かせた脚。スカートの中の太ももまである）があれば、切り出した脚と差し替える
        match load_leg_parts(fig, rig, &key) {
            Ok(Some(pieces)) => {
                legs::use_pieces(&rest, &mut lg, pieces);
                done.push("脚（部品）".into());
            }
            Ok(None) => done.push("脚".into()),
            Err(e) => {
                eprintln!("[アバター] {e}（脚の部品を使わず、体から切り出した脚にします）");
                done.push("脚".into());
            }
        }
        fig.sprite.replace(&key, rest);
        fig.legs = Some(lg);
    }
    // 振った腕が立ち絵の外（窓の外）へ出る分だけ、左右に余白を足す
    let m = swing_margin(&fig.arms, fig.sprite.w as f64);
    widen_figure(fig, m);
    done
}

/// 立ち絵の左右に `m` 画素ずつ余白を足す（切り分けた腕・脚・前もいっしょにずらす）。
fn widen_figure(fig: &mut Figure, m: u32) {
    if m == 0 {
        return;
    }
    fig.sprite.widen(m);
    let d = m as i32;
    for a in &mut fig.arms {
        a.piece.x += d;
        a.pivot.0 += d as f64;
    }
    if let Some(lg) = &mut fig.legs {
        for p in &mut lg.legs {
            p.x += d;
        }
        for h in &mut lg.hip {
            h.0 += d as f64;
        }
        lg.cover.x += d;
    }
    if let Some(fr) = &mut fig.front {
        fr.x += d;
    }
    if let Some(fr) = &mut fig.frames {
        for p in &mut fr.parts {
            p.x += d;
        }
    }
}

/// 1 人を描く: コマ素材のコマがあればそれ、無ければ 脚 → 体と表情 → 腕 → 前。`stride` は歩く周期の位置。
/// 白いふち（`[walk.outline]`）があれば、いったん別に描いてからまわりにふちを引いて重ねる。
/// `clear`: `dst` はまだ何も描いていない（透明）。描き上がりをそのまま写せる
#[allow(clippy::too_many_arguments)]
fn draw_figure(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    fig: &Figure,
    look: &Look,
    stride: Option<f64>,
    mirror: Option<i32>,
    clear: bool,
) {
    let Some(cache) = &fig.drawn else {
        if fig.outline.is_some() {
            let p = draw_own(fig, look, stride, mirror);
            blit(dst, dw, dh, ox, oy, &p, None);
        } else {
            draw_layers(dst, dw, dh, ox, oy, fig, look, stride, mirror);
        }
        return;
    };
    // 歩くときの立ち絵は、同じ絵（表情・向き・脚のコマ）を前に描いていればそれを使う。
    // ふちを引くのがいちばん重いので、歩く 1 周期を描き終えたあとはほとんど描かない
    let rigged = look.frame.is_none() && (fig.legs.is_some() || !fig.arms.is_empty());
    let key = DrawKey {
        mood: look.mood.clone(),
        mouth: look.mouth,
        blink: look.blink,
        gaze: look.gaze,
        frame: look.frame,
        mirror: mirror.is_some(),
        stride: stride.filter(|_| rigged).map(f64::to_bits),
    };
    let mut c = cache.borrow_mut();
    c.clock += 1;
    let clock = c.clock;
    let i = match c.items.iter().position(|e| e.0 == key) {
        Some(i) => {
            c.items[i].2 = clock;
            i
        }
        None => {
            let t = stats::cycles();
            let p = Packed::new(
                &draw_own(fig, look, stride, mirror),
                fig.sprite.w,
                fig.sprite.h,
            );
            stats::FRESH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            stats::add(&stats::FRESH_CY, t);
            if c.items.len() >= DRAWN_MAX
                && let Some(old) = (0..c.items.len()).min_by_key(|&k| c.items[k].2)
            {
                c.items.swap_remove(old);
            }
            c.items.push((key, p, clock));
            c.items.len() - 1
        }
    };
    c.items[i].1.draw(dst, dw, dh, ox, oy, clear);
    stats::CACHED.store(
        c.items.iter().map(|e| e.1.bytes() as u64).sum(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// 1 人を立ち絵の大きさの画布に描く（ふちがあれば引く）。
fn draw_own(fig: &Figure, look: &Look, stride: Option<f64>, mirror: Option<i32>) -> Part {
    let (w, h) = (fig.sprite.w as usize, fig.sprite.h as usize);
    let mut own = vec![0u32; w * h];
    draw_layers(&mut own, w, h, 0, 0, fig, look, stride, mirror);
    if let Some(style) = &fig.outline {
        own = outline::apply(&own, w, h, style);
    }
    Part {
        x: 0,
        y: 0,
        w: w as u32,
        h: h as u32,
        px: own,
        order: 0,
    }
}

/// 描き上がった絵を、行ごとに絵のある（透明でない）範囲だけ詰めて持つ（覚えておく量を減らす）。
struct Packed {
    /// 行ごとの (左端の x, 幅, px の中の始まり)。上から順に、立ち絵の y 座標 `top` の行から
    rows: Vec<(u32, u32, u32)>,
    top: i32,
    px: Vec<u32>,
}

impl Packed {
    /// 立ち絵の大きさ（w×h）の絵を詰める。
    fn new(p: &Part, w: u32, h: u32) -> Packed {
        let (w, h) = (w as usize, h as usize);
        let mut rows = Vec::new();
        let mut px = Vec::new();
        let mut top = None;
        let mut last = 0;
        for y in 0..h {
            let row = &p.px[y * w..(y + 1) * w];
            let Some(l) = row.iter().position(|&v| v >> 24 != 0) else {
                if top.is_some() {
                    rows.push((0, 0, px.len() as u32));
                }
                continue;
            };
            let r = row.iter().rposition(|&v| v >> 24 != 0).unwrap() + 1;
            top.get_or_insert(y);
            rows.push((l as u32, (r - l) as u32, px.len() as u32));
            px.extend_from_slice(&row[l..r]);
            last = rows.len();
        }
        // 下の透明な行は持たない
        rows.truncate(last);
        rows.shrink_to_fit();
        Packed {
            rows,
            top: top.unwrap_or(0) as i32,
            px,
        }
    }

    /// 覚えている量（バイト）。
    fn bytes(&self) -> usize {
        self.px.len() * 4 + self.rows.len() * 12
    }

    /// `dst` の (ox, oy) を立ち絵の左上として写す。`clear` なら `dst` は透明なので重ねる計算をしない。
    fn draw(&self, dst: &mut [u32], dw: usize, dh: usize, ox: i32, oy: i32, clear: bool) {
        for (k, &(l, n, at)) in self.rows.iter().enumerate() {
            let y = oy + self.top + k as i32;
            if n == 0 || y < 0 || y >= dh as i32 {
                continue;
            }
            let x0 = ox + l as i32;
            let a = (-x0).max(0);
            let b = (dw as i32 - x0).min(n as i32);
            if b <= a {
                continue;
            }
            let src = &self.px[(at as i32 + a) as usize..(at as i32 + b) as usize];
            let d0 = y as usize * dw + (x0 + a) as usize;
            let row = &mut dst[d0..d0 + src.len()];
            if clear {
                row.copy_from_slice(src);
            } else {
                for (d, &v) in row.iter_mut().zip(src) {
                    *d = over(*d, v);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_layers(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    fig: &Figure,
    look: &Look,
    stride: Option<f64>,
    mirror: Option<i32>,
) {
    // コマ素材のコマがあれば、表情・腕・脚の代わりにそれを描く
    if let (Some(i), Some(fr)) = (look.frame, &fig.frames) {
        blit(dst, dw, dh, ox, oy, &fr.parts[i], mirror);
        return;
    }
    // 切り分けた脚は体より先に（奥に）描く
    if let Some(lg) = &fig.legs {
        legs::draw(dst, dw, dh, ox, oy, lg, stride, mirror);
    }
    for part in parts_for(&fig.sprite, &fig.face, look) {
        blit(dst, dw, dh, ox, oy, part, mirror);
    }
    // 切り分けた腕は体の上に
    for (k, arm) in fig.arms.iter().enumerate() {
        let a = arms::angle(stride, k == 0 && fig.arms.len() > 1);
        arms::draw(dst, dw, dh, ox, oy, arm, a, mirror);
    }
    // 腕より手前の髪など
    if let Some(fr) = &fig.front {
        blit(dst, dw, dh, ox, oy, fr, mirror);
    }
}

/// 腕をいちばん大きく振ったとき（`arms::SWING`）に、幅 `w` の立ち絵の左右からはみ出す画素数（腕の四隅で見積もる）。
fn swing_margin(arms: &[arms::Arm], w: f64) -> u32 {
    let mut out = 0.0f64;
    for a in arms {
        let p = &a.piece;
        let (l, t, r, b) = (
            p.x as f64,
            p.y as f64,
            (p.x + p.w as i32) as f64,
            (p.y + p.h as i32) as f64,
        );
        for ang in [-arms::SWING, arms::SWING] {
            let (sn, cs) = ang.sin_cos();
            for (x, y) in [(l, t), (r, t), (l, b), (r, b)] {
                let (dx, dy) = (x - a.pivot.0, y - a.pivot.1);
                let nx = a.pivot.0 + dx * cs + dy * sn;
                out = out.max(-nx).max(nx - w);
            }
        }
    }
    out.ceil().max(0.0) as u32 + if out > 0.0 { 2 } else { 0 }
}

/// 確かめ用（`desktop-ai-avatar-rig --walk`）: 歩くときの立ち絵を、1 歩（2 歩で 1 周期）の `frames` コマ横に並べて描く。
/// 描き方は歩き回るモードの窓と同じ（脚 → 体と表情 → 腕 → 前）。返すのは (幅, 高さ, 乗算済み BGRA)。
/// PSD のレイヤーのキーの一覧（`desktop-ai-avatar-rig --layers`。表情表を書くため）。
pub fn layer_keys(path: &std::path::Path) -> Result<Vec<String>, String> {
    assets::layer_keys(path)
}

/// `moods` があれば、歩くコマの代わりに、その表情（`名前` か `名前@視線`、視線は left・right・up・down）で立っている絵を並べる。
pub fn walk_sheet(
    p: &Pack,
    height: u32,
    frames: usize,
    moods: &[String],
) -> Result<(usize, usize, Vec<u32>), String> {
    let frames = if moods.is_empty() {
        frames
    } else {
        moods.len()
    };
    let (fig, done) = load_walk_figure(p, height, 1.0, true)?;
    let how = if fig.waddles() {
        "部品なし（歩くときは体全体をゆらす）"
    } else {
        "部品あり"
    };
    eprintln!("{}: {how} {}", p.id, done.join("・"));
    let (sw, fh) = (fig.sprite.w as usize, fig.sprite.h as usize);
    // 立ち絵の外へはみ出した所も見えるように、左右に余白
    let pad = sw / 8;
    let fw = sw + 2 * pad;
    let (w, h) = (fw * frames, fh);
    let mut px = vec![0u32; w * h];
    let look = Look {
        who: 0,
        mood: "idle".into(),
        mouth: 0,
        blink: false,
        flip: false,
        gaze: None,
        frame: None,
    };
    for k in 0..frames {
        if let Some(m) = moods.get(k) {
            let (mood, gaze) = m.split_once('@').unwrap_or((m, ""));
            let gaze = match gaze {
                "left" => Some(Gaze::Left),
                "right" => Some(Gaze::Right),
                "up" => Some(Gaze::Up),
                "down" => Some(Gaze::Down),
                _ => None,
            };
            let look = Look {
                mood: mood.into(),
                gaze,
                ..look.clone()
            };
            draw_figure(
                &mut px,
                w,
                h,
                (k * fw + pad) as i32,
                0,
                &fig,
                &look,
                None,
                None,
                false,
            );
            continue;
        }
        let stride = Some(k as f64 / frames as f64);
        let ox = (k * fw + pad) as i32;
        // コマ素材の walk があれば、0.1 秒おきのコマを並べる
        let look = Look {
            frame: fig
                .frames
                .as_ref()
                .and_then(|fr| fr.pick("walk", k as u64 * 100)),
            ..look.clone()
        };
        if fig.waddles() {
            // 部品が無ければ、窓と同じく体全体をゆらす
            let mut one = vec![0u32; fw * fh];
            draw_figure(
                &mut one, fw, fh, pad as i32, 0, &fig, &look, None, None, false,
            );
            let pivot = (fw as f64 / 2.0, fh as f64);
            let tf = warp::Tf::of(&walk::Pose::waddling(k as f64 / frames as f64, pivot));
            let (cw, ch) = (fw as i32, fh as i32);
            let mut turned = vec![0u32; fw * fh];
            warp::warp(&one, cw, ch, &tf, (0, 0), &mut turned, cw, ch, 0, 0, cw, ch);
            for y in 0..fh {
                px[y * w + k * fw..][..fw].copy_from_slice(&turned[y * fw..][..fw]);
            }
            continue;
        }
        draw_figure(&mut px, w, h, ox, 0, &fig, &look, stride, None, false);
    }
    Ok((w, h, px))
}

/// 表情表に出てくるレイヤーだけを読む。いつも描くレイヤー（body）が無ければ断る。
fn load_sprite(path: &Path, height: u32, face: &FaceMap) -> Result<Sprite, String> {
    if !path.exists() {
        return Err(format!(
            "立ち絵 {} がありません（パックの psd を確かめてください）",
            path.display()
        ));
    }
    let sprite = assets::load(path, height, Some(&face.all_keys()))?;
    if let Some(missing) = face.base.body.iter().find(|b| sprite.get(b).is_none()) {
        return Err(format!(
            "立ち絵 {} に「{missing}」レイヤーがありません（パックの [face] body）",
            path.display()
        ));
    }
    Ok(sprite)
}

/// 表情表にあって、立ち絵に無い部品（「happy の目」など）。読めない・体が無いなら Err。
pub fn missing_parts(path: &Path, face: &FaceMap) -> Result<Vec<String>, String> {
    let sprite = load_sprite(path, 200, face)?;
    let mut v = Vec::new();
    for mood in face.mood_names().chain(["neutral"]) {
        let f = face.face(mood_of(mood));
        for (what, cands) in [
            ("眉", f.brow),
            ("目", f.eyes),
            ("ほっぺ", f.cheek),
            ("口(閉)", f.mouth[0]),
            ("口(半)", f.mouth[1]),
            ("口(開)", f.mouth[2]),
        ] {
            // 頬は無くてもよい（体に描いてある立ち絵がある）
            let optional = what == "ほっぺ" && cands.is_empty();
            if !optional && sprite.first_of(cands).is_none() {
                v.push(format!("{mood} の{what} {cands:?}"));
            }
        }
    }
    if sprite.first_of(&face.base.blink).is_none() {
        v.push(format!("まばたき {:?}", face.base.blink));
    }
    Ok(v)
}

/// 待機の顔を描いて、目のまわり（頭）を正方形に切り出し、`size` 四方にする。
fn head_image(fig: &Figure, size: u32) -> Option<Vec<u32>> {
    let sprite = &fig.sprite;
    let eyes = sprite
        .first_of(fig.face.face(Mood::Idle).eyes)
        .and_then(|k| sprite.get(k))?;
    let (w, h) = (sprite.w as usize, sprite.h as usize);
    let mut canvas = vec![0u32; w * h];
    let look = Look {
        who: 0,
        mood: "idle".into(),
        mouth: 0,
        blink: false,
        flip: false,
        gaze: None,
        frame: None,
    };
    for p in parts_for(sprite, &fig.face, &look) {
        blit(&mut canvas, w, h, 0, 0, p, None);
    }
    let side = ((eyes.w as f32 * 1.75) as i32).clamp(8, w.min(h) as i32);
    let cx = eyes.x + eyes.w as i32 / 2;
    let cy = eyes.y + eyes.h as i32 / 2 - side / 8;
    let x0 = (cx - side / 2).clamp(0, w as i32 - side);
    let y0 = (cy - side / 2).clamp(0, h as i32 - side);
    let mut crop = Vec::with_capacity((side * side) as usize);
    for y in y0..y0 + side {
        let row = y as usize * w;
        crop.extend_from_slice(&canvas[row + x0 as usize..row + (x0 + side) as usize]);
    }
    Some(box_resize(&crop, side as u32, side as u32, size, size))
}

/// 乗算済み BGRA を面積平均で縮小する（拡大はしない前提の簡易版）。
fn box_resize(src: &[u32], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u32> {
    let mut out = vec![0u32; (dw * dh) as usize];
    for y in 0..dh {
        let sy0 = y * sh / dh;
        let sy1 = ((y + 1) * sh / dh).max(sy0 + 1).min(sh);
        for x in 0..dw {
            let sx0 = x * sw / dw;
            let sx1 = ((x + 1) * sw / dw).max(sx0 + 1).min(sw);
            let mut acc = [0u32; 4];
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let p = src[(sy * sw + sx) as usize];
                    for (k, a) in acc.iter_mut().enumerate() {
                        *a += (p >> (k * 8)) & 0xFF;
                    }
                }
            }
            let n = (sy1 - sy0) * (sx1 - sx0);
            out[(y * dw + x) as usize] = acc
                .iter()
                .enumerate()
                .fold(0, |v, (k, a)| v | ((a / n) << (k * 8)));
        }
    }
    out
}

/// 発言ごとに、大きめの音（95 パーセンタイル）を 1 として正規化する。小さい声の発言でも口がよく動くように。
fn normalize(env: &[f32]) -> Vec<f32> {
    let mut sorted: Vec<f32> = env.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by(f32::total_cmp);
    let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)].max(0.02);
    env.iter().map(|v| (v / p95).clamp(0.0, 1.0)).collect()
}

/// 口の開き（0 閉じ・1 半開き・2 開き）。
fn mouth_level(env: &[f32], elapsed: Duration) -> usize {
    let i = (elapsed.as_millis() as u64 / ENVELOPE_MS) as usize;
    match env.get(i) {
        Some(&v) if v > 0.55 => 2,
        Some(&v) if v > 0.2 => 1,
        _ => 0,
    }
}

/// 1 人分の「今の顔」。描き直しが要るかは、これの比較で決める。
#[derive(Clone, PartialEq, Debug)]
struct Look {
    /// 何人目のキャラか（Shared::ids の位置）
    who: usize,
    mood: String,
    mouth: usize,
    blink: bool,
    /// 左右反転して描く（歩き回るモードで右へ向いているとき。絵は左向きに描かれている）
    flip: bool,
    /// 視線（絵に描いてある向きで。歩くときの立ち絵に視線の差分があるときだけ）
    gaze: Option<Gaze>,
    /// コマ素材のコマ（Figure::frames の parts の番号）。あれば表情の代わりにこれを描く
    frame: Option<usize>,
}

/// 状態から、表示するキャラとそれぞれの顔（まばたき以外）を決める。
/// モードがキャラの id ならその人だけ、それ以外（全員のモード）なら全員。
fn decide(s: &Shared, now: Instant) -> Vec<Look> {
    let visible: Vec<usize> = match s.ids.iter().position(|id| *id == s.mode) {
        Some(i) => vec![i],

        None => (0..s.ids.len()).collect(),
    };
    visible
        .into_iter()
        .map(|i| {
            let name = s.ids[i].as_str();
            let (mood, mouth) = match &s.speaking {
                _ if s.listening => ("listening".to_string(), 0),
                Some(sp) if sp.speaker == name => (
                    sp.emotion.clone().unwrap_or_else(|| "neutral".into()),
                    mouth_level(&sp.env, now - sp.start),
                ),
                Some(_) => ("listening".to_string(), 0),
                None if s.thinking => ("thinking".to_string(), 0),
                None => match s.recent.get(name) {
                    Some((e, until)) if *until > now => (e.clone(), 0),
                    _ => ("idle".to_string(), 0),
                },
            };
            Look {
                who: i,
                mood,
                mouth,
                blink: false,
                flip: false,
                gaze: None,
                frame: None,
            }
        })
        .collect()
}

fn mood_of(name: &str) -> Mood<'_> {
    match name {
        "idle" => Mood::Idle,
        "listening" => Mood::Listening,
        "thinking" => Mood::Thinking,
        e => Mood::Emotion(e),
    }
}

/// 顔に使うパーツを、描く順（下から）に並べる。
fn parts_for<'a>(sprite: &'a Sprite, map: &FaceMap, look: &Look) -> Vec<&'a Part> {
    let f: Face = map.face(mood_of(&look.mood));
    let closed = look.blink && f.blink && !map.base.blink.is_empty();
    let eyes = match look.gaze {
        _ if closed => map.base.blink.as_slice(),
        // 待機の目のときだけ、視線の差分に替える
        Some(g) if f.plain_eyes && sprite.first_of(map.gaze.get(g)).is_some() => map.gaze.get(g),
        _ => f.eyes,
    };
    let skin = if closed && !map.base.blink_skin.is_empty() {
        map.base.blink_skin.as_slice()
    } else {
        f.skin
    };
    let mut keys: Vec<&str> = map.base.body.iter().map(String::as_str).collect();
    for cands in [skin, f.cheek, f.brow, eyes, f.mouth[look.mouth.min(2)]] {
        if let Some(k) = sprite.first_of(cands) {
            keys.push(k);
        }
    }
    keys.extend(
        f.extra
            .iter()
            .map(String::as_str)
            .filter(|k| sprite.get(k).is_some()),
    );
    let mut parts: Vec<&Part> = keys.iter().filter_map(|k| sprite.get(k)).collect();
    parts.sort_by_key(|p| std::cmp::Reverse(p.order));
    parts
}

/// 乗算済みアルファの「上に重ねる」合成。`mirror` に立ち絵の幅を渡すと、その幅の中で左右反転して描く。
fn blit(dst: &mut [u32], dw: usize, dh: usize, ox: i32, oy: i32, p: &Part, mirror: Option<i32>) {
    for py in 0..p.h as i32 {
        let y = oy + p.y + py;
        if y < 0 || y >= dh as i32 {
            continue;
        }
        for px in 0..p.w as i32 {
            let x = match mirror {
                Some(sw) => ox + sw - 1 - (p.x + px),
                None => ox + p.x + px,
            };
            if x < 0 || x >= dw as i32 {
                continue;
            }
            let s = p.px[(py as u32 * p.w + px as u32) as usize];
            if s >> 24 == 0 {
                continue;
            }
            let di = y as usize * dw + x as usize;
            dst[di] = over(dst[di], s);
        }
    }
}

/// 乗算済みアルファの 1 画素 `s` を `d` の上に重ねる。
#[inline]
fn over(d: u32, s: u32) -> u32 {
    let sa = s >> 24;
    if sa == 255 {
        return s;
    }
    if sa == 0 {
        return d;
    }
    let inv = 255 - sa;
    let ch = |shift: u32| {
        let sc = (s >> shift) & 0xFF;
        let dc = (d >> shift) & 0xFF;
        (sc + (dc * inv + 127) / 255).min(255) << shift
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sisters() -> Vec<String> {
        vec!["kuro".into(), "shiro".into()]
    }

    #[test]
    fn mouth_follows_volume() {
        let env = normalize(&[0.0, 0.01, 0.05, 0.1, 0.1, 0.1]);
        assert_eq!(mouth_level(&env, Duration::from_millis(0)), 0);
        assert_eq!(mouth_level(&env, Duration::from_millis(65)), 1);
        assert_eq!(mouth_level(&env, Duration::from_millis(95)), 2);
        assert_eq!(mouth_level(&env, Duration::from_millis(10_000)), 0);
    }

    #[test]
    fn decide_speaker_talks_and_sister_listens() {
        let now = Instant::now();
        let s = Shared {
            ids: sisters(),
            mode: "duo".into(),
            speaking: Some(Speaking {
                speaker: "shiro".into(),
                emotion: Some("happy".into()),
                env: vec![1.0; 10],
                start: now,
            }),
            ..Default::default()
        };
        let looks = decide(&s, now);
        assert_eq!(looks.len(), 2);
        assert_eq!(looks[0].mood, "listening");
        assert_eq!((looks[1].mood.as_str(), looks[1].mouth), ("happy", 2));
    }

    #[test]
    fn bubbles_expire_and_queue() {
        let mut s = Shared {
            bubble_on: true,
            ..Default::default()
        };
        let now = Instant::now();
        s.set_bubble(None, "考え中…", None);
        assert_eq!(s.bubble_now(now).unwrap().text, "考え中…");
        s.bubble_queue.push_back((
            Bubble {
                who: Some("kuro".into()),
                text: "a".into(),
            },
            Duration::from_secs(1),
        ));
        // 期限なしの吹き出しが出ている間は順番待ち
        assert_eq!(s.bubble_now(now).unwrap().text, "考え中…");
        s.bubble = None;
        assert_eq!(s.bubble_now(now).unwrap().text, "a");
        assert!(s.bubble_now(now + Duration::from_secs(2)).is_none());
        // お知らせは、ほかの吹き出しが無くなってから
        let b = |t: &str| Bubble {
            who: None,
            text: t.into(),
        };
        s.notices.push_back((b("お知らせ"), Duration::from_secs(1)));
        s.set_bubble(Some("shiro"), "話す", None);
        assert_eq!(s.bubble_now(now).unwrap().text, "話す");
        s.bubble = None;
        assert_eq!(s.bubble_now(now).unwrap().text, "お知らせ");
        // 長い文は切る
        s.set_bubble(Some("shiro"), &"あ".repeat(300), None);
        assert_eq!(
            s.bubble_now(now).unwrap().text.chars().count(),
            BUBBLE_MAX_CHARS + 1
        );
        // 設定で切っていれば出さない
        s.bubble_on = false;
        assert!(s.bubble_now(now).is_none());
    }

    #[test]
    fn listening_wins_over_everything() {
        let now = Instant::now();
        let s = Shared {
            ids: sisters(),
            mode: "duo".into(),
            thinking: true,
            listening: true,
            speaking: Some(Speaking {
                speaker: "kuro".into(),
                emotion: None,
                env: vec![1.0; 10],
                start: now,
            }),
            ..Default::default()
        };
        assert!(
            decide(&s, now)
                .iter()
                .all(|l| l.mood == "listening" && l.mouth == 0)
        );
    }

    #[test]
    fn decide_single_mode_and_thinking() {
        let s = Shared {
            ids: sisters(),
            mode: "kuro".into(),
            thinking: true,
            ..Default::default()
        };
        let looks = decide(&s, Instant::now());
        assert_eq!(looks.len(), 1);
        assert_eq!((looks[0].who, looks[0].mood.as_str()), (0, "thinking"));
    }

    #[test]
    fn blit_over_premultiplied() {
        let mut dst = vec![0xFF00_00FFu32]; // 不透明の青
        let p = Part {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            px: vec![0x8080_0000], // 半透明の赤（乗算済み）
            order: 0,
        };
        blit(&mut dst, 1, 1, 0, 0, &p, None);
        let d = dst[0];
        assert_eq!(d >> 24, 0xFF);
        assert_eq!((d >> 16) & 0xFF, 0x80);
        assert!(((d & 0xFF) as i32 - 0x7F).abs() <= 1);
    }

    #[test]
    fn packed_drawing_matches_the_plain_one() {
        // 6×5 の絵: 1 行目と 4・5 行目は透明、途中に半透明
        let (w, h) = (6u32, 5u32);
        let mut px = vec![0u32; 30];
        px[6 + 1] = 0xFF11_2233;
        px[6 + 4] = 0x8040_4040;
        px[12 + 2] = 0xFFAA_BBCC;
        let part = Part {
            x: 0,
            y: 0,
            w,
            h,
            px,
            order: 0,
        };
        let packed = Packed::new(&part, w, h);
        assert_eq!(packed.rows.len(), 2);
        assert_eq!(packed.px.len(), 4 + 1);
        // 透明な所へ・下地のある所へ、はみ出す位置にも
        for (ox, oy) in [(0, 0), (3, 2), (-2, -1), (5, 4)] {
            for base in [0u32, 0xFF00_8000] {
                let mut a = vec![base; 8 * 7];
                let mut b = a.clone();
                blit(&mut a, 8, 7, ox, oy, &part, None);
                packed.draw(&mut b, 8, 7, ox, oy, base == 0);
                assert_eq!(a, b, "({ox}, {oy}) 下地 {base:x}");
            }
        }
    }

    #[test]
    fn blit_mirrors_within_the_figure() {
        // 幅 4 の立ち絵の左端 1px のパーツ → 反転すると右端に来る
        let p = Part {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            px: vec![0xFF11_2233],
            order: 0,
        };
        let mut dst = vec![0u32; 6];
        blit(&mut dst, 6, 1, 1, 0, &p, Some(4));
        assert_eq!(dst, vec![0, 0, 0, 0, 0xFF11_2233, 0]);
    }

    #[test]
    fn walk_hold_keeps_the_bar_then_lets_go() {
        let s = Arc::new(Mutex::new(Shared {
            walk: true,
            ..Default::default()
        }));
        let h = AvatarHandle {
            shared: s,
            head: Arc::new(Vec::new()),
        };
        assert!(!h.bar_wanted(), "歩いている間は入力欄を出さない");
        h.hold_for_input();
        assert!(h.bar_wanted(), "呼ばれたら出す");
        h.set_walk(false);
        assert!(h.with(|s| s.place_request), "やめたらおうちへ");
        assert!(!h.bar_wanted(), "おうちへ歩いて帰る間は出さない");
        h.with(|s| s.homing = false); // 立ち絵の窓が、着いたら下ろす
        assert!(h.bar_wanted(), "歩かないときはいつも出す");
    }

    /// 立ち絵の無いキャラがいても、ほかのキャラは出す（実物の素材があるときだけ、後半も調べる）。
    #[test]
    fn a_missing_picture_does_not_hide_the_others() {
        let cast = crate::pack::tests::test_cast();
        let mut sizes = size::Sizes::new();
        assert!(load_figures(&cast, "duo", 100, &sizes).is_err());
        let mut cast = crate::pack::tests::repo_cast();
        if !cast.packs.iter().all(|p| p.psd.as_ref().unwrap().exists()) {
            eprintln!("skip: 素材が無い");
            return;
        }
        cast.packs[1].psd = Some("no-such.psd".into());
        let (here, gone) = (cast.packs[0].id.clone(), cast.packs[1].id.clone());
        let (shown, problems) = load_figures(&cast, "duo", 100, &sizes).unwrap();
        assert_eq!((shown.len(), problems.len()), (1, 1));
        assert_eq!(shown[0].1.id, here);
        // 使っていないキャラの分は知らせない
        assert!(
            load_figures(&cast, &here, 100, &sizes)
                .unwrap()
                .1
                .is_empty()
        );
        assert!(load_figures(&cast, &gone, 100, &sizes).is_err());
        // 大きさは、いつもの立ち絵にも歩くときの立ち絵にも効く
        let (p, before) = (&shown[0].0, shown[0].1.sprite.h as f32);
        sizes.insert(here.clone(), 50);
        let half = load_figures(&cast, &here, 100, &sizes).unwrap().0;
        assert!((half[0].1.sprite.h as f32 - before / 2.0).abs() <= 2.0);
        let h = |size| load_walk_figure(p, 200, size, true).unwrap().0.sprite.h as f32;
        assert!((h(0.5) - h(1.0) / 2.0).abs() <= 2.0);
    }

    /// 実物の素材で、使う表情のパーツがすべて見つかるか（素材があるときだけ）。
    #[test]
    fn real_assets_have_every_face_part() {
        let cast = crate::pack::tests::repo_cast();
        for p in &cast.packs {
            check_faces(p.psd.as_ref().unwrap(), &p.face, &p.id);
            // 歩き用の立ち絵（デフォルメ）の表情と視線も
            if let Some(w) = &p.walk {
                check_faces(&w.psd, &w.face, &p.id);
                for g in [Gaze::Left, Gaze::Right, Gaze::Up, Gaze::Down] {
                    let cands = w.face.gaze.get(g);
                    if w.psd.exists() && !cands.is_empty() {
                        let sprite = load_sprite(&w.psd, 300, &w.face).unwrap();
                        assert!(
                            sprite.first_of(cands).is_some(),
                            "視線 {g:?} {cands:?} が無い"
                        );
                    }
                }
            }
        }
    }

    fn check_faces(path: &std::path::Path, face: &FaceMap, id: &str) {
        {
            if !path.exists() {
                eprintln!("skip: {} が無い", path.display());
                return;
            }
            let sprite = load_sprite(path, 400, face).unwrap();
            let full = assets::load(path, 400, None).unwrap();
            eprintln!(
                "{}: 使うレイヤーだけ {}x{} / 全部 {}x{}",
                id, sprite.w, sprite.h, full.w, full.h
            );
            assert_eq!(
                missing_parts(path, face).unwrap(),
                Vec::<String>::new(),
                "{id}"
            );
        }
    }
}
