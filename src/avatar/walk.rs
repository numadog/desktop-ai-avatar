//! 歩き回るモードの動きの計算（Win32 を呼ばない部分。時計を進めて試験できるように分けてある）。
//!
//! ここでは 1 枚の窓（立ち絵の並び）を 1 人として動かす。
//!
//! - 位置は立ち絵の範囲（回す前）の**真ん中の x と下端（足元）の y**で持つ。**画面全体を縦横無尽に**歩く（Desktop Goose のように、
//!   作業領域の中の好きな点へ斜めにも縦にも向かう。空中でも落ちない。隣のモニターへもそのまま歩いて渡る）。
//! - 体は 1 枚絵なので、動きは絵全体の**傾き（回転）・つぶし**と窓の位置で表す（`Pose`）。回す軸（`pivot`）は状態ごとに変える
//!   （つままれる＝つまんだ点、着地＝足元）。壁登りはしない
//! - つままれると、つまんだ点を軸に振り子になる（重心が下に来るように回り、カーソルを振ると揺れる）
//! - 話している・考え中・聞いている・吹き出し・誰も見ていないときは新しく動き出さない
//! - 位置は経過時間×速さで進める（tick が遅れても速さは変わらない）

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::time::{Duration, Instant};

use super::place::Rect;

/// 1 枚のモニター。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    /// モニター全体
    pub full: Rect,
    /// 作業領域（タスクバーを除いた範囲）。この中を動く
    pub work: Rect,
}

impl Screen {
    fn left(&self) -> f64 {
        self.work.x as f64
    }
    fn right(&self) -> f64 {
        self.work.right() as f64
    }
    fn top(&self) -> f64 {
        self.work.y as f64
    }
    fn floor(&self) -> f64 {
        self.work.bottom() as f64
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.left() && x < self.right() && y >= self.top() && y < self.floor()
    }
}

/// 動きの多さ（設定 `avatar.walk.activity`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Activity {
    /// 控えめ（ほとんど立ち止まっている）
    #[default]
    Calm,
    Normal,
    Lively,
}

impl Activity {
    pub fn parse(s: &str) -> Option<Activity> {
        match s.trim().to_ascii_lowercase().as_str() {
            "calm" | "控えめ" => Some(Activity::Calm),
            "normal" | "ふつう" => Some(Activity::Normal),
            "lively" | "元気" => Some(Activity::Lively),
            _ => None,
        }
    }

    /// 休み終わりに、歩く代わりにひとり遊びをする割合。
    fn play_chance(self) -> f64 {
        match self {
            Activity::Calm => 0.2,
            Activity::Normal => 0.25,
            Activity::Lively => 0.3,
        }
    }

    /// 休む秒数の幅と、動く秒数の幅。
    fn ranges(self) -> ((u64, u64), (u64, u64)) {
        match self {
            Activity::Calm => ((8, 30), (6, 15)),
            Activity::Normal => ((4, 18), (8, 20)),
            Activity::Lively => ((2, 8), (10, 25)),
        }
    }
}

/// いまの動き（表情を決めるのに使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Stand,
    Walk,
    /// つままれている
    Held,
    /// つままれたまま、じたばたしている
    Struggle,
    /// 着地・放されたあとの、むにっ
    Land,
    /// 頭をなでられている（照れる）
    Petted,
    /// 眠っている（閉じ目）
    Sleep,
    /// ひとり遊び・起きたとき（伸び・くるっと回る・跳ねる）
    Play,
    /// 鳴っている音に合わせて揺れている
    Dance,
    /// 作業のお供: 打っている窓のそばで、一緒にうなずいている
    Nod,
    /// 跳んでいる（前面の窓の上へ・から）
    Jump,
    /// 構ってほしい（前面の窓の上に乗っている）: わくわく → こちらを見る・窓をのぞき込む → むくれる → しょんぼり
    Eager,
    Peek,
    Pout,
    Dejected,
    /// 乗っているときにクリックされた（ぱっと笑顔）
    Joy,
    /// ゲームを遊んでいる窓の横で観戦している
    Watch,
}

/// 作業のお供（段 3）: キーボードを打っている窓のそばの、立つ場所。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Company {
    /// 足元の真ん中を置く所
    pub spot: (f64, f64),
    /// そこで窓の方を向くと右向きか
    pub face_right: bool,
    /// 今まさに打っている（うなずく）。打つ手が止まって少しの間は、そばにいるだけ
    pub typing: bool,
    /// ゲームの観戦（うなずかず、観戦の顔で窓の方を見ている）
    pub watch: bool,
}

/// 一緒に歩くとき、ついて行く方の立つ所（段 4。`Pair` が tick ごとに決める）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    /// 足元の真ん中を置く所（先に歩く方の後ろ、止まっていれば横）
    pub spot: (f64, f64),
    /// そばで止まったら向く向き（先に歩く方と同じ）
    pub face_right: bool,
    /// 先に歩く方が歩いている（離されないようについて歩く）
    pub moving: bool,
}

/// 2 人のつきあい方の設定（`[avatar.walk] pair`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PairMode {
    /// 一緒とばらばらを 5〜20 分ごとに切り替える
    #[default]
    Mix,
    Together,
    Apart,
}

impl PairMode {
    pub fn parse(s: &str) -> Option<PairMode> {
        match s {
            "mix" | "いろいろ" => Some(PairMode::Mix),
            "together" | "一緒" => Some(PairMode::Together),
            "apart" | "ばらばら" => Some(PairMode::Apart),
            _ => None,
        }
    }
}

/// ひとり遊びの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Play {
    /// 伸び（縦に伸びて戻る）。起きたときもこれ
    Stretch,
    /// 見回す（左右を 2 回ずつ見る）
    LookAround,
    /// その場でくるっと振り向いて戻る（小さく 1 回跳ねて、跳んでいる間だけ反対を向く）。
    /// 画面の中で 1 回転させるのは、転げ回って暴れているように見えたのでやめた
    Spin,
    /// 小さく 3 回跳ねる
    Hop,
}

impl Play {
    const ALL: [Play; 4] = [Play::Stretch, Play::LookAround, Play::Spin, Play::Hop];

    /// 続く秒数。
    fn secs(self) -> f64 {
        match self {
            Play::Stretch => 1.6,
            Play::LookAround => 2.4,
            Play::Spin => 0.9,
            Play::Hop => 3.0 * HOP,
        }
    }
}

// 壁登り（壁を登る・しがみつく・天井を伝う・ぶら下がる・手を離して落ちる・壁から跳び下りる）は
// 壁登りは使っていない。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// 立ち止まっている（この時刻まで）
    Rest { until: Instant },
    /// 歩いている（足元の真ん中が `to` へ `speed` px/秒で向かう）
    Walk {
        to: (f64, f64),
        until: Instant,
        speed: f64,
    },
    /// つままれている
    Held(Grab),
    /// 頭をなでられている（この時刻まで。なで続けると延びる）
    Pet { until: Instant },
    /// 眠っている（誰も見ていない間。起きたら伸びをする）
    Sleep,
    /// ひとり遊び（`facing0` は始めたときの向き。見回したあと元に戻す）
    Play { kind: Play, facing0: bool },
    /// 跳んでいる（`from` から `to` へ放物線で。`up` なら着いたら窓の上に乗る、そうでなければ着地）
    Jump {
        from: (f64, f64),
        to: (f64, f64),
        start: Instant,
        secs: f64,
        up: bool,
    },
    /// 前面の窓の上に乗って、構ってほしがっている（`clicked` はクリックされた時刻、`dodge` はカーソルを横へ避けている途中）
    Perch {
        clicked: Option<Instant>,
        dodge: Option<Dodge>,
    },
    /// 着地・放された直後（`tilt0` から傾きを戻し、そのあと足元を軸にむにっとつぶれて戻る）
    Land {
        start: Instant,
        tilt0: f64,
        pivot: (f64, f64),
    },
}

/// 窓の上でカーソルを避けて、タイトルバーの上を `from` から `to` へ小さく跳んで動いている（x だけ）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dodge {
    from: f64,
    to: f64,
    start: Instant,
}

/// つままれている間の振り子の状態。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grab {
    /// つまんだ点（回す前の立ち絵の中の位置）
    at: (f64, f64),
    /// カーソル（画面）
    cursor: (f64, f64),
    /// 前の tick のカーソルと、その横の速さ（加速度を出すため）
    prev: (f64, f64),
    vx: f64,
    /// 振れ（重心が真下に来る向きからの角度）と角速度
    theta: f64,
    omega: f64,
    /// 最後にカーソルが大きく動いた時刻（じっとしているとじたばた）
    still_since: Instant,
}

/// いまの見た目。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// 立ち絵（回す前）の左上（跳ねる高さも込み）
    pub x: i32,
    pub y: i32,
    /// 右を向いている（絵が左向きに描かれているので、右へ進むときは左右反転する）
    pub facing_right: bool,
    /// 位置が tick ごとに変わる
    pub moving: bool,
    /// 傾き（ラジアン。画面で時計回りが正）。`pivot` を軸に回す
    pub tilt: f64,
    /// 回す・つぶす軸（回す前の立ち絵の中の位置）
    pub pivot: (f64, f64),
    /// 縦の伸び縮み（1.0 でそのまま。0.85 なら 15% つぶれ、横は少し広がる）
    pub squash: f64,
    pub act: Act,
    /// 歩いている間の脚の周期（0〜1 で 1 周＝2 歩）。歩いていなければ None（`legs.rs`）
    pub stride: Option<f64>,
}

/// 部品の無い立ち絵の歩き: 周期の位置 `pos`（1 で 1 周＝2 歩）と強さ `amp` のときの（傾き、沈む深さ）。
fn waddle(pos: f64, amp: f64) -> (f64, f64) {
    let a = pos * 2.0 * PI;
    (WADDLE * amp * a.sin(), WADDLE_DIP * amp * a.cos().powi(2))
}

impl Pose {
    /// 確かめ用: 部品の無い立ち絵が歩いているところ（`pivot` は足元の真ん中）。
    pub fn waddling(pos: f64, pivot: (f64, f64)) -> Pose {
        let (tilt, dip) = waddle(pos, 1.0);
        Pose {
            x: 0,
            y: 0,
            facing_right: false,
            moving: true,
            tilt,
            pivot,
            squash: 1.0 - dip,
            act: Act::Walk,
            stride: None,
        }
    }

    /// 回しも・つぶしもしない（そのまま描ける）。
    pub fn is_plain(&self) -> bool {
        self.tilt.abs() < 0.002 && (self.squash - 1.0).abs() < 0.002
    }
}

/// 歩き手（1 枚の窓）。
pub struct Walker {
    /// 立ち絵の真ん中の x と、足元の y
    cx: f64,
    feet: f64,
    /// 立ち絵の幅・高さ
    w: f64,
    h: f64,
    facing_right: bool,
    phase: Phase,
    /// 歩く速さ（px/秒）
    speed: f64,
    activity: Activity,
    rng: u64,
    last: Instant,
    /// 今の動きを始めた時刻（跳ねる周期の起点）
    since: Instant,
    /// おうち（歩き回るのをやめたときに帰る、足元の真ん中）。帰っている間だけ Some
    home: Option<(f64, f64)>,
    /// おうちに着いた（または、全画面のモニター・時間切れでこれ以上近づけない）
    arrived: bool,
    /// 鳴っている音の拍（`music.rs`）。立ち止まっている間はこれに合わせて揺れる
    groove: Option<super::music::Groove>,
    /// 作業のお供の立つ場所（キーボードを打っている間だけ Some）
    company: Option<Company>,
    /// 一緒に歩くとき、ついて行く方の立つ所（ついて行く方だけ Some）
    follow: Option<Follow>,
    /// 夜（休みが長く、ひとり遊びが減り、ときどきうとうとする）
    night: bool,
    /// うとうとしている（この時刻まで。誰も見ていなくて眠っているときは None）
    doze_until: Option<Instant>,
    /// 窓のふちを渡り歩いている（構ってほしくて乗っているのではない）。窓の上にいない間は None
    ledge: Option<Ledge>,
    /// 腕・脚の部品が無い立ち絵: 歩く間、体全体を左右にゆらして歩きを表す
    waddle: bool,
    /// ゆれの強さ（0〜1。歩き出し・止まりでなめらかに変える）と、ゆれの位置（1 で 1 周＝2 歩）
    waddle_amp: f64,
    waddle_pos: f64,
}

/// 窓のふちを渡り歩いているときのこと。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ledge {
    /// この時刻を過ぎたら、隣の窓へ跳び移るか降りる（窓の側が決める）
    until: Instant,
    /// ふちの上を歩いている途中（x だけ。歩く速さで）
    stroll: Option<Dodge>,
}

