//! 常駐版（タスクトレイ・会話窓・自動起動）。
//!
//! スレッド:
//! - UI（このモジュール。main スレッド）: 見えない窓でメッセージを受け、タスクトレイと会話窓を動かす
//! - アバター（avatar/window.rs）: キャラの窓
//! - 会話（session_loop）: サーバーとのやり取り。結果は `Msg` のキューに積んで WM_APP_NOTES で知らせる
//! - 読み上げ（voice.rs）: 合成と再生

mod autostart;
mod bar;
mod chat;
mod icon;
mod react_worker;
mod setup;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    FindWindowW, GetCursorPos, GetMessageW, HICON, KillTimer, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, SetTimer, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW,
};

use crate::avatar::AvatarHandle;
use crate::avatar::place::Corner;
use crate::avatar::size::{self, Sizes};
use crate::config::{Config, ProactiveConfig};
use crate::notify::{Kind, Notice, NotifyConfig, wpn};
use crate::proactive::lines::{self, Line};
use crate::proactive::{Event, Obs, Planner, probe};
use crate::session::{self, Note, Session, phase_text};
use crate::steam::SteamConfig;
use crate::ui_bridge::{
    self, WM_APP_AVATAR_CLICKED, WM_APP_AVATAR_CORNER, WM_APP_AVATAR_MOVED, WM_APP_AVATAR_SIZE,
    WM_APP_AVATAR_TOPMOST, WM_APP_AVATAR_WALK, WM_APP_BASE, WM_APP_MODE_CHANGED, WM_APP_NOTES,
    WM_APP_OPEN_CHAT, WM_APP_QUIT,
};

/// 入力欄が空で、考え中でもないときの薄い文字
const IDLE_CUE: &str = "話しかける（Enter で送信）";

/// 会話窓の送信ボタン（入力欄の Enter）
pub(crate) const WM_APP_SEND: u32 = WM_APP_BASE + 20;
/// 会話窓のメニュー（wParam = 項目 ID）
pub(crate) const WM_APP_MENU: u32 = WM_APP_BASE + 21;
/// タスクトレイのアイコンの知らせ
const WM_APP_TRAY: u32 = WM_APP_BASE + 22;
/// 入力欄のマイクのボタン
pub(crate) const WM_APP_MIC: u32 = WM_APP_BASE + 23;

pub(crate) const ID_OPEN_CHAT: usize = 100;
pub(crate) const ID_NEW: usize = 101;
pub(crate) const ID_MEMORY: usize = 102;
const ID_TALK: usize = 103;
/// モード（全員・1 人ずつ。pack::Cast::modes の順）は ID_MODE_FIRST から
pub(crate) const ID_MODE_FIRST: usize = 200;
pub(crate) const ID_MODE_LAST: usize = 299;
const ID_AVATAR: usize = 130;
const ID_VOICE: usize = 131;
const ID_AUTOSTART: usize = 132;
const ID_TOPMOST: usize = 133;
/// 立ち絵の位置（左上・右上・左下・右下。Corner::ALL の順）は ID_CORNER から
const ID_CORNER: usize = 134;
/// 歩き回る（入り切り）
const ID_WALK: usize = 138;
/// 覚えていること（記憶・友達のメモ。friends）
const ID_FRIENDS_LIST: usize = 150;
const ID_FRIENDS_ON: usize = 151;
const ID_FRIENDS_CLEAR: usize = 152;
const ID_SLANG_LIST: usize = 153;
const ID_MEDIA_TITLES: usize = 154;
/// 読み上げの音量（VOLUME_STEPS の順）は ID_VOLUME から
const ID_VOLUME: usize = 160;
/// タスクトレイの「読み上げの音量」で選べる段階（%）。100 が VOICEPEAK などの作ったそのままの大きさ
const VOLUME_STEPS: [u32; 6] = [25, 50, 75, 100, 125, 150];
const ID_QUIT: usize = 199;
/// 設定の画面を開く
const ID_SETUP: usize = 190;
/// 押して話すホットキーの登録番号
const HOTKEY_TALK: i32 = 1;
/// マイクの選択（300 = Windows の既定、301〜 = 一覧の順）
const ID_MIC_DEFAULT: usize = 300;
const ID_MIC_FIRST: usize = 301;
const ID_MIC_MAX: usize = 399;
/// 立ち絵の大きさ（avatar/size.rs の並び）は ID_SIZE から
const ID_SIZE: usize = 1000;
const ID_SIZE_MAX: usize = 9999;

const APP_CLASS: &str = "DesktopAiAvatarApp";
const TIMER_BUSY: usize = 1;
/// 会話の記録を何件まで持つか
const LOG_LIMIT: usize = 400;

/// 窓の題などに出す顔ぶれ（例「クロ・シロ」）
pub(crate) fn cast_title() -> String {
    let names: Vec<&str> = crate::pack::cast()
        .packs
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    if names.is_empty() {
        "desktop-ai-avatar".into()
    } else {
        names.join("・")
    }
}