/// 振り子の重力（px/秒²。拡大率 100% のとき）
const GRAVITY_96: f64 = 2600.0;
/// 歩く速さ（px/秒。拡大率 100% のとき）
pub const SPEED_96: f64 = 40.0;
/// 1 歩の時間
const STEP: f64 = 0.4;
/// 跳ねる高さ（背丈に対する割合）。0 なら跳ねずに滑るように進む
const BOUNCE: f64 = 0.0;
/// 部品の無い立ち絵の歩き: 左右のゆれ（ラジアン。3 度ほど）、1 歩ごとに沈む深さ、強さが 0 から 1 になるまでの秒数。
/// 足元を軸に傾けるだけで、足は浮かせない
const WADDLE: f64 = 0.05;
const WADDLE_DIP: f64 = 0.015;
const WADDLE_EASE: f64 = 0.3;
/// 話し終わってから動き出すまで
const AFTER_BUSY: Duration = Duration::from_secs(5);
/// 放されてから傾きを戻すまで・むにっとするまで（秒）
const SETTLE: f64 = 0.3;
const SQUISH: f64 = 0.6;
/// つままれたままじっとしていると、じたばたし始めるまで
const STRUGGLE_AFTER: Duration = Duration::from_millis(900);
/// 振り子の減衰（1/秒）と振れの上限（ラジアン）。試し版で「思ったより激しい」と言われたので穏やかにしてある
const DAMPING: f64 = 3.5;
const MAX_SWING: f64 = 0.7;
/// カーソルを振ったときの効き（本物の振り子の何割か）
const KICK: f64 = 0.35;
/// ぶら下がって静かにしているときの傾き: 重心が真下に来る角度の何割か、と上限（ラジアン。足をつまんでも逆さまにはならない）
const REST_SOFT: f64 = 0.5;
const REST_MAX: f64 = 0.6;
/// じたばたの振れ（ラジアン）と速さ（ラジアン/秒）
const STRUGGLE: f64 = 0.05;
const STRUGGLE_RATE: f64 = 14.0;
/// なでるのをやめてから、照れた顔が残る秒数
/// 作業のお供: 立つ場所の「そば」の距離（px）、向かう速さ（ふだんの何倍か）、休み終わりに跳ねて応援する割合、うなずく周期（秒）
const COMPANY_NEAR: f64 = 30.0;
const COMPANY_RUN: f64 = 1.5;
const CHEER: f64 = 0.25;
const NOD: f64 = 1.1;
/// 音が鳴っている間、休み終わりに歩き出さずに揺れ続ける割合
const GROOVE_STAY: f64 = 0.7;
/// 揺れの傾き（ラジアン）と、拍ごとに沈む深さ
const SWAY: f64 = 0.05;
const DIP: f64 = 0.02;
/// なでるのをやめてから、照れた顔が残る秒数
/// ついて行く方: 止まっている相手からこれ（立ち絵の幅の割合）より離れたら歩き出す。離されたら最大この倍の速さで追う
const FOLLOW_NEAR: f64 = 0.35;
const FOLLOW_RUN: f64 = 1.6;
/// 一緒・ばらばらを続ける秒数
const BOND_SECS: (u64, u64) = (300, 1200);
/// 窓の上へ跳ぶ秒数（距離で決める）と、放物線の高さ（背丈の割合）
const JUMP_SECS: (f64, f64) = (0.6, 1.5);
const JUMP_ARC: f64 = 0.35;
/// 乗ってからの移り変わり（秒）: わくわく → ちらちら → むくれる → しょんぼり → 降りる
const PERCH_EAGER: f64 = 4.0;
const PERCH_PEEK: f64 = 30.0;
const PERCH_POUT: f64 = 60.0;
const PERCH_MAX: f64 = 90.0;
/// 窓のふちに乗っていられる長さの上限（秒。ふつうは窓の側が先に跳び移らせる・降ろす）
const LEDGE_MAX: f64 = 300.0;
/// ちらちら: こちらを見る・のぞき込むを切り替える間隔。むくれて足踏みする間隔
const PEEK_EVERY: f64 = 2.5;
const STOMP: f64 = 0.8;
/// 窓の上でカーソルを避ける 1 跳びの秒数と高さ（背丈に対して）
const DODGE_SECS: f64 = 0.4;
const DODGE_HOP: f64 = 0.08;
const PET_LINGER: Duration = Duration::from_millis(900);
/// 1 回跳ねる秒数と、高さ（背丈に対して）
const HOP: f64 = 0.38;
const HOP_HEIGHT: f64 = 0.06;
/// くるっと振り向くときに跳ぶ高さ（背丈に対して）
const SPIN_HOP: f64 = 0.08;
/// 夜: 休む長さの倍率・ひとり遊びの割合の倍率・休み終わりにうとうとする割合・うとうとする秒数
const NIGHT_REST: u32 = 2;
const NIGHT_PLAY: f64 = 0.4;
const DOZE: f64 = 0.3;
const DOZE_SECS: (u64, u64) = (20, 60);
/// 寝息の 1 回の秒数と、つぶれの深さ・ゆれ幅（座り込んだように少しつぶれて、ゆっくり上下）
const BREATH: f64 = 4.0;
const SLEEP_SQUASH: f64 = 0.95;
const BREATH_DEPTH: f64 = 0.012;

/// おうちへ帰るときの速さ（ふだんの何倍か）と、遠くても帰り着くまでの秒数の上限（それより遠ければもっと速く）
const HOME_RUN: f64 = 3.0;
const HOME_SECS: f64 = 5.0;
/// 小走りでも脚の振りはふだんの 2 倍まで（速すぎるとちらつく）
const MAX_LEG_RATE: f64 = 2.0;

impl Walker {
    /// 今の立ち絵の範囲（回す前）から始める。その場に立つ（空中でも落ちない）。
    pub fn new(fig: Rect, speed: f64, activity: Activity, now: Instant, seed: u64) -> Self {
        Walker {
            cx: fig.x as f64 + fig.w as f64 / 2.0,
            feet: fig.bottom() as f64,
            w: fig.w as f64,
            h: fig.h as f64,
            facing_right: false,
            phase: Phase::Rest {
                until: now + Duration::from_millis(1500),
            },
            speed,
            activity,
            rng: seed | 1,
            last: now,
            since: now,
            home: None,
            arrived: false,
            groove: None,
            company: None,
            follow: None,
            night: false,
            doze_until: None,
            ledge: None,
            waddle: false,
            waddle_amp: 0.0,
            waddle_pos: 0.0,
        }
    }

    /// 腕・脚の部品が無い立ち絵か（歩く間、体全体をゆらす）。
    pub fn set_waddle(&mut self, on: bool) {
        self.waddle = on;
    }

    /// 立ち絵の大きさが変わった（モードの切替など）。足元の真ん中はそのまま。
    pub fn resize(&mut self, w: i32, h: i32) {
        self.w = w as f64;
        self.h = h as f64;
    }

    pub fn set_activity(&mut self, a: Activity) {
        self.activity = a;
    }

    /// 夜になった・朝になった。
    pub fn set_night(&mut self, on: bool) {
        self.night = on;
    }

    /// 知らせ: その場でひとり遊びの動きをする（Steam のフレンドが遊び始めた → 小さく 3 回跳ねる、新しい曲 → くるっと回る）。立っている・歩いている・ひとり遊びの間だけ
    /// （つままれている・跳んでいる・窓の上・眠っている・帰る途中はしない）。頭が作業領域の上に出るならしない。したら true。
    pub fn play_now(&mut self, kind: Play, screens: &[Screen], now: Instant) -> bool {
        if self.home.is_some()
            || !matches!(
                self.phase,
                Phase::Rest { .. } | Phase::Walk { .. } | Phase::Play { .. }
            )
        {
            return false;
        }
        let room = self
            .screen_of(screens)
            .map_or(0.0, |i| self.feet - self.h - screens[i].top());
        if room < self.h * HOP_HEIGHT + 2.0 {
            return false;
        }
        self.play(kind, now);
        true
    }

    /// つままれた。`at` はつまんだ点（回す前の立ち絵の中）、`cursor` は画面のカーソル。
    pub fn hold(&mut self, at: (f64, f64), cursor: (f64, f64), now: Instant) {
        let at = (at.0.clamp(0.0, self.w), at.1.clamp(0.0, self.h));
        // 今の傾きから振り始める（ぶら下がっている重心の向きからのずれ）
        let tilt = self.pose(now).tilt;
        let theta = wrap(tilt - self.rest_tilt(at));
        self.place_at(at, cursor);
        self.phase = Phase::Held(Grab {
            at,
            cursor,
            prev: cursor,
            vx: 0.0,
            theta,
            omega: 0.0,
            still_since: now,
        });
        self.since = now;
    }

    /// つままれたまま、カーソルが動いた。
    pub fn drag_to(&mut self, cursor: (f64, f64)) {
        if let Phase::Held(g) = &mut self.phase {
            g.cursor = cursor;
        }
    }

    /// 放された。その場に立つ（傾きを戻してから、むにっとつぶれる）。
    pub fn release(&mut self, now: Instant) {
        if let Phase::Held(g) = self.phase {
            let tilt = self.rest_tilt(g.at) + g.theta;
            self.place_at(g.at, g.cursor);
            self.phase = Phase::Land {
                start: now,
                tilt0: wrap(tilt),
                pivot: g.at,
            };
            self.since = now;
        }
    }

    pub fn is_held(&self) -> bool {
        matches!(self.phase, Phase::Held(_))
    }

    /// 頭をなでられた（なでている間は何度でも呼ぶ）。歩いていたら止まり、照れる。つままれている・帰る途中は何もしない。
    pub fn pet(&mut self, now: Instant) {
        if self.home.is_some()
            || self.is_perched()
            || matches!(self.phase, Phase::Held(_) | Phase::Land { .. })
        {
            return;
        }
        let until = now + PET_LINGER;
        if !matches!(self.phase, Phase::Pet { .. }) {
            self.start(Phase::Pet { until }, now);
        } else {
            self.phase = Phase::Pet { until };
        }
    }

    /// 鳴っている音の拍（無ければ None）。tick ごとに渡す。
    pub fn set_groove(&mut self, g: Option<super::music::Groove>) {
        self.groove = g;
    }

    /// 作業のお供の立つ場所（打っていなければ None）。ときどき渡す。
    pub fn set_company(&mut self, c: Option<Company>) {
        self.company = c;
    }

    /// 一緒に歩くときの、ついて行く先（`Pair` が決める）。
    pub fn set_follow(&mut self, f: Option<Follow>) {
        self.follow = f;
    }

    /// 前面の窓の上（足元の真ん中 `spot`）へ跳んで乗る。歩いている・休んでいる・遊んでいるときだけ（乗れたら true）。
    pub fn perch(&mut self, spot: (f64, f64), now: Instant) -> bool {
        if !self.can_perch() {
            return false;
        }
        self.jump(spot, true, now);
        true
    }

    /// 乗れる状態か（つままれている・なでられている・眠っている・帰る途中・もう乗っているときは乗らない）。
    pub fn can_perch(&self) -> bool {
        self.home.is_none()
            && matches!(
                self.phase,
                Phase::Rest { .. } | Phase::Walk { .. } | Phase::Play { .. }
            )
    }

    /// 乗っている窓が動いた: 一緒に動く（跳んでいる途中なら行き先が変わる）。
    pub fn perch_moved(&mut self, spot: (f64, f64)) {
        match &mut self.phase {
            Phase::Perch { dodge, .. } => {
                // 避けている途中なら、跳ぶ先（`spot`）と出た所を同じだけずらす
                match dodge {
                    Some(d) => {
                        d.from += spot.0 - d.to;
                        d.to = spot.0;
                    }
                    None => match self.ledge.as_mut().and_then(|l| l.stroll.as_mut()) {
                        // ふちを歩いている途中なら、行き先（`spot`）と出た所を同じだけずらす
                        Some(s) => {
                            s.from += spot.0 - s.to;
                            s.to = spot.0;
                        }
                        None => self.cx = spot.0,
                    },
                }
                self.feet = spot.1;
            }
            Phase::Jump { to, up: true, .. } => *to = spot,
            _ => {}
        }
    }

    /// 乗っているときにクリックされた: ぱっと笑顔になる（降りるのは話し終わってから。`unperch` を呼ぶ）。
    pub fn perch_clicked(&mut self, now: Instant) {
        if let Phase::Perch { clicked, .. } = &mut self.phase {
            *clicked = Some(now);
        }
    }

    /// 乗っていてクリックされた時刻。
    pub fn perch_clicked_at(&self) -> Option<Instant> {
        match self.phase {
            Phase::Perch { clicked, .. } => clicked,
            _ => None,
        }
    }

    /// 窓の上に立っていて、動いていない（跳んで向かっている・カーソルを避けている途中は false）。
    pub fn perch_settled(&self) -> bool {
        matches!(self.phase, Phase::Perch { dodge: None, .. })
    }

    /// 窓の上でカーソルを避けて、タイトルバーの上を足元の真ん中 `x` へ小さく跳んで動く（立っているときだけ。動けたら true）。
    /// 乗ってからの時間（わくわく → … → しょんぼり）はそのまま続く。
    pub fn perch_dodge(&mut self, x: f64, now: Instant) -> bool {
        let Phase::Perch { dodge, .. } = &mut self.phase else {
            return false;
        };
        if dodge.is_some() || (x - self.cx).abs() < 1.0 {
            return false;
        }
        *dodge = Some(Dodge {
            from: self.cx,
            to: x,
            start: now,
        });
        self.facing_right = x > self.cx;
        if let Some(l) = self.ledge.as_mut() {
            l.stroll = None;
        }
        true
    }

    /// 窓のふち（足元の真ん中 `spot`）へ跳んで乗り、`stay` のあいだ渡り歩く（構ってほしいのではない。わくわく・むくれるはしない）。
    /// 乗れる状態のときと、もうふちの上にいて隣の窓へ跳び移るとき（`ledge_done`）だけ。跳べたら true。
    pub fn ledge(&mut self, spot: (f64, f64), stay: Duration, now: Instant) -> bool {
        let moving_on = self.ledge.is_some() && self.perch_settled();
        if !(self.can_perch() || moving_on) {
            return false;
        }
        self.ledge = Some(Ledge {
            until: now + stay,
            stroll: None,
        });
        self.facing_right = spot.0 > self.cx;
        self.jump(spot, true, now);
        true
    }

    /// 窓のふちを渡り歩いている（跳んで向かっている途中も）。
    pub fn on_ledge(&self) -> bool {
        self.ledge.is_some() && self.is_perched()
    }

    /// ふちの上で立ち止まっている（歩いている・避けている・跳んでいる・クリックされた後ではない）。
    pub fn ledge_idle(&self) -> bool {
        self.on_ledge()
            && self.perch_settled()
            && self.perch_clicked_at().is_none()
            && self.ledge.is_some_and(|l| l.stroll.is_none())
    }

    /// ふちの上を足元の真ん中 `x` へ歩く（立ち止まっているときだけ。歩き出したら true）。
    pub fn ledge_walk(&mut self, x: f64, now: Instant) -> bool {
        if !self.ledge_idle() || (x - self.cx).abs() < 1.0 {
            return false;
        }
        self.facing_right = x > self.cx;
        if let Some(l) = self.ledge.as_mut() {
            l.stroll = Some(Dodge {
                from: self.cx,
                to: x,
                start: now,
            });
        }
        true
    }

    /// ふちにいる時間が終わった（隣の窓へ跳び移るか、降りる）。
    pub fn ledge_done(&self, now: Instant) -> bool {
        self.ledge_idle() && self.ledge.is_some_and(|l| now >= l.until)
    }

    /// 窓の上に乗っている（跳んで向かっている途中も）。
    pub fn is_perched(&self) -> bool {
        matches!(
            self.phase,
            Phase::Perch { .. } | Phase::Jump { up: true, .. }
        )
    }

    /// 窓から降りる: 下のモニターの床（作業領域の下端）へ跳び下りて着地する。
    pub fn unperch(&mut self, screens: &[Screen], now: Instant) {
        if !self.is_perched() {
            return;
        }
        let below = screens
            .iter()
            .filter(|s| self.cx >= s.left() && self.cx < s.right() && s.floor() >= self.feet - 1.0)
            .map(|s| s.floor())
            .min_by(f64::total_cmp);
        let floor = match below {
            Some(f) => f,
            None => match self.screen_of(screens) {
                Some(i) => screens[i].floor(),
                None => self.feet,
            },
        };
        self.ledge = None;
        self.jump((self.cx, floor), false, now);
    }

    fn jump(&mut self, to: (f64, f64), up: bool, now: Instant) {
        let from = (self.cx, self.feet);
        if (to.0 - from.0).abs() >= 1.0 {
            self.facing_right = to.0 > from.0;
        }
        let dist = (to.0 - from.0).hypot(to.1 - from.1);
        let secs = (JUMP_SECS.0 + dist / 1500.0).min(JUMP_SECS.1);
        self.start(
            Phase::Jump {
                from,
                to,
                start: now,
                secs,
                up,
            },
            now,
        );
    }

    /// 作業のお供の立つ場所のそばにいる。
    /// 作業のお供・観戦の立つ場所を渡されている。
    pub fn has_company(&self) -> bool {
        self.company.is_some()
    }

    fn near_company(&self) -> Option<Company> {
        self.company
            .filter(|c| (c.spot.0 - self.cx).hypot(c.spot.1 - self.feet) <= COMPANY_NEAR)
    }

    pub fn is_asleep(&self) -> bool {
        matches!(self.phase, Phase::Sleep)
    }

    /// 歩き回るのをやめた: おうち（足元の真ん中 `to`）へ小走りで帰る。帰っている間に呼び直すと行き先だけ変わる
    /// （隅を選び直したとき）。話している・誰も見ていないときも帰る。つままれていたら、放されてから帰る。
    pub fn go_home(&mut self, to: (f64, f64)) {
        if self.home != Some(to) {
            self.home = Some(to);
            self.arrived = false;
        }
    }

    /// 帰っている途中でまた歩き回ることになった: その場で少し休んでから、いつもどおり。
    pub fn stay(&mut self, now: Instant) {
        if self.home.take().is_some() {
            self.arrived = false;
            if matches!(self.phase, Phase::Walk { .. }) {
                self.start(
                    Phase::Rest {
                        until: now + Duration::from_millis(1500),
                    },
                    now,
                );
            }
        }
    }

    /// おうちに着いた（帰っているときだけ true になる）。
    pub fn is_home(&self) -> bool {
        self.home.is_some() && self.arrived
    }

    /// 足元の真ん中（試験・入力欄用）。
    pub fn feet(&self) -> (f64, f64) {
        (self.cx, self.feet)
    }

    /// つまんだ点 `at` がカーソルの位置に来るように、立ち絵（回す前）を置く。
    fn place_at(&mut self, at: (f64, f64), cursor: (f64, f64)) {
        self.cx = cursor.0 - at.0 + self.w / 2.0;
        self.feet = cursor.1 - at.1 + self.h;
    }

    /// つまんだ点 `at` からぶら下がって静かにしているときの傾き。本物なら重心が真下に来る角度だが、
    /// そのままだと横や足をつまんだときに大きく回りすぎるので、半分にして上限をつける（人形が少し踏ん張っている感じ）。
    fn rest_tilt(&self, at: (f64, f64)) -> f64 {
        let com = (self.w / 2.0, self.h * 0.55);
        let v = (com.0 - at.0, com.1 - at.1);
        if v.0.hypot(v.1) < 1.0 {
            0.0
        } else {
            (v.0.atan2(v.1) * REST_SOFT).clamp(-REST_MAX, REST_MAX)
        }
    }

    fn rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// 0.0 以上 1.0 未満。
    fn chance(&mut self) -> f64 {
        (self.rand() % 10_000) as f64 / 10_000.0
    }

    fn secs_between(&mut self, (lo, hi): (u64, u64)) -> Duration {
        let span = (hi - lo) * 1000;
        Duration::from_millis(lo * 1000 + self.rand() % span.max(1))
    }

    fn rest_for(&mut self) -> Duration {
        let (rest, _) = self.activity.ranges();
        let d = self.secs_between(rest);
        // 夜は休みが長い
        if self.night { d * NIGHT_REST } else { d }
    }

    /// 休み終わりにひとり遊びをする割合（夜は減る）。
    fn play_chance(&self) -> f64 {
        let p = self.activity.play_chance();
        if self.night { p * NIGHT_PLAY } else { p }
    }

    fn move_for(&mut self) -> Duration {
        let (_, mv) = self.activity.ranges();
        self.secs_between(mv)
    }

    /// 体の真ん中がいるモニター。どこにもいなければ None。
    fn screen_of(&self, screens: &[Screen]) -> Option<usize> {
        let (x, y) = (self.cx, self.feet - self.h / 2.0);
        screens.iter().position(|s| s.contains(x, y)).or_else(|| {
            // 背が作業領域より高いときなどは、足元のすぐ上で見る
            screens.iter().position(|s| s.contains(x, self.feet - 1.0))
        })
    }

    fn start(&mut self, phase: Phase, now: Instant) {
        self.phase = phase;
        self.since = now;
    }

    /// 時計を `now` まで進める。
    /// - `busy`: 話している・考え中・聞いている・吹き出しを出している（新しく動き出さず、動いていたらその場で止まる）
    /// - `away`: 誰も見ていない（新しく動き出さない）
    /// - `blocked`: 入らないモニター（全画面のアプリがある）の番号
    pub fn step(
        &mut self,
        now: Instant,
        screens: &[Screen],
        busy: bool,
        away: bool,
        blocked: &[usize],
    ) -> Pose {
        let dt = now
            .saturating_duration_since(self.last)
            .as_secs_f64()
            .min(0.25);
        self.last = now;
        self.step_waddle(dt);
        // 窓の上から離れた（つままれた・降りた）ら、ふちを渡り歩くのも終わり
        if !self.is_perched() {
            self.ledge = None;
        }
        if screens.is_empty() {
            return self.pose(now);
        }
        // 帰るときに窓の上にいたら、まず跳び下りる（着地してから歩いて帰る）
        if self.home.is_some() && matches!(self.phase, Phase::Perch { .. }) {
            self.unperch(screens, now);
        }
        if let Some(h) = self.home
            && !matches!(
                self.phase,
                Phase::Held(_) | Phase::Land { .. } | Phase::Jump { .. }
            )
        {
            self.homing(h, dt, now, screens, blocked);
            return self.pose(now);
        }
        let quiet = busy || away;
        // 作業のお供: 打っている窓のそばへ向かう（話している間・つままれている間などはそのまま）
        if let Some(c) = self.company
            && !busy
            && self.near_company().is_none()
        {
            let heading = matches!(self.phase, Phase::Walk { to, .. } if (to.0 - c.spot.0).hypot(to.1 - c.spot.1) < 1.0);
            if !heading
                && matches!(
                    self.phase,
                    Phase::Rest { .. } | Phase::Play { .. } | Phase::Sleep | Phase::Walk { .. }
                )
            {
                let speed = self.speed * COMPANY_RUN;
                self.walk_to(c.spot, speed, now);
            }
        }
        // 一緒に歩く: ついて行く方は、先に歩く方の後ろ（止まっていれば横）へ
        if let Some(f) = self.follow
            && self.company.is_none()
            && !quiet
        {
            let d = (f.spot.0 - self.cx).hypot(f.spot.1 - self.feet);
            // 離されるほど速く（近いと少し遅くなるので、追いついて止まる・また離されるのくり返しにならない）
            let speed = self.speed * (0.8 + d / (self.w * 0.5).max(1.0)).clamp(0.8, FOLLOW_RUN);
            let near = if f.moving { 4.0 } else { self.w * FOLLOW_NEAR };
            match &mut self.phase {
                Phase::Walk {
                    to,
                    until,
                    speed: sp,
                } => {
                    *to = f.spot;
                    *until = now + Duration::from_secs(5);
                    *sp = speed;
                    if (f.spot.0 - self.cx).abs() >= 2.0 {
                        self.facing_right = f.spot.0 > self.cx;
                    }
                }
                Phase::Rest { .. } | Phase::Play { .. } | Phase::Sleep if d > near => {
                    self.walk_to(f.spot, speed, now);
                }
                Phase::Rest { .. } if !f.moving => self.facing_right = f.face_right,
                _ => {}
            }
        }
        let scale = self.speed / SPEED_96;
        match self.phase {
            Phase::Jump {
                from,
                to,
                start,
                secs,
                up,
            } => {
                let u = (now.saturating_duration_since(start).as_secs_f64() / secs).min(1.0);
                self.cx = from.0 + (to.0 - from.0) * u;
                // 乗るときは行き先より上まで跳び上がってから降りる（高さの差の半分＋背丈の JUMP_ARC）。降りるときは小さく
                let arc = if up {
                    (to.1 - from.1).abs() / 2.0 + self.h * JUMP_ARC
                } else {
                    self.h * JUMP_ARC
                };
                self.feet = from.1 + (to.1 - from.1) * u - 4.0 * arc * u * (1.0 - u);
                if u >= 1.0 {
                    (self.cx, self.feet) = to;
                    if up {
                        self.start(
                            Phase::Perch {
                                clicked: None,
                                dodge: None,
                            },
                            now,
                        );
                    } else {
                        let pivot = (self.w / 2.0, self.h);
                        self.start(
                            Phase::Land {
                                start: now,
                                tilt0: 0.0,
                                pivot,
                            },
                            now,
                        );
                    }
                }
                return self.pose(now);
            }
            Phase::Perch { clicked, dodge } => {
                if let Some(l) = self.ledge.as_mut() {
                    // ふちを歩いている: 歩く速さで進む
                    if let Some(s) = l.stroll {
                        let secs = ((s.to - s.from).abs() / self.speed.max(1.0)).max(0.2);
                        let u =
                            (now.saturating_duration_since(s.start).as_secs_f64() / secs).min(1.0);
                        self.cx = s.from + (s.to - s.from) * u;
                        if u >= 1.0 {
                            l.stroll = None;
                        }
                    }
                }
                if let Some(d) = dodge {
                    let u = (now.saturating_duration_since(d.start).as_secs_f64() / DODGE_SECS)
                        .min(1.0);
                    self.cx = d.from + (d.to - d.from) * u;
                    if u >= 1.0 {
                        self.phase = Phase::Perch {
                            clicked,
                            dodge: None,
                        };
                    }
                }
                // 放っておかれたら、しょんぼりして降りる（クリックされたら、話し終わるまで窓の側が降ろさない）。
                // ふちを渡り歩いているときは、窓の側が跳び移る・降りるを決める（念のため、長すぎたら降りる）
                let max = if self.ledge.is_some() {
                    LEDGE_MAX
                } else {
                    PERCH_MAX
                };
                if clicked.is_none() && (now - self.since).as_secs_f64() >= max {
                    self.unperch(screens, now);
                }
                return self.pose(now);
            }
            Phase::Held(g) => self.swing(g, dt, scale, now),
            Phase::Land { start, .. } => {
                if (now - start).as_secs_f64() >= SETTLE + SQUISH {
                    let d = self.rest_for().min(Duration::from_secs(8));
                    self.start(Phase::Rest { until: now + d }, now);
                }
            }
            Phase::Rest { until } => {
                if busy {
                    self.phase = Phase::Rest {
                        until: until.max(now + AFTER_BUSY),
                    };
                } else if now >= until
                    && let Some(c) = self.near_company()
                {
                    // 作業のお供: そばにいて、打っている間はときどき跳ねて応援する
                    if c.typing && self.chance() < CHEER {
                        self.play(Play::Hop, now);
                    } else {
                        let d = self.rest_for();
                        self.phase = Phase::Rest { until: now + d };
                    }
                } else if now >= until
                    && self.groove.is_some()
                    && (away || self.chance() < GROOVE_STAY)
                {
                    // 音が鳴っている → その場で揺れ続ける（誰も見ていなくても、眠らずに）
                    let d = self.rest_for();
                    self.phase = Phase::Rest { until: now + d };
                } else if now >= until && away {
                    // 誰も見ていない → その場で眠る
                    self.doze_until = None;
                    self.start(Phase::Sleep, now);
                } else if now >= until && self.night && self.chance() < DOZE {
                    // 夜: ときどきその場でうとうとする（閉じ目・寝息。少しして起きて伸びをする）
                    let d = self.secs_between(DOZE_SECS);
                    self.doze_until = Some(now + d);
                    self.start(Phase::Sleep, now);
                } else if now >= until && self.follow.is_some() {
                    // ついて行く方は自分では歩き出さない（ときどきひとり遊び）
                    if self.chance() < self.play_chance() * 0.5 {
                        self.play(Play::Stretch, now);
                    } else {
                        let d = self.rest_for();
                        self.phase = Phase::Rest { until: now + d };
                    }
                } else if now >= until {
                    if self.chance() < self.play_chance() {
                        let mut kind = Play::ALL[(self.rand() % Play::ALL.len() as u64) as usize];
                        // 頭が作業領域の上の端に近ければ跳ねない（画面の外へ出ないように）
                        let room = self
                            .screen_of(screens)
                            .map_or(0.0, |i| self.feet - self.h - screens[i].top());
                        if kind == Play::Hop && room < self.h * HOP_HEIGHT + 2.0 {
                            kind = Play::Stretch;
                        }
                        self.play(kind, now);
                    } else {
                        self.choose_walk(now, screens, blocked);
                    }
                }
            }
            Phase::Pet { until } => {
                if now >= until {
                    let d = self.rest_for().min(Duration::from_secs(6));
                    self.start(Phase::Rest { until: now + d }, now);
                }
            }
            Phase::Sleep => {
                // 戻ってきた（操作があった）・話すことになった・うとうとし終わった → 起きて伸びをする
                let dozing = self.doze_until.is_some_and(|t| now < t);
                if busy || (!away && !dozing) {
                    self.doze_until = None;
                    self.play(Play::Stretch, now);
                }
            }
            Phase::Play { kind, facing0 } => {
                if busy || (now - self.since).as_secs_f64() >= kind.secs() {
                    if kind == Play::LookAround {
                        self.facing_right = facing0;
                    }
                    let d = if busy { AFTER_BUSY } else { self.rest_for() };
                    self.start(Phase::Rest { until: now + d }, now);
                }
            }
            Phase::Walk { to, until, speed } => {
                if quiet || now >= until {
                    let d = if busy { AFTER_BUSY } else { self.rest_for() };
                    self.start(Phase::Rest { until: now + d }, now);
                } else if self.walk(dt, to, speed, screens, blocked) {
                    let d = self.rest_for();
                    self.start(Phase::Rest { until: now + d }, now);
                }
            }
        }
        self.keep_on_screen(screens, now);
        self.pose(now)
    }