/// メニューの項目 ID → モード
pub(crate) fn mode_of_id(id: usize) -> Option<String> {
    if !(ID_MODE_FIRST..=ID_MODE_LAST).contains(&id) {
        return None;
    }
    crate::pack::cast()
        .modes()
        .into_iter()
        .nth(id - ID_MODE_FIRST)
        .map(|m| m.0)
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 会話窓に出す記録の 1 件。
#[derive(Clone, Debug)]
pub enum Entry {
    User(String),
    Sister {
        speaker: String,
        name: String,
        text: String,
        emotion: Option<String>,
    },
    /// 出典・かかった時間
    Footer(String),
    Info(String),
    Error(String),
}

/// UI → 会話スレッド
enum Cmd {
    Connect,
    Ask {
        text: String,
        deep: bool,
    },
    New,
    Mode(String),
    Memory,
    /// キャラが自分から話す（サーバーには送らない。終わっても Finished を返さない）
    Speak(Vec<Line>),
}

/// 会話スレッド・聞き取りスレッド → UI
enum Msg {
    Note(Note),
    /// 1 つの依頼が終わった（成功でも失敗でも）
    Finished,
    /// 録り終えて文字にしている
    SttTranscribing,
    /// 聞き取れた文
    SttText(String),
    /// 話さなかった・聞き取れなかった
    SttNothing,
    SttError(String),
    /// 自分から話すこと（観察のスレッドから）
    Proactive(Event),
    /// アプリからのお知らせ（会話の履歴と吹き出しで見せる）
    Tell(String),
    /// 友達のメモ・自動の項目の一覧や結果（react のスレッドから。会話の履歴を開いて見せる）
    Listing(String),
    /// 届いた通知（見張りのスレッドから）
    Notices(Vec<(Instant, Notice)>),
    /// 前面でゲームを遊び始めた・やめた（観察のスレッドから。歩き回る間は観戦する）
    Gaming(bool),
    /// 鳴っている曲・動画が変わった・鳴り続けた（観察のスレッドから）
    Media(crate::media::Change),
    /// AI サーバーからの反応（react のスレッドから）
    React {
        what: ReactWhat,
        at: Instant,
        result: Result<Vec<Line>, String>,
        unsupported: bool,
        /// ほかの PC が先に反応した・取り消した（何も言わない）
        skipped: bool,
    },
}

/// 遊びすぎの休憩のすすめで、画面の真ん中に出てきている時間（歩いて行く・言う・少し待つ）
const COME_FORWARD: Duration = Duration::from_secs(40);
/// 通知の見張りの間隔
const NOTIFY_TICK: Duration = Duration::from_secs(2);
/// 見張りを始められなかったとき、次に試すまで
const WATCH_RETRY: Duration = Duration::from_secs(5 * 60);
/// 会話中などで読めなかった通知を、どれだけ後まで読むか
const NOTICE_HOLD: Duration = Duration::from_secs(600);
const ID_NOTIFY_ON: usize = 146;
const ID_STEAM_ON: usize = 147;
const ID_CLEAR_HISTORY: usize = 148;
const ID_LOCATION: usize = 149;
/// Steam: 鍵のファイルが書かれるのを待つ間隔・失敗したあと次に試すまで
const STEAM_KEY_WAIT: Duration = Duration::from_secs(60);
const STEAM_RETRY: Duration = Duration::from_secs(300);

/// 自分から話すことが、会話中・聞き取り中で言えなかったとき、どれだけ後まで言ってよいか
const PROACTIVE_HOLD: Duration = Duration::from_secs(180);
/// 自分から話す: 観察の間隔
const PROACTIVE_TICK: Duration = Duration::from_secs(5);
/// トレイの「自分から話す」の下の項目
const ID_PRO_ON: usize = 140;
const ID_PRO_NOW: usize = 141;
const ID_PRO_SNOOZE_30: usize = 142;
const ID_PRO_SNOOZE_60: usize = 143;
const ID_PRO_SNOOZE_180: usize = 144;
const ID_PRO_RESUME: usize = 145;

struct App {
    hwnd: HWND,
    icons: (HICON, HICON),
    tx: Sender<Cmd>,
    queue: Arc<Mutex<VecDeque<Msg>>>,
    log: Vec<Entry>,
    mode: String,
    status: String,
    busy: Option<Instant>,
    avatar: Option<AvatarHandle>,
    muted: Option<Arc<dyn Fn(Option<bool>) -> bool + Send + Sync>>,
    /// 読み上げの音量（%）。声が無いときは None
    volume: Option<Arc<AtomicU32>>,
    taskbar_created: u32,
    tray_added: bool,
    /// 立ち絵の下の入力欄で話しかける（既定）。false なら会話窓で。
    use_bar: bool,
    /// 聞き取り（マイク）。使えないときは None。送るのは（止める合図, 使うマイクの名前）
    stt_tx: Option<Sender<(Arc<AtomicBool>, Option<String>)>>,
    /// 使うマイク（None なら Windows の既定）
    mic_device: Option<String>,
    /// メニューで選んだことの保存先
    state: crate::state::State,
    mic: bar::MicState,
    mic_stop: Option<Arc<AtomicBool>>,
    /// 読み上げを止める（マイクを押したとき）
    interrupt: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 聞き取った文をそのまま送る
    auto_send: bool,
    /// 自分から話す: 設定で使える（観察のスレッドがある）か
    proactive_available: bool,
    /// 自分から話す: トレイで入れているか
    proactive_on: bool,
    /// この時刻まで黙る
    snooze_until: Option<Instant>,
    /// 会話中などで言えなかったこと（受け取った時刻と一緒に。いちばん新しいものだけ）
    /// 待たせている自分から話すこと（届いた時刻, 出来事, トレイの「いま、ひとこと話して」で頼まれたか）
    proactive_pending: Option<(Instant, Event, bool)>,
    /// AI に頼んでいる自分から話すこと（頼んだ時刻, 出来事, トレイで頼まれたか）。届かなければ決まり文句で言う
    timer_asked: Option<(Instant, Event, bool)>,
    /// 続けて AI に断られた・つながらなかった回数（2 回続いたら 1 度だけ知らせる）
    ai_fails: u32,
    /// 通知の読み上げ: 設定・入れているか（設定かトレイ）・見張りのスレッドを止める合図（入れている間だけある）
    notify_cfg: NotifyConfig,
    notify_on: bool,
    notify_stop: Option<Arc<AtomicBool>>,
    /// Steam のフレンド: 設定で使える（見張りのスレッドがある）か・トレイで入れているか
    steam_available: bool,
    steam_on: bool,
    /// 天気のために Windows の位置情報を使う（トレイ）。切り替えたら位置のスレッドを起こす
    location_on: Arc<AtomicBool>,
    location_wake: Sender<()>,
    /// AI サーバーとの 2 本目の接続のスレッドへ（反応の依頼・記録と辞書の同期）
    worker: Sender<react_worker::Job>,
    /// 作り置きを止める合図（クリック・通知・雑談を頼むときに立てる）
    urgent: Arc<AtomicBool>,
    /// 反応を AI に頼む（設定の [react] enabled）
    react_enabled: bool,
    react_notices: bool,
    react_chatter: bool,
    react_max_age: Duration,
    /// 鳴っている曲・動画の名前を送ってコメントしてもらう（トレイ。既定はオフ）
    media_titles: bool,
    /// 直前の `/memory` の一覧の id（`/memory forget 番号` のため）
    memory_ids: Vec<String>,
    media_every: Duration,
    /// 最後に曲・動画へのコメントを頼んだ時刻
    media_asked: Option<Instant>,
    /// 会話中などで言えなかった反応（いちばん新しいものだけ）
    react_pending: Option<(ReactWhat, Instant, Vec<Line>, bool)>,
    /// 立ち絵のクリックで雑談を頼んで、返事を待っている
    click_pending: bool,
    /// 直近 2 分のクリックの時刻（何度もつつかれたら返事を変えてもらう）
    clicks: VecDeque<Instant>,
    /// 会話中などで読めなかった通知
    notice_pending: Vec<(Instant, Notice)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    // 窓の操作の途中で呼び戻されたとき（もう借りている）は、何もしない
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

/// 会話窓のメニューから（会話窓は App を借りずに、こちらへ投げる）
pub(crate) fn post_menu(id: usize) {
    if let Some(h) = APP.with(|a| a.borrow().as_ref().map(|a| a.hwnd)) {
        // SAFETY: 自分の窓へ後で処理する知らせを送る。
        unsafe { PostMessageW(h, WM_APP_MENU, id, 0) };
    }
}

pub struct Options {
    /// Windows の起動時に起動された（会話窓は開かない）
    pub autostart: bool,
    /// 起動のときに指定した設定ファイル（`--config`）
    pub config: Option<std::path::PathBuf>,
}

/// 常駐版の本体。終了するまで戻らない。
/// 設定の [voice.readings]（この PC だけの手書きの表）。`/yomi` の一覧に出す
static LOCAL_READINGS: std::sync::OnceLock<std::collections::BTreeMap<String, String>> =
    std::sync::OnceLock::new();

pub fn run(mut cfg: Config, opts: Options) -> i32 {
    let _ = LOCAL_READINGS.set(cfg.voice.readings.clone());
    // SAFETY: Win32 の初期化と窓作り。文字列は呼び出しの間生きている。
    unsafe {
        // 2 重起動しない。すでに動いていれば、そちらの会話窓を開いて終わる。
        let mutex_name = wide("Local\\DesktopAiAvatar-SingleInstance");
        let _mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let other = FindWindowW(wide(APP_CLASS).as_ptr(), std::ptr::null());
            if !other.is_null() {
                // wParam=1: 「いつもの話しかけ方」を前に出す（入力欄、または会話窓）
                PostMessageW(other, WM_APP_OPEN_CHAT, 1, 0);
            }
            return 0;
        }
        // キャラクターのパックを読む（顔ぶれ・モード・聞き取りの呼び名が決まる）
        let pack_warnings = crate::pack::init(&mut cfg);
        let looks_new = crate::settings::looks_new(&cfg);
        let _ = CONFIG_FILE.set(opts.config.clone());
        // 窓を作る前に（アバターの窓も含めて）高 DPI 対応にする
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let use_bar = cfg.input_style != "window";
        if use_bar {
            // アバターを初めて置くとき、下に入力欄の分を空けておく
            let dpi = GetDpiForSystem().max(96) as i32;
            cfg.avatar.bottom_reserve = (bar::HEIGHT_96 + 2 * bar::GAP_96) * dpi / 96;
        }

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(APP_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(app_proc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // 見えない窓（メッセージの受け口）。HWND_MESSAGE にするとタスクトレイの再作成の知らせが来ないので、普通の窓を出さずに使う。
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("desktop-ai-avatar").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return 1;
        }
        ui_bridge::set_target(hwnd);
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());

        // 部品を用意（アバターは別スレッドで窓を出す）
        let mode = cfg.mode.clone();
        let stt_cfg = cfg.stt.clone();
        let stt_tmp = cfg.voice.tmp_dir();
        let state = crate::state::load();
        // 初めての起動で、まだ何も用意していないようなら、設定の画面を開く（1 度だけ）
        let first_setup = looks_new && !state.setup_shown && !opts.autostart;
        let mic_device = state.effective_mic(cfg.stt.device.as_deref());
        let pro_cfg = cfg.proactive.clone();
        let proactive_on = state.proactive.unwrap_or(true);
        let notify_cfg = cfg.notify.clone();
        // 通知の読み上げも、タスクトレイで選んだものが優先
        let notify_on = state.notify.unwrap_or(notify_cfg.enabled);
        let steam_cfg = cfg.steam.clone();
        let steam_on = state.steam.unwrap_or(true);
        let location_cfg = cfg.location.clone();
        crate::steam::store::enable(cfg.steam.enabled);
        // 強制終了などで残った録音を消す
        crate::stt::remove_leftovers(&stt_tmp);
        let location_on = state.location_windows.unwrap_or(location_cfg.windows);
        let media_titles = state.media_titles.unwrap_or(cfg.react.media_titles);
        let react_cfg = cfg.react.clone();
        let reactor_cfg = cfg.clone();
        // 「常に前面に表示」はタスクトレイ・立ち絵の右クリックで選んだものが優先
        cfg.avatar.topmost = state.avatar_topmost.unwrap_or(cfg.avatar.topmost);
        let topmost = cfg.avatar.topmost;
        // 立ち絵を置く隅も、タスクトレイで選んだものが優先
        if let Some(c) = state.avatar_corner.as_deref().and_then(Corner::parse) {
            cfg.avatar.corner = c.as_str().into();
        }
        // 立ち絵の大きさも、選んだ人の分は選んだものが優先
        cfg.avatar.sizes.extend(state.avatar_sizes.clone());
        // 読み上げの音量も、タスクトレイで選んだものが優先
        if let Some(v) = state.voice_volume {
            cfg.voice.volume = v;
        }
        // 歩き回るかも、タスクトレイ・立ち絵の右クリックで選んだものが優先
        cfg.avatar.walk.enabled = state.avatar_walk.unwrap_or(cfg.avatar.walk.enabled);
        let (session, build_warnings) = session::build(cfg);
        let mut warnings = pack_warnings;
        if let Some(r) = location_cfg.region.as_deref()
            && crate::location::prefecture(r).is_none()
        {
            warnings.push(format!(
                "[位置] [location] region の「{r}」が分かりません（「大阪府」のように都道府県名で書きます）"
            ));
        }
        warnings.extend(build_warnings);
        let interrupt = session.voice().map(|v| v.interrupt_handle());
        let avatar = session.avatar().cloned();
        let small = avatar.as_ref().and_then(|a| a.icon_image(32));
        let big = avatar.as_ref().and_then(|a| a.icon_image(64));
        let icons = (
            icon::from_premultiplied(small.as_deref(), 32),
            icon::from_premultiplied(big.as_deref(), 64),
        );
        let volume = session.voice().map(|v| v.volume_handle());
        let muted = session.voice().map(|v| {
            let v = v.mute_handle();
            Arc::new(move |set: Option<bool>| {
                if let Some(on) = set {
                    v.store(on, std::sync::atomic::Ordering::SeqCst);
                }
                v.load(std::sync::atomic::Ordering::SeqCst)
            }) as Arc<dyn Fn(Option<bool>) -> bool + Send + Sync>
        });

        let queue: Arc<Mutex<VecDeque<Msg>>> = Arc::default();
        let (tx, rx) = mpsc::channel::<Cmd>();
        let q = Arc::clone(&queue);
        std::thread::Builder::new()
            .name("session".into())
            .spawn(move || session_loop(session, rx, q))
            .expect("session thread");

        // 通知の読み上げ（見張りのスレッド）
        let notify_stop = notify_on.then(|| start_notify(&notify_cfg, &queue));

        // AI サーバーとの 2 本目の接続のスレッド（反応の依頼と、記録・読み方の辞書の同期。同期のためいつも動かす）
        let urgent = Arc::new(AtomicBool::new(false));
        let worker = {
            let (wtx, wrx) = mpsc::channel::<react_worker::Job>();
            let q = Arc::clone(&queue);
            let u = Arc::clone(&urgent);
            let max_age = Duration::from_secs(react_cfg.max_age_secs);
            std::thread::Builder::new()
                .name("react".into())
                .spawn(move || react_worker::run(reactor_cfg, max_age, wrx, q, u))
                .expect("react thread");
            wtx
        };

        // Steam のフレンドが遊び始めたら（見張りのスレッド）
        let steam_available = steam_cfg.enabled;
        if steam_available {
            let q = Arc::clone(&queue);
            std::thread::Builder::new()
                .name("steam".into())
                .spawn(move || steam_loop(steam_cfg, q))
                .expect("steam thread");
        }

        // 天気の話題のための位置（設定の地域はすぐ、Windows の位置情報は位置のスレッドで）
        crate::location::set(crate::location::configured(&location_cfg));
        let location_on = Arc::new(AtomicBool::new(location_on));
        let location_wake = {
            let (ltx, lrx) = mpsc::channel::<()>();
            let on = Arc::clone(&location_on);
            let q = Arc::clone(&queue);
            let w = worker.clone();
            std::thread::Builder::new()
                .name("location".into())
                .spawn(move || location_loop(location_cfg, on, lrx, q, w))
                .expect("location thread");
            ltx
        };

        // 自分から話す（観察のスレッド）
        // （オフでも動かす: PC が使われていること・遊んだゲームを記録に送るため。話すことは決めない）
        let proactive_available = pro_cfg.enabled;
        {
            let q = Arc::clone(&queue);
            let w = worker.clone();
            let autostart = opts.autostart;
            std::thread::Builder::new()
                .name("proactive".into())
                .spawn(move || proactive_loop(pro_cfg, autostart, q, w))
                .expect("proactive thread");
        }

        // 聞き取り（使えるときだけ。マイクのボタンも出す）
        let auto_send = stt_cfg.auto_send;
        let hotkey_text = stt_cfg.hotkey.clone();
        let stt_tx = match crate::stt::check(&stt_cfg) {
            Ok(()) if use_bar => {
                let (stx, srx) = mpsc::channel::<(Arc<AtomicBool>, Option<String>)>();
                let q = Arc::clone(&queue);
                std::thread::Builder::new()
                    .name("stt".into())
                    .spawn(move || stt_loop(stt_cfg, stt_tmp, srx, q))
                    .expect("stt thread");
                Some(stx)
            }
            Ok(()) => None,
            Err(e) => {
                if stt_cfg.enabled {
                    warnings.push(format!("[聞き取り] マイクは使えません: {e}"));
                }
                None
            }
        };

        // 押して話すホットキー（どのアプリを使っていても）。Windows 標準の RegisterHotKey だけを使う
        if stt_tx.is_some() {
            match crate::hotkey::parse(&hotkey_text) {
                Ok(None) => {}
                Ok(Some(hk)) => {
                    if RegisterHotKey(hwnd, HOTKEY_TALK, hk.mods | MOD_NOREPEAT, hk.vk) == 0 {
                        warnings.push(format!(
                            "[聞き取り] ホットキー「{hotkey_text}」を登録できませんでした（ほかのアプリが使っている可能性があります。設定の stt.hotkey で変えられます）"
                        ));
                    }
                }
                Err(e) => warnings.push(format!("[聞き取り] {e}")),
            }
        }

        let mut log = Vec::new();
        // 起動時の注意は会話の履歴に残し、初めの 1 件を吹き出しでも見せる
        let first_warning = warnings.first().map(|w| match warnings.len() {
            1 => w.clone(),
            n => format!("{w}（ほか {} 件は会話の履歴に）", n - 1),
        });
        for w in warnings {
            log.push(Entry::Info(w));
        }
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd,
                icons,
                tx: tx.clone(),
                queue,
                log,
                mode,
                status: "（起動しました）".into(),
                busy: None,
                avatar,
                muted,
                volume,
                taskbar_created,
                tray_added: false,
                use_bar,
                mic: bar::MicState::Idle,
                mic_stop: None,
                interrupt,
                auto_send,
                stt_tx: stt_tx.clone(),
                mic_device,
                state,
                proactive_available,
                proactive_on,
                snooze_until: None,
                proactive_pending: None,
                timer_asked: None,
                ai_fails: 0,
                notify_cfg,
                notify_on,
                notify_stop,
                steam_available,
                steam_on,
                location_on,
                location_wake,
                worker,
                urgent,
                react_enabled: react_cfg.enabled,
                react_notices: react_cfg.notices,
                react_chatter: react_cfg.chatter,
                react_max_age: Duration::from_secs(react_cfg.max_age_secs),
                media_titles,
                memory_ids: Vec::new(),
                media_every: Duration::from_secs_f64(react_cfg.media_minutes.max(1.0) * 60.0),
                media_asked: None,
                react_pending: None,
                click_pending: false,
                clicks: VecDeque::new(),
                notice_pending: Vec::new(),
            })
        });
        tray_add();
        let _ = tx.send(Cmd::Connect);
        if use_bar {
            bar::create(stt_tx.is_some());
            bar::set_topmost(topmost);
            bar::place(with_app(|a| a.avatar.as_ref().and_then(AvatarHandle::placement)).flatten());
            // 歩き回っている間は入力欄を出さない（呼ばれたときだけ）
            if with_app(|a| a.avatar.as_ref().is_none_or(AvatarHandle::bar_wanted)).unwrap_or(true)
            {
                bar::show(!opts.autostart);
            }
        } else if !opts.autostart {
            open_chat();
        }
        if let Some(w) = first_warning {
            show_notice(&w, !opts.autostart);
        }

        if first_setup {
            with_app(|a| a.state.setup_shown = true);
            let _ = save_choices(None, None);
            open_setup();
        }

        let mut msg: MSG = Default::default();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if setup::handle_key(&msg) {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        tray_remove();
        if RESTART.load(Ordering::SeqCst) {
            start_again(opts.config.as_deref());
        }
        0
    }
}

/// 会話スレッド。依頼を 1 つずつ処理し、起きたことを UI に知らせる。
fn session_loop(mut s: Session, rx: mpsc::Receiver<Cmd>, queue: Arc<Mutex<VecDeque<Msg>>>) {
    let push = |m: Msg| {
        queue.lock().unwrap().push_back(m);
        ui_bridge::post(WM_APP_NOTES);
    };
    let mut out = |n: Note| push(Msg::Note(n));
    for cmd in rx {
        let r = match cmd {
            Cmd::Speak(lines) => {
                // 会話の依頼ではないので Finished は返さない（返すと、その間に始まった会話の busy を消してしまう）
                s.speak_lines(&lines);
                continue;
            }
            Cmd::Connect => s.ensure_conn(&mut out),
            Cmd::Ask { text, deep } => s.ask(&text, deep, &mut out),
            Cmd::New => {
                s.new_conversation();
                Ok(())
            }
            Cmd::Mode(m) => {
                s.set_mode(&m, &mut out);
                Ok(())
            }
            Cmd::Memory => s.show_memory(&mut out),
        };
        if let Err(e) = r {
            out(Note::Error(e));
        }
        push(Msg::Finished);
    }
}