    /// どのモニターの中にもいない（モニターを外した・作業領域が縮んだ）→ いちばん近いモニターの中へ戻す。
    fn keep_on_screen(&mut self, screens: &[Screen], now: Instant) {
        if matches!(self.phase, Phase::Held(_)) || self.screen_of(screens).is_some() {
            return;
        }
        // モニターの間のすき間を横切っているだけ（行き先はまだどこかのモニターの中）
        if let Phase::Walk { to, .. } = self.phase
            && screens.iter().any(|s| self.fits(s, to))
        {
            return;
        }
        let (x, y) = (self.cx, self.feet - self.h / 2.0);
        let dist = |s: &Screen| {
            let dx = (s.left() - x).max(0.0).max(x - s.right());
            let dy = (s.top() - y).max(0.0).max(y - s.floor());
            dx.hypot(dy)
        };
        let s = screens
            .iter()
            .min_by(|a, b| dist(a).total_cmp(&dist(b)))
            .copied()
            .unwrap();
        let hw = self.w / 2.0;
        self.cx = self
            .cx
            .clamp(s.left() + hw, (s.right() - hw).max(s.left() + hw));
        self.feet = self
            .feet
            .clamp((s.top() + self.h).min(s.floor()), s.floor());
        self.start(
            Phase::Rest {
                until: now + Duration::from_secs(2),
            },
            now,
        );
    }

    /// 足元の真ん中を `to` に置いたとき、立ち絵がモニター `sc` の作業領域に収まる（背が高すぎるときは足元だけ見る）。
    fn fits(&self, sc: &Screen, to: (f64, f64)) -> bool {
        let hw = self.w / 2.0;
        to.0 - hw >= sc.left()
            && to.0 + hw <= sc.right()
            && to.1 <= sc.floor()
            && to.1 - self.h.min(sc.floor() - sc.top()) >= sc.top()
    }

    /// 足元の真ん中を `to` に置いて、モニター `sc` の作業領域に収まるように寄せる。
    fn clamp_into(&self, sc: &Screen, to: (f64, f64)) -> (f64, f64) {
        let hw = self.w / 2.0;
        let x =
            to.0.clamp(sc.left() + hw, (sc.right() - hw).max(sc.left() + hw));
        let y = to.1.clamp((sc.top() + self.h).min(sc.floor()), sc.floor());
        (x, y)
    }

    fn play(&mut self, kind: Play, now: Instant) {
        let facing0 = self.facing_right;
        self.start(Phase::Play { kind, facing0 }, now);
    }

    /// 休み終わり: 次に歩く先を決める。画面のどこか（向きはばらばら、距離は動く秒数ぶん）。
    fn choose_walk(&mut self, now: Instant, screens: &[Screen], blocked: &[usize]) {
        let Some(s) = self.screen_of(screens) else {
            return;
        };
        let sc = screens[s];
        let d = self.move_for();
        let dist = self.speed * d.as_secs_f64();
        let a = self.chance() * 2.0 * PI;
        let mut to = (self.cx + dist * a.cos(), self.feet + dist * a.sin());
        // 行き先に体が収まるモニター（全画面のアプリがあるモニターは除く）が無ければ、今のモニターの中へ寄せる
        let ok = screens
            .iter()
            .enumerate()
            .any(|(i, n)| !blocked.contains(&i) && self.fits(n, to));
        if !ok {
            to = self.clamp_into(&sc, to);
        }
        let speed = self.speed;
        self.walk_to(to, speed, now);
    }

    fn walk_to(&mut self, to: (f64, f64), speed: f64, now: Instant) {
        let dx = to.0 - self.cx;
        if dx.abs() >= 1.0 {
            self.facing_right = dx > 0.0;
        }
        // 着くまでの時間に余裕を足して打ち切る（足止めされても歩き続けないように）
        let need = dx.hypot(to.1 - self.feet) / speed.max(1.0);
        let until = now + Duration::from_secs_f64(need * 1.5 + 2.0);
        self.start(Phase::Walk { to, until, speed }, now);
    }

    /// `to` へ 1 tick 進む。着いたら true。全画面のアプリがあるモニターに入りそうなら、そこで止まる（true）。
    fn walk(
        &mut self,
        dt: f64,
        to: (f64, f64),
        speed: f64,
        screens: &[Screen],
        blocked: &[usize],
    ) -> bool {
        let (dx, dy) = (to.0 - self.cx, to.1 - self.feet);
        let dist = dx.hypot(dy);
        let step = speed * dt;
        if dist <= step {
            (self.cx, self.feet) = to;
            return true;
        }
        let next = (self.cx + dx / dist * step, self.feet + dy / dist * step);
        let mid = next.1 - self.h / 2.0;
        let into_blocked = screens
            .iter()
            .enumerate()
            .any(|(i, n)| blocked.contains(&i) && n.contains(next.0, mid));
        if into_blocked {
            return true;
        }
        (self.cx, self.feet) = next;
        false
    }

    /// おうちへ帰る 1 tick。着いたら（近づけなくなったら）`arrived`。
    fn homing(
        &mut self,
        h: (f64, f64),
        dt: f64,
        now: Instant,
        screens: &[Screen],
        blocked: &[usize],
    ) {
        if self.arrived {
            return;
        }
        match self.phase {
            Phase::Walk { to, until, speed } if to == h => {
                if now >= until || self.walk(dt, h, speed, screens, blocked) {
                    self.arrived = true;
                    self.start(
                        Phase::Rest {
                            until: now + Duration::from_secs(3600),
                        },
                        now,
                    );
                }
            }
            _ => {
                let dist = (h.0 - self.cx).hypot(h.1 - self.feet);
                if dist < 1.0 {
                    self.arrived = true;
                    return;
                }
                let speed = (self.speed * HOME_RUN).max(dist / HOME_SECS);
                self.walk_to(h, speed, now);
            }
        }
    }

    /// つままれている間の振り子を 1 tick 進める。
    fn swing(&mut self, mut g: Grab, dt: f64, scale: f64, now: Instant) {
        if dt > 0.0 {
            // カーソルの横の加速度（速さをなめらかにしてから）
            let vx = (g.cursor.0 - g.prev.0) / dt;
            let ax = ((vx - g.vx) / dt).clamp(-20_000.0, 20_000.0);
            g.vx += (vx - g.vx) * 0.5;
            let moved = (g.cursor.0 - g.prev.0).hypot(g.cursor.1 - g.prev.1);
            if moved > 3.0 {
                g.still_since = now;
            }
            g.prev = g.cursor;
            // 重心までの長さ
            let com = (self.w / 2.0, self.h * 0.55);
            let len = (com.0 - g.at.0).hypot(com.1 - g.at.1).max(self.h * 0.1);
            let gravity = GRAVITY_96 * scale;
            // θ が正 = 重心が左へ振れる。カーソルが右へ加速すると、体は取り残されて左へ振れる
            let alpha = -(gravity / len) * g.theta.sin() + KICK * (ax / len) * g.theta.cos()
                - DAMPING * g.omega;
            g.omega += alpha * dt;
            // 上限を越えて大きく振れようとしたら止める（つまんだ直後の大きな傾きから戻っていくのは止めない）
            let limit = MAX_SWING.max(g.theta.abs());
            g.theta += g.omega * dt;
            if g.theta.abs() > limit {
                g.theta = g.theta.signum() * limit;
                g.omega = 0.0;
            }
        }
        self.place_at(g.at, g.cursor);
        self.phase = Phase::Held(g);
    }

    /// 窓の上に乗っている間の見た目（`t` は乗ってからの秒数）。`feet` を跳ねる分だけ上げる。
    fn perch_pose(
        &self,
        t: f64,
        now: Instant,
        clicked: Option<Instant>,
        feet: &mut f64,
    ) -> (bool, f64, (f64, f64), f64, Act) {
        let feet_pivot = (self.w / 2.0, self.h);
        let hop = |since: f64, times: f64, height: f64, feet: &mut f64| {
            if since < times * HOP {
                *feet -= ((since / HOP).fract() * PI).sin() * self.h * height;
                true
            } else {
                false
            }
        };
        if let Some(c) = clicked {
            // クリックされた: ぱっと笑顔で 2 回跳ねる
            let moving = hop(
                now.saturating_duration_since(c).as_secs_f64(),
                2.0,
                HOP_HEIGHT,
                feet,
            );
            return (moving, 0.0, feet_pivot, 1.0, Act::Joy);
        }
        // 窓の中（足元の先）をのぞき込む向きの傾き
        let lean = if self.facing_right { 0.06 } else { -0.06 };
        if t < PERCH_EAGER {
            // わくわく: 小さく 3 回跳ねる
            let moving = hop(t, 3.0, HOP_HEIGHT * 0.7, feet);
            (moving, 0.0, feet_pivot, 1.0, Act::Eager)
        } else if t < PERCH_PEEK {
            // ちらちら: こちらを見る・窓をのぞき込むをくり返し、ときどき体を左右に揺らす
            let n = ((t - PERCH_EAGER) / PEEK_EVERY).floor() as i64;
            let sway = 0.02 * (t * 2.0 * PI / 3.0).sin();
            if n % 2 == 1 {
                (false, lean + sway, feet_pivot, 1.0, Act::Peek)
            } else {
                (false, sway, feet_pivot, 1.0, Act::Eager)
            }
        } else if t < PERCH_POUT {
            // むくれる: その場で小さく足踏み
            let v = ((t - PERCH_PEEK) / STOMP).fract() * STOMP;
            let moving = hop(v, 1.0, 0.02, feet);
            (moving, 0.0, feet_pivot, 1.0, Act::Pout)
        } else {
            // しょんぼり: 少し縮こまる
            let k = ((t - PERCH_POUT) / 3.0).min(1.0);
            (false, 0.0, feet_pivot, 1.0 - 0.03 * k, Act::Dejected)
        }
    }

    /// 部品の無い立ち絵のゆれを進める。つままれる・跳ぶなどの動きに入ったら、すぐやめる。
    fn step_waddle(&mut self, dt: f64) {
        if !self.waddle {
            return;
        }
        let Some(rate) = self.leg_rate() else {
            if matches!(self.phase, Phase::Rest { .. }) || self.is_perched() {
                self.waddle_amp = (self.waddle_amp - dt / WADDLE_EASE).max(0.0);
                self.waddle_pos = (self.waddle_pos + dt / (2.0 * STEP)).fract();
            } else {
                self.waddle_amp = 0.0;
            }
            if self.waddle_amp == 0.0 {
                self.waddle_pos = 0.0;
            }
            return;
        };
        self.waddle_amp = (self.waddle_amp + dt / WADDLE_EASE).min(1.0);
        self.waddle_pos = (self.waddle_pos + dt * rate / (2.0 * STEP)).fract();
    }

    /// 歩いていれば、足の運びの速さ（ふだんを 1 とした倍率）。
    fn leg_rate(&self) -> Option<f64> {
        match self.phase {
            Phase::Walk { speed, .. } => {
                Some((speed / self.speed.max(1.0)).clamp(1.0, MAX_LEG_RATE))
            }
            Phase::Perch { dodge: None, .. } => self.ledge.and_then(|l| l.stroll).map(|_| 1.0),
            _ => None,
        }
    }