/// 観察のスレッド。5 秒ごとに時刻・操作・前面のゲームを見て、言うことがあれば UI に知らせる。
/// あわせて、PC が使われていること（presence）と遊んだゲーム（user_played）、操作していた時間（active）を記録に送る。
/// サーバーが friends に対応していれば、起動のあいさつ（サインイン後・4 時間ぶり）も頼む。
fn proactive_loop(
    cfg: ProactiveConfig,
    autostart: bool,
    queue: Arc<Mutex<VecDeque<Msg>>>,
    worker: Sender<react_worker::Job>,
) {
    let start = Instant::now();
    let seed = std::hash::BuildHasher::hash_one(
        &std::collections::hash_map::RandomState::new(),
        std::process::id(),
    );
    let speak = cfg.enabled;
    let mut planner = Planner::new(cfg.clone(), 0, seed);
    let mut finder = probe::GameFinder::new(cfg);
    let mut play = react_worker::PlayTracker::new();
    let mut last_game: Option<String> = None;
    let mut rhythm = crate::rhythm::Rhythm::load(crate::sync::local_offset_mins());
    // 起動のあいさつを頼んだ時刻（すぐあとの「おかえり」と重ねない）
    let mut greeted_at: Option<Instant> = None;
    // サインインして起動したときのあいさつは、サーバーの対応（features）が分かってから決める
    let mut launch_pending = true;
    // 前面でゲームを遊んでいるか（変わったらアバターに知らせる）
    let mut gaming = false;
    // 鳴っている曲・動画（手元の反応と、選んだときだけのコメント）
    let mut media = crate::media::Watcher::new();
    let mut tracker = crate::media::Tracker::default();
    loop {
        std::thread::sleep(PROACTIVE_TICK);
        let o = Obs {
            t: start.elapsed().as_secs(),
            clock: probe::clock(),
            idle_secs: probe::idle_secs(),
            game: finder.foreground_game(),
        };
        if o.game.is_some() != gaming {
            gaming = o.game.is_some();
            queue.lock().unwrap().push_back(Msg::Gaming(gaming));
            ui_bridge::post(WM_APP_NOTES);
        }
        if let Some(c) = tracker.update(media.now().as_ref(), Instant::now()) {
            queue.lock().unwrap().push_back(Msg::Media(c));
            ui_bridge::post(WM_APP_NOTES);
        }
        // 操作していた時間と起動のあいさつ（friends のあるサーバーだけ）
        if react_worker::friends_supported() == Some(true) {
            let now = crate::sync::unix_secs();
            let mut outs = Vec::new();
            if launch_pending {
                launch_pending = false;
                // サーバーにつながるのが遅れたら、もう「起動したとき」ではない
                let fresh = start.elapsed() < Duration::from_secs(600);
                outs.extend(rhythm.launch(now, autostart && fresh));
            }
            let gaming = o.game.is_some();
            let last_input = if gaming {
                now
            } else {
                now - o.idle_secs as i64
            };
            outs.extend(rhythm.tick(now, gaming || o.idle_secs < 60, last_input));
            for out in outs {
                match out {
                    crate::rhythm::Out::Active { start, minutes } => {
                        let _ = worker.send(react_worker::Job::History(crate::sync::active(
                            start, minutes,
                        )));
                    }
                    crate::rhythm::Out::Greet { away_mins } if speak => {
                        crate::eventlog::log("[自分から] 起動のあいさつ");
                        greeted_at = Some(Instant::now());
                        queue
                            .lock()
                            .unwrap()
                            .push_back(Msg::Proactive(Event::Start { away_mins }));
                        ui_bridge::post(WM_APP_NOTES);
                    }
                    crate::rhythm::Out::Greet { .. } => {}
                }
            }
        }
        // 遊び始めたゲームの名前が英字なら、読みを推定してもらう
        let game = o.game.as_ref().map(|g| g.name.clone());
        if game.is_some() && game != last_game {
            let name = game.clone().unwrap_or_default();
            if crate::sync::estimable(&name) {
                let _ = worker.send(react_worker::Job::Words(vec![crate::protocol::Word {
                    text: name.trim().to_string(),
                    hint: "game",
                }]));
            }
        }
        if game.is_some() {
            last_game = game;
        }
        if o.idle_secs < 60 {
            // 5 分に 1 回まで（数えるのは react のスレッド）
            let _ = worker.send(react_worker::Job::Presence);
        }
        if let Some((game, mins)) =
            play.step(o.game.as_ref().map(|g| g.name.as_str()), Instant::now())
        {
            crate::eventlog::log(&format!("[同期] ゲームを {mins} 分遊んだ記録"));
            let _ = worker.send(react_worker::Job::History(crate::sync::user_played(
                &game, mins,
            )));
        }
        if !speak {
            continue;
        }
        if let Some(ev) = planner.step(&o) {
            // 起動のあいさつをしたばかりなら「おかえり」は言わない
            if matches!(ev, Event::WelcomeBack { .. })
                && greeted_at.is_some_and(|t| t.elapsed() < Duration::from_secs(300))
            {
                continue;
            }
            queue.lock().unwrap().push_back(Msg::Proactive(ev));
            ui_bridge::post(WM_APP_NOTES);
        }
    }
}

/// 自分から話すことが届いた。`asked` はトレイの「いま、ひとこと話して」（だまっている間でも言う）。
fn on_proactive(ev: Event, received: Instant, asked: bool) {
    let Some((on, snoozed, busy, mic, mode, silent)) = with_app(|a| {
        (
            a.proactive_on,
            a.snooze_until.is_some_and(|t| Instant::now() < t),
            a.busy.is_some(),
            a.mic != bar::MicState::Idle,
            a.mode.clone(),
            // 消音中で、アバターも出ていなければ、誰にも届かない
            a.muted.as_ref().is_none_or(|m| m(None))
                && a.avatar.as_ref().is_none_or(|v| !v.is_visible()),
        )
    }) else {
        return;
    };
    if !on || (snoozed && !asked) || silent || received.elapsed() > PROACTIVE_HOLD {
        return;
    }
    if busy || mic {
        // 会話中・聞き取り中は割り込まない。終わったら言う（遅れすぎたら捨てる）
        with_app(|a| a.proactive_pending = Some((received, ev, asked)));
        return;
    }
    // 遊びすぎの休憩のすすめは、歩き回っていれば画面の真ん中へ出てきて言う（AI に頼んだときは、返事を待つ間に出てくる）
    if matches!(ev, Event::GameLong { .. }) {
        with_app(|a| {
            if let Some(v) = &a.avatar {
                v.come_forward(COME_FORWARD);
            }
        });
    }
    // 雑談は AI に長めの掛け合いを頼む（使えなければ決まり文句）
    // 起動のあいさつも AI に
    if matches!(ev, Event::Chatter | Event::Start { .. }) {
        if !request_timer(&ev, asked) {
            say_fallback(&ev, &mode, asked);
        }
        return;
    }
    let script = lines::render(crate::pack::cast(), &ev, &mode, new_seed());
    // パックに決まり文句が無ければ AI に頼む（使えなければ標準の短い言い方で）
    if script.is_empty() {
        if request_timer(&ev, asked) {
            crate::eventlog::log("[自分から] 決まり文句が無いので AI に頼む");
        } else {
            say_fallback(&ev, &mode, asked);
        }
        return;
    }
    speak_script(script);
}

/// AI に頼めなかった・届かなかったときに、手元の決まり文句で言う。
/// 言える文が無ければ黙る（トレイで頼まれたときは、届かなかったことを見せる）。
fn say_fallback(ev: &Event, mode: &str, asked: bool) {
    let script = lines::fallback(crate::pack::cast(), ev, mode, new_seed());
    if script.is_empty() && asked {
        show_status("AI から返事が届きませんでした…");
    }
    speak_script(script);
}

/// 自分から話す出来事を、AI に頼む react の event にする（決まり文句の無いパック用）
fn proactive_event(ev: &Event) -> serde_json::Value {
    let c = probe::clock();
    let time = format!("{}:{:02}", c.hour, c.minute);
    match ev {
        Event::TimeSignal { hour } => {
            serde_json::json!({"kind": "time_signal", "hour": hour, "time": time})
        }
        Event::WelcomeBack { away_mins } => {
            serde_json::json!({"kind": "welcome_back", "away_minutes": away_mins, "time": time})
        }
        Event::GameStarted { name } => {
            serde_json::json!({"kind": "game_started", "game": name, "time": time})
        }
        Event::GameLong { name, mins } => {
            serde_json::json!({"kind": "game_long", "game": name, "minutes": mins, "time": time})
        }
        Event::Chatter => crate::react::chatter_event("timer", &time, None),
        Event::Start { away_mins } => {
            let mut ev = crate::react::chatter_event("start", &time, None);
            if let Some(m) = away_mins {
                ev["away"] = serde_json::json!((*m).min(10_080));
            }
            ev
        }
    }
}

/// キャラが自分から言うことを、会話の履歴に残して読み上げる。
fn speak_script(script: Vec<Line>) {
    for l in &script {
        ask_line_readings(&l.text);
    }
    speak_unlearned(script);
}

/// `speak_script` と同じ。ただし、読み方の推定のためにセリフの英単語を AI に送らない。
fn speak_unlearned(script: Vec<Line>) {
    if script.is_empty() {
        return;
    }
    for l in &script {
        push_entry(Entry::Sister {
            name: crate::pack::cast().full_name(&l.speaker).to_string(),
            speaker: l.speaker.clone(),
            text: l.text.clone(),
            emotion: l.emotion.clone(),
        });
    }
    send_cmd(Cmd::Speak(script));
}

/// セリフの英単語・略語（「NAS」など）で辞書に無いものを、手が空いたときに推定してもらう（次から正しく読む）。
fn ask_line_readings(text: &str) {
    let words = crate::sync::line_words(text);
    if words.is_empty() {
        return;
    }
    with_app(|a| send_words(&a.worker, words));
}

/// 通知の読み上げのセリフの英単語。通知の中身を AI に送ってよい設定のときだけ頼む。
/// 数字の混じる語は、確認コードやパスワードかもしれないので送らない。
fn ask_notice_readings(script: &[Line]) {
    with_app(|a| {
        if !(a.react_enabled && a.react_notices) {
            return;
        }
        for l in script {
            let mut words = crate::sync::line_words(&l.text);
            words.retain(|w| !w.text.chars().any(|c| c.is_ascii_digit()));
            if !words.is_empty() {
                send_words(&a.worker, words);
            }
        }
    });
}

/// 読みの推定を頼む。読み上げがこの答えを少し待てるよう、送る前に「推定待ち」に入れる
/// （頼まない語は係が外す）。
fn send_words(worker: &mpsc::Sender<react_worker::Job>, words: Vec<crate::protocol::Word>) {
    for w in &words {
        crate::sync::set_pending(&w.text, true);
    }
    if worker
        .send(react_worker::Job::Words(words.clone()))
        .is_err()
    {
        for w in &words {
            crate::sync::set_pending(&w.text, false);
        }
    }
}

// ── AI サーバーへの反応の依頼（react）──

/// 何への反応か
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReactWhat {
    /// 通知・フレンドのゲームを読み上げたあとのコメント
    Notice,
    /// 立ち絵のクリック
    Click,
    /// 時々のひとこと・トレイの「いま、ひとこと話して」
    Timer,
    /// 鳴っている曲・動画へのコメント
    Media,
}

/// 時々の雑談（決まり文句の無いパックの「自分から話す」も）を頼む（react が使えなければ false）。
/// `react.chatter` がオフなら、時々の雑談だけは頼まない（トレイで頼まれたときは頼む）。
fn request_timer(ev: &Event, asked: bool) -> bool {
    let event = proactive_event(ev);
    with_app(|a| {
        let chatter = matches!(ev, Event::Chatter);
        if !a.react_enabled || (chatter && !a.react_chatter && !asked) {
            return false;
        }
        let at = Instant::now();
        a.urgent.store(true, Ordering::SeqCst);
        let sent = a
            .worker
            .send(react_worker::Job::Timer {
                at,
                mode: a.mode.clone(),
                event,
            })
            .is_ok();
        if sent {
            a.timer_asked = Some((at, ev.clone(), asked));
        }
        sent
    })
    .unwrap_or(false)
}

/// 立ち絵のクリックの雑談を頼む（クリックは設定の chatter に関係なく、いつも AI。react がオフなら false）。
fn request_click() -> bool {
    with_app(|a| {
        if !a.react_enabled {
            return false;
        }
        let now = Instant::now();
        a.clicks
            .retain(|t| now.duration_since(*t) < Duration::from_secs(120));
        a.clicks.push_back(now);
        a.urgent.store(true, Ordering::SeqCst);
        a.worker
            .send(react_worker::Job::Click {
                at: now,
                mode: a.mode.clone(),
                clicks: a.clicks.len() as u32,
            })
            .is_ok()
    })
    .unwrap_or(false)
}

/// 読み上げた通知へのコメントを頼む（react のスレッドが少し待ってまとめる）。
fn request_notice_comment(n: &Notice) -> bool {
    with_app(|a| {
        if !(a.react_enabled && a.react_notices) {
            return false;
        }
        a.urgent.store(true, Ordering::SeqCst);
        a.worker
            .send(react_worker::Job::Notice {
                at: Instant::now(),
                mode: a.mode.clone(),
                notice: n.clone(),
            })
            .is_ok()
    })
    .unwrap_or(false)
}

/// 届いた通知・フレンドのゲームを、出来事の記録に送る（トレイで読み上げをオフにしているものは送らない。本文は送らない）。
fn record_notices(got: &[(Instant, Notice)]) {
    with_app(|a| {
        for (_, n) in got {
            let on = if matches!(n.kind, Kind::Playing { .. }) {
                a.steam_on
            } else {
                a.notify_on
            };
            let no_game = matches!(&n.kind, Kind::Playing { game, .. } if game.trim().is_empty());
            if on && !no_game {
                let _ = a
                    .worker
                    .send(react_worker::Job::History(crate::sync::history_of(n)));
            }
            // 英字の名前・ゲーム名は、読みを AI に推定してもらう（辞書にあるものは除く。2 回目からは正しく読む）。
            // 通知の中身を AI に送ってよい設定のときだけ
            if on && a.react_enabled && a.react_notices {
                let words = crate::sync::words_of(n);
                if !words.is_empty() {
                    send_words(&a.worker, words);
                }
            }
        }
    });
}

fn new_seed() -> u64 {
    std::hash::BuildHasher::hash_one(
        &std::collections::hash_map::RandomState::new(),
        Instant::now(),
    )
}

/// 立ち絵がクリックされた → AI に雑談の台本を頼む（手元の決まり文句では返さない。待つ間は「考え中…」）。
fn on_avatar_click() {
    let Some((busy, mic, waiting)) = with_app(|a| {
        (
            a.busy.is_some(),
            a.mic != bar::MicState::Idle,
            a.click_pending,
        )
    }) else {
        return;
    };
    if busy || mic || waiting {
        return;
    }
    // クリックはいつも AI に台本を書かせる（手元の決まり文句は使わない）。届くまでは考え中の顔だけ
    if request_click() {
        crate::eventlog::log("[雑談] 立ち絵のクリック → AI に雑談を頼む");
        with_app(|a| {
            a.click_pending = true;
            if let Some(v) = &a.avatar {
                v.set_thinking(true);
                v.set_bubble(None, "考え中…", None);
            }
        });
    } else {
        crate::eventlog::log("[雑談] 立ち絵のクリック → AI の反応が設定でオフ");
        show_status("AI の雑談は設定（[react]）でオフになっています");
    }
}

/// 頼まれたことがうまくいかなかったのを、吹き出しですぐ見せる
fn show_status(why: &str) {
    with_app(|a| {
        if let Some(v) = &a.avatar {
            v.set_bubble(None, why, Some(Duration::from_secs(6)));
        }
    });
}

/// AI サーバーから反応が届いた。
fn on_react(
    what: ReactWhat,
    at: Instant,
    result: Result<Vec<Line>, String>,
    unsupported: bool,
    skipped: bool,
) {
    if what == ReactWhat::Click {
        with_app(|a| {
            a.click_pending = false;
            if let Some(v) = &a.avatar {
                v.set_thinking(false);
                if skipped {
                    v.clear_bubble();
                }
            }
        });
    }
    // 頼んだ出来事（届かなければ、それを手元の決まり文句で言う）と、トレイで頼まれたか
    let timer = with_app(|a| {
        a.timer_asked
            .take_if(|t| what == ReactWhat::Timer && t.0 == at)
    })
    .flatten();
    let asked = timer.as_ref().is_some_and(|t| t.2);
    let label = match what {
        ReactWhat::Notice => "通知へのコメント",
        ReactWhat::Click => "クリックの雑談",
        ReactWhat::Timer => "雑談",
        ReactWhat::Media => "曲・動画へのコメント",
    };
    if skipped {
        // ほかの PC が先に反応した・この PC は今使われていない・古くなって取り消した → 黙る
        if let Err(e) = &result {
            crate::eventlog::log(&format!("[反応] {label}: {e}"));
        }
        return;
    }
    let fails = with_app(|a| {
        a.ai_fails = match &result {
            Err(_) if !unsupported => a.ai_fails + 1,
            _ => 0,
        };
        a.ai_fails
    })
    .unwrap_or(0);
    if fails == 2
        && let Err(e) = &result
    {
        tell(Entry::Error(format!(
            "AI から返事が来ません。つながるまで、自分から話すときは短い決まり文句だけになります: {e}"
        )));
    }
    match result {
        Ok(lines) if !lines.is_empty() => {
            crate::eventlog::log(&format!(
                "[反応] {label}: {} 発言（{:.0} 秒）",
                lines.len(),
                at.elapsed().as_secs_f32()
            ));
            speak_react(what, at, lines, asked || what == ReactWhat::Click);
        }
        Ok(_) => {
            crate::eventlog::log(&format!("[反応] {label}: 空の返事"));
            match (what, timer) {
                (ReactWhat::Click, _) => show_status("AI から返事が届きませんでした…"),
                (_, Some((_, ev, asked))) => react_fallback(&ev, at, asked),
                _ => {}
            }
        }
        Err(e) => {
            crate::eventlog::log(&format!(
                "[反応] {label}: 失敗 {}",
                crate::eventlog::brief(&e)
            ));
            if unsupported {
                // サーバーが対応するまでは、通知へのコメントは頼まない（雑談は毎回決まり文句に戻る）
                with_app(|a| a.react_notices = false);
            }
            match (what, timer) {
                (ReactWhat::Click, _) if unsupported => {
                    show_status("サーバーがまだ AI の雑談（react）に対応していません")
                }
                (ReactWhat::Click, _) => show_status("AI から返事が届きませんでした…"),
                // 自分から話すことは、AI が使えなければ決まり文句で
                (_, Some((_, ev, asked))) if !e.contains("取り消しました") => {
                    react_fallback(&ev, at, asked)
                }
                _ => {}
            }
        }
    }
}

/// AI に頼んだ自分から話すことが届かなかった → 手元の決まり文句を、届いた返事と同じ決まり（会話中は待つ・古ければ捨てる）で言う。
fn react_fallback(ev: &Event, at: Instant, asked: bool) {
    let mode = with_app(|a| a.mode.clone()).unwrap_or_default();
    let script = lines::fallback(crate::pack::cast(), ev, &mode, new_seed());
    if script.is_empty() {
        if asked {
            show_status("AI から返事が届きませんでした…");
        }
        return;
    }
    speak_react(ReactWhat::Timer, at, script, asked);
}

/// 届いた反応を言う。会話中なら終わってから（古すぎたら捨てる）。`asked` は利用者が頼んだもの（だまっている間でも言う）。
fn speak_react(what: ReactWhat, at: Instant, lines: Vec<Line>, asked: bool) {
    let Some((snoozed, busy, mic, silent, max_age)) = with_app(|a| {
        (
            a.snooze_until.is_some_and(|t| Instant::now() < t),
            a.busy.is_some(),
            a.mic != bar::MicState::Idle,
            a.muted.as_ref().is_none_or(|m| m(None))
                && a.avatar.as_ref().is_none_or(|v| !v.is_visible()),
            a.react_max_age,
        )
    }) else {
        return;
    };
    if (snoozed && !asked) || silent || at.elapsed() > max_age {
        // クリックの「考え中…」を出したままにしない
        if what == ReactWhat::Click {
            with_app(|a| a.avatar.as_ref().map(AvatarHandle::clear_bubble));
        }
        return;
    }
    if busy || mic {
        with_app(|a| a.react_pending = Some((what, at, lines, asked)));
        return;
    }
    speak_script(lines);
}

/// 会話・聞き取りが終わったら、待たせていたことを言う（通知が先）。
fn flush_proactive() {
    let held: Vec<(Instant, Notice)> =
        with_app(|a| std::mem::take(&mut a.notice_pending)).unwrap_or_default();
    if !held.is_empty() {
        on_notices(held);
    }
    if let Some((t, ev, asked)) = with_app(|a| a.proactive_pending.take()).flatten() {
        on_proactive(ev, t, asked);
    }
    if let Some((what, at, lines, asked)) = with_app(|a| a.react_pending.take()).flatten() {
        speak_react(what, at, lines, asked);
    }
}

/// 通知の見張りを始める。返す合図を立てると止まる（止めたあとは通知データベースを読まない）。
fn start_notify(cfg: &NotifyConfig, queue: &Arc<Mutex<VecDeque<Msg>>>) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let (cfg, queue, s) = (cfg.clone(), Arc::clone(queue), Arc::clone(&stop));
    std::thread::Builder::new()
        .name("notify".into())
        .spawn(move || notify_loop(cfg, queue, &s))
        .expect("notify thread");
    stop
}

/// 通知の見張りのスレッド。2 秒ごとに通知データベースを見て、読み上げるアプリの新しい通知を UI に知らせる。
fn notify_loop(cfg: NotifyConfig, queue: Arc<Mutex<VecDeque<Msg>>>, stop: &AtomicBool) {
    let push = |m: Msg| {
        queue.lock().unwrap().push_back(m);
        ui_bridge::post(WM_APP_NOTES);
    };
    let mut told = false;
    let mut w = loop {
        match wpn::Watcher::open(cfg.clone()) {
            Ok(w) => break w,
            Err(e) => {
                // 知らせるのは 1 回。あとから読めるようになることがあるので、ときどき試す
                if !told {
                    crate::eventlog::log(&format!("[通知] 見張りなし: {e}"));
                    push(Msg::Tell(format!(
                        "[通知] 通知をまだ読めません（ときどき試します）: {e}"
                    )));
                }
                told = true;
                std::thread::sleep(WATCH_RETRY);
                if stop.load(Ordering::SeqCst) {
                    return;
                }
            }
        }
    };
    if told {
        crate::eventlog::log("[通知] 読めるようになった");
    }
    loop {
        std::thread::sleep(NOTIFY_TICK);
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let got = w.poll();
        if !got.is_empty() {
            let now = Instant::now();
            push(Msg::Notices(got.into_iter().map(|n| (now, n)).collect()));
        }
    }
}

/// 通知が届いた。会話中・聞き取り中なら終わるまで待たせ、そのあいだに届いたものとまとめて読む。
fn on_notices(mut got: Vec<(Instant, Notice)>) {
    let Some((on, steam_on, snoozed, busy, mic, mode, silent, read_body, summarize_at)) =
        with_app(|a| {
            (
                a.notify_on,
                a.steam_on,
                a.snooze_until.is_some_and(|t| Instant::now() < t),
                a.busy.is_some(),
                a.mic != bar::MicState::Idle,
                a.mode.clone(),
                a.muted.as_ref().is_none_or(|m| m(None))
                    && a.avatar.as_ref().is_none_or(|v| !v.is_visible()),
                a.notify_cfg.read_body,
                a.notify_cfg.summarize_at,
            )
        })
    else {
        return;
    };
    if snoozed || silent {
        let why = if snoozed {
            "だまる中"
        } else {
            "消音でアバターも非表示"
        };
        for (_, n) in &got {
            crate::eventlog::log(&format!("{} → 読まない（{why}）", describe(n)));
        }
        return;
    }
    // Steam のフレンドと、それ以外の通知は別々に入り切りできる
    got.retain(|(t, n)| {
        let keep = t.elapsed() <= NOTICE_HOLD
            && if matches!(n.kind, Kind::Playing { .. }) {
                steam_on
            } else {
                on
            };
        if !keep {
            crate::eventlog::log(&format!(
                "{} → 読まない（トレイでオフ・古すぎ）",
                describe(n)
            ));
        }
        keep
    });
    if got.is_empty() {
        return;
    }
    if busy || mic {
        for (_, n) in &got {
            crate::eventlog::log(&format!(
                "{} → 会話中・聞き取り中なので待たせる",
                describe(n)
            ));
        }
        with_app(|a| a.notice_pending.extend(got));
        return;
    }
    let notices: Vec<Notice> = got.into_iter().map(|(_, n)| n).collect();
    let seed = std::hash::BuildHasher::hash_one(
        &std::collections::hash_map::RandomState::new(),
        Instant::now(),
    );
    let script = lines::render_notices(
        crate::pack::cast(),
        &notices,
        &mode,
        seed,
        read_body,
        summarize_at,
    );
    for n in &notices {
        crate::eventlog::log(&format!(
            "{} → {}",
            describe(n),
            if script.is_empty() {
                "読まない（読む文が無い）"
            } else {
                "読み上げる"
            }
        ));
    }
    // Steam のフレンドが遊び始めた: 歩き回っていれば跳ねて知らせる
    if notices
        .iter()
        .any(|n| matches!(n.kind, Kind::Playing { .. }))
    {
        with_app(|a| {
            if let Some(v) = &a.avatar {
                v.cue_hop();
            }
        });
    }
    ask_notice_readings(&script);
    speak_unlearned(script);
    // 読み上げたあと、AI にコメントを頼む（react のスレッドが、続けて届いた分とまとめて 1 回で頼む）
    let mut asked = 0;
    for n in &notices {
        if crate::react::notice_event(n).is_some() && request_notice_comment(n) {
            asked += 1;
        }
    }
    if asked > 0 {
        crate::eventlog::log(&format!("[反応] {asked} 件のコメントを頼む（まとめて）"));
    }
}

/// 記録用の短い説明（通知の本文・人の名前・ゲームの名前は入れない）
fn describe(n: &Notice) -> String {
    match &n.kind {
        Kind::Playing { .. } => "[Steam] フレンドがゲームを始めた".into(),
        Kind::Direct => format!("[{}] DM", n.app),
        Kind::Group { .. } => format!("[{}] グループ", n.app),
        Kind::Channel { .. } => format!("[{}] チャンネル", n.app),
        Kind::Announce if n.body.is_empty() => format!("[{}] お知らせ（本文なし）", n.app),
        Kind::Announce => format!("[{}] お知らせ", n.app),
        Kind::Other {
            needs_reply: true, ..
        } => format!("[{}] 通知（返事待ち）", n.app),
        Kind::Other { .. } => format!("[{}] 通知", n.app),
    }
}