    fn pose(&self, now: Instant) -> Pose {
        let t = (now - self.since).as_secs_f64();
        let feet_pivot = (self.w / 2.0, self.h);
        let mut feet = self.feet;
        let (moving, tilt, pivot, squash, act) = match self.phase {
            Phase::Rest { .. } => match self.groove {
                // 2 拍で左右に 1 往復、拍ごとに少し沈む（足元を軸に）
                Some(g) => {
                    let s = g.strength;
                    let tilt = SWAY * s * (g.beats * PI).sin();
                    let dip = DIP * s * (g.beats * 2.0 * PI).cos().max(0.0);
                    (false, tilt, feet_pivot, 1.0 - dip, Act::Dance)
                }
                // 作業のお供: 窓の方へ小さくうなずく
                None => match self.near_company().filter(|c| c.typing || c.watch) {
                    // ゲームの観戦: 窓の方を向いて見ている
                    Some(c) if c.watch => (false, 0.0, feet_pivot, 1.0, Act::Watch),
                    Some(c) => {
                        let k = (t * 2.0 * PI / NOD).sin().max(0.0).powi(2);
                        let lean = if c.face_right { 0.035 } else { -0.035 };
                        (false, lean * k, feet_pivot, 1.0 - 0.02 * k, Act::Nod)
                    }
                    None => (false, 0.0, feet_pivot, 1.0, Act::Stand),
                },
            },
            Phase::Pet { .. } => {
                // 照れて、頭を押さえられたように少しつぶれて小さく揺れる
                let sq = 0.965 + 0.012 * (t * 2.0 * PI * 1.6).sin();
                (false, 0.0, feet_pivot, sq, Act::Petted)
            }
            Phase::Sleep => {
                // 少しつぶれて（座り込んだように）、寝息でゆっくり上下。眠りに入るときは 1.5 秒かけてつぶれる
                let sink = (t / 1.5).min(1.0);
                let sq = 1.0 - (1.0 - SLEEP_SQUASH) * sink
                    + BREATH_DEPTH * sink * (t * 2.0 * PI / BREATH).sin();
                (false, 0.0, feet_pivot, sq, Act::Sleep)
            }
            Phase::Play { kind, .. } => {
                let u = (t / kind.secs()).clamp(0.0, 1.0);
                match kind {
                    // 伸び: 縦に 8% 伸びて、少しためてから戻る
                    Play::Stretch => {
                        let k = (u * PI).sin().powf(0.6);
                        (false, 0.0, feet_pivot, 1.0 + 0.08 * k, Act::Play)
                    }
                    // 見回す: 向きの切り替えは step ではなく見た目だけ（下で facing を決める）
                    Play::LookAround => (false, 0.0, feet_pivot, 1.0, Act::Stand),
                    // くるっと振り向く: 小さく 1 回跳ねる（向きは下で決める）
                    Play::Spin => {
                        feet -= (u * PI).sin() * self.h * SPIN_HOP;
                        let sq = if !(0.1..=0.9).contains(&u) { 0.97 } else { 1.0 };
                        (true, 0.0, feet_pivot, sq, Act::Play)
                    }
                    // 跳ねる: 3 回。着地のたびに少しつぶれる
                    Play::Hop => {
                        let v = (t / HOP).fract();
                        let up = (v * PI).sin();
                        feet -= up * self.h * HOP_HEIGHT;
                        let sq = if v < 0.15 || v > 0.85 { 0.96 } else { 1.0 };
                        (true, 0.0, feet_pivot, sq, Act::Play)
                    }
                }
            }
            Phase::Jump { up, .. } => {
                let act = if up { Act::Jump } else { Act::Land };
                (true, 0.0, feet_pivot, 1.0, act)
            }
            Phase::Perch { dodge: Some(d), .. } => {
                // カーソルを避けて、小さく 1 回跳ぶ
                let u =
                    (now.saturating_duration_since(d.start).as_secs_f64() / DODGE_SECS).min(1.0);
                feet -= (u * PI).sin() * self.h * DODGE_HOP;
                (true, 0.0, feet_pivot, 1.0, Act::Jump)
            }
            Phase::Perch { clicked: None, .. } if self.ledge.is_some() => {
                match self.ledge.and_then(|l| l.stroll) {
                    Some(_) => (true, 0.0, feet_pivot, 1.0, Act::Walk),
                    // 立ち止まって景色を見ている（音が鳴っていれば揺れる）
                    None => match self.groove {
                        Some(g) => {
                            let s = g.strength;
                            let tilt = SWAY * s * (g.beats * PI).sin();
                            let dip = DIP * s * (g.beats * 2.0 * PI).cos().max(0.0);
                            (false, tilt, feet_pivot, 1.0 - dip, Act::Dance)
                        }
                        None => (false, 0.0, feet_pivot, 1.0, Act::Stand),
                    },
                }
            }
            Phase::Perch { clicked, .. } => self.perch_pose(t, now, clicked, &mut feet),
            Phase::Walk { .. } => {
                // 1 歩ごとに |sin| で跳ねる（今は BOUNCE = 0 で跳ねない）
                feet -= (t / STEP * PI).sin().abs() * self.h * BOUNCE;
                (true, 0.0, feet_pivot, 1.0, Act::Walk)
            }
            Phase::Held(g) => {
                let mut tilt = self.rest_tilt(g.at) + g.theta;
                let struggling = now.saturating_duration_since(g.still_since) >= STRUGGLE_AFTER;
                if struggling {
                    tilt += STRUGGLE * ((now - g.still_since).as_secs_f64() * STRUGGLE_RATE).sin();
                }
                let act = if struggling { Act::Struggle } else { Act::Held };
                (true, wrap(tilt), g.at, 1.0, act)
            }
            Phase::Land {
                start,
                tilt0,
                pivot,
            } => {
                let u = now.saturating_duration_since(start).as_secs_f64();
                if u < SETTLE {
                    // 傾きを戻す（つまんでいた点を軸に）
                    let k = 1.0 - u / SETTLE;
                    (true, tilt0 * k * k, pivot, 1.0, Act::Land)
                } else {
                    // 足元を軸に、むにっとつぶれて戻る
                    let v = u - SETTLE;
                    let sq = if v >= SQUISH {
                        1.0
                    } else {
                        1.0 - 0.16 * (-6.0 * v).exp() * (14.0 * v).cos()
                    };
                    (false, 0.0, feet_pivot, sq, Act::Land)
                }
            }
        };
        // 見回す: 0.6 秒ごとに向きを変える（反対 → 元 → 反対 → 元）
        let facing_right = match self.phase {
            Phase::Play {
                kind: Play::LookAround,
                facing0,
            } => {
                let n = (t / (Play::LookAround.secs() / 4.0)).floor() as i64;
                if n % 2 == 0 { !facing0 } else { facing0 }
            }
            // くるっと振り向く: 跳んでいる真ん中の間だけ反対を向く
            Phase::Play {
                kind: Play::Spin,
                facing0,
            } => {
                let u = t / Play::Spin.secs();
                if (0.3..0.7).contains(&u) {
                    !facing0
                } else {
                    facing0
                }
            }
            // 作業のお供: そばで立ち止まっている間は窓の方を向く
            Phase::Rest { .. } | Phase::Play { .. } if self.near_company().is_some() => {
                self.near_company().is_some_and(|c| c.face_right)
            }
            _ => self.facing_right,
        };
        // 部品の無い立ち絵: 1 歩ごとに左右へ傾き、足を着くところで少し沈む（ほかの動きの傾きに重ねる）
        let (tilt, squash) = if self.waddle_amp > 0.0 && matches!(act, Act::Walk | Act::Stand) {
            let (dt, dip) = waddle(self.waddle_pos, self.waddle_amp);
            (tilt + dt, squash - dip)
        } else {
            (tilt, squash)
        };
        Pose {
            x: (self.cx - self.w / 2.0).round() as i32,
            y: (feet - self.h).round() as i32,
            facing_right,
            moving,
            tilt,
            pivot,
            squash,
            act,
            stride: match self.phase {
                Phase::Walk { .. } => {
                    let rate = self.leg_rate().unwrap_or(1.0);
                    Some((t * rate / (2.0 * STEP)).fract())
                }
                Phase::Perch { dodge: None, .. } => self.ledge.and_then(|l| l.stroll).map(|s| {
                    (now.saturating_duration_since(s.start).as_secs_f64() / (2.0 * STEP)).fract()
                }),
                _ => None,
            },
        }
    }
}

/// 2 人のつきあい方（段 4）: 一緒（先に歩く方の後ろをもう 1 人がついて行く）と、ばらばら（それぞれ勝手に）。
/// ばらばら → 一緒は、ついて行く方が相手のところまで歩いて行くだけ（離れていれば小走りで）。
pub struct Pair {
    mode: PairMode,
    /// 一緒のとき、先に歩く方（0 か 1）
    lead: Option<usize>,
    until: Instant,
    rng: u64,
    /// 並んで立つときの重なり（`avatar.overlap`）
    overlap: f64,
}

impl Pair {
    pub fn new(mode: PairMode, overlap: f64, now: Instant, seed: u64) -> Self {
        let mut p = Pair {
            mode,
            lead: (mode != PairMode::Apart).then_some(0),
            until: now,
            rng: seed | 1,
            overlap,
        };
        p.until = now + p.span();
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

    fn span(&mut self) -> Duration {
        let (lo, hi) = BOND_SECS;
        Duration::from_secs(lo + self.rand() % (hi - lo))
    }

    /// 一緒なら先に歩く方（0 か 1）。
    pub fn lead(&self) -> Option<usize> {
        self.lead
    }

    /// 幅 `a`・`b` の 2 人が並んで立つときの、足元の真ん中どうしの間隔（並べた窓と同じ見た目）。
    pub fn gap(&self, a: f64, b: f64) -> f64 {
        (a + b) / 2.0 - a.min(b) * self.overlap
    }

    /// 2 人の歩き手 `ws[0]`・`ws[1]` に、ついて行く先を渡す（tick ごと。2 人でなければ何もしない）。
    pub fn step(&mut self, ws: &mut [&mut Walker], screens: &[Screen], now: Instant) {
        if ws.len() != 2 {
            for w in ws {
                w.follow = None;
            }
            return;
        }
        if now >= self.until {
            self.until = now + self.span();
            let pick = (self.rand() % 2) as usize;
            self.lead = match (self.mode, self.lead) {
                (PairMode::Apart, _) => None,
                (PairMode::Together, _) => Some(pick),
                (PairMode::Mix, Some(_)) => None,
                (PairMode::Mix, None) => Some(pick),
            };
        }
        let Some(l) = self.lead else {
            ws[0].follow = None;
            ws[1].follow = None;
            return;
        };
        let (a, b) = ws.split_at_mut(1);
        let (lead, fol) = if l == 0 {
            (&mut *a[0], &mut *b[0])
        } else {
            (&mut *b[0], &mut *a[0])
        };
        lead.follow = None;
        // 先に歩く方が帰る途中・窓の上にいる、ついて行く方が帰る途中 → ついて行かない
        if lead.home.is_some() || lead.is_perched() || fol.home.is_some() || fol.is_perched() {
            fol.follow = None;
            return;
        }
        // 並んで立つときの間隔（並べた窓と同じ見た目）
        let gap = self.gap(lead.w, fol.w);
        let moving = matches!(lead.phase, Phase::Walk { .. });
        let pose = lead.pose(now);
        let side = if moving {
            // 後ろ
            if lead.facing_right { -1.0 } else { 1.0 }
        } else if let Some(c) = lead.near_company() {
            // 作業のお供: 窓と反対の側
            if c.face_right { -1.0 } else { 1.0 }
        } else if fol.cx < lead.cx {
            -1.0
        } else {
            1.0
        };
        let mut spot = (lead.cx + side * gap, lead.feet);
        if !moving && !screens.iter().any(|s| fol.fits(s, spot)) {
            spot.0 = lead.cx - side * gap;
        }
        fol.follow = Some(Follow {
            spot,
            face_right: pose.facing_right,
            moving,
        });
    }
}

/// 頭の上でカーソルを左右に動かしているか（なでる）を見分ける。カーソルが向きを変えた回数を数え、
/// 1.5 秒の間に 3 回（少しずつ動いた分は数えない）ならなでている。
pub struct PetSense {
    x: Option<f64>,
    dir: f64,
    travel: f64,
    turns: Vec<Instant>,
}

impl Default for PetSense {
    fn default() -> Self {
        Self::new()
    }
}

/// 向きを変えたと数える前に、同じ向きへ動いた距離（立ち絵の幅に対して）
const PET_TRAVEL: f64 = 0.04;
const PET_WINDOW: Duration = Duration::from_millis(1500);
const PET_TURNS: usize = 3;

impl PetSense {
    pub const fn new() -> Self {
        PetSense {
            x: None,
            dir: 0.0,
            travel: 0.0,
            turns: Vec::new(),
        }
    }

    /// 頭の上でカーソルが `x` に来た（`width` は立ち絵の幅）。なでていれば true。
    pub fn feed(&mut self, x: f64, width: f64, now: Instant) -> bool {
        let min = (width * PET_TRAVEL).max(6.0);
        if let Some(px) = self.x {
            let dx = x - px;
            if dx != 0.0 {
                let d = dx.signum();
                if d == self.dir {
                    self.travel += dx.abs();
                } else {
                    if self.dir != 0.0 && self.travel >= min {
                        self.turns.push(now);
                    }
                    self.dir = d;
                    self.travel = dx.abs();
                }
            }
        }
        self.x = Some(x);
        self.turns
            .retain(|t| now.saturating_duration_since(*t) <= PET_WINDOW);
        self.turns.len() >= PET_TURNS
    }