/// 位置を取り直す間隔
const LOCATION_EVERY: Duration = Duration::from_secs(30 * 60);

/// 位置のスレッド。Windows の位置情報（トレイでオンのときだけ）か設定の地域を、30 分ごと・切り替えたときに取り直す。
/// 変わったら presence でサーバーに知らせる（座標はログに書かない）。
fn location_loop(
    cfg: crate::location::LocationConfig,
    on: Arc<AtomicBool>,
    wake: mpsc::Receiver<()>,
    queue: Arc<Mutex<VecDeque<Msg>>>,
    worker: Sender<react_worker::Job>,
) {
    use crate::location;
    let mut last_err: Option<String> = None;
    let mut source = "";
    loop {
        let windows = on.load(Ordering::SeqCst);
        let (loc, from) = if windows {
            match location::from_windows() {
                Ok(l) => {
                    last_err = None;
                    (Some(l), "Windows の位置情報")
                }
                Err(e) => {
                    if last_err.as_ref() != Some(&e) {
                        crate::eventlog::log(&format!("[位置] {e}"));
                        queue
                            .lock()
                            .unwrap()
                            .push_back(Msg::Tell(format!("[位置] {e}")));
                        ui_bridge::post(WM_APP_NOTES);
                        last_err = Some(e);
                    }
                    (
                        location::configured(&cfg),
                        "設定の地域（位置情報が取れないため）",
                    )
                }
            }
        } else {
            (location::configured(&cfg), "設定の地域")
        };
        let from = if loc.is_none() {
            "なし（送らない）"
        } else {
            from
        };
        let changed = location::set(loc);
        if from != source {
            crate::eventlog::log(&format!("[位置] 天気の場所: {from}"));
            source = from;
        }
        if changed {
            let _ = worker.send(react_worker::Job::Presence);
        }
        match wake.recv_timeout(LOCATION_EVERY) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// 鳴っている曲・動画が変わった・鳴り続けた。
/// 始まったら歩き回っているキャラがくるっと回る（名前はどこにも送らない）。鳴り続けたら、ユーザーが名前を送ると選んでいて、
/// 自分から話すがオンで、だまっていなくて、前のコメントから間があいていればコメントを頼む（サーバーが media を知らなければ送らない）
fn on_media(c: crate::media::Change) {
    with_app(|a| match c {
        crate::media::Change::Started => {
            if let Some(v) = &a.avatar {
                v.cue_media();
            }
        }
        crate::media::Change::Settled(p) => {
            let now = Instant::now();
            let ok = a.media_titles
                && a.react_enabled
                && a.proactive_on
                && !a.snooze_until.is_some_and(|t| now < t)
                && a.media_asked.is_none_or(|t| now - t >= a.media_every);
            if ok {
                a.media_asked = Some(now);
                crate::eventlog::log("[反応] 曲・動画へのコメントを頼む");
                let _ = a.worker.send(react_worker::Job::Media {
                    at: now,
                    mode: a.mode.clone(),
                    event: crate::media::event(&p),
                });
            }
        }
    });
}

/// トレイの「曲・動画の名前を送ってコメントしてもらう」
fn toggle_media_titles() {
    let r = with_app(|app| {
        app.media_titles = !app.media_titles;
        app.state.media_titles = Some(app.media_titles);
        crate::state::save(&app.state).map(|()| app.media_titles)
    });
    match r {
        Some(Ok(true)) => push_entry(Entry::Info(
            "鳴っている曲・動画の名前（曲名・アーティスト・動画名・アプリ）を AI に送って、ときどきコメントしてもらいます"
                .into(),
        )),
        Some(Ok(false)) => push_entry(Entry::Info(
            "曲・動画の名前を送るのをやめました（新しい曲で回るのは続けます）".into(),
        )),
        Some(Err(e)) => tell(Entry::Error(format!("設定を保存できませんでした: {e}"))),
        None => {}
    }
}

/// トレイの「天気のために位置情報を使う」
fn toggle_location() {
    let r = with_app(|app| {
        let on = !app.location_on.load(Ordering::SeqCst);
        app.location_on.store(on, Ordering::SeqCst);
        let _ = app.location_wake.send(());
        app.state.location_windows = Some(on);
        crate::state::save(&app.state).map(|()| on)
    });
    match r {
        Some(Ok(true)) => push_entry(Entry::Info(
            "天気の話題に Windows の位置情報を使います（約 10 km に丸めて使います）".into(),
        )),
        Some(Ok(false)) => push_entry(Entry::Info(
            "Windows の位置情報を使うのをやめました（設定の地域があればそれを使います）".into(),
        )),
        Some(Err(e)) => tell(Entry::Error(format!("設定を保存できませんでした: {e}"))),
        None => {}
    }
}

/// 起動のときに指定した設定ファイル
static CONFIG_FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
/// 終わったあと、もう一度起動する
static RESTART: AtomicBool = AtomicBool::new(false);

fn open_setup() {
    let Some(icons) = with_app(|a| a.icons) else {
        return;
    };
    let file = CONFIG_FILE.get().and_then(|f| f.as_deref());
    if let Err(e) = setup::open(icons, file) {
        tell(Entry::Error(e));
    }
}

/// 設定の画面で選んだもののうち、タスクトレイでも選べるものを state.json に覚える。
fn save_choices(notify: Option<bool>, steam: Option<bool>) -> Result<(), String> {
    with_app(|a| {
        a.state.notify = notify.or(a.state.notify);
        a.state.steam = steam.or(a.state.steam);
        crate::state::save(&a.state)
    })
    .unwrap_or(Ok(()))
}

/// 終了して、もう一度起動する。
fn restart() {
    RESTART.store(true, Ordering::SeqCst);
    command(ID_QUIT);
}

/// 次のアプリを起動する。次のアプリは、このアプリが終わるのを待ってから始める（main.rs の `--after`）。
fn start_again(config: Option<&std::path::Path>) {
    // 止まりかけのエンジンを、次のアプリが「動いている」と見間違えないように
    crate::voicevox::stop();
    let r = std::env::current_exe().and_then(|exe| {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["--after", &std::process::id().to_string()]);
        if let Some(c) = config {
            cmd.arg("--config").arg(c);
        }
        cmd.spawn()
    });
    if let Err(e) = r {
        crate::eventlog::log(&format!("[起動] 起動し直せませんでした: {e}"));
    }
}

fn toggle_steam() {
    let r = with_app(|app| {
        app.steam_on = !app.steam_on;
        app.state.steam = Some(app.steam_on);
        crate::state::save(&app.state)
    });
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

/// Steam の見張りのスレッド。フレンドがゲームを始めたら UI に知らせる。
/// 鍵のファイルがまだ無ければ、1 度だけ知らせて、書かれるまで待つ。
fn steam_loop(cfg: SteamConfig, queue: Arc<Mutex<VecDeque<Msg>>>) {
    let push = |m: Msg| {
        queue.lock().unwrap().push_back(m);
        ui_bridge::post(WM_APP_NOTES);
    };
    let tick = Duration::from_secs(cfg.poll_secs.max(30));
    if !cfg.key_path().exists() {
        crate::eventlog::log("[Steam] 鍵のファイルがまだ無い");
        push(Msg::Tell(format!(
            "[Steam] 鍵のファイルがまだありません（書けば始めます）: {}",
            cfg.key_path().display()
        )));
    }
    while !cfg.key_path().exists() {
        std::thread::sleep(STEAM_KEY_WAIT);
    }
    let mut told = false;
    let mut w = loop {
        match crate::steam::watch::Watcher::open(cfg.clone()) {
            Ok((w, _)) => break w,
            Err(e) => {
                if !told {
                    crate::eventlog::log(&format!("[Steam] 見張りなし: {e}"));
                    push(Msg::Tell(format!(
                        "[Steam] フレンドのお知らせをまだ始められません（ときどき試します）: {e}"
                    )));
                }
                told = true;
                std::thread::sleep(WATCH_RETRY);
            }
        }
    };
    let start = Instant::now();
    let mut failing = false;
    let mut first = true;
    loop {
        match w.poll(start.elapsed().as_secs()) {
            Ok(got) => {
                if first {
                    // 最初の様子は覚えるだけ。すでに遊んでいる人は言わない
                    crate::eventlog::log(&format!(
                        "[Steam] 見張り開始: フレンド {} 人。すでに遊んでいて言わない人: {} 人",
                        w.friend_count(),
                        w.last.iter().filter(|p| !p.gameid.is_empty()).count()
                    ));
                    first = false;
                } else if failing {
                    crate::eventlog::log("[Steam] また取れるようになった");
                }
                failing = false;
                if !got.is_empty() {
                    let now = Instant::now();
                    push(Msg::Notices(got.into_iter().map(|n| (now, n)).collect()));
                }
                std::thread::sleep(tick);
            }
            Err(e) => {
                // 同じ失敗を何度も知らせない。つながらないあいだは間を空ける
                if !failing {
                    crate::eventlog::log(&format!("[Steam] 取れない: {e}"));
                    push(Msg::Tell(format!(
                        "[Steam] {e}（このまま数分ごとに試します）"
                    )));
                }
                failing = true;
                std::thread::sleep(tick.max(STEAM_RETRY));
            }
        }
    }
}

/// 立ち絵を置く隅。すぐその隅へ動かし（ドラッグで動かしていても）、次の起動からもそこに置くよう state.json に覚えておく。
/// `move_avatar` が false なのは、立ち絵の右クリックで選ばれて、もう動かしてあるとき。
fn set_corner(c: Corner, move_avatar: bool) {
    let r = with_app(|app| {
        if let Some(a) = &app.avatar
            && move_avatar
        {
            a.set_corner(c);
        }
        app.state.avatar_corner = Some(c.as_str().into());
        crate::state::save(&app.state)
    });
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

/// 立ち絵の大きさを変える（`picked` は選ばれた人の分だけ）。選んだものは state.json に覚えておく。
/// `tell_avatar` が false なのは、立ち絵の右クリックで選ばれて、もう反映してあるとき。
fn set_sizes(picked: Sizes, tell_avatar: bool) {
    let r = with_app(|app| {
        if let Some(a) = &app.avatar
            && tell_avatar
        {
            a.pick_sizes(picked.clone());
        }
        app.state.avatar_sizes.extend(picked);
        crate::state::save(&app.state)
    });
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

/// 歩き回る（入り切り）。選んだものは state.json に覚えておく。
/// `tell_avatar` が false なのは、立ち絵の右クリックで切り替えられて、もう反映してあるとき。
/// 入力欄は、歩き出したら隠し、やめたら戻す（立ち絵の窓が WM_APP_AVATAR_MOVED で知らせてくる）。
fn set_walk(on: bool, tell_avatar: bool) {
    let r = with_app(|app| {
        if let Some(a) = &app.avatar
            && tell_avatar
        {
            a.set_walk(on);
        }
        app.state.avatar_walk = Some(on);
        crate::state::save(&app.state)
    });
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

/// 立ち絵が動いた・入力欄を出すかが変わった → 入力欄をついていかせる。歩いている間は隠す（呼ばれたときだけ出す）。
fn follow_avatar() {
    let Some((placement, wanted)) = with_app(|a| {
        a.avatar
            .as_ref()
            .map(|v| (v.placement(), v.bar_wanted()))
            .unwrap_or((None, true))
    }) else {
        return;
    };
    // 打ちかけ・入力欄を使っている間は、立ち止まったまま待つ（隠れている入力欄は使っていない）
    if !wanted && bar::is_visible() && (bar::has_text() || bar::has_focus()) {
        crate::eventlog::log(if bar::has_text() {
            "[歩く] 入力欄に打ちかけの文字があるので立ち止まる"
        } else {
            "[歩く] 入力欄を使っているので立ち止まる"
        });
        with_app(|a| {
            if let Some(v) = &a.avatar {
                v.hold_for_input();
            }
        });
        return;
    }
    if wanted {
        bar::place(placement);
        if with_app(|a| a.use_bar).unwrap_or(false) {
            bar::show(false);
        }
    } else {
        bar::hide();
    }
}

/// 「常に前面に表示」（立ち絵・吹き出し・入力欄）。選んだものは state.json に覚えておく。
fn set_topmost(on: bool) {
    let r = with_app(|app| {
        if let Some(a) = &app.avatar {
            a.set_topmost(on);
        }
        app.state.avatar_topmost = Some(on);
        crate::state::save(&app.state)
    });
    bar::set_topmost(on);
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

/// 読み上げの音量（%）。次に鳴らす声から効く。選んだものは state.json に覚えておく。
fn set_volume(percent: u32) {
    let r = with_app(|app| {
        if let Some(v) = &app.volume {
            v.store(crate::voice::clamp_volume(percent), Ordering::SeqCst);
        }
        app.state.voice_volume = Some(percent);
        crate::state::save(&app.state)
    });
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

fn toggle_notify() {
    let r = with_app(|app| {
        app.notify_on = !app.notify_on;
        if let Some(stop) = app.notify_stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        let apps = app.notify_on.then(|| {
            app.notify_stop = Some(start_notify(&app.notify_cfg, &app.queue));
            let names: Vec<&str> = app.notify_cfg.apps.values().map(String::as_str).collect();
            names.join("・")
        });
        app.state.notify = Some(app.notify_on);
        (crate::state::save(&app.state), apps)
    });
    let Some((saved, apps)) = r else { return };
    if let Err(e) = saved {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    } else if let Some(apps) = apps {
        // 何を読むのかを、入れたときに見せる（アプリは設定の [notify.apps] で変えられる）
        tell(Entry::Info(format!(
            "これから届く通知を読み上げます（{apps}）"
        )));
    }
}

fn snooze(mins: Option<u64>) {
    with_app(|a| a.snooze_until = mins.map(|m| Instant::now() + Duration::from_secs(m * 60)));
}

fn toggle_proactive() {
    let r = with_app(|app| {
        app.proactive_on = !app.proactive_on;
        app.state.proactive = Some(app.proactive_on);
        crate::state::save(&app.state)
    });
    if let Some(Err(e)) = r {
        tell(Entry::Error(format!("設定を保存できませんでした: {e}")));
    }
}

/// 聞き取りスレッド。マイクのボタンが押されるたびに、録音して文字にする。
fn stt_loop(
    cfg: crate::config::SttConfig,
    tmp: std::path::PathBuf,
    rx: mpsc::Receiver<(Arc<AtomicBool>, Option<String>)>,
    queue: Arc<Mutex<VecDeque<Msg>>>,
) {
    let push = |m: Msg| {
        queue.lock().unwrap().push_back(m);
        ui_bridge::post(WM_APP_NOTES);
    };
    for (stop, device) in rx {
        let cfg = crate::config::SttConfig {
            device,
            ..cfg.clone()
        };
        let r = crate::stt::listen(&cfg, &tmp, &stop, &mut |p| match p {
            crate::stt::Progress::Transcribing => push(Msg::SttTranscribing),
        });
        push(match r {
            Ok(Some(text)) => Msg::SttText(text),
            Ok(None) => Msg::SttNothing,
            Err(e) => Msg::SttError(e),
        });
    }
}

/// マイクのボタン: 待機中なら聞き始め、聞いている間なら止めて文字にする。
fn mic_toggle() {
    let Some((state, busy)) = with_app(|a| (a.mic, a.busy.is_some())) else {
        return;
    };
    match state {
        bar::MicState::Idle => {
            if busy {
                set_status("考えてもらっている間は話せません".into());
                return;
            }
            let started = with_app(|app| {
                let Some(tx) = &app.stt_tx else { return false };
                if let Some(stop_voice) = &app.interrupt {
                    stop_voice(); // キャラが話していたら止める
                }
                let stop = Arc::new(AtomicBool::new(false));
                if tx
                    .send((Arc::clone(&stop), app.mic_device.clone()))
                    .is_err()
                {
                    return false;
                }
                app.mic_stop = Some(stop);
                app.mic = bar::MicState::Listening;
                if let Some(a) = &app.avatar {
                    a.set_listening(true);
                }
                true
            })
            .unwrap_or(false);
            if started {
                bar::set_mic(bar::MicState::Listening);
                set_status("聞いています…（黙ると送信）".into());
            }
        }
        bar::MicState::Listening => {
            with_app(|app| {
                if let Some(s) = &app.mic_stop {
                    s.store(true, Ordering::SeqCst);
                }
                app.mic = bar::MicState::Working;
            });
            bar::set_mic(bar::MicState::Working);
            set_status("文字にしています…".into());
        }
        bar::MicState::Working => {}
    }
}

/// マイクを選ぶ（None は Windows の既定）。選んだものは state.json に覚えておく。
fn select_mic(device: Option<String>) {
    let r = with_app(|app| {
        app.mic_device = device.clone();
        app.state.mic_device = Some(device.clone().unwrap_or_default());
        crate::state::save(&app.state)
    });
    match r {
        Some(Ok(())) => push_entry(Entry::Info(format!(
            "マイク: {}",
            device.as_deref().unwrap_or("Windows の既定のマイク")
        ))),
        Some(Err(e)) => tell(Entry::Error(format!(
            "マイクの選択を保存できませんでした: {e}"
        ))),
        None => {}
    }
}

fn mic_done() {
    with_app(|app| {
        app.mic = bar::MicState::Idle;
        app.mic_stop = None;
        if let Some(a) = &app.avatar {
            a.set_listening(false);
        }
    });
    bar::set_mic(bar::MicState::Idle);
}

fn tip_text(app: &App) -> String {
    let mut t = format!("{} — {}", cast_title(), app.status);
    if t.chars().count() > 120 {
        t = t.chars().take(120).collect();
    }
    t
}

fn notify_data(app: &App) -> NOTIFYICONDATAW {
    // SAFETY: すべて数値とポインタの C 構造体なので 0 埋めで初期化できる。
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = app.hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = app.icons.0;
    for (d, s) in nid
        .szTip
        .iter_mut()
        .zip(tip_text(app).encode_utf16().chain([0]))
    {
        *d = s;
    }
    nid
}

fn tray_add() {
    with_app(|app| {
        let nid = notify_data(app);
        // SAFETY: タスクトレイにアイコンを足す。
        app.tray_added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
    });
}

fn tray_update() {
    with_app(|app| {
        if app.tray_added {
            let nid = notify_data(app);
            // SAFETY: 吹き出しの文字を更新する。
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
        }
    });
}

fn tray_remove() {
    with_app(|app| {
        if app.tray_added {
            let nid = notify_data(app);
            // SAFETY: 終了時にアイコンを消す（残すとマウスを乗せるまで幽霊が残る）。
            unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
            app.tray_added = false;
        }
    });
}

fn open_chat() {
    let snapshot = with_app(|app| {
        (
            app.icons,
            app.log.clone(),
            app.status.clone(),
            app.busy.is_some(),
            app.mode.clone(),
        )
    });
    if let Some((icons, log, status, busy, mode)) = snapshot {
        chat::open(icons, &log, &status, busy, &mode);
    }
}

fn push_entry(e: Entry) {
    with_app(|app| {
        app.log.push(e.clone());
        if app.log.len() > LOG_LIMIT {
            let over = app.log.len() - LOG_LIMIT;
            app.log.drain(..over);
        }
    });
    chat::append_entry(&e);
}

/// アプリからのお知らせを、会話の履歴に残して吹き出しでも見せる（履歴を開いていない人にも気づけるように）。
fn tell(e: Entry) {
    if let Entry::Info(t) | Entry::Error(t) = &e {
        let t = t.clone();
        push_entry(e);
        show_notice(&t, true);
    } else {
        push_entry(e);
    }
}

/// 吹き出しで見せる。立ち絵が出ていなければ、会話の履歴を開く（`open` のときだけ）。
fn show_notice(text: &str, open: bool) {
    let shown = with_app(|a| {
        let v = a.avatar.as_ref().filter(|v| v.is_visible());
        v.map(|v| v.notice(text)).is_some()
    });
    if shown == Some(false) && open {
        open_chat();
    }
}

fn set_status(text: String) {
    let busy = with_app(|app| {
        app.status = text.clone();
        app.busy.is_some()
    })
    .unwrap_or(false);
    chat::set_status(&text, busy);
    // 入力欄が空のときの薄い文字: 考え中・聞き取り中・接続中はその状態、ふだんは「話しかける」
    let mic_active = with_app(|a| a.mic != bar::MicState::Idle).unwrap_or(false);
    let cue = if busy
        || mic_active
        || text.contains("接続")
        || text.starts_with("エラー")
        || text.starts_with("聞き取れ")
        || text.starts_with("考えてもらって")
    {
        text.as_str()
    } else {
        IDLE_CUE
    };
    bar::set_cue(cue);
    bar::set_busy(busy);
    tray_update();
}

/// いつもの話しかけ方を前に出す（入力欄、無ければ会話窓）。
fn talk(why: &str) {
    if with_app(|a| a.use_bar).unwrap_or(false) && bar::exists() {
        // 歩いていたら、その場で立ち止まって足元に入力欄を出す（会話が終わって 30 秒で歩き出す）
        with_app(|a| {
            if let Some(v) = &a.avatar {
                if v.is_walking() {
                    crate::eventlog::log(&format!(
                        "[歩く] 話しかけるので立ち止まって入力欄を出す（{why}）"
                    ));
                }
                v.hold_for_input();
                bar::place(v.placement());
            }
        });
        bar::show(true);
    } else {
        open_chat();
    }
}

/// 文字で読むしかないとき（読み上げが無い・消音中）は、会話の履歴を開いて返事を見せる。
fn text_only() -> bool {
    with_app(|a| {
        a.muted.as_ref().is_none_or(|m| m(None))
            // 声を作れない間は吹き出しで見せる。立ち絵も出ていなければ、履歴で
            || (crate::voice::failing()
                && a.avatar.as_ref().is_none_or(|v| !v.is_visible()))
    })
    .unwrap_or(true)
}

fn send_cmd(cmd: Cmd) {
    with_app(|app| {
        let _ = app.tx.send(cmd);
    });
}

/// 会話窓の入力を処理する（/ で始まればコマンド）。
fn on_send() {
    if with_app(|a| a.busy.is_some()).unwrap_or(true) {
        return;
    }
    // 入力欄（立ち絵の下）に文字があればそちら、なければ会話窓の入力
    let text = if bar::has_text() {
        bar::take_input()
    } else {
        chat::take_input()
    };
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    match text.split_once(' ').unwrap_or((text, "")) {
        ("/new", _) => command(ID_NEW),
        ("/memory", arg) => match crate::friends::parse_memory(arg) {
            Ok(None) => command(ID_MEMORY),
            Ok(Some(crate::friends::Op::MemoryForget(n))) => forget_memory(&n),
            Ok(Some(crate::friends::Op::MemoryClear)) => clear_memory(),
            Ok(Some(op)) => friends_op(op),
            Err(e) => tell(Entry::Error(e)),
        },
        ("/friends", arg) => match crate::friends::parse_friends(arg) {
            Ok(crate::friends::Op::Clear) => clear_friends(),
            Ok(op) => friends_op(op),
            Err(e) => tell(Entry::Error(e)),
        },
        ("/mode", m) => {
            let m = m.trim();
            let cast = crate::pack::cast();
            if cast.is_mode(m) {
                change_mode(m);
            } else {
                let mut all = vec![crate::pack::ENSEMBLE];
                all.extend(cast.ids());
                tell(Entry::Error(format!(
                    "モードは {} のどれかです",
                    all.join(" / ")
                )));
            }
        }
        ("/deep", q) if !q.trim().is_empty() => ask(q.trim(), true),
        ("/yomi", arg) => yomi(arg),
        ("/imi", arg) => match crate::slang::parse(arg) {
            Ok(op) => slang_op(op),
            Err(e) => tell(Entry::Error(e)),
        },
        _ => ask(text, false),
    }
}

/// `/yomi 言葉 よみ`: 読み方を直す（自作サーバーなら、すべての PC の辞書に入る。読みを省くと消す）。
fn yomi(arg: &str) {
    if arg.trim().is_empty() {
        let config = LOCAL_READINGS.get().cloned().unwrap_or_default();
        push_entry(Entry::Info(crate::sync::format_readings(&config)));
        open_chat();
        return;
    }
    match crate::sync::parse_yomi(arg) {
        Ok((text, reading)) => {
            crate::sync::learn(&[(text.clone(), reading.clone())]);
            let note = if reading.is_empty() {
                format!("「{text}」の読み方を消しました")
            } else {
                format!("「{text}」は「{reading}」と読みます")
            };
            with_app(|a| {
                let _ = a
                    .worker
                    .send(react_worker::Job::SetReading { text, reading });
            });
            tell(Entry::Info(note));
        }
        Err(e) => tell(Entry::Error(e)),
    }
}

fn ask(text: &str, deep: bool) {
    push_entry(Entry::User(text.to_string()));
    start_busy();
    send_cmd(Cmd::Ask {
        text: text.to_string(),
        deep,
    });
}

fn start_busy() {
    with_app(|app| {
        app.busy = Some(Instant::now());
        // SAFETY: 1 秒ごとに状態の行（経過秒）を更新するタイマー。
        unsafe { SetTimer(app.hwnd, TIMER_BUSY, 1000, None) };
    });
    set_status("送りました。考えてもらっています…".into());
}

fn stop_busy() {
    with_app(|app| {
        app.busy = None;
        // SAFETY: タイマーを止める。
        unsafe { KillTimer(app.hwnd, TIMER_BUSY) };
    });
}

/// 消す前に確かめる（既定は「いいえ」）。
fn confirm(title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
    };
    let hwnd = with_app(|a| a.hwnd).unwrap_or(std::ptr::null_mut());
    let (title, text) = (wide(title), wide(text));
    // SAFETY: 文字列は呼び出しの間生きている。
    let r = unsafe {
        MessageBoxW(
            hwnd,
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    r == IDYES
}

/// トレイの「出来事の記録を消す…」: 確かめてから消す。
fn clear_history() {
    if !confirm(
        "出来事の記録を消す",
        "キャラが覚えている出来事の記録（フレンドが遊んだゲーム・届いた通知の送り主・あなたが遊んだゲーム・前に話したこと）を消します。\n\
         元に戻せません（自作の AI サーバーにつないでいるときは、すべての PC の分が消えます）。読み方の辞書は残ります。\n\n消しますか？",
    ) {
        return;
    }
    with_app(|a| {
        let _ = a.worker.send(react_worker::Job::ClearHistory);
    });
    tell(Entry::Info("出来事の記録を消すよう頼みました…".into()));
}

/// 友達のメモ・自動の項目の操作を react のスレッドに頼む（結果は会話の履歴に出る）。
fn friends_op(op: crate::friends::Op) {
    if react_worker::friends_supported() == Some(false) {
        tell(Entry::Error(
            "いまのつなぎ先・設定では、友達のメモ・自動の項目を使えません".into(),
        ));
        return;
    }
    with_app(|a| {
        let _ = a.worker.send(react_worker::Job::Friends(op));
    });
}

/// 語録の辞書の操作を react のスレッドに頼む（結果は会話の履歴に出る）。
fn slang_op(op: crate::slang::Op) {
    if react_worker::slang_supported() == Some(false) {
        tell(Entry::Error(
            "いまのつなぎ先・設定では、語録（/imi）を使えません".into(),
        ));
        return;
    }
    with_app(|a| {
        let _ = a.worker.send(react_worker::Job::Slang(op));
    });
}

/// `/friends clear`・トレイ: 確かめてから、覚えている友達を全部消す。
fn clear_friends() {
    if confirm(
        "覚えている友達を消す",
        "キャラが覚えている友達のメモ（よく連絡する人・よく遊ぶゲーム・最近の話題・印象）を全部消します。\n\
         元に戻せません（自作の AI サーバーにつないでいるときは、すべての PC の分が消えます）。覚えない人の一覧は残ります。\n\n消しますか？",
    ) {
        friends_op(crate::friends::Op::Clear);
    }
}

/// `/memory forget 番号`: 直前の一覧の番号の項目を消す。
fn forget_memory(n: &str) {
    let id = with_app(|a| {
        let i = n.parse::<usize>().ok()?.checked_sub(1)?;
        a.memory_ids.get(i).cloned()
    })
    .flatten();
    match id {
        Some(id) => {
            friends_op(crate::friends::Op::MemoryForget(id));
            // 番号がずれるので、次は一覧を見てから
            with_app(|a| a.memory_ids.clear());
        }
        None => tell(Entry::Error(
            "その番号の項目がありません。/memory で一覧を出してから、番号を書いてください".into(),
        )),
    }
}

/// `/memory clear`: 確かめてから、会話から覚えたことを全部消す。
fn clear_memory() {
    if confirm(
        "覚えていることを消す",
        "キャラが会話から覚えたこと（あなたについて・キャラそれぞれの育ち）を全部消します。元に戻せません。\n\n消しますか？",
    ) {
        friends_op(crate::friends::Op::MemoryClear);
    }
}

fn change_mode(m: &str) {
    with_app(|app| app.mode = m.to_string());
    chat::set_mode(m);
    send_cmd(Cmd::Mode(m.to_string()));
}

fn command(id: usize) {
    match id {
        ID_OPEN_CHAT => open_chat(),
        ID_TALK => talk("メニューの「話しかける」"),
        ID_NEW => {
            send_cmd(Cmd::New);
            push_entry(Entry::Info("── 新しい会話 ──".into()));
        }
        ID_MEMORY => {
            if with_app(|a| a.busy.is_some()).unwrap_or(true) {
                return;
            }
            start_busy();
            send_cmd(Cmd::Memory);
        }
        id if mode_of_id(id).is_some() => change_mode(&mode_of_id(id).unwrap_or_default()),
        ID_AVATAR => {
            with_app(|app| {
                if let Some(a) = &app.avatar {
                    a.set_visible(!a.is_visible());
                }
            });
        }
        ID_TOPMOST => {
            let on =
                with_app(|a| a.avatar.as_ref().is_some_and(|v| !v.is_topmost())).unwrap_or(false);
            set_topmost(on);
        }
        id if (ID_CORNER..ID_CORNER + Corner::ALL.len()).contains(&id) => {
            set_corner(Corner::ALL[id - ID_CORNER], true);
        }
        id if (ID_SIZE..=ID_SIZE_MAX).contains(&id) => {
            let now = with_app(|a| a.avatar.as_ref().map(AvatarHandle::sizes)).flatten();
            if let Some((ids, _)) = now
                && id - ID_SIZE < size::id_count(ids.len())
            {
                set_sizes(size::choose(&ids, id - ID_SIZE), true);
            }
        }
        ID_WALK => {
            let on =
                with_app(|a| a.avatar.as_ref().is_some_and(|v| !v.is_walking())).unwrap_or(false);
            set_walk(on, true);
        }
        ID_VOICE => {
            with_app(|app| {
                if let Some(m) = &app.muted {
                    let now = m(None);
                    m(Some(!now));
                }
            });
        }
        id if (ID_VOLUME..ID_VOLUME + VOLUME_STEPS.len()).contains(&id) => {
            set_volume(VOLUME_STEPS[id - ID_VOLUME]);
        }
        ID_AUTOSTART => {
            let on = !autostart::is_enabled();
            match autostart::set(on) {
                Ok(()) => push_entry(Entry::Info(if on {
                    "Windows の起動時に開始するようにしました。".into()
                } else {
                    "Windows の起動時に開始しないようにしました。".into()
                })),
                Err(e) => tell(Entry::Error(e)),
            }
        }
        ID_PRO_ON => toggle_proactive(),
        ID_PRO_NOW => on_proactive(Event::Chatter, Instant::now(), true),
        ID_PRO_SNOOZE_30 => snooze(Some(30)),
        ID_PRO_SNOOZE_60 => snooze(Some(60)),
        ID_PRO_SNOOZE_180 => snooze(Some(180)),
        ID_PRO_RESUME => snooze(None),
        ID_NOTIFY_ON => toggle_notify(),
        ID_STEAM_ON => toggle_steam(),
        ID_CLEAR_HISTORY => clear_history(),
        ID_FRIENDS_LIST => friends_op(crate::friends::Op::List),
        ID_SLANG_LIST => slang_op(crate::slang::Op::List(None)),
        ID_FRIENDS_ON => {
            let on = react_worker::friends_enabled().unwrap_or(true);
            friends_op(crate::friends::Op::Enable(!on));
        }
        ID_FRIENDS_CLEAR => clear_friends(),
        ID_LOCATION => toggle_location(),
        ID_MEDIA_TITLES => toggle_media_titles(),
        ID_SETUP => open_setup(),
        ID_QUIT => {
            // SAFETY: メッセージループを終える。
            unsafe { PostQuitMessage(0) };
        }
        _ => {}
    }
}

fn show_tray_menu() {
    let volume = with_app(|app| app.volume.as_ref().map(|v| v.load(Ordering::SeqCst))).flatten();
    let Some((hwnd, mode, avatar, muted, use_bar, stt, mic_device, pro)) = with_app(|app| {
        (
            app.hwnd,
            app.mode.clone(),
            app.avatar
                .as_ref()
                .map(|a| (a.is_visible(), a.is_topmost(), a.corner(), a.is_walking())),
            app.muted.as_ref().map(|m| m(None)),
            app.use_bar,
            app.stt_tx.is_some(),
            app.mic_device.clone(),
            (
                app.proactive_available,
                app.proactive_on,
                app.snooze_until
                    .and_then(|t| t.checked_duration_since(Instant::now())),
                app.notify_on,
                app.steam_available,
                app.steam_on,
            ),
        )
    }) else {
        return;
    };
    let location_on = with_app(|a| a.location_on.load(Ordering::SeqCst)).unwrap_or(false);
    let media_titles = with_app(|a| a.media_titles).unwrap_or(false);
    // マイクの一覧はメニューを開くたびに取り直す（抜き差し・NVIDIA Broadcast の入り切りに追いつく）
    let mics = if stt {
        crate::mic::list_devices()
    } else {
        Vec::new()
    };
    let current_mic = mic_device
        .as_deref()
        .and_then(|d| crate::mic::find_device(&mics, d));
    // SAFETY: メニューはこの関数内で作って壊す。文字列は呼び出しの間生きている。
    let cmd = unsafe {
        let menu = CreatePopupMenu();
        let mut keep: Vec<Vec<u16>> = Vec::new();
        let mut add = |flags: u32, id: usize, text: &str| {
            keep.push(wide(text));
            AppendMenuW(menu, flags, id, keep.last().unwrap().as_ptr());
        };
        let check = |b: bool| if b { MF_CHECKED } else { 0 };
        if use_bar {
            add(MF_STRING, ID_TALK, "話しかける");
        }
        add(MF_STRING, ID_OPEN_CHAT, "会話の履歴を開く");
        add(MF_SEPARATOR, 0, "");
        for (i, (m, label)) in crate::pack::cast().modes().iter().enumerate() {
            add(MF_STRING | check(mode == *m), ID_MODE_FIRST + i, label);
        }
        add(MF_SEPARATOR, 0, "");
        match avatar {
            Some((v, top, corner, walk)) => {
                add(MF_STRING | check(v), ID_AVATAR, "アバターを表示");
                add(MF_STRING | check(top), ID_TOPMOST, "常に前面に表示");
                // 立ち絵の位置: 選ぶとすぐその隅へ動き、次の起動からもそこに置く
                let sub = CreatePopupMenu();
                let mut sub_keep: Vec<Vec<u16>> = Vec::new();
                for (i, c) in Corner::ALL.iter().enumerate() {
                    sub_keep.push(wide(c.label()));
                    AppendMenuW(
                        sub,
                        MF_STRING | check(*c == corner),
                        ID_CORNER + i,
                        sub_keep.last().unwrap().as_ptr(),
                    );
                }
                add(MF_POPUP, sub as usize, "立ち絵の位置");
                // 立ち絵の大きさ: 選ぶとすぐ変わり、次の起動からもその大きさ
                let sizes = with_app(|a| a.avatar.as_ref().map(AvatarHandle::sizes)).flatten();
                if let Some((ids, sizes)) = sizes {
                    let sub = size::menu(&sizes, &ids, ID_SIZE);
                    add(MF_POPUP, sub as usize, "立ち絵の大きさ");
                }
                add(MF_STRING | check(walk), ID_WALK, "歩き回る");
            }
            None => add(
                MF_STRING | MF_GRAYED,
                ID_AVATAR,
                "アバターを表示（素材なし）",
            ),
        }
        match muted {
            Some(m) => add(MF_STRING | check(!m), ID_VOICE, "声で読み上げる"),
            None => add(MF_STRING | MF_GRAYED, ID_VOICE, "声で読み上げる（声なし）"),
        }
        // 読み上げの音量: 選ぶと次に鳴らす声から効き、次の起動からもその大きさ
        if let Some(vol) = volume {
            let sub = CreatePopupMenu();
            let mut sub_keep: Vec<Vec<u16>> = Vec::new();
            for (i, p) in VOLUME_STEPS.iter().enumerate() {
                let label = if *p == 100 {
                    "100%（そのまま）".to_string()
                } else {
                    format!("{p}%")
                };
                sub_keep.push(wide(&label));
                AppendMenuW(
                    sub,
                    MF_STRING | check(*p == vol),
                    ID_VOLUME + i,
                    sub_keep.last().unwrap().as_ptr(),
                );
            }
            add(MF_POPUP, sub as usize, &format!("読み上げの音量（{vol}%）"));
        }
        if stt {
            // 「マイク」の下に、Windows の既定と、つながっているマイクを並べる
            let sub = CreatePopupMenu();
            let mut sub_keep: Vec<Vec<u16>> = Vec::new();
            let mut sub_add = |flags: u32, id: usize, text: &str| {
                sub_keep.push(wide(text));
                AppendMenuW(sub, flags, id, sub_keep.last().unwrap().as_ptr());
            };
            sub_add(
                MF_STRING | check(mic_device.is_none()),
                ID_MIC_DEFAULT,
                "Windows の既定のマイク",
            );
            sub_add(MF_SEPARATOR, 0, "");
            for (i, name) in mics.iter().enumerate().take(ID_MIC_MAX - ID_MIC_FIRST) {
                sub_add(
                    MF_STRING | check(current_mic == Some(i)),
                    ID_MIC_FIRST + i,
                    name,
                );
            }
            if let Some(d) = mic_device.as_deref().filter(|_| current_mic.is_none()) {
                sub_add(
                    MF_STRING | MF_GRAYED | MF_CHECKED,
                    0,
                    &format!("{d}（見つかりません）"),
                );
            }
            add(MF_POPUP, sub as usize, "マイク");
        } else {
            add(MF_STRING | MF_GRAYED, 0, "マイク（聞き取りなし）");
        }
        // 自分から話す（時報・ひとこと・おかえり・ゲームの遊びすぎ）
        // 通知の読み上げも同じメニューに（「だまる」は両方に効く）
        let (pro_available, pro_on, snooze_left, notify_on, steam_available, steam_on) = pro;
        {
            let sub = CreatePopupMenu();
            let mut sub_keep: Vec<Vec<u16>> = Vec::new();
            let mut sub_add = |flags: u32, id: usize, text: &str| {
                sub_keep.push(wide(text));
                AppendMenuW(sub, flags, id, sub_keep.last().unwrap().as_ptr());
            };
            if pro_available {
                sub_add(
                    MF_STRING | check(pro_on),
                    ID_PRO_ON,
                    "話しかけてもらう（時報・ゲームなど）",
                );
            }
            sub_add(
                MF_STRING | check(notify_on),
                ID_NOTIFY_ON,
                "通知を読み上げる（Discord など）",
            );
            if steam_available {
                sub_add(
                    MF_STRING | check(steam_on),
                    ID_STEAM_ON,
                    "Steam のフレンドが遊び始めたら知らせる",
                );
            }
            sub_add(
                MF_STRING
                    | if pro_available && pro_on {
                        0
                    } else {
                        MF_GRAYED
                    },
                ID_PRO_NOW,
                "いま、ひとこと話して",
            );
            sub_add(MF_SEPARATOR, 0, "");
            sub_add(MF_STRING, ID_PRO_SNOOZE_30, "30 分だまる");
            sub_add(MF_STRING, ID_PRO_SNOOZE_60, "1 時間だまる");
            sub_add(MF_STRING, ID_PRO_SNOOZE_180, "3 時間だまる");
            if snooze_left.is_some() {
                sub_add(MF_STRING, ID_PRO_RESUME, "だまるのをやめる");
            }
            sub_add(MF_SEPARATOR, 0, "");
            sub_add(
                MF_STRING | check(location_on),
                ID_LOCATION,
                "天気のために位置情報を使う（Windows の位置情報）",
            );
            sub_add(
                MF_STRING | check(media_titles),
                ID_MEDIA_TITLES,
                "曲・動画の名前を送ってコメントしてもらう",
            );
            sub_add(MF_STRING, ID_CLEAR_HISTORY, "出来事の記録を消す…");
            let any_on = (pro_available && pro_on) || notify_on || (steam_available && steam_on);
            let label = match (any_on, snooze_left) {
                (false, _) => "自分から話す（オフ）".to_string(),
                (true, Some(d)) => {
                    format!("自分から話す（あと {} 分だまる）", d.as_secs() / 60 + 1)
                }
                (true, None) => "自分から話す".to_string(),
            };
            add(MF_POPUP, sub as usize, &label);
        }
        // 覚えていること（記憶・友達のメモ）。友達のメモは friends のあるサーバーだけ
        {
            let sub = CreatePopupMenu();
            let mut sub_keep: Vec<Vec<u16>> = Vec::new();
            let mut sub_add = |flags: u32, id: usize, text: &str| {
                sub_keep.push(wide(text));
                AppendMenuW(sub, flags, id, sub_keep.last().unwrap().as_ptr());
            };
            sub_add(MF_STRING, ID_MEMORY, "覚えていることを見る");
            if react_worker::friends_supported() == Some(true) {
                sub_add(MF_STRING, ID_FRIENDS_LIST, "覚えている友達を見る");
                sub_add(
                    MF_STRING | check(react_worker::friends_enabled().unwrap_or(true)),
                    ID_FRIENDS_ON,
                    "友達のことを覚える（よく連絡する人・遊ぶゲーム・話題）",
                );
                sub_add(MF_STRING, ID_FRIENDS_CLEAR, "覚えている友達を消す…");
            }
            if react_worker::slang_supported() == Some(true) {
                sub_add(MF_STRING, ID_SLANG_LIST, "教えた言葉（語録）を見る");
            }
            add(MF_POPUP, sub as usize, "覚えていること");
        }
        // レジストリに書くので、ポータブル版には出さない
        if crate::paths::portable().is_none() {
            add(
                MF_STRING | check(autostart::is_enabled()),
                ID_AUTOSTART,
                "Windows の起動時に開始",
            );
        }
        add(MF_SEPARATOR, 0, "");
        // 声・立ち絵のクレジット（VOICEVOX などの規約で表示が要る）
        let credits = crate::pack::cast().credits();
        if !credits.is_empty() {
            for c in &credits {
                add(MF_STRING | MF_GRAYED, 0, c);
            }
            add(MF_SEPARATOR, 0, "");
        }
        add(MF_STRING, ID_SETUP, "設定…");
        add(MF_STRING, ID_QUIT, "終了");
        SetMenuDefaultItem(menu, if use_bar { ID_TALK } else { ID_OPEN_CHAT } as u32, 0);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd); // これが無いと、メニューの外をクリックしても閉じない
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        cmd as usize
    };
    match cmd {
        0 => {}
        ID_MIC_DEFAULT => select_mic(None),
        c if (ID_MIC_FIRST..ID_MIC_MAX).contains(&c) => {
            if let Some(name) = mics.get(c - ID_MIC_FIRST) {
                select_mic(Some(name.clone()));
            }
        }
        c => command(c),
    }
}

fn emotion_free_status(phase: &str, detail: Option<&str>, elapsed: f64) -> String {
    format!("{}…（{elapsed:.0} 秒）", phase_text(phase, detail))
}

fn handle_note(n: Note) {
    match n {
        Note::Connecting(h) => set_status(format!("{h} に接続しています…")),
        Note::Connected(h) => {
            let busy = with_app(|a| a.busy.is_some()).unwrap_or(false);
            if !busy {
                set_status(format!("つながっています（{h}）"));
            }
        }
        Note::Status {
            phase,
            detail,
            elapsed,
        } => set_status(emotion_free_status(&phase, detail.as_deref(), elapsed)),
        Note::Turn {
            speaker,
            name,
            text,
            emotion,
        } => {
            set_status("返事が届きました".into());
            ask_line_readings(&text);
            push_entry(Entry::Sister {
                speaker,
                name,
                text,
                emotion,
            });
            if text_only() {
                open_chat();
            }
        }
        Note::Done {
            sources,
            seconds,
            context_reset,
        } => {
            if context_reset {
                push_entry(Entry::Info(
                    "（再起動などで前の話が残っていなかったので、ここから新しい話として答えています）".into(),
                ));
            }
            let mut foot: Vec<String> = sources.iter().map(|s| format!("出典: {s}")).collect();
            if let Some(sec) = seconds {
                foot.push(format!("（{sec:.1} 秒）"));
            }
            if !foot.is_empty() {
                push_entry(Entry::Footer(foot.join("\n")));
            }
        }
        Note::Memory { user, growth, auto } => {
            let ids = user.as_array().into_iter().flatten();
            let ids = ids.map(|i| i["id"].as_str().unwrap_or("").to_string());
            let ids: Vec<String> = ids.collect();
            with_app(|app| app.memory_ids = ids);
            let mut text = format_memory(&user, &growth);
            let extra = crate::friends::format_auto(&auto);
            if !extra.is_empty() {
                text.push('\n');
                text.push_str(&extra);
            }
            push_entry(Entry::Info(text));
            open_chat(); // 記憶の一覧は文字で見るもの
        }
        Note::Info(s) => push_entry(Entry::Info(s)),
        Note::Error(s) => {
            push_entry(Entry::Error(s));
            set_status("エラー（会話の履歴を見てください）".into());
            open_chat(); // 入力欄だけだとエラーに気づけないので
        }
        Note::ModeChanged(m) => {
            with_app(|app| app.mode = m.clone());
            chat::set_mode(&m);
        }
    }
}

/// 記憶の一覧を読みやすく（形が想定と違えば JSON のまま）。
fn format_memory(user: &serde_json::Value, growth: &serde_json::Value) -> String {
    let mut s = String::from("■ 覚えていること（あなたについて）\n");
    match user.as_array() {
        Some(items) if !items.is_empty() => {
            for (i, it) in items.iter().enumerate() {
                let text = it.get("text").and_then(|t| t.as_str()).unwrap_or("");
                s.push_str(&format!("{}. {text}\n", i + 1));
            }
            s.push_str("（消す: /memory forget 番号、全部なら /memory clear）\n");
        }
        Some(_) => s.push_str("（まだありません）\n"),
        None => s.push_str(&format!("{user}\n")),
    }
    s.push_str("■ キャラそれぞれの育ち\n");
    match growth.as_object() {
        Some(map) => {
            for (who, items) in map {
                let name = crate::pack::cast().name(who);
                for it in items.as_array().into_iter().flatten() {
                    let text = it.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    if !text.is_empty() {
                        s.push_str(&format!("・{name}: {text}\n"));
                    }
                }
            }
        }
        None => s.push_str(&format!("{growth}\n")),
    }
    s.trim_end().to_string()
}

fn drain_notes() {
    let msgs: Vec<Msg> =
        with_app(|app| app.queue.lock().unwrap().drain(..).collect()).unwrap_or_default();
    for m in msgs {
        match m {
            Msg::Note(n) => handle_note(n),
            Msg::Finished => {
                let was_busy = with_app(|a| a.busy.is_some()).unwrap_or(false);
                stop_busy();
                if was_busy {
                    set_status("どうぞ（Enter で送信）".into());
                }
                flush_proactive();
            }
            Msg::Proactive(ev) => on_proactive(ev, Instant::now(), false),
            Msg::Tell(text) => tell(Entry::Info(text)),
            Msg::Listing(text) => {
                push_entry(Entry::Info(text));
                open_chat(); // 一覧・結果は文字で見るもの
            }
            Msg::Notices(v) => {
                record_notices(&v);
                on_notices(v)
            }
            Msg::Media(c) => on_media(c),
            Msg::Gaming(on) => {
                with_app(|a| {
                    if let Some(v) = &a.avatar {
                        v.set_gaming(on)
                    }
                });
            }
            Msg::React {
                what,
                at,
                result,
                unsupported,
                skipped,
            } => on_react(what, at, result, unsupported, skipped),
            Msg::SttTranscribing => {
                with_app(|a| a.mic = bar::MicState::Working);
                bar::set_mic(bar::MicState::Working);
                set_status("文字にしています…".into());
            }
            Msg::SttText(text) => {
                mic_done();
                if with_app(|a| a.auto_send).unwrap_or(true) {
                    ask(&text, false);
                } else {
                    bar::set_input(&text);
                    set_status("聞き取りました（Enter で送信）".into());
                    bar::show(true);
                    flush_proactive();
                }
            }
            Msg::SttNothing => {
                mic_done();
                set_status("聞き取れませんでした".into());
                flush_proactive();
            }
            Msg::SttError(e) => {
                mic_done();
                flush_proactive();
                push_entry(Entry::Error(e));
                set_status("エラー（会話の履歴を見てください）".into());
                open_chat();
            }
        }
    }
}

unsafe extern "system" fn app_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = APP.with(|a| a.try_borrow().ok()?.as_ref().map(|a| a.taskbar_created));
    match msg {
        WM_APP_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP => talk("トレイのアイコンのクリック"),
                WM_RBUTTONUP => show_tray_menu(),
                _ => {}
            }
            0
        }
        WM_APP_NOTES => {
            drain_notes();
            0
        }
        ui_bridge::WM_APP_VOICE_PROBLEM => {
            if let Some(why) = crate::voice::take_problem() {
                tell(Entry::Info(format!(
                    "[声] {why}（それまでは文字で見せます）"
                )));
            }
            0
        }
        WM_APP_OPEN_CHAT => {
            if wp == 1 {
                talk("2 つ目の起動"); // 2 つ目の起動から
            } else {
                open_chat(); // アバターの「会話の履歴を開く」から
            }
            0
        }
        WM_APP_AVATAR_CLICKED => {
            on_avatar_click();
            0
        }
        WM_APP_AVATAR_TOPMOST => {
            // 立ち絵の右クリックで切り替えられた → 入力欄と state.json にも
            if let Some(on) = with_app(|a| {
                a.avatar
                    .as_ref()
                    .and_then(AvatarHandle::take_topmost_change)
            })
            .flatten()
            {
                set_topmost(on);
            }
            0
        }
        WM_APP_AVATAR_CORNER => {
            // 立ち絵の右クリックで隅が選ばれた（立ち絵はもう動いている）→ state.json にも
            if let Some(c) =
                with_app(|a| a.avatar.as_ref().and_then(AvatarHandle::take_corner_change)).flatten()
            {
                set_corner(c, false);
            }
            0
        }
        WM_APP_AVATAR_SIZE => {
            // 立ち絵の右クリックで大きさが選ばれた（立ち絵はもう変わっている）→ state.json にも
            let picked =
                with_app(|a| a.avatar.as_ref().map(AvatarHandle::take_sizes_change)).flatten();
            if let Some(p) = picked.filter(|p| !p.is_empty()) {
                set_sizes(p, false);
            }
            0
        }
        WM_APP_AVATAR_MOVED => {
            follow_avatar();
            0
        }
        WM_APP_AVATAR_WALK => {
            // 立ち絵の右クリックで「歩き回る」が切り替えられた（立ち絵はもう反映している）→ state.json にも
            if let Some(on) =
                with_app(|a| a.avatar.as_ref().and_then(AvatarHandle::take_walk_change)).flatten()
            {
                set_walk(on, false);
            }
            0
        }
        WM_APP_QUIT => {
            command(ID_QUIT);
            0
        }
        WM_APP_SEND => {
            on_send();
            0
        }
        WM_HOTKEY if wp == HOTKEY_TALK as usize => {
            mic_toggle();
            0
        }
        WM_APP_MIC => {
            mic_toggle();
            0
        }
        WM_APP_MENU => {
            command(wp);
            0
        }
        WM_APP_MODE_CHANGED => {
            // アバターの右クリックでモードが変わった
            if let Some(m) = with_app(|app| app.avatar.as_ref().map(AvatarHandle::mode)).flatten() {
                change_mode(&m);
            }
            0
        }
        WM_TIMER if wp == TIMER_BUSY => {
            if let Some(Some(t)) = with_app(|a| a.busy) {
                let status = with_app(|a| a.status.clone()).unwrap_or_default();
                // 「…（12 秒）」の秒だけ進める
                let head = status.split('（').next().unwrap_or(&status).to_string();
                set_status(format!("{head}（{} 秒）", t.elapsed().as_secs()));
            }
            0
        }
        m if Some(m) == taskbar_created => {
            // エクスプローラーが再起動した → アイコンを付け直す
            with_app(|a| a.tray_added = false);
            tray_add();
            0
        }
        // SAFETY: 既定の処理に任せる。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