    /// カーソルが頭の上から外れた。
    pub fn reset(&mut self) {
        *self = PetSense::new();
    }
}

/// キーボードを打っているかを、何のキーかは見ずに見分ける（作業のお供）。
/// 0.25 秒ごとに「最後の入力の時刻が進んだか」「カーソルが動いたか」を入れ、カーソルが動かないのに入力があった回が
/// 2 秒（8 回）のうち 5 回以上なら打っている。打ち終わって 15 秒は「作業中」のまま。
pub struct TypeSense {
    marks: VecDeque<bool>,
    last_typing: Option<Instant>,
}

const TYPE_WINDOW: usize = 8;
const TYPE_MIN: usize = 5;
const WORK_LINGER: Duration = Duration::from_secs(15);

impl Default for TypeSense {
    fn default() -> Self {
        Self::new()
    }
}

impl TypeSense {
    pub const fn new() -> Self {
        TypeSense {
            marks: VecDeque::new(),
            last_typing: None,
        }
    }

    /// 0.25 秒ごとに呼ぶ。戻り値は（今打っている, 作業中）。
    pub fn feed(&mut self, input: bool, cursor_moved: bool, now: Instant) -> (bool, bool) {
        self.marks.push_back(input && !cursor_moved);
        if self.marks.len() > TYPE_WINDOW {
            self.marks.pop_front();
        }
        let typing = self.marks.iter().filter(|&&m| m).count() >= TYPE_MIN;
        if typing {
            self.last_typing = Some(now);
        }
        let working = self
            .last_typing
            .is_some_and(|t| now.saturating_duration_since(t) < WORK_LINGER);
        (typing, working)
    }
}

/// 角度を -π〜π に。
fn wrap(a: f64) -> f64 {
    let a = a % (2.0 * PI);
    if a > PI {
        a - 2.0 * PI
    } else if a < -PI {
        a + 2.0 * PI
    } else {
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: i32, y: i32, w: i32, h: i32, taskbar: i32) -> Screen {
        let full = Rect { x, y, w, h };
        Screen {
            full,
            work: Rect {
                h: h - taskbar,
                ..full
            },
        }
    }

    /// 1920×1080（タスクバー 48）
    fn one() -> Vec<Screen> {
        vec![screen(0, 0, 1920, 1080, 48)]
    }

    fn fig(x: i32, bottom: i32) -> Rect {
        Rect {
            x,
            y: bottom - 200,
            w: 100,
            h: 200,
        }
    }

    /// `secs` 秒ぶん、33ms ごとに進める。
    fn run(
        w: &mut Walker,
        start: Instant,
        secs: f64,
        screens: &[Screen],
        busy: bool,
        blocked: &[usize],
    ) -> (Instant, Pose) {
        let mut t = start;
        let mut p = w.pose(t);
        let n = (secs / 0.033) as usize;
        for _ in 0..n {
            t += Duration::from_millis(33);
            p = w.step(t, screens, busy, false, blocked);
        }
        (t, p)
    }

    /// 条件を満たすまで（最大 `secs` 秒）進める。満たした時刻と見た目。
    fn until(
        w: &mut Walker,
        start: Instant,
        secs: f64,
        screens: &[Screen],
        f: impl Fn(&Walker) -> bool,
    ) -> Option<(Instant, Pose)> {
        let mut t = start;
        for _ in 0..(secs / 0.033) as usize {
            t += Duration::from_millis(33);
            let p = w.step(t, screens, false, false, &[]);
            if f(w) {
                return Some((t, p));
            }
        }
        None
    }

    #[test]
    fn walks_home_when_walking_is_turned_off() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(300, 400), SPEED_96, Activity::Lively, now, 5);
        let (t, _) = run(&mut w, now, 3.0, &s, false, &[]);
        // 右下の隅（いつもの大きさの立ち絵の足元の真ん中）へ。話している間も帰る
        let home = (1800.0, 1032.0);
        w.go_home(home);
        let mut tt = t;
        let mut legs = false;
        let mut arrived = None;
        for i in 0..(20.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            let p = w.step(tt, &s, true, true, &[]);
            legs |= p.stride.is_some() && p.act == Act::Walk;
            if w.is_home() {
                arrived = Some(i as f64 * 0.033);
                break;
            }
        }
        let secs = arrived.expect("帰り着く");
        assert!(legs, "瞬間移動ではなく、歩いて帰る");
        assert!(secs <= 5.5, "遠くても 5 秒ほどで着く: {secs}");
        assert!(secs > 1.5, "小走りでも見える速さ: {secs}");
        let (x, y) = w.feet();
        assert!((x - home.0).abs() < 1.0 && (y - home.1).abs() < 1.0);
    }

    #[test]
    fn going_home_can_be_redirected_or_called_off() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 600), SPEED_96, Activity::Calm, now, 9);
        w.go_home((1800.0, 1032.0));
        let (t, p) = run(&mut w, now, 0.5, &s, false, &[]);
        assert!(p.facing_right && p.act == Act::Walk, "右下へ向かう");
        // 隅を選び直した → 行き先だけ変わる
        w.go_home((100.0, 300.0));
        let (t, p) = run(&mut w, t, 0.5, &s, false, &[]);
        assert!(!p.facing_right && p.act == Act::Walk, "左上へ向きを変える");
        // つままれたら、放されてから帰る
        w.hold((50.0, 20.0), (700.0, 500.0), t);
        let (t, p) = run(&mut w, t, 0.3, &s, false, &[]);
        assert_eq!(p.act, Act::Held);
        w.release(t);
        let (t, _) = until(
            &mut w,
            t,
            2.0,
            &s,
            |w| matches!(w.phase, Phase::Walk { to, .. } if to == (100.0, 300.0)),
        )
        .expect("放されたら、また帰り始める");
        // また歩き回ることにした → その場で休んでから、いつもどおり
        w.stay(t);
        assert!(!w.is_home());
        let p = w.step(t + Duration::from_millis(33), &s, false, false, &[]);
        assert_eq!(p.act, Act::Stand);
    }

    #[test]
    fn stops_and_blushes_while_petted() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 700), SPEED_96, Activity::Lively, now, 3);
        w.walk_to((1500.0, 700.0), w.speed, now);
        let (t, p) = run(&mut w, now, 0.5, &s, false, &[]);
        assert_eq!(p.act, Act::Walk);
        let x = w.feet().0;
        // なで続ける間（0.3 秒ごと）は止まって照れる
        let mut t = t;
        for _ in 0..10 {
            w.pet(t);
            let (t2, p) = run(&mut w, t, 0.3, &s, false, &[]);
            assert_eq!(p.act, Act::Petted);
            assert!(!p.is_plain(), "少しつぶれて揺れる");
            t = t2;
        }
        assert_eq!(w.feet().0, x, "なでられている間は動かない");
        // やめたら少しして元に戻る
        let (t, p) = run(&mut w, t, 1.2, &s, false, &[]);
        assert_eq!(p.act, Act::Stand);
        // つままれている間はなでても変わらない
        w.hold((50.0, 20.0), (700.0, 500.0), t);
        w.pet(t);
        let (_, p) = run(&mut w, t, 0.1, &s, false, &[]);
        assert_eq!(p.act, Act::Held);
    }

    #[test]
    fn sleeps_when_nobody_is_around_and_stretches_on_waking() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 700), SPEED_96, Activity::Calm, now, 3);
        let mut t = now;
        let mut sq = Vec::new();
        for _ in 0..(40.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, true, &[]);
            if p.act == Act::Sleep {
                sq.push(p.squash);
            }
        }
        assert!(w.is_asleep(), "誰も見ていなければ、休み終わりに眠る");
        let (lo, hi) = sq[sq.len() / 2..]
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(
            hi < 1.0 && hi - lo > 0.015,
            "少しつぶれて寝息で上下: {lo}..{hi}"
        );
        // 戻ってきた → 伸びをして起きる
        let p = w.step(t + Duration::from_millis(33), &s, false, false, &[]);
        assert_eq!(p.act, Act::Play);
        let (_, p) = run(&mut w, t, 0.8, &s, false, &[]);
        assert!(p.squash > 1.03, "縦に伸びる: {}", p.squash);
        assert!(!w.is_asleep());
    }

    /// 部品の無い立ち絵は歩く間だけ体ごとゆれる。飛び跳ねた絵にならず、止まればまっすぐに戻る
    #[test]
    fn waddles_smoothly_only_while_walking() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 700), SPEED_96, Activity::Lively, now, 3);
        w.set_waddle(true);
        let mut t = now;
        let (mut lo, mut hi, mut prev): (f64, f64, Option<Pose>) = (0.0, 0.0, None);
        let mut rested = 0;
        for _ in 0..(300.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, false, &[]);
            if p.act == Act::Walk {
                lo = lo.min(p.tilt);
                hi = hi.max(p.tilt);
            }
            if let Some(q) = prev
                && matches!(p.act, Act::Walk | Act::Stand)
                && matches!(q.act, Act::Walk | Act::Stand)
            {
                assert!((p.tilt - q.tilt).abs() < 0.03, "急に傾かない");
            }
            if matches!(w.phase, Phase::Rest { .. })
                && (t - w.since).as_secs_f64() > WADDLE_EASE + 0.1
            {
                assert!(p.is_plain(), "止まったらまっすぐ: {p:?}");
                rested += 1;
            }
            prev = Some(p);
        }
        assert!(
            hi > WADDLE * 0.9 && lo < -WADDLE * 0.9,
            "左右にゆれる: {lo}..{hi}"
        );
        assert!(hi <= WADDLE + 1e-9 && lo >= -WADDLE - 1e-9);
        assert!(rested > 0);
    }

    #[test]
    fn plays_alone_sometimes_and_comes_back_to_normal() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 700), SPEED_96, Activity::Lively, now, 11);
        let mut t = now;
        let mut seen = std::collections::HashSet::new();
        let mut max_tilt: f64 = 0.0;
        let mut spin_turns = 0;
        let mut flips = 0;
        let mut was_play = false;
        let mut prev_face = None;
        for _ in 0..(900.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, false, &[]);
            if let Phase::Play { kind, .. } = w.phase {
                seen.insert(format!("{kind:?}"));
                if kind == Play::Spin {
                    max_tilt = max_tilt.max(p.tilt.abs());
                    if prev_face.is_some_and(|f| f != p.facing_right) {
                        spin_turns += 1;
                    }
                }
                if kind == Play::LookAround && prev_face.is_some_and(|f| f != p.facing_right) {
                    flips += 1;
                }
                was_play = true;
            } else if was_play {
                was_play = false;
                assert!(
                    p.tilt.abs() < 0.01 && (p.squash - 1.0).abs() < 0.01,
                    "遊び終わりは元の形"
                );
            }
            prev_face = Some(p.facing_right);
        }
        assert_eq!(
            seen.len(),
            4,
            "伸び・見回す・回る・跳ねるを全部する: {seen:?}"
        );
        assert!(
            max_tilt < 1e-9,
            "くるっと回るときも傾かない（画面の中で回すと暴れて見える）: {max_tilt}"
        );
        assert!(spin_turns >= 2, "くるっと振り向いて戻る: {spin_turns}");
        assert!(flips >= 3, "左右を見回す: {flips}");
    }

    #[test]
    fn pet_sense_counts_back_and_forth_over_the_head() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut p = PetSense::new();
        // 横切るだけではなでていない
        assert!(!(0..20).any(|i| p.feed(100.0 + i as f64 * 5.0, 200.0, ms(i * 16))));
        // 小刻みに震えるだけ（数 px）でもない
        p.reset();
        assert!(!(0..40).any(|i| p.feed(100.0 + (i % 2) as f64 * 3.0, 200.0, ms(i * 16))));
        // 左右に 20px ずつ 2 往復でなでている
        p.reset();
        let xs = [
            100.0, 110.0, 120.0, 110.0, 100.0, 110.0, 120.0, 110.0, 100.0,
        ];
        let hit = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| p.feed(x, 200.0, ms(i as u64 * 60)))
            .collect::<Vec<_>>();
        assert!(hit.last().copied().unwrap(), "{hit:?}");
        // ゆっくりすぎる（1.5 秒より間が空く）往復は数えない
        p.reset();
        let slow = xs
            .iter()
            .enumerate()
            .any(|(i, &x)| p.feed(x, 200.0, ms(i as u64 * 700)));
        assert!(!slow);
    }

    #[test]
    fn sways_to_the_beat_while_standing_and_does_not_fall_asleep() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 700), SPEED_96, Activity::Calm, now, 3);
        let mut t = now;
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        let mut danced = 0;
        let mut beats = 0.0;
        for _ in 0..(60.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            beats += 0.033 / 0.5;
            w.set_groove(Some(super::super::music::Groove {
                beats,
                strength: 1.0,
                period: 0.5,
            }));
            // 誰も見ていなくても、音が鳴っていれば眠らずに揺れる
            let p = w.step(t, &s, false, true, &[]);
            if p.act == Act::Dance {
                danced += 1;
                lo = lo.min(p.tilt);
                hi = hi.max(p.tilt);
            }
            assert_ne!(p.act, Act::Sleep);
        }
        assert!(danced > 1000, "ほとんど揺れている: {danced}");
        assert!(lo < -0.04 && hi > 0.04, "左右に揺れる: {lo}..{hi}");
        // 止んだら元どおり
        w.set_groove(None);
        let p = w.step(t + Duration::from_millis(33), &s, false, false, &[]);
        assert!(p.is_plain() || p.act != Act::Dance);
    }

    #[test]
    fn watches_a_game_beside_its_window_without_nodding() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(200, 900), SPEED_96, Activity::Lively, now, 3);
        w.set_company(Some(Company {
            spot: (1500.0, 800.0),
            face_right: false,
            typing: false,
            watch: true,
        }));
        let (t, _) =
            until(&mut w, now, 40.0, &s, |w| w.near_company().is_some()).expect("窓の横へ向かう");
        let mut watch = 0;
        let mut tt = t;
        for _ in 0..(60.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            let p = w.step(tt, &s, false, false, &[]);
            assert!(
                (w.feet().0 - 1500.0).abs() <= COMPANY_NEAR + 1.0,
                "観戦の間は離れない"
            );
            assert_ne!(p.act, Act::Nod, "うなずかない");
            if p.act == Act::Watch {
                watch += 1;
                assert!(!p.facing_right, "ゲームの窓の方を向く");
                assert!(p.is_plain(), "傾かない");
            }
        }
        assert!(watch > 1000, "観戦の顔で見ている: {watch}");
    }

    #[test]
    fn hops_to_tell_and_not_while_held_or_asleep() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(500, 900), SPEED_96, Activity::Calm, now, 3);
        let t = now + Duration::from_millis(100);
        w.step(t, &s, false, false, &[]);
        assert!(w.play_now(Play::Hop, &s, t), "立っていれば跳ねる");
        let mut up = 0.0f64;
        let mut tt = t;
        for _ in 0..40 {
            tt += Duration::from_millis(33);
            let p = w.step(tt, &s, false, false, &[]);
            up = up.max(900.0 - (p.y as f64 + 200.0));
        }
        assert!(up > 5.0, "跳ねて上がる: {up}");
        // 眠っている間は跳ねない（起こさない）
        let mut w = Walker::new(fig(500, 900), SPEED_96, Activity::Calm, now, 3);
        let mut tt = now;
        for _ in 0..(120.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            w.step(tt, &s, false, true, &[]);
        }
        assert!(w.is_asleep());
        assert!(!w.play_now(Play::Hop, &s, tt));
        // 頭が作業領域の上に出るなら跳ねない
        let mut w = Walker::new(fig(500, 210), SPEED_96, Activity::Calm, now, 3);
        w.step(t, &s, false, false, &[]);
        assert!(!w.play_now(Play::Hop, &s, t));
    }

    #[test]
    fn dozes_off_sometimes_at_night_and_wakes_up() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(500, 900), SPEED_96, Activity::Normal, now, 5);
        w.set_night(true);
        let mut dozes = 0;
        let mut asleep = false;
        let mut longest = 0.0f64;
        let mut fell = now;
        let mut tt = now;
        for _ in 0..(1800.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            w.step(tt, &s, false, false, &[]);
            if w.is_asleep() && !asleep {
                dozes += 1;
                fell = tt;
            }
            if !w.is_asleep() && asleep {
                longest = longest.max((tt - fell).as_secs_f64());
            }
            asleep = w.is_asleep();
        }
        assert!(dozes >= 2, "30 分のうちに何度かうとうとする: {dozes}");
        assert!(
            longest >= DOZE_SECS.0 as f64 - 0.1 && longest <= DOZE_SECS.1 as f64 + 1.0,
            "少しして起きる: {longest}"
        );
        // 昼はうとうとしない
        let mut w = Walker::new(fig(500, 900), SPEED_96, Activity::Normal, now, 5);
        let mut tt = now;
        for _ in 0..(1800.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            w.step(tt, &s, false, false, &[]);
            assert!(!w.is_asleep());
        }
    }

    #[test]
    fn keeps_company_beside_the_window_being_typed_in() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(200, 900), SPEED_96, Activity::Lively, now, 3);
        // 窓の右に立って、窓（左）の方を向く
        let c = Company {
            spot: (1500.0, 800.0),
            face_right: false,
            typing: true,
            watch: false,
        };
        w.set_company(Some(c));
        let (t, _) =
            until(&mut w, now, 40.0, &s, |w| w.near_company().is_some()).expect("窓のそばへ向かう");
        let mut nod = 0;
        let mut cheer = 0;
        let mut tt = t;
        for _ in 0..(90.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            let p = w.step(tt, &s, false, false, &[]);
            assert!(
                (w.feet().0 - 1500.0).abs() <= COMPANY_NEAR + 1.0,
                "打っている間はそばを離れない"
            );
            if p.act == Act::Nod {
                nod += 1;
                assert!(!p.facing_right, "窓の方を向く");
                assert!(p.tilt <= 0.0, "窓の方へうなずく");
            }
            if matches!(
                w.phase,
                Phase::Play {
                    kind: Play::Hop,
                    ..
                }
            ) {
                cheer += 1;
            }
        }
        assert!(nod > 500, "うなずく: {nod}");
        assert!(cheer > 0, "ときどき跳ねて応援する");
        // 打ち終わった（作業中でなくなった）→ いつもどおり歩き回る
        w.set_company(None);
        let (_, _) = until(&mut w, tt, 120.0, &s, |w| {
            matches!(w.phase, Phase::Walk { .. })
        })
        .expect("また歩き回る");
    }

    #[test]
    fn type_sense_tells_typing_from_mouse_use() {
        let t0 = Instant::now();
        let at = |i: u64| t0 + Duration::from_millis(i * 250);
        let mut s = TypeSense::new();
        // マウスを動かしているだけ
        assert!(!(0..20).any(|i| s.feed(true, true, at(i)).0));
        // 打っている（カーソルは動かない）
        let mut s = TypeSense::new();
        let r: Vec<_> = (0..8).map(|i| s.feed(true, false, at(i))).collect();
        assert!(r[7].0 && r[7].1, "{r:?}");
        // 打つ手が止まっても 15 秒は作業中、そのあとは終わり
        let mut last = (true, true);
        for i in 8..20 {
            last = s.feed(false, false, at(i));
        }
        let (typing, working) = last;
        assert!(!typing && working);
        assert!(!s.feed(false, false, at(10 + 61)).1);
        // ときどきのクリックだけでは打っていない
        let mut s = TypeSense::new();
        assert!(!(0..40).any(|i| s.feed(i % 4 == 0, false, at(i)).0));
    }

    #[test]
    fn walks_together_behind_the_leader_and_stands_side_by_side() {
        let now = Instant::now();
        let s = one();
        let mut a = Walker::new(fig(600, 900), SPEED_96, Activity::Lively, now, 3);
        let mut b = Walker::new(fig(1400, 900), SPEED_96, Activity::Lively, now, 7);
        let mut pair = Pair::new(PairMode::Together, 0.25, now, 11);
        let lead = pair.lead().unwrap();
        let mut t = now;
        let mut close = 0;
        let mut walked_together = 0;
        for _ in 0..(240.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            {
                let (x, y) = (&mut a, &mut b);
                pair.step(&mut [x, y], &s, t);
            }
            a.step(t, &s, false, false, &[]);
            b.step(t, &s, false, false, &[]);
            let (l, f) = if lead == 0 { (&a, &b) } else { (&b, &a) };
            let d = (l.cx - f.cx).abs();
            if t - now > Duration::from_secs(60) {
                // 追いついたあとは、並んで立てる間隔のそば（離されても少し）にいる
                assert!(d < l.w * 2.5, "離れすぎ: {d}");
                if d < l.w * 1.2 {
                    close += 1;
                }
                if matches!(l.phase, Phase::Walk { .. }) && matches!(f.phase, Phase::Walk { .. }) {
                    walked_together += 1;
                }
            }
            // 重なりすぎない（並んで立つ間隔の半分より近づかない）
            if matches!(l.phase, Phase::Rest { .. }) && matches!(f.phase, Phase::Rest { .. }) {
                assert!(d > l.w * 0.3, "重なっている: {d}");
            }
        }
        assert!(close > 3000, "ほとんどそばにいる: {close}");
        assert!(walked_together > 100, "一緒に歩く: {walked_together}");
    }

    #[test]
    fn apart_each_walks_alone_and_mix_switches() {
        let now = Instant::now();
        let s = one();
        let mut a = Walker::new(fig(600, 900), SPEED_96, Activity::Lively, now, 3);
        let mut b = Walker::new(fig(1400, 900), SPEED_96, Activity::Lively, now, 7);
        let mut pair = Pair::new(PairMode::Apart, 0.25, now, 11);
        let mut t = now;
        for _ in 0..(30.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            pair.step(&mut [&mut a, &mut b], &s, t);
            assert!(a.follow.is_none() && b.follow.is_none());
        }
        assert_eq!(pair.lead(), None);
        // いろいろ: 一緒から始めて、5〜20 分で切り替わる
        let mut pair = Pair::new(PairMode::Mix, 0.25, now, 11);
        assert!(pair.lead().is_some());
        let mut switched = 0;
        let mut was = pair.lead();
        let mut t = now;
        for _ in 0..(3 * 3600) {
            t += Duration::from_secs(1);
            pair.step(&mut [&mut a, &mut b], &s, t);
            if pair.lead().is_some() != was.is_some() {
                switched += 1;
                was = pair.lead();
            }
        }
        assert!((9..=36).contains(&switched), "3 時間で {switched} 回");
    }

    #[test]
    fn jumps_onto_a_window_gets_bored_and_jumps_down() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(600, 900), SPEED_96, Activity::Calm, now, 3);
        // 窓のタイトルバー（y=400）の上へ
        assert!(w.perch((900.0, 400.0), now));
        assert!(w.is_perched() && !w.can_perch());
        let mut t = now;
        let mut acts = Vec::new();
        let mut top = f64::MAX;
        let mut landed = None;
        for _ in 0..(120.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, false, &[]);
            top = top.min(w.feet().1);
            if acts.last() != Some(&p.act) {
                acts.push(p.act);
            }
            if landed.is_none() && matches!(w.phase, Phase::Land { .. }) {
                landed = Some(w.feet());
            }
            if matches!(w.phase, Phase::Perch { .. }) {
                // 乗っている間は窓の上（跳ねる分だけ上下）
                assert!((w.feet().0 - 900.0).abs() < 0.5 && (w.feet().1 - 400.0).abs() < 0.5);
                // 窓が動いたら一緒に
                if (t - now).as_secs_f64() > 20.0 && (t - now).as_secs_f64() < 21.0 {
                    w.perch_moved((900.0, 400.0));
                }
            }
        }
        assert!(top < 400.0 - 1.0, "放物線で跳ぶ: {top}");
        for a in [
            Act::Jump,
            Act::Eager,
            Act::Peek,
            Act::Pout,
            Act::Dejected,
            Act::Land,
        ] {
            assert!(acts.contains(&a), "{a:?} が無い: {acts:?}");
        }
        // 放っておかれて降りた → 床（作業領域の下端）に着地して、いつもどおり
        assert!(!w.is_perched());
        let landed = landed.expect("着地する");
        assert!((landed.1 - s[0].floor()).abs() < 0.5, "{landed:?}");
    }

    #[test]
    fn strolls_along_a_window_edge_and_moves_on() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(600, 900), SPEED_96, Activity::Calm, now, 3);
        assert!(w.ledge((700.0, 500.0), Duration::from_secs(30), now));
        assert!(w.on_ledge());
        let (t, _) = until(&mut w, now, 5.0, &s, |w| w.ledge_idle()).expect("ふちに乗る");
        assert!((w.feet().1 - 500.0).abs() < 0.5);
        // 立ち止まっている間は、わくわく・むくれるではなく、ふつうに立っている
        let p = w.step(t + Duration::from_millis(33), &s, false, false, &[]);
        assert_eq!(p.act, Act::Stand);
        // ふちを歩く: 歩く速さで、脚を振って
        let t = t + Duration::from_millis(33);
        assert!(w.ledge_walk(900.0, t));
        assert!(!w.ledge_walk(950.0, t), "歩いている間は次を頼まない");
        let mut tt = t;
        let mut walked = 0;
        while w.feet().0 < 899.5 {
            tt += Duration::from_millis(33);
            let p = w.step(tt, &s, false, false, &[]);
            assert!((w.feet().1 - 500.0).abs() < 0.5, "ふちから落ちない");
            if w.feet().0 < 899.5 {
                assert_eq!(p.act, Act::Walk);
                assert!(p.stride.is_some() && p.facing_right);
            }
            walked += 1;
            assert!(walked < 400, "歩き終わる");
        }
        let secs = walked as f64 * 0.033;
        assert!((secs - 200.0 / SPEED_96).abs() < 0.5, "歩く速さ: {secs} 秒");
        // 時間が来るまでは終わらない。来たら隣の窓へ跳び移れる
        assert!(!w.ledge_done(tt));
        let mut tt2 = tt;
        until(&mut w, tt, 0.1, &s, |_| false);
        tt2 += Duration::from_secs(31);
        w.step(tt2, &s, false, false, &[]);
        assert!(w.ledge_done(tt2));
        assert!(w.ledge((1100.0, 450.0), Duration::from_secs(30), tt2));
        let (t3, _) = until(&mut w, tt2, 5.0, &s, |w| w.ledge_idle()).expect("隣の窓に乗る");
        assert!((w.feet().0 - 1100.0).abs() < 0.5 && (w.feet().1 - 450.0).abs() < 0.5);
        // 降りたら、ふちのことは忘れる
        w.unperch(&s, t3);
        until(&mut w, t3, 5.0, &s, |w| !w.is_perched());
        assert!(!w.on_ledge());
        assert!(!w.ledge_walk(500.0, t3 + Duration::from_secs(5)));
    }

    #[test]
    fn going_home_from_a_ledge_jumps_down_first() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(600, 900), SPEED_96, Activity::Calm, now, 3);
        w.ledge((700.0, 500.0), Duration::from_secs(30), now);
        let (t, _) = until(&mut w, now, 5.0, &s, |w| w.ledge_idle()).expect("ふちに乗る");
        w.go_home((1500.0, s[0].floor()));
        let mut tt = t;
        let mut lowest = 0.0f64;
        for _ in 0..(60.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            w.step(tt, &s, false, false, &[]);
            lowest = lowest.max(w.feet().1);
            // 宙を歩かない: 床より上にいる間は、横へは跳んでいるときだけ動く
            if matches!(w.phase, Phase::Walk { .. }) {
                assert!((w.feet().1 - s[0].floor()).abs() < 1.0, "{:?}", w.feet());
            }
        }
        assert!(w.arrived, "おうちに着く");
        assert!((w.feet().0 - 1500.0).abs() < 1.0);
    }

    #[test]
    fn a_click_while_perched_makes_her_happy_until_told_to_get_down() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(600, 900), SPEED_96, Activity::Calm, now, 3);
        w.perch((900.0, 400.0), now);
        let (t, _) = until(&mut w, now, 5.0, &s, |w| {
            matches!(w.phase, Phase::Perch { .. })
        })
        .expect("乗る");
        w.perch_clicked(t);
        assert_eq!(w.perch_clicked_at(), Some(t));
        // クリックされたら、時間がたっても自分では降りない（話し終わるまで窓の側が待つ）
        let mut tt = t;
        for _ in 0..(150.0 / 0.033) as usize {
            tt += Duration::from_millis(33);
            let p = w.step(tt, &s, false, false, &[]);
            assert_eq!(p.act, Act::Joy);
        }
        w.unperch(&s, tt);
        assert!(!w.is_perched());
        // つままれている・帰る途中は乗らない
        let mut h = Walker::new(fig(600, 900), SPEED_96, Activity::Calm, now, 3);
        h.hold((10.0, 10.0), (600.0, 600.0), now);
        assert!(!h.perch((900.0, 400.0), now));
    }

    #[test]
    fn dodges_along_the_title_bar_and_keeps_her_mood() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(600, 900), SPEED_96, Activity::Calm, now, 3);
        w.perch((900.0, 400.0), now);
        let (t, _) = until(&mut w, now, 5.0, &s, |w| w.perch_settled()).expect("乗る");
        // 30 秒すぎ（むくれる）まで待ってから避ける
        let mut t = t + Duration::from_secs(35);
        w.step(t, &s, false, false, &[]);
        assert!(w.perch_dodge(1100.0, t));
        assert!(!w.perch_settled() && w.is_perched());
        assert!(!w.perch_dodge(700.0, t), "避けている途中は重ねない");
        let mut top = f64::MAX;
        for _ in 0..20 {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, false, &[]);
            // 立ち絵の下端（跳ねた分も入った足元）
            top = top.min(p.y as f64 + w.h);
        }
        assert!(w.perch_settled(), "0.4 秒で着く");
        assert!((w.feet().0 - 1100.0).abs() < 0.5 && (w.feet().1 - 400.0).abs() < 0.5);
        assert!(top < 400.0 - 1.0, "小さく跳ぶ: {top}");
        assert!(w.facing_right);
        // 乗ってからの時間は続いている（むくれたまま）
        assert_eq!(w.step(t, &s, false, false, &[]).act, Act::Pout);
        // 避けている途中に窓が動いたら、跳ぶ先も一緒に
        assert!(w.perch_dodge(1000.0, t));
        w.perch_moved((1050.0, 420.0));
        t += Duration::from_millis(500);
        w.step(t, &s, false, false, &[]);
        assert!((w.feet().0 - 1050.0).abs() < 0.5 && (w.feet().1 - 420.0).abs() < 0.5);
    }

    /// 放っておいたとき（つまむ・音・打鍵なし）は、2 人とも大きく傾かない。画面の中で 1 回転するひとり遊びが
    /// 暴れているように見えたので、その戻りを防ぐ
    #[test]
    fn left_alone_she_never_tumbles() {
        let two = vec![
            screen(0, 0, 1920, 1080, 48),
            screen(1920, 0, 2560, 1440, 48),
        ];
        for seed in 0..4u64 {
            for mode in [PairMode::Together, PairMode::Apart] {
                let now = Instant::now();
                let mut a = Walker::new(
                    fig(600, 1032),
                    SPEED_96,
                    Activity::Lively,
                    now,
                    seed * 7 + 1,
                );
                let mut b = Walker::new(
                    fig(700, 1032),
                    SPEED_96,
                    Activity::Lively,
                    now,
                    seed * 7 + 2,
                );
                let mut pair = Pair::new(mode, 0.3, now, seed);
                let mut t = now;
                for _ in 0..(600.0 / 0.033) as usize {
                    t += Duration::from_millis(33);
                    {
                        let mut ws: Vec<&mut Walker> = vec![&mut a, &mut b];
                        pair.step(&mut ws, &two, t);
                    }
                    for w in [&mut a, &mut b] {
                        let p = w.step(t, &two, false, false, &[]);
                        assert!(
                            p.tilt.abs() < 0.15,
                            "{:?} で {:.2} ラジアン傾いた",
                            p.act,
                            p.tilt
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn stands_where_placed_even_in_the_air() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(500, 600), SPEED_96, Activity::Calm, now, 7);
        let (_, p) = run(&mut w, now, 1.0, &s, false, &[]);
        assert_eq!((p.x, p.y + 200), (500, 600), "空中に置かれても落ちない");
        assert!(p.is_plain() && !p.moving);
    }

    #[test]
    fn wanders_anywhere_including_up_and_down() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 700), SPEED_96 * 3.0, Activity::Lively, now, 3);
        let mut t = now;
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        let mut walked = false;
        for _ in 0..(600.0 / 0.033) as usize {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, false, &[]);
            let feet = w.feet().1.round() as i32;
            walked |= p.act == Act::Walk;
            if p.act == Act::Walk {
                assert_eq!(p.y + 200, feet, "跳ねずに滑るように進む");
            }
            assert!(p.x >= 0 && p.x + 100 <= 1920, "画面の外へ出ない: {}", p.x);
            assert!(p.y >= 0 && p.y + 200 <= 1032, "画面の外へ出ない: {}", p.y);
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_y = min_y.min(p.y);
            max_y = max_y.max(p.y);
        }
        assert!(walked);
        assert!(max_x - min_x > 300, "横にも動く: {min_x}..{max_x}");
        assert!(max_y - min_y > 200, "縦にも動く: {min_y}..{max_y}");
    }

    #[test]
    fn faces_the_way_it_walks() {
        let now = Instant::now();
        let mut w = Walker::new(fig(900, 700), SPEED_96, Activity::Calm, now, 3);
        w.walk_to((1500.0, 400.0), w.speed, now);
        assert!(w.facing_right);
        w.walk_to((300.0, 900.0), w.speed, now);
        assert!(!w.facing_right);
        // 真上・真下へは向きを変えない
        w.walk_to((w.cx, 100.0), w.speed, now);
        assert!(!w.facing_right);
    }

    #[test]
    fn busy_stops_moving() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(900, 1032), SPEED_96, Activity::Lively, now, 3);
        w.walk_to((1500.0, 600.0), w.speed, now);
        let (t, p) = run(&mut w, now, 0.5, &s, true, &[]);
        assert!(!p.moving);
        let (x, y) = (p.x, p.y);
        let (_, p) = run(&mut w, t, 4.0, &s, true, &[]);
        assert_eq!((p.x, p.y), (x, y), "話している間は動き出さない");
    }

    #[test]
    fn walks_across_to_the_next_monitor() {
        let now = Instant::now();
        let s = vec![screen(0, 0, 1000, 800, 40), screen(1000, 0, 1000, 800, 40)];
        let mut w = Walker::new(fig(850, 500), SPEED_96 * 5.0, Activity::Lively, now, 9);
        w.walk_to((1300.0, 300.0), w.speed, now);
        let (_, p) = run(&mut w, now, 3.0, &s, false, &[]);
        assert_eq!(
            (p.x, p.y + 200),
            (1250, 300),
            "隣のモニターへ斜めに歩いて渡る"
        );
    }

    #[test]
    fn crosses_the_gap_between_monitors_of_different_sizes() {
        let now = Instant::now();
        // 右のモニターは小さく、下にずれている（左の下端とのあいだに、どちらにも入らない所がある）
        let s = vec![screen(0, 0, 1000, 800, 40), screen(1000, 400, 600, 400, 0)];
        let mut w = Walker::new(fig(100, 200), SPEED_96 * 5.0, Activity::Lively, now, 9);
        w.walk_to((1300.0, 780.0), w.speed, now);
        let (_, p) = run(&mut w, now, 8.0, &s, false, &[]);
        assert_eq!((p.x, p.y + 200), (1250, 780), "すき間で引き戻されずに着く");
    }

    #[test]
    fn does_not_enter_a_fullscreen_monitor() {
        let now = Instant::now();
        let s = vec![screen(0, 0, 1000, 800, 40), screen(1000, 0, 1000, 800, 40)];
        let mut w = Walker::new(fig(850, 500), SPEED_96 * 5.0, Activity::Lively, now, 9);
        w.walk_to((1300.0, 500.0), w.speed, now);
        let (_, p) = run(&mut w, now, 3.0, &s, false, &[1]);
        assert!(p.x + 50 < 1000, "全画面のモニターには入らない: {}", p.x);
        // 行き先にも選ばない
        for seed in 1..50 {
            let mut w = Walker::new(fig(850, 500), SPEED_96 * 20.0, Activity::Lively, now, seed);
            w.choose_walk(now, &s, &[1]);
            if let Phase::Walk { to, .. } = w.phase {
                assert!(to.0 + 50.0 <= 1000.0, "行き先は左のモニター: {to:?}");
            }
        }
    }

    #[test]
    fn hangs_from_the_grab_point_and_swings_gently_when_shaken() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(500, 700), SPEED_96, Activity::Calm, now, 4);
        // 頭のてっぺんの真ん中をつまむ → まっすぐぶら下がる
        w.hold((50.0, 0.0), (550.0, 500.0), now);
        let (t, p) = run(&mut w, now, 0.3, &s, false, &[]);
        assert!(p.tilt.abs() < 0.05, "まっすぐ: {}", p.tilt);
        assert_eq!((p.x, p.y), (500, 500), "つまんだ点がカーソルの位置");
        // カーソルを右へ急に動かす → 体は取り残されて左へ振れる（θ が正 = 時計回り）。ただし穏やかに
        let mut t2 = t;
        let mut max_tilt: f64 = 0.0;
        for i in 0..10 {
            t2 += Duration::from_millis(33);
            w.drag_to((550.0 + 30.0 * (i + 1) as f64, 500.0));
            let p = w.step(t2, &s, false, false, &[]);
            max_tilt = max_tilt.max(p.tilt);
        }
        assert!(max_tilt > 0.1, "振れる: {max_tilt}");
        assert!(max_tilt <= MAX_SWING + 0.01, "振れすぎない: {max_tilt}");
        // 足や横をつまんでも、少し傾くだけ（逆さまにはならない）
        for at in [(50.0, 200.0), (0.0, 100.0), (100.0, 30.0)] {
            let mut w = Walker::new(fig(500, 700), SPEED_96, Activity::Calm, now, 4);
            w.hold(at, (550.0, 700.0), now);
            let (_, p) = run(&mut w, now, 3.0, &s, false, &[]);
            assert!(p.tilt.abs() <= REST_MAX + 0.05, "{at:?}: {}", p.tilt);
        }
    }

    #[test]
    fn struggles_when_held_still_and_stands_where_released() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(500, 700), SPEED_96, Activity::Calm, now, 4);
        w.hold((50.0, 20.0), (550.0, 300.0), now);
        let (t, p) = run(&mut w, now, 1.5, &s, false, &[]);
        assert_eq!(p.act, Act::Struggle, "じっと持っているとじたばた");
        w.release(t);
        let (_, p) = until(&mut w, t, 2.0, &s, |w| {
            matches!(w.phase, Phase::Rest { .. })
        })
        .expect("放すとその場に立つ");
        assert_eq!((p.x, p.y), (500, 280), "つまんだ点が放した位置に残る");
        assert!(p.is_plain());
    }

    #[test]
    fn lands_with_a_squish() {
        let now = Instant::now();
        let s = one();
        let mut w = Walker::new(fig(500, 700), SPEED_96, Activity::Calm, now, 4);
        w.hold((50.0, 100.0), (550.0, 600.0), now);
        w.release(now);
        let mut min_sq: f64 = 1.0;
        let mut t = now;
        for _ in 0..30 {
            t += Duration::from_millis(33);
            let p = w.step(t, &s, false, false, &[]);
            min_sq = min_sq.min(p.squash);
        }
        assert!(min_sq < 0.9, "むにっとつぶれる: {min_sq}");
    }

    #[test]
    fn lost_monitor_recovers() {
        let now = Instant::now();
        let two = vec![screen(0, 0, 1000, 800, 40), screen(1000, 0, 1000, 800, 40)];
        let mut w = Walker::new(fig(1400, 500), SPEED_96, Activity::Calm, now, 1);
        let (t, _) = run(&mut w, now, 0.2, &two, false, &[]);
        let (_, p) = run(&mut w, t, 0.2, &two[..1], false, &[]);
        assert!(p.x + 100 <= 1000, "外したモニターから戻る: {}", p.x);
    }

    #[test]
    fn activity_names() {
        assert_eq!(Activity::parse("calm"), Some(Activity::Calm));
        assert_eq!(Activity::parse("元気"), Some(Activity::Lively));
        assert_eq!(Activity::parse("ふつう"), Some(Activity::Normal));
        assert_eq!(Activity::parse("x"), None);
    }
}
