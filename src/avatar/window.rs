//! Win32 の layered window（ピクセル単位の透過）でキャラを描く。WebView2 などは使わない。
//!
//! - 最前面・枠なし・タスクバーに出さない・クリックしても他の窓からフォーカスを奪わない
//! - 透明な部分はクリックが下の窓に抜ける。絵の上をドラッグすると移動、右クリックでメニュー
//! - 置き場所は立ち絵そのものが基準（place.rs）。大きさが変わる（モード切替）ときは画面の端に近い側をそろえ、
//!   吹き出しは画面の内側（下半分にいれば上、上半分にいれば下）に足す

use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_SINGLELINE,
    DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FW_BOLD, FW_NORMAL, FillRect, GdiFlush, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromRect, PS_SOLID, Polygon,
    ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, GetWindowRect, HTCAPTION, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST,
    IDC_ARROW, LoadCursorW, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
    PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WM_DESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCRBUTTONUP, WM_TIMER,
    WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HMONITOR, MonitorFromWindow};
use windows_sys::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    UnregisterPowerSettingNotification,
};
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::SystemServices::{
    GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, LASTINPUTINFO, ReleaseCapture, SetCapture,
};
use windows_sys::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, KillTimer, PBT_POWERSETTINGCHANGE, WM_POWERBROADCAST,
    WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor, GetClassNameW,
    GetForegroundWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, IsZoomed, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCMOUSEMOVE, WM_SETTINGCHANGE, WindowFromPoint,
};

use super::face::Gaze;
use super::music;
use super::place::{self, Rect};
use super::size::{self, Sizes};
use super::walk::{self, Act, Pose, Screen, Walker};
use super::warp::{self, Tf};
use super::{Bubble, Figure, Look, Shared, decide};
use crate::pack::{Facing, Pack};
use crate::ui_bridge;

/// 歩き回るモードの準備（AvatarHandle::start から）。
pub(super) struct WalkSetup {
    pub packs: Vec<Pack>,
    /// 歩くときのキャンバスの高さ（実ピクセル）
    pub height: u32,
    pub activity: walk::Activity,
    /// 鳴っている音に合わせて揺れる
    pub music: bool,
    /// 作業のお供
    pub company: bool,
    /// 2 人のつきあい方（一緒・ばらばら）
    pub pair: walk::PairMode,
    /// これだけ構ってもらえないと、前面の窓に乗る（None は乗らない）
    pub attention: Option<Duration>,
    /// 負荷を測っている（誰も見ていなくても眠らない）
    pub bench: bool,
    /// パックの歩き用の立ち絵（`[walk]`。デフォルメなど）を使う。false ならいつもの立ち絵を縮めて使う
    pub own_look: bool,
    /// 夜の時間（始まり・終わりの時。終わりの時は含まない）。None なら夜にしない
    pub night: Option<(u8, u8)>,
    /// 窓のふちを渡り歩く
    pub ledges: bool,
}

/// `hour` 時が夜（`from` 時から `to` 時の前まで。日をまたいでもよい）か。
fn is_night(hour: u8, (from, to): (u8, u8)) -> bool {
    if from < to {
        (from..to).contains(&hour)
    } else {
        hour >= from || hour < to
    }
}

/// 今の時（ローカル時刻、0〜23）。
fn local_hour() -> u8 {
    // SAFETY: 渡した構造体に今の時刻を書いてもらうだけ。
    unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t.wHour as u8
    }
}

/// 1 枚の窓と、そこに前に描いたもの。
struct Surface {
    hwnd: HWND,
    dib: Option<Dib>,
    shown: bool,
    last: Option<Vec<Look>>,
    last_bubble: Option<Bubble>,
    /// 前に描いたとき、窓の中のどこに立ち絵を描いたか（左上からのずれ x, y と、立ち絵の幅・高さ）。None はまだ描いていない
    fig_off: Option<(i32, i32, i32, i32)>,
    /// 立ち絵が画面の上半分・左半分にいるか（吹き出しと入力欄をどちらに出すか）
    sides: (bool, bool),
}

impl Surface {
    fn new(hwnd: HWND, shown: bool) -> Self {
        Surface {
            hwnd,
            dib: None,
            shown,
            last: None,
            last_bubble: None,
            fig_off: None,
            sides: (false, false),
        }
    }
}

/// 歩き回っている間の状態。歩くのをやめたら捨てる（歩き用の小さな立ち絵と、1 人ずつの窓も）。
struct WalkRun {
    /// 歩き回るのをやめて、おうちへ歩いて帰っている途中
    homing: bool,
    /// 歩き用の大きさで読み直した立ち絵（並び順は Ui::figures と同じ）
    figures: Vec<Figure>,
    /// キャラ 1 人 1 枚の窓（見えている人の分。立ち絵の番号の順）
    bodies: Vec<Body>,
    /// 2 人のつきあい方（一緒・ばらばら）
    pair: walk::Pair,
    screens: Vec<Screen>,
    screens_at: Option<Instant>,
    /// 全画面のアプリがあるモニター（screens の番号）
    blocked: Vec<usize>,
    /// 全画面・席にいるかを最後に見た時刻
    checked_at: Option<Instant>,
    /// 誰も見ていない（5 分以上操作が無い）
    away: bool,
    /// 出力の音量と、そこから推定した拍
    meter: music::Meter,
    beat: music::Beat,
    /// 作業のお供: キーボードを打っているかと、それを最後に見た時刻・そのときの最後の入力の時刻とカーソル
    typing: walk::TypeSense,
    typed_at: Option<Instant>,
    last_input: u32,
    last_cursor: (i32, i32),
    /// 最後に構ってもらった（クリック・なでる・会話・キャラが話した）時刻
    attended_at: Instant,
    /// 最後に前面の窓に乗ろうとした時刻
    perched_at: Option<Instant>,
    rng: u64,
    /// 歩き始めたときの拡大率（歩く速さ・窓の右上のボタンの幅）
    dpi: u32,
    /// 歩き始めた時刻（ときどき相手の方を見る間合い）
    since: Instant,
    /// 最後に音が鳴っていた時刻（鳴っている間は拍を数えるので、tick を遅くしない）
    loud_at: Option<Instant>,
    /// 音量を読む順番（静かな間は間引く）
    meter_turn: u32,
    /// 夜（眠そうにする）
    night: bool,
    /// 観戦・休憩のすすめで立つ場所（作業のお供より先）
    post: Option<walk::Company>,
    /// 次に窓のふちを渡り歩きに行ってよい時刻
    ledge_next: Instant,
}

/// 歩き回る間の、キャラ 1 人分の窓と歩き手。
struct Body {
    /// 立ち絵の番号（Ui::figures の並び）
    who: usize,
    surf: Surface,
    walker: Walker,
    /// 今の見た目の位置
    pose: Option<Pose>,
    /// 前に描いたときの傾き・つぶし（量子化。変わったら描き直す）と、回した絵の範囲の左上のずれ
    tf_key: Option<[i32; 5]>,
    tf_off: (i32, i32),
    /// つまんでいる間: つまんだときのカーソルと時刻（クリックとの見分け）
    grab: Option<(POINT, Instant)>,
    /// 窓の上に乗っているときに押した（動かさずに放せばクリック、動かしたらそこからつまむ）
    grab_perch: bool,
    /// 頭をなでているかを見分ける
    pet: walk::PetSense,
    /// 全画面のアプリがあるモニターにいるので姿を隠している
    fs_hidden: bool,
    /// 乗っている前面の窓
    perch: Option<PerchWin>,
    /// 今の動作と、それを始めた時刻（コマ素材のコマを決める）
    act: Option<(Act, Instant)>,
}

impl Drop for Body {
    fn drop(&mut self) {
        // SAFETY: 自分で作った窓を壊すだけ。
        unsafe { DestroyWindow(self.surf.hwnd) };
    }
}

/// 乗っている前面の窓: 窓と、足元の真ん中の窓の左端からの位置と、前に見たときの見えている枠。
#[derive(Clone, Copy)]
struct PerchWin {
    hwnd: HWND,
    rel: f64,
    rect: Rect,
    /// 窓のふちを渡り歩いている（前面でない窓にも乗る。構ってほしくて乗ったのではない）
    ledge: bool,
}

/// 窓のふちを渡り歩きに行く間隔（秒。この間でくじ）と、1 つの窓のふちにいる長さ（秒）
const LEDGE_GAP: (u64, u64) = (240, 600);
const LEDGE_STAY: (u64, u64) = (25, 70);
/// 乗れるふちが無かったとき、また探すまで
const LEDGE_RETRY: Duration = Duration::from_secs(60);
/// ふちの上で立ち止まっているとき、1 秒ごとに歩き出す確率（%）
const LEDGE_STROLL_PCT: u64 = 12;
/// ふちにいる時間が終わったとき、隣の窓へ跳び移る確率（%。移れる窓が無ければ降りる）
const LEDGE_HOP_PCT: u64 = 60;

/// モニターの一覧を取り直す間隔（WM_DISPLAYCHANGE などでもすぐ取り直す）
const SCREENS_EVERY: Duration = Duration::from_secs(3);
/// 脚の 1 周（2 歩・0.8 秒）を何コマで描くか（歩いている間は 1 秒に 10 回だけ描き直し、あとは位置だけ動かす）
const STRIDE_FRAMES: u32 = 8;
/// キーボードを打っているかを見る間隔
const TYPE_EVERY: Duration = Duration::from_millis(250);
/// 全画面・席にいるかを見る間隔
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// これだけ操作が無ければ誰も見ていない（歩き出さない）
const AWAY_MS: u32 = 5 * 60 * 1000;
/// 前面の窓に乗るのは 1 時間に 1 回まで。乗れる窓が無かったら 1 分後にまた見る
const PERCH_GAP: Duration = Duration::from_secs(3600);
const PERCH_RETRY: Duration = Duration::from_secs(60);
/// 乗っているときにクリックされたら、少なくともこれだけ待ってから、話し終わったら降りる（話が長くても最大 2 分）
const PERCH_TALK: Duration = Duration::from_secs(4);
const PERCH_TALK_MAX: Duration = Duration::from_secs(120);
/// 2 人そろって乗る割合（1 / この数。乗れる人が 2 人いて、窓の幅が足りるとき）
const PERCH_BOTH: u64 = 3;
/// 窓の上でカーソルを避ける: 体の幅（立ち絵の幅に対して。まわりの透明な余白を除いた分）・カーソルとの間をあける幅・
/// タイトルバーの高さ（96 dpi で）
const DODGE_BODY: f64 = 0.8;
const DODGE_CLEAR: f64 = 24.0;
const DODGE_BAR: f64 = 40.0;

const TICK_MS: u32 = 33;
/// 誰も動いていない・話していない・音も鳴っていない間の tick の間隔（起きる回数を減らす。まばたきは 0.1 秒ほど長くなる）
const TICK_STILL_MS: u32 = 100;
/// 省電力がオンで、眠っている間の tick の間隔
const TICK_SAVER_MS: u32 = 250;
/// 音が止んでから、速い tick に戻さずに待つ時間（曲の切れ目で揺れが止まらないように）
const LOUD_HOLD: Duration = Duration::from_secs(3);
/// 静かな間は、音量を何 tick に 1 回読むか
const METER_QUIET_EVERY: u32 = 3;
const MARGIN: i32 = 16;
/// 常に前面のとき、吹き出しを出している間はこの間隔で前に出し直す（あとから出た通知のトーストなどに隠されないように）
const RAISE_EVERY: Duration = Duration::from_millis(1000);
/// 立ち絵の窓の種類の名前
const CLASS: &str = "DesktopAiAvatarAvatar";

struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: 自分で作った DC とビットマップを、作ったときと逆の順に片付ける。
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

struct Blink {
    next: Instant,
    until: Option<Instant>,
}

struct Ui {
    /// いつもの窓（キャラを並べて描く。歩き回る間は隠して、1 人 1 枚の窓にする）
    main: Surface,
    shared: Arc<Mutex<Shared>>,
    figures: Vec<Figure>,
    /// いつもの立ち絵の高さ（大きさ 100% のとき）と、`figures` を読んだときの大きさ
    base_height: u32,
    sizes: Sizes,
    overlap: f32,
    blink: Vec<Blink>,
    rng: u64,
    /// 初めて置くとき、作業領域の下端から空けておく高さ（常駐版の入力欄の分）
    reserve: i32,
    /// 吹き出しの文字（DPI ごとに作り直す）: (dpi, 本文, 名前用の太字)
    fonts: Option<(u32, HFONT, HFONT)>,
    /// いま窓に効かせている「常に前面」（None はまだ）
    topmost: Option<bool>,
    /// 最後に前に出し直した時刻
    raised: Option<Instant>,
    walk_setup: WalkSetup,
    /// 歩き回っている間だけ Some
    walk: Option<WalkRun>,
    /// 前の tick で入力欄を出しておくべきだったか（変わったら常駐版の UI に知らせる）
    bar_wanted: Option<bool>,
    /// 歩いておうちに着いたとき、いつもの窓を置くモニターの作業領域（1 回だけ使う）
    home_work: Option<Rect>,
    /// 今の tick の間隔（ms。動いていない間は遅くする）
    tick_ms: u32,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    /// 立ち絵をドラッグしている間（Windows の移動のループの中）
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
    /// いつもの窓（これが壊れたらメッセージループを終える。1 人ずつの窓では終えない）
    static MAIN: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    /// 画面がロックされている・画面が消えている（誰にも見えないので止める）
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static DISPLAY_OFF: Cell<bool> = const { Cell::new(false) };
    /// 省電力（バッテリー節約）がオン（眠って、tick も遅くする）
    static SAVER: Cell<bool> = const { Cell::new(false) };
}

/// GUID が同じか（windows-sys の GUID は比べられないので、中身で比べる）。
fn same_guid(a: &windows_sys::core::GUID, b: &windows_sys::core::GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// 誰にも見えない（ロック中・画面が消えている）ので、tick を止めている。
fn paused() -> bool {
    LOCKED.get() || DISPLAY_OFF.get()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 立ち絵の窓を 1 枚作る（まだ見せない。位置と大きさは描くときに決める）。作れなければ null。
fn create_window(title: &str) -> HWND {
    let class = wide(CLASS);
    let title = wide(title);
    // SAFETY: 登録済みの窓の種類で窓を作るだけ。文字列は呼び出しの間生きている。
    unsafe {
        CreateWindowExW(
            // 常に前面にするかは tick で決める（切り替えられるので）
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    }
}

/// UI スレッドの本体。窓を作って、メッセージループを回す。
pub(super) fn run(
    shared: Arc<Mutex<Shared>>,
    figures: Vec<Figure>,
    (base_height, sizes): (u32, Sizes),
    overlap: f32,
    reserve: i32,
    walk_setup: WalkSetup,
) {
    // SAFETY: Win32 の呼び出し。引数はこの関数内で生きている値だけを渡している。
    unsafe {
        // 高 DPI の画面で Windows に引き伸ばされてぼやけないように（窓を作る前に 1 回）。
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let names: Vec<&str> = figures.iter().map(|f| f.name.as_str()).collect();
        let hwnd = create_window(&names.join("・"));
        if hwnd.is_null() {
            eprintln!("[アバター] 窓を作れませんでした");
            return;
        }
        MAIN.set(hwnd);
        // ロック・解除と、画面の点灯・省電力の切り替えを知らせてもらう（登録したときに今の状態も届く）
        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        let power: Vec<HPOWERNOTIFY> = [GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS]
            .iter()
            .map(|g| RegisterPowerSettingNotification(hwnd, g, DEVICE_NOTIFY_WINDOW_HANDLE))
            .filter(|&h| h != 0)
            .collect();
        let now = Instant::now();
        UI.with(|u| {
            *u.borrow_mut() = Some(Ui {
                main: Surface::new(hwnd, true),
                shared,
                // まばたきの始まりは人ごとにずらす（1.8 秒・3.1 秒・4.4 秒…）
                blink: (0..figures.len() as u64)
                    .map(|i| Blink {
                        next: now + Duration::from_millis(1800 + 1300 * i),
                        until: None,
                    })
                    .collect(),
                figures,
                base_height,
                sizes,
                overlap,
                rng: now.elapsed().as_nanos() as u64 ^ 0x9E37_79B9_7F4A_7C15,
                reserve,
                fonts: None,
                topmost: None,
                raised: None,
                walk_setup,
                walk: None,
                bar_wanted: None,
                home_work: None,
                tick_ms: TICK_MS,
            })
        });
        tick(true);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, 1, TICK_MS, None);

        let mut msg: MSG = Default::default();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for h in power {
            UnregisterPowerSettingNotification(h);
        }
        UI.with(|u| u.borrow_mut().take());
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // 絵の上（不透明な部分）はタイトルバー扱い → ドラッグで移動できる
        WM_NCHITTEST => HTCAPTION as LRESULT,
        WM_TIMER => {
            tick(false);
            0
        }
        WM_NCRBUTTONUP => {
            show_menu(hwnd);
            0
        }
        WM_NCLBUTTONDOWN if wp == HTCAPTION as usize => {
            // 既定の処理はボタンを離すまで戻らない（ドラッグで窓を動かす）。戻ったときにほとんど動いていなければクリック
            // 常に前面でないときは、触ったら前に出す（フォーカスは取らない窓なので自分で）
            let topmost = UI.with(|u| {
                u.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(|ui| ui.topmost))
            });
            if topmost == Some(false) {
                raise(hwnd, HWND_TOP);
            }
            // 歩き回っている間は自分でつまむ（振り子の計算に毎回のカーソルの位置が要るので、Windows の移動のループに任せない）
            if begin_grab(hwnd) {
                return 0;
            }
            let mut before = POINT { x: 0, y: 0 };
            let mut after = POINT { x: 0, y: 0 };
            let t = std::time::Instant::now();
            // SAFETY: カーソルの位置を読み、既定の処理（移動のループ）に任せる。
            DRAGGING.set(true);
            let r = unsafe {
                GetCursorPos(&mut before);
                let r = DefWindowProcW(hwnd, msg, wp, lp);
                GetCursorPos(&mut after);
                r
            };
            DRAGGING.set(false);
            if (after.x - before.x).abs() <= 4
                && (after.y - before.y).abs() <= 4
                && t.elapsed() < std::time::Duration::from_millis(800)
            {
                ui_bridge::post(ui_bridge::WM_APP_AVATAR_CLICKED);
            } else {
                // 置いた場所が画面の上半分か下半分かで、吹き出しと入力欄の側を決め直す
                tick(true);
            }
            r
        }
        WM_WINDOWPOSCHANGED => {
            // ドラッグで動いた → 入力欄がついてくるように知らせる。
            // 描画中（UpdateLayeredWindow の中から呼ばれたとき）は UI を借りられないが、そのときは render が知らせる。
            UI.with(|u| {
                if let Ok(g) = u.try_borrow()
                    && let Some(ui) = g.as_ref()
                {
                    publish_rect(ui);
                }
            });
            // SAFETY: 既定の処理（WM_MOVE / WM_SIZE を送る）も行う。
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_NCMOUSEMOVE => {
            // 絵の上（不透明な所）でカーソルが動いた。歩き回っている間は、頭の上で左右に動かすとなでる
            pet_move(hwnd);
            // SAFETY: 既定の処理に任せる。
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_MOUSEMOVE => {
            // つまんでいる間（SetCapture しているので窓の外でも来る）
            drag_move(hwnd);
            0
        }
        WM_LBUTTONUP => {
            // SAFETY: つまむのをやめる（WM_CAPTURECHANGED が来て、そこで放す）。
            unsafe { ReleaseCapture() };
            end_grab(hwnd);
            0
        }
        WM_CAPTURECHANGED => {
            end_grab(hwnd);
            0
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            // モニターをつないだ・外した・タスクバーを動かした → 歩いていれば床を取り直す
            with_walk(|w| w.screens_at = None);
            // SAFETY: 既定の処理に任せる。
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_DESTROY => {
            // SAFETY: このスレッドのメッセージループを終える（いつもの窓が壊れたときだけ。1 人ずつの窓は歩き終わると壊す）。
            if hwnd == MAIN.get() {
                unsafe {
                    WTSUnRegisterSessionNotification(hwnd);
                    PostQuitMessage(0)
                };
            }
            0
        }
        WM_WTSSESSION_CHANGE => {
            match wp as u32 {
                WTS_SESSION_LOCK => LOCKED.set(true),
                WTS_SESSION_UNLOCK => LOCKED.set(false),
                _ => return 0,
            }
            seen_changed();
            0
        }
        WM_POWERBROADCAST if wp as u32 == PBT_POWERSETTINGCHANGE && lp != 0 => {
            // SAFETY: この知らせでは lParam が POWERBROADCAST_SETTING を指している（Data は DataLength バイト）。
            let (guid, value) = unsafe {
                let s = &*(lp as *const POWERBROADCAST_SETTING);
                let v = if s.DataLength >= 4 {
                    std::ptr::read_unaligned(s.Data.as_ptr() as *const u32)
                } else {
                    s.Data[0] as u32
                };
                (s.PowerSetting, v)
            };
            if same_guid(&guid, &GUID_CONSOLE_DISPLAY_STATE) {
                // 0: 消えている、1: ついている、2: 暗くなっている（まだ見えるので動かす）
                DISPLAY_OFF.set(value == 0);
            } else if same_guid(&guid, &GUID_POWER_SAVING_STATUS) {
                SAVER.set(value != 0);
            }
            seen_changed();
            1
        }
        // SAFETY: 既定の処理に任せる。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 歩いていれば、その状態で `f` を呼ぶ（描画の途中などで借りられなければ何もしない）。
fn with_walk(f: impl FnOnce(&mut WalkRun)) {
    UI.with(|u| {
        if let Ok(mut g) = u.try_borrow_mut()
            && let Some(w) = g.as_mut().and_then(|ui| ui.walk.as_mut())
        {
            f(w);
        }
    });
}

/// 窓 `hwnd` が歩き回っているキャラの窓なら、その人と歩く状態で `f` を呼ぶ（借りられなければ・違えば None）。
fn with_body<R>(hwnd: HWND, f: impl FnOnce(&mut WalkRun, usize) -> R) -> Option<R> {
    UI.with(|u| {
        let mut g = u.try_borrow_mut().ok()?;
        let w = g.as_mut()?.walk.as_mut()?;
        let i = w.bodies.iter().position(|b| b.surf.hwnd == hwnd)?;
        Some(f(w, i))
    })
}

fn cursor() -> POINT {
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: カーソルの位置を読むだけ。
    unsafe { GetCursorPos(&mut p) };
    p
}

/// カーソルが立ち絵の頭の上（立ち絵の上から 3 割）にあれば、なでているかを見る。
fn pet_move(hwnd: HWND) {
    let now = Instant::now();
    let c = cursor();
    with_body(hwnd, |w, i| {
        let s = &w.figures[w.bodies[i].who].sprite;
        let (fw, fh) = (s.w as f64, s.h as f64);
        let b = &mut w.bodies[i];
        let Some(p) = b.pose else { return };
        if b.grab.is_some() {
            return;
        }
        // カーソルを、回す前の立ち絵の中の点へ写し戻す（右向きの反転はその場でするので、範囲は同じ）
        let at = Tf::of(&p).back((c.x - p.x) as f64, (c.y - p.y) as f64);
        let on_head = at.0 >= 0.0 && at.0 < fw && at.1 >= 0.0 && at.1 < fh * 0.3;
        if !on_head {
            b.pet.reset();
        } else if b.pet.feed(c.x as f64, fw, now) {
            b.walker.pet(now);
            w.attended_at = now;
        }
    });
}

/// 歩き回っていれば、カーソルの下の点をつまむ（true）。歩いていなければ false（ふつうのドラッグ）。
fn begin_grab(hwnd: HWND) -> bool {
    let now = Instant::now();
    let c = cursor();
    let ok = with_body(hwnd, |w, i| {
        let b = &mut w.bodies[i];
        let Some(p) = b.pose else { return false };
        b.grab = Some((c, now));
        // 窓の上に乗っているときは、動かすまでつままない（クリックなら構ってもらえた）
        b.grab_perch = b.walker.is_perched();
        if !b.grab_perch {
            // カーソルの位置を、回す前の立ち絵の中の点へ写し戻す
            let at = Tf::of(&p).back((c.x - p.x) as f64, (c.y - p.y) as f64);
            b.walker.hold(at, (c.x as f64, c.y as f64), now);
        }
        true
    })
    .unwrap_or(false);
    if ok {
        // SAFETY: 放すまでマウスの知らせを自分の窓に集める。
        unsafe { SetCapture(hwnd) };
    }
    ok
}

/// つまんでいる間にカーソルが動いた。
fn drag_move(hwnd: HWND) {
    let now = Instant::now();
    let c = cursor();
    with_body(hwnd, |w, i| {
        let b = &mut w.bodies[i];
        let Some((start, _)) = b.grab else { return };
        if b.grab_perch {
            // 窓の上で押して、動かした → そこからつまむ（窓から降ろされる）
            if (c.x - start.x).abs() > 4 || (c.y - start.y).abs() > 4 {
                b.grab_perch = false;
                if let Some(p) = b.pose {
                    let at = Tf::of(&p).back((start.x - p.x) as f64, (start.y - p.y) as f64);
                    b.walker.hold(at, (start.x as f64, start.y as f64), now);
                }
            } else {
                return;
            }
        }
        b.walker.drag_to((c.x as f64, c.y as f64));
    });
}

/// つまんでいたら放す。ほとんど動かさずにすぐ放したならクリック。
fn end_grab(hwnd: HWND) {
    let now = Instant::now();
    let c = cursor();
    let click = with_body(hwnd, |w, i| {
        let b = &mut w.bodies[i];
        let Some((start, t)) = b.grab.take() else {
            return false;
        };
        let click = (c.x - start.x).abs() <= 4
            && (c.y - start.y).abs() <= 4
            && now - t < Duration::from_millis(800);
        if std::mem::take(&mut b.grab_perch) {
            if click {
                // 乗っているときにクリックされた → ぱっと笑顔（いつものクリックの雑談もする）。同じ窓に乗っている人もみんな
                let on = b.perch.map(|p| p.hwnd);
                for (j, o) in w.bodies.iter_mut().enumerate() {
                    if j == i || (on.is_some() && o.perch.map(|p| p.hwnd) == on) {
                        o.walker.perch_clicked(now);
                    }
                }
            }
        } else {
            b.walker.release(now);
        }
        if click {
            w.attended_at = now;
        }
        click
    })
    .unwrap_or(false);
    if click {
        ui_bridge::post(ui_bridge::WM_APP_AVATAR_CLICKED);
    }
}

/// 窓の重なり順だけを変える（位置・大きさ・フォーカスはそのまま）。
fn raise(hwnd: HWND, after: HWND) {
    // SAFETY: 自分の窓の重なり順を変えるだけ。
    unsafe {
        SetWindowPos(
            hwnd,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
}

/// 今の立ち絵の置き場所を共有の状態に書き、常駐版の UI に知らせる（入力欄がついてくる）。
/// 歩き回っている間は、吹き出しを出している人（いなければ先頭の人）の窓。
fn publish_rect(ui: &Ui) {
    let (surf, walking) = match ui.walk.as_ref() {
        Some(w) => match lead_body(w) {
            Some(b) => (&b.surf, true),
            None => return,
        },
        None => (&ui.main, false),
    };
    let Some(figure) = current_figure(surf) else {
        return;
    };
    let work = monitor_work(figure);
    // 歩いている間は窓の位置だけ動かして描き直さないので、上下・左右の側はここで決め直す（入力欄を正しい側に出すため）
    let (top, left) = if walking {
        place::sides(figure, work)
    } else {
        surf.sides
    };
    let p = place::Placement {
        figure,
        work,
        top,
        left,
    };
    let (changed, quiet) = {
        let mut s = ui.shared.lock().unwrap();
        let changed = s.placement != Some(p);
        s.placement = Some(p);
        // 歩いている間は入力欄を出さないので、毎 tick 知らせない（呼ばれて立ち止まっているときだけ）
        let quiet = (s.walk || s.homing) && s.hold_until.is_none_or(|t| t <= Instant::now());
        (changed, quiet)
    };
    if changed && !quiet {
        ui_bridge::post(ui_bridge::WM_APP_AVATAR_MOVED);
    }
}

/// 入力欄を付ける人: 吹き出しを出している人、いなければ先頭の人。
fn lead_body(w: &WalkRun) -> Option<&Body> {
    w.bodies
        .iter()
        .find(|b| b.surf.last_bubble.is_some())
        .or(w.bodies.first())
}

/// 窓 `surf` に前に描いた立ち絵の、今の画面上の範囲（ドラッグで動いていればその分も）。まだ描いていなければ None。
fn current_figure(surf: &Surface) -> Option<Rect> {
    let (dx, dy, w, h) = surf.fig_off?;
    // SAFETY: 自分の窓の位置を読むだけ。
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(surf.hwnd, &mut rc) };
    Some(Rect {
        x: rc.left + dx,
        y: rc.top + dy,
        w,
        h,
    })
}

fn to_rect(r: RECT) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    }
}

/// そのモニターの作業領域（タスクバーを除いた範囲）。
fn work_of(mon: windows_sys::Win32::Graphics::Gdi::HMONITOR) -> Rect {
    // SAFETY: cbSize を入れた構造体に書いてもらうだけ。
    unsafe {
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..std::mem::zeroed()
        };
        GetMonitorInfoW(mon, &mut mi);
        to_rect(mi.rcWork)
    }
}

/// `r` がいちばん多く重なっているモニター（どこにも重ならなければいちばん近いモニター）の作業領域。
fn monitor_work(r: Rect) -> Rect {
    let rc = RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    };
    // SAFETY: モニターを聞くだけ。
    work_of(unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) })
}

/// 主モニターの作業領域。
fn primary_work() -> Rect {
    // SAFETY: モニターを聞くだけ（(0, 0) は必ず主モニターにある）。
    work_of(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

/// いつもの窓に今度描く立ち絵（幅 `w`・高さ `h`）の画面上の範囲。
/// 初めて描くときは主モニターの、タスクトレイで隅を選び直したときは今いるモニターの、歩いて帰ってきたときは
/// 帰ってきたモニター（`home_work`）の、選んだ隅に置く。
/// それ以外は今の場所のまま（大きさが変わるときは画面の端に近い側をそろえる。ドラッグした位置を保つ）。
fn figure_rect(
    shared: &Mutex<Shared>,
    reserve: i32,
    surf: &Surface,
    home_work: Option<Rect>,
    w: i32,
    h: i32,
) -> Rect {
    let (corner, request) = {
        let mut s = shared.lock().unwrap();
        (s.corner, std::mem::take(&mut s.place_request))
    };
    let current = current_figure(surf);
    let (x, y) = match current {
        Some(old) if !request && home_work.is_none() => {
            place::resize_origin(old, w, h, surf.sides.0, surf.sides.1)
        }
        _ => {
            let work = home_work
                .or(current.map(monitor_work))
                .unwrap_or_else(primary_work);
            place::corner_origin(corner, work, w, h, MARGIN, reserve)
        }
    };
    Rect { x, y, w, h }
}

fn next_rand(rng: &mut u64) -> u64 {
    // xorshift64
    let mut x = *rng;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *rng = x;
    x
}

fn tick(force: bool) {
    let t = super::stats::cycles();
    tick_once(force);
    pace();
    super::stats::TICKS.fetch_add(1, Relaxed);
    super::stats::add(&super::stats::TICK_CY, t);
    super::stats::mark_ui();
}

/// 動いていない間はタイマーを遅くする。動き出す・話し始める・つまむ・音が鳴り出すと、次の tick から速く戻す。
fn pace() {
    UI.with(|u| {
        let mut g = u.borrow_mut();
        let Some(ui) = g.as_mut() else { return };
        let want = tick_interval(paused(), SAVER.get(), is_still(ui, Instant::now()));
        if ui.tick_ms != want {
            ui.tick_ms = want;
            // SAFETY: 自分の窓のタイマーの間隔を変える（同じ番号で置き換わる）・止めるだけ。
            unsafe {
                if want == 0 {
                    KillTimer(ui.main.hwnd, 1);
                } else {
                    SetTimer(ui.main.hwnd, 1, want, None);
                }
            }
        }
    });
}

/// tick の間隔（ms）。0 なら止める。
fn tick_interval(paused: bool, saver: bool, still: bool) -> u32 {
    match (paused, saver, still) {
        (true, _, _) => 0,
        (false, true, true) => TICK_SAVER_MS,
        (false, false, true) => TICK_STILL_MS,
        (false, _, false) => TICK_MS,
    }
}

/// ロック・画面の点灯・省電力が切り替わった: 見えなくなったら tick を止め、見えるようになったら速い tick から始め直す
/// （次の tick で遅くしてよいか決め直す）。右クリックのメニューを出している間などに届いても大丈夫なように、
/// 立ち絵の状態は借りられるときだけ書く。
fn seen_changed() {
    let main = MAIN.get();
    let ms = if paused() { 0 } else { TICK_MS };
    // SAFETY: 自分の窓のタイマーを止める・始めるだけ。
    unsafe {
        if ms == 0 {
            KillTimer(main, 1);
        } else {
            SetTimer(main, 1, ms, None);
        }
    }
    UI.with(|u| {
        if let Ok(mut g) = u.try_borrow_mut()
            && let Some(ui) = g.as_mut()
        {
            ui.tick_ms = ms;
        }
    });
}

/// 誰も動いていない（立っている・眠っているだけ）、話していない、音も鳴っていない。
fn is_still(ui: &Ui, now: Instant) -> bool {
    if DRAGGING.get() {
        return false;
    }
    {
        let s = ui.shared.lock().unwrap();
        if s.thinking
            || s.listening
            || s.speaking.is_some()
            || s.bubble.is_some()
            || s.homing
            || s.walk != ui.walk.is_some()
        {
            return false;
        }
    }
    let Some(w) = ui.walk.as_ref() else {
        return true;
    };
    !w.homing
        && w.loud_at.is_none_or(|t| now - t >= LOUD_HOLD)
        && w.bodies.iter().all(|b| {
            b.pose.is_none_or(|p| {
                !p.moving
                    && p.stride.is_none()
                    && p.tilt.abs() < 0.002
                    && matches!(p.act, Act::Stand | Act::Sleep)
            })
        })
}

fn tick_once(force: bool) {
    UI.with(|u| {
        let mut guard = u.borrow_mut();
        let Some(ui) = guard.as_mut() else { return };
        let mut force = force;
        let now = Instant::now();
        let (
            mut looks,
            hidden,
            bubble,
            topmost,
            place_request,
            walk_on,
            busy,
            hold,
            voice,
            talking,
        ) = {
            let t = super::stats::cycles();
            let mut s = ui.shared.lock().unwrap();
            let b = s.bubble_now(now);
            // 立ち止まるのは会話の間（考え中・聞き取り中・返事を話している）だけ。
            // 自分から話している（通知へのコメント・クリックの雑談など）間は、話しながら歩く
            let busy =
                s.thinking || s.listening || (!s.aside && (s.speaking.is_some() || b.is_some()));
            // 話しかけるために立ち止まっている間に会話が続いたら、終わってから 30 秒まで延ばす
            if busy && s.hold_until.is_some_and(|t| t > now) {
                s.hold_until = Some(now + super::HOLD_FOR_INPUT);
            }
            let hold = s.walk && s.hold_until.is_some_and(|t| t > now);
            // 構ってもらっている（話している・考え中・聞いている・吹き出しがある）
            let talking = s.thinking || s.listening || s.speaking.is_some() || b.is_some();
            let d = decide(&s, now);
            super::stats::add(&super::stats::DECIDE_CY, t);
            (
                d,
                s.hidden,
                b,
                s.topmost,
                s.place_request,
                s.walk,
                busy,
                hold,
                s.speaking.is_some(),
                talking,
            )
        };
        if resize(ui, now) {
            force = true;
        }
        // 歩き回るモードの入り切り。切ったら、歩いておうち（選んである隅）へ帰ってから、いつもの窓に戻る
        match (walk_on, ui.walk.as_mut()) {
            (true, None) => {
                let from = main_feet(ui, &looks);
                start_walk(ui, from, now);
                force = true;
            }
            (true, Some(w)) if w.homing => {
                // 帰っている途中でまた歩き回る
                w.homing = false;
                for b in &mut w.bodies {
                    b.walker.stay(now);
                }
                ui.shared.lock().unwrap().homing = false;
            }
            (false, Some(w)) if !w.homing => {
                if w.bodies.iter().any(|b| b.pose.is_some()) {
                    w.homing = true;
                    ui.shared.lock().unwrap().homing = true;
                } else {
                    ui.walk = None;
                    force = true;
                }
            }
            _ => {}
        }
        if ui.walk.is_none() {
            // 歩いていなかった（読み込めなかったなど）のに「帰る途中」になっていたら下ろして、入力欄を出し直してもらう
            let mut s = ui.shared.lock().unwrap();
            if std::mem::take(&mut s.homing) {
                drop(s);
                ui_bridge::post(ui_bridge::WM_APP_AVATAR_MOVED);
            }
        }
        if ui.walk.as_ref().is_some_and(|w| w.homing) {
            // おうちは先頭の人が今いるモニターの隅。並べた窓に描いたときのそれぞれの足元へ帰る
            let work = ui
                .walk
                .as_ref()
                .and_then(|w| w.bodies.first())
                .and_then(|b| current_figure(&b.surf))
                .map(monitor_work);
            let homes = work.map_or_else(Vec::new, |wk| home_feet(ui, &looks, wk));
            let w = ui.walk.as_mut().unwrap();
            let mut done = true;
            for b in &mut w.bodies {
                if let Some(&(_, h)) = homes.iter().find(|h| h.0 == b.who)
                    && !b.walker.is_home()
                {
                    b.walker.go_home(h);
                    done = false;
                }
            }
            if done {
                // みんな着いた（または帰る先が分からない）→ いつもの窓に戻して、隅にぴったり置く
                ui.walk = None;
                ui.home_work = work;
                let mut s = ui.shared.lock().unwrap();
                s.homing = false;
                s.place_request = true;
                force = true;
            }
        }
        // 入力欄を出しておくか（歩いていない、または呼ばれて立ち止まっている）が変わったら常駐版の UI に知らせる
        let bar_wanted = ui.walk.is_none() || hold;
        if ui.bar_wanted != Some(bar_wanted) {
            ui.bar_wanted = Some(bar_wanted);
            ui_bridge::post(ui_bridge::WM_APP_AVATAR_MOVED);
        }
        // まばたき: 3〜6 秒ごとに 0.12 秒
        for b in 0..ui.blink.len() {
            let bl = &mut ui.blink[b];
            if let Some(until) = bl.until
                && now >= until
            {
                bl.until = None;
            }
            if bl.until.is_none() && now >= bl.next {
                bl.until = Some(now + Duration::from_millis(120));
                bl.next = now + Duration::from_millis(3000 + next_rand(&mut ui.rng) % 3000);
            }
        }
        if ui.topmost != Some(topmost) {
            ui.topmost = Some(topmost);
            ui.raised = Some(now);
            // 常に前面をやめるときも、いったんふつうの窓のいちばん前に置く（急に隠れないように）
            let after = if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            raise(ui.main.hwnd, after);
            // 先頭の人が手前に来るように、奥の人から
            if let Some(w) = ui.walk.as_ref() {
                for b in w.bodies.iter().rev() {
                    raise(b.surf.hwnd, after);
                }
            }
        }
        if ui.walk.is_some() {
            // 歩き回っている間は、いつもの窓を隠して 1 人 1 枚の窓に描く
            if ui.main.shown {
                ui.main.shown = false;
                // SAFETY: 自分の窓を隠すだけ。
                unsafe { ShowWindow(ui.main.hwnd, SW_HIDE) };
            }
            let t = super::stats::cycles();
            step_walk(ui, &looks, now, busy || hold, voice, talking);
            super::stats::add(&super::stats::STEP_CY, t);
            tick_bodies(
                ui,
                &looks,
                hidden,
                topmost,
                bubble,
                force || place_request,
                now,
            );
            return;
        }
        if hidden {
            if ui.main.shown {
                ui.main.shown = false;
                // SAFETY: 自分の窓を隠すだけ。
                unsafe { ShowWindow(ui.main.hwnd, SW_HIDE) };
            }
            return;
        }
        // 常に前面のとき、吹き出しを出している間は前に出し直す。前面の窓どうしは後から前に出たものが上に来るので、
        // 通知のトーストやほかのアプリの「常に手前」の窓に吹き出しが隠されたままにならないように。
        if topmost
            && bubble.is_some()
            && (bubble != ui.main.last_bubble || ui.raised.is_none_or(|t| now - t >= RAISE_EVERY))
        {
            ui.raised = Some(now);
            raise(ui.main.hwnd, HWND_TOPMOST);
        }
        for l in &mut looks {
            l.blink = ui.blink[l.who].until.is_some();
        }
        if force
            || place_request
            || !ui.main.shown
            || ui.main.last.as_ref() != Some(&looks)
            || ui.main.last_bubble != bubble
        {
            render_main(ui, &looks, bubble.as_ref());
            ui.main.last = Some(looks);
            ui.main.last_bubble = bubble;
        }
        if !ui.main.shown {
            ui.main.shown = true;
            // SAFETY: 自分の窓を（フォーカスを取らずに）見せるだけ。
            unsafe { ShowWindow(ui.main.hwnd, SW_SHOWNOACTIVATE) };
        }
    });
}

/// 歩き回っているキャラの窓をそれぞれ描く（絵が同じなら位置だけ動かす）。
fn tick_bodies(
    ui: &mut Ui,
    looks: &[Look],
    hidden: bool,
    topmost: bool,
    bubble: Option<Bubble>,
    force: bool,
    now: Instant,
) {
    let Ui {
        walk,
        fonts,
        blink,
        overlap,
        raised,
        ..
    } = &mut *ui;
    let Some(w) = walk.as_mut() else { return };
    // 吹き出しは話している人の窓に（状態の知らせ・見えていない人の発言なら先頭の人）
    let speaker = bubble
        .as_ref()
        .and_then(|b| b.who.as_deref())
        .and_then(|id| w.figures.iter().position(|f| f.id == id))
        .and_then(|who| w.bodies.iter().position(|b| b.who == who))
        .unwrap_or(0);
    // 掛け合いでキャラの 1 人が話していれば、もう 1 人はその人の方を見る
    let talker = bubble
        .as_ref()
        .and_then(|b| b.who.as_deref())
        .and_then(|id| w.figures.iter().position(|f| f.id == id))
        .and_then(|who| w.bodies.iter().position(|b| b.who == who))
        .filter(|_| w.bodies.len() == 2);
    let c = cursor();
    let apart = w.pair.lead().is_none() && w.bodies.len() == 2;
    let feet: Vec<f64> = w.bodies.iter().map(|b| b.walker.feet().0).collect();
    let since = w.since;
    // 脚・腕を切り分けた立ち絵なら、歩いている間は脚のコマが変わるたびに描き直す
    let rigged = w
        .figures
        .iter()
        .any(|f| f.legs.is_some() || !f.arms.is_empty());
    for i in 0..w.bodies.len() {
        let b = &mut w.bodies[i];
        let Some(p) = b.pose else { continue };
        let Some(mut look) = looks.iter().find(|l| l.who == b.who).cloned() else {
            continue;
        };
        // コマ素材があれば、動作を始めてからの時間でコマを選ぶ
        if b.act.is_none_or(|(a, _)| a != p.act) {
            b.act = Some((p.act, now));
        }
        let fig = &w.figures[b.who];
        if let (Some(fr), Some((a, t0))) = (&fig.frames, b.act) {
            look.frame = fr.pick(super::frames::act_name(a), (now - t0).as_millis() as u64);
        }
        // 絵が向いている側と進む向きが違うときだけ反転する
        look.flip = match fig.facing {
            Facing::Left => p.facing_right,
            Facing::Right => !p.facing_right,
            Facing::Front => false,
        };
        if !fig.face.gaze.is_empty() {
            let (fw, fh) = (fig.sprite.w as f64, fig.sprite.h as f64);
            let head = (p.x as f64 + fw / 2.0, p.y as f64 + fh * 0.3);
            // ばらばらのとき、12 秒に 2 秒ほど相手の方を見る（2 人でずらす）
            let glance = (now - since).as_secs() + 6 * b.who as u64;
            let partner = (apart && glance % 12 < 2).then(|| feet[1 - i]);
            let listen = talker.filter(|&t| t != i).map(|t| feet[t]);
            look.gaze = screen_gaze(&p, head, fh, (c.x as f64, c.y as f64), listen, partner)
                .map(|g| drawn_gaze(g, look.flip));
        }
        // 動きに合わせた顔（話している・考え中・聞いている間はそちらが優先）
        // 窓の上の顔は、パックにその名前（eager など）があればそれ、無ければ近い表情
        if look.mood == "idle"
            && let Some(m) = act_face(p.act)
                .filter(|n| fig.face.mood_names().any(|k| k == *n))
                .or_else(|| act_mood(p.act))
        {
            look.mood = m.into();
        }
        // 夜は、ふだんの顔の代わりに眠そうな顔（パックに sleepy があれば）
        if w.night && look.mood == "idle" && fig.face.mood_names().any(|k| k == "sleepy") {
            look.mood = "sleepy".into();
        }
        // 眠っているときは閉じ目
        look.blink = blink[b.who].until.is_some() || p.act == Act::Sleep;
        let bub = bubble.clone().filter(|_| i == speaker);
        // 傾き・つぶしが変わったら描き直す（0.005 ラジアン・0.5% 刻み。ゆっくり揺れている間は描き直しが減る）
        let frame = p
            .stride
            .filter(|_| rigged)
            .map_or(-1, |c| (c * STRIDE_FRAMES as f64).floor() as i32);
        let key = (!p.is_plain() || frame >= 0).then(|| {
            // 音に合わせて揺れている・うなずいている間は刻みを粗く（描き直しを 1 秒に十数回に抑える）
            let fine = if matches!(p.act, Act::Dance | Act::Nod | Act::Walk) {
                100.0
            } else {
                200.0
            };
            [
                (p.tilt * fine).round() as i32,
                (p.squash * 200.0).round() as i32,
                p.pivot.0.round() as i32,
                p.pivot.1.round() as i32,
                frame,
            ]
        });
        let mut redraw = force;
        if key != b.tf_key {
            b.tf_key = key;
            redraw = true;
        }
        if hidden || b.fs_hidden {
            if b.surf.shown {
                b.surf.shown = false;
                // SAFETY: 自分の窓を隠すだけ。
                unsafe { ShowWindow(b.surf.hwnd, SW_HIDE) };
            }
            continue;
        }
        // 常に前面のとき、吹き出しを出している人は前に出し直す（もう 1 人より手前にも来る）
        if topmost
            && bub.is_some()
            && (bub != b.surf.last_bubble || raised.is_none_or(|t| now - t >= RAISE_EVERY))
        {
            *raised = Some(now);
            raise(b.surf.hwnd, HWND_TOPMOST);
        }
        let look = vec![look];
        if redraw
            || !b.surf.shown
            || b.surf.last.as_ref() != Some(&look)
            || b.surf.last_bubble != bub
        {
            render_body(fonts, w, i, *overlap, &look, bub.as_ref());
            let b = &mut w.bodies[i];
            b.surf.last = Some(look);
            b.surf.last_bubble = bub;
        } else {
            let t = super::stats::cycles();
            move_to_pose(&w.bodies[i]);
            super::stats::add(&super::stats::MOVE_CY, t);
        }
        let b = &mut w.bodies[i];
        if !b.surf.shown {
            b.surf.shown = true;
            // SAFETY: 自分の窓を（フォーカスを取らずに）見せるだけ。
            unsafe { ShowWindow(b.surf.hwnd, SW_SHOWNOACTIVATE) };
        }
    }
    let t = super::stats::cycles();
    publish_rect(ui);
    super::stats::add(&super::stats::PUB_CY, t);
}

/// 大きさが選び直されていたら、変わった人の立ち絵を読み直す。歩いていれば、今いる場所から新しい大きさで歩き出す。
/// 読み直したら true（描き直す）。
fn resize(ui: &mut Ui, now: Instant) -> bool {
    let sizes = ui.shared.lock().unwrap().sizes.clone();
    if sizes == ui.sizes {
        return false;
    }
    for (i, p) in ui.walk_setup.packs.iter().enumerate() {
        if size::percent(&sizes, &p.id) == size::percent(&ui.sizes, &p.id) {
            continue;
        }
        match super::load_figure(p, ui.base_height, size::factor(&sizes, &p.id)) {
            Ok(f) => ui.figures[i] = f,
            Err(e) => eprintln!("[アバター] 立ち絵を読み直せません: {e}"),
        }
    }
    ui.sizes = sizes;
    // 見た目（表情）が同じでも描き直す
    ui.main.last = None;
    if let Some(w) = ui.walk.take() {
        if w.homing {
            // 帰る途中なら、すぐおうちに置く
            let mut s = ui.shared.lock().unwrap();
            s.homing = false;
            s.place_request = true;
        } else {
            let from = w.bodies.iter().map(|b| (b.who, b.walker.feet())).collect();
            drop(w);
            start_walk(ui, from, now);
        }
    }
    true
}

/// 歩き回るモードを始める: 立ち絵を歩き用の大きさで読み直し、`from`（キャラの番号と足元の真ん中。
/// ふつうは、いつもの窓に並んでいた場所）から 1 人ずつ歩き出す。読めなければ歩かない（設定を戻す）。
fn start_walk(ui: &mut Ui, from: Vec<(usize, (f64, f64))>, now: Instant) {
    let t = Instant::now();
    let figures = ui
        .walk_setup
        .packs
        .iter()
        .map(|p| {
            let size = size::factor(&ui.sizes, &p.id);
            let load = |own| super::load_walk_figure(p, ui.walk_setup.height, size, own);
            let own = ui.walk_setup.own_look;
            load(own).or_else(|e| {
                // 歩き用の立ち絵が読めなければ、いつもの立ち絵で歩く
                eprintln!("[アバター] 歩き用の立ち絵を読めません: {e}");
                if own { load(false) } else { Err(e) }
            })
        })
        .collect::<Result<Vec<_>, _>>();
    let figures = match figures {
        Ok(f) if f.len() == ui.figures.len() => {
            // パックの歩き用の立ち絵、またはいつもの立ち絵（腕・脚の部品があれば振る。無ければ全体をゆらす）
            f.into_iter()
                .map(|(g, done)| {
                    if !done.is_empty() {
                        eprintln!("[アバター] {} の{}を使います", g.name, done.join("・"));
                    }
                    g
                })
                .collect()
        }
        Ok(_) => {
            eprintln!("[アバター] 歩き用の立ち絵の数が合いません");
            ui.shared.lock().unwrap().walk = false;
            return;
        }
        Err(e) => {
            eprintln!("[アバター] 歩き用の立ち絵を読めません: {e}");
            ui.shared.lock().unwrap().walk = false;
            return;
        }
    };
    eprintln!(
        "[アバター] 歩き用の立ち絵を読みました（{} ms）",
        t.elapsed().as_millis()
    );
    // SAFETY: 自分の窓の DPI を聞くだけ。
    let dpi = unsafe { GetDpiForWindow(ui.main.hwnd) }.max(96);
    let seed = ui.rng ^ now.elapsed().as_nanos() as u64 ^ 0xA076_1D64_78BD_642F;
    let mut run = WalkRun {
        homing: false,
        figures,
        bodies: Vec::new(),
        pair: walk::Pair::new(ui.walk_setup.pair, ui.overlap as f64, now, seed ^ 0x5555),
        screens: Vec::new(),
        screens_at: None,
        blocked: Vec::new(),
        checked_at: None,
        away: false,
        meter: music::Meter::new(),
        beat: music::Beat::new(),
        typing: walk::TypeSense::new(),
        typed_at: None,
        last_input: 0,
        last_cursor: (0, 0),
        attended_at: now,
        perched_at: None,
        rng: seed | 1,
        dpi,
        since: now,
        loud_at: None,
        meter_turn: 0,
        night: false,
        post: None,
        ledge_next: now + Duration::from_secs(LEDGE_GAP.0),
    };
    // 先頭の人が手前に来るように、奥の人の窓から作る
    for &(who, feet) in from.iter().rev() {
        add_body(&mut run, who, feet, ui.walk_setup.activity, ui.topmost, now);
    }
    run.bodies.sort_by_key(|b| b.who);
    ui.walk = Some(run);
}

/// キャラ 1 人分の窓と歩き手を足す（足元の真ん中 `feet` から）。
fn add_body(
    run: &mut WalkRun,
    who: usize,
    feet: (f64, f64),
    activity: walk::Activity,
    topmost: Option<bool>,
    now: Instant,
) {
    let f = &run.figures[who];
    let (w, h) = (f.sprite.w as i32, f.sprite.h as i32);
    let hwnd = create_window(&f.name);
    if hwnd.is_null() {
        eprintln!("[アバター] {} の窓を作れませんでした", f.name);
        return;
    }
    if let Some(t) = topmost {
        raise(hwnd, if t { HWND_TOPMOST } else { HWND_TOP });
    }
    let fig = Rect {
        x: (feet.0 - w as f64 / 2.0).round() as i32,
        y: feet.1.round() as i32 - h,
        w,
        h,
    };
    let speed = walk::SPEED_96 * run.dpi as f64 / 96.0;
    let seed = next_rand(&mut run.rng);
    run.bodies.push(Body {
        who,
        surf: Surface::new(hwnd, false),
        walker: {
            let mut w = Walker::new(fig, speed, activity, now, seed);
            w.set_waddle(f.waddles());
            w
        },
        pose: None,
        tf_key: None,
        tf_off: (0, 0),
        grab: None,
        grab_perch: false,
        pet: walk::PetSense::new(),
        fs_hidden: false,
        perch: None,
        act: None,
    });
}

/// いつもの窓に並べて描いている立ち絵の、それぞれの足元の真ん中。まだ描いていなければ主モニターの右下あたり。
fn main_feet(ui: &Ui, looks: &[Look]) -> Vec<(usize, (f64, f64))> {
    let (_, _, placed) = layout_of(&ui.figures, ui.overlap, looks);
    let origin = current_figure(&ui.main).map(|r| (r.x, r.y));
    let wa = primary_work();
    placed
        .iter()
        .map(|&(who, px, py)| {
            let s = &ui.figures[who].sprite;
            let at = match origin {
                Some((x, y)) => (
                    (x + px) as f64 + s.w as f64 / 2.0,
                    (y + py + s.h as i32) as f64,
                ),
                None => ((wa.right() - 300 + px) as f64, (wa.bottom() - 40) as f64),
            };
            (who, at)
        })
        .collect()
}

/// おうち（作業領域 `work` の選んである隅）に、いつもの窓で並べて描いたときの、それぞれの足元の真ん中。
fn home_feet(ui: &Ui, looks: &[Look], work: Rect) -> Vec<(usize, (f64, f64))> {
    let (w, h, placed) = layout_of(&ui.figures, ui.overlap, looks);
    let corner = ui.shared.lock().unwrap().corner;
    let (x, y) = place::corner_origin(corner, work, w, h, MARGIN, ui.reserve);
    placed
        .iter()
        .map(|&(who, px, py)| {
            let s = &ui.figures[who].sprite;
            (
                who,
                (
                    (x + px) as f64 + s.w as f64 / 2.0,
                    (y + py + s.h as i32) as f64,
                ),
            )
        })
        .collect()
}

/// 歩き手たちを 1 tick 進める。
/// `busy`: 会話中・呼ばれて立ち止まっている。`voice`: キャラが声で話している（自分の声には合わせて揺れない）。
/// `talking`: 構ってもらっている（話している・考え中・聞いている・吹き出しがある）。
fn step_walk(ui: &mut Ui, looks: &[Look], now: Instant, busy: bool, voice: bool, talking: bool) {
    let music_on = ui.walk_setup.music;
    let company_on = ui.walk_setup.company;
    let activity = ui.walk_setup.activity;
    let attention = ui.walk_setup.attention;
    let ledges_on = ui.walk_setup.ledges;
    let bench = ui.walk_setup.bench;
    let night_hours = ui.walk_setup.night;
    let own = ui.main.hwnd;
    let topmost = ui.topmost;
    // 外からの合図: ゲーム中（観戦）・真ん中へ出てきて話す（休憩のすすめ）・跳ねて知らせる（Steam のフレンド）
    let (gaming, forward, cue) = {
        let mut s = ui.shared.lock().unwrap();
        (
            s.gaming,
            s.forward_until.is_some_and(|t| t > now),
            s.cue.take(),
        )
    };
    let Some(w) = ui.walk.as_mut() else { return };
    // 見えているキャラが変わった（モードの切替）→ 窓を減らす・足す（足す人は、今いる人の隣から）
    w.bodies.retain(|b| looks.iter().any(|l| l.who == b.who));
    for l in looks {
        if !w.bodies.iter().any(|b| b.who == l.who) {
            let at = match w.bodies.first() {
                Some(b) => {
                    let f = b.walker.feet();
                    (f.0 + 40.0, f.1)
                }
                None => {
                    let wa = primary_work();
                    ((wa.right() - 300) as f64, (wa.bottom() - 40) as f64)
                }
            };
            add_body(w, l.who, at, activity, topmost, now);
        }
    }
    w.bodies.sort_by_key(|b| b.who);
    // 立ち絵の大きさを歩き手に教える
    for b in w.bodies.iter_mut() {
        let s = &w.figures[b.who].sprite;
        b.walker.resize(s.w as i32, s.h as i32);
    }
    if w.screens_at.is_none_or(|t| now - t >= SCREENS_EVERY) {
        w.screens = enum_screens();
        w.screens_at = Some(now);
    }
    let checked = w.checked_at.is_none_or(|t| now - t >= CHECK_EVERY);
    if checked {
        w.checked_at = Some(now);
        // 省電力がオンの間も眠る（歩き回らない）
        w.away = !bench && (idle_ms() >= AWAY_MS || SAVER.get());
        // 夜は眠そうにする
        let night = night_hours.is_some_and(|n| is_night(local_hour(), n));
        if night != w.night {
            w.night = night;
            eprintln!(
                "[アバター] {}",
                if night {
                    "夜なので眠そうにします"
                } else {
                    "朝になりました"
                }
            );
        }
        for b in w.bodies.iter_mut() {
            b.walker.set_night(night);
        }
        w.blocked = match fullscreen_monitor(own) {
            Some(m) => w
                .screens
                .iter()
                .enumerate()
                .filter(|(_, s)| s.full == m)
                .map(|(i, _)| i)
                .collect(),
            None => Vec::new(),
        };
    }
    if busy || talking {
        w.attended_at = now;
    }
    // 鳴っている音の拍（自分が話している間・設定で切っているときは聞かない）
    // 静かな間（音が止んで LOUD_HOLD たった）は 3 回に 1 回だけ読む（鳴り出しは 0.1 秒ほど遅れて気づく）
    w.meter_turn = w.meter_turn.wrapping_add(1);
    let loud = w.loud_at.is_some_and(|t| now - t < LOUD_HOLD);
    let groove = if music_on && !voice && !loud && w.meter_turn % METER_QUIET_EVERY != 0 {
        None
    } else {
        let tm = super::stats::cycles();
        let peak = (music_on && !voice).then(|| w.meter.peak(now)).flatten();
        super::stats::add(&super::stats::MUSIC_CY, tm);
        if peak.is_some_and(|p| p >= music::QUIET) {
            w.loud_at = Some(now);
        }
        match peak {
            Some(p) => w.beat.feed(p, now),
            None => {
                w.beat.reset();
                None
            }
        }
    };
    for b in w.bodies.iter_mut() {
        b.walker.set_groove(groove);
    }
    // 2 人のつきあい方（一緒なら、ついて行く方の行き先を決める）
    {
        let mut ws: Vec<&mut Walker> = w.bodies.iter_mut().map(|b| &mut b.walker).collect();
        w.pair.step(&mut ws, &w.screens, now);
    }
    // 作業のお供: 0.25 秒ごとに、キーボードを打っているか（カーソルが動かないのに入力がある）を見る。
    // 窓のそばへ行くのは先頭の人（一緒なら先に歩く方。もう 1 人はついて来る）
    let lead = w.pair.lead().filter(|&l| l < w.bodies.len()).unwrap_or(0);
    if company_on && w.typed_at.is_none_or(|t| now - t >= TYPE_EVERY) {
        w.typed_at = Some(now);
        let input = last_input_tick();
        let c = cursor();
        let (typing, working) =
            w.typing
                .feed(input != w.last_input, (c.x, c.y) != w.last_cursor, now);
        w.last_input = input;
        w.last_cursor = (c.x, c.y);
        let size = w.bodies.get(lead).map(|b| {
            let s = &w.figures[b.who].sprite;
            (s.w as i32, s.h as i32)
        });
        let spot = working
            .then_some(size)
            .flatten()
            .and_then(|(sw, sh)| company_spot(own, sw, sh))
            .map(|(spot, face_right)| walk::Company {
                spot,
                face_right,
                typing,
                watch: false,
            });
        for (i, b) in w.bodies.iter_mut().enumerate() {
            b.walker.set_company(if i == lead { spot } else { None });
        }
    } else if !company_on {
        for b in w.bodies.iter_mut() {
            b.walker.set_company(None);
        }
    }
    // 観戦・休憩のすすめの立つ場所（1 秒ごとに決め直す）。作業のお供より先。行くのは先頭の人（一緒ならもう 1 人はついて来る）
    if checked {
        let size = w.bodies.get(lead).map(|b| {
            let s = &w.figures[b.who].sprite;
            (s.w as i32, s.h as i32)
        });
        w.post = match size {
            Some((sw, sh)) if forward => w.bodies.get(lead).and_then(|b| {
                let (x, y) = b.walker.feet();
                let s = w.screens.iter().find(|s| s.contains(x, y - 1.0))?;
                center_spot(s.work, sw, sh)
            }),
            Some((sw, sh)) if gaming => game_spot(own, sw, sh),
            _ => None,
        }
        .map(|(spot, face_right)| walk::Company {
            spot,
            face_right,
            typing: false,
            watch: !forward,
        });
    }
    if let Some(p) = w.post {
        for (i, b) in w.bodies.iter_mut().enumerate() {
            b.walker.set_company((i == lead).then_some(p));
        }
    }
    // 跳ねて知らせる・くるっと回る
    if let Some(kind) = cue {
        for b in w.bodies.iter_mut() {
            b.walker.play_now(kind, &w.screens, now);
        }
    }
    // 窓の上でカーソルがタイトルバーの足元に来た（タブやボタンを押そうとしている）→ 横へ避ける。避ける場所が無ければ降りる
    let c = cursor();
    let cur = (c.x as f64, c.y as f64);
    let scale = w.dpi as f64 / 96.0;
    for i in 0..w.bodies.len() {
        let b = &w.bodies[i];
        let Some(pw) = b.perch else { continue };
        if !b.walker.perch_settled() || b.grab.is_some() {
            continue;
        }
        let s = &w.figures[b.who].sprite;
        let half = s.w as f64 / 2.0 * DODGE_BODY;
        let feet = b.walker.feet();
        if !under_feet(cur, feet, half, DODGE_BAR * scale) {
            continue;
        }
        // 同じ窓に乗っているもう 1 人とは重ならない
        let others: Vec<(f64, f64)> = w
            .bodies
            .iter()
            .enumerate()
            .filter(|&(j, o)| j != i && o.perch.is_some_and(|p| p.hwnd == pw.hwnd))
            .map(|(_, o)| {
                let os = &w.figures[o.who].sprite;
                (o.walker.feet().0, w.pair.gap(s.w as f64, os.w as f64))
            })
            .collect();
        let span = if pw.ledge {
            ledge_span(pw.rect, s.w as i32, s.h as i32, w.dpi)
        } else {
            perch_span(pw.rect, s.w as i32, s.h as i32, w.dpi)
        };
        let to = span.and_then(|(lo, hi)| {
            dodge_x(feet.0, cur.0, half + DODGE_CLEAR * scale, (lo, hi), &others)
        });
        let b = &mut w.bodies[i];
        match to {
            Some(x) => {
                if b.walker.perch_dodge(x, now) {
                    b.perch = Some(PerchWin {
                        rel: x - pw.rect.x as f64,
                        ..pw
                    });
                }
            }
            None => {
                b.walker.unperch(&w.screens, now);
                b.perch = None;
            }
        }
    }
    // 前面の窓の上に乗っている人: 窓が動いたら一緒に動く。別の窓に切り替えた・閉じた・最小化・最大化したら降りる。
    // クリックされたら、話し終わってから降りる
    for b in w.bodies.iter_mut() {
        if !b.walker.is_perched() {
            b.perch = None;
            continue;
        }
        let Some(pw) = b.perch else { continue };
        let s = &w.figures[b.who].sprite;
        let at = if pw.ledge {
            // ふち: 前面でなくてもよい。足元が別の窓に隠れたら降りる（1 秒ごとに見る）
            let x = b.walker.feet().0;
            let half = s.w as f64 / 2.0;
            ledge_window(pw.hwnd)
                .filter(|&r| !checked || r != pw.rect || edge_visible(pw.hwnd, x, r.y, half))
                .and_then(|r| {
                    let (lo, hi) = ledge_span(r, s.w as i32, s.h as i32, w.dpi)?;
                    Some((r, ((r.x as f64 + pw.rel).clamp(lo, hi), r.y as f64)))
                })
        } else {
            perch_rect(pw.hwnd).and_then(|r| {
                perch_spot(r, s.w as i32, s.h as i32, w.dpi, Some(pw.rel), 0.0)
                    .map(|spot| (r, spot))
            })
        };
        let leave = match at {
            Some((r, spot)) => {
                if r != pw.rect {
                    b.walker.perch_moved(spot);
                    b.perch = Some(PerchWin { rect: r, ..pw });
                }
                b.walker.perch_clicked_at().is_some_and(|c| {
                    (now - c >= PERCH_TALK && !talking) || now - c >= PERCH_TALK_MAX
                })
            }
            None => true,
        };
        if leave {
            b.walker.unperch(&w.screens, now);
            b.perch = None;
        }
    }
    // 構ってほしい: しばらく構ってもらえていなければ、前面の窓の上へ跳んで乗る（1 時間に 1 回まで。1 人だけ）
    if checked
        && let Some(att) = attention
        && !busy
        && !talking
        && !w.away
        && !w.homing
        && w.blocked.is_empty()
        && now - w.attended_at >= att
        && w.perched_at.is_none_or(|t| now - t >= PERCH_GAP)
        && w.bodies.iter().all(|b| !b.walker.is_perched())
    {
        let pick = (next_rand(&mut w.rng) % 1000) as f64 / 1000.0;
        let ready: Vec<usize> = (0..w.bodies.len())
            .filter(|&i| w.bodies[i].walker.can_perch())
            .collect();
        let mut ok = false;
        let both = ready.len() == 2 && next_rand(&mut w.rng).is_multiple_of(PERCH_BOTH);
        if let Some((hwnd, r)) = (!ready.is_empty()).then(|| perch_target(own)).flatten() {
            // 2 人そろって: 並んで立てる幅があれば（左に立つ人はくじ）
            let mut spots: Vec<(usize, (f64, f64))> = Vec::new();
            if both {
                let (l, rt) = if next_rand(&mut w.rng) % 2 == 1 {
                    (ready[1], ready[0])
                } else {
                    (ready[0], ready[1])
                };
                let a = &w.figures[w.bodies[l].who].sprite;
                let b = &w.figures[w.bodies[rt].who].sprite;
                let gap = w.pair.gap(a.w as f64, b.w as f64);
                if let (Some(sa), Some(sb)) = (
                    perch_span(r, a.w as i32, a.h as i32, w.dpi),
                    perch_span(r, b.w as i32, b.h as i32, w.dpi),
                ) && let Some([x0, x1]) = pair_spots(sa, sb, gap, pick)
                {
                    spots = vec![(l, (x0, r.y as f64)), (rt, (x1, r.y as f64))];
                }
            }
            if spots.is_empty() {
                let i = ready[(next_rand(&mut w.rng) % ready.len() as u64) as usize];
                let s = &w.figures[w.bodies[i].who].sprite;
                if let Some(spot) = perch_spot(r, s.w as i32, s.h as i32, w.dpi, None, pick) {
                    spots.push((i, spot));
                }
            }
            for (i, spot) in spots {
                let b = &mut w.bodies[i];
                if b.walker.perch(spot, now) {
                    b.perch = Some(PerchWin {
                        hwnd,
                        rel: spot.0 - r.x as f64,
                        rect: r,
                        ledge: false,
                    });
                    ok = true;
                }
            }
            if ok {
                eprintln!("[アバター] 構ってほしくて、前面の窓の上に乗ります");
            }
        }
        // 乗れる窓が無ければ、少ししてからまた見る
        w.perched_at = Some(if ok {
            now
        } else {
            now.checked_sub(PERCH_GAP - PERCH_RETRY).unwrap_or(now)
        });
    }
    // 窓のふちを渡り歩く（1 秒ごと）
    if checked && ledges_on {
        step_ledges(w, own, now, busy || talking);
    }
    for b in w.bodies.iter_mut() {
        let pose = b.walker.step(now, &w.screens, busy, w.away, &w.blocked);
        b.pose = Some(pose);
        // 足元の真ん中が全画面のモニターの上なら隠れる
        let cx = pose.x + w.figures[b.who].sprite.w as i32 / 2;
        b.fs_hidden = w.blocked.iter().any(|&i| {
            let f = w.screens[i].full;
            cx >= f.x && cx < f.right()
        });
    }
}

/// 見る向き（画面で）: 歩く・跳ぶ → 進む向き、窓をのぞき込む → 下、`listen`（話している相手の足元の x）があればその方、
/// カーソルが近ければその方、`partner`（相手の足元の x）があればその方。正面を見るなら None。`head` は頭のあたり、`size` は背丈。
fn screen_gaze(
    p: &Pose,
    head: (f64, f64),
    size: f64,
    cursor: (f64, f64),
    listen: Option<f64>,
    partner: Option<f64>,
) -> Option<Gaze> {
    let ahead = if p.facing_right {
        Gaze::Right
    } else {
        Gaze::Left
    };
    match p.act {
        // 観戦は遊んでいる窓の方（向いている方）を見る
        Act::Walk | Act::Jump | Act::Watch => return Some(ahead),
        Act::Peek => return Some(Gaze::Down),
        Act::Sleep | Act::Held | Act::Struggle | Act::Play | Act::Joy | Act::Eager => return None,
        _ => {}
    }
    let toward = |x: f64| if x > head.0 { Gaze::Right } else { Gaze::Left };
    if let Some(x) = listen {
        return Some(toward(x));
    }
    let (dx, dy) = (cursor.0 - head.0, cursor.1 - head.1);
    let d = dx.hypot(dy);
    if d < size * 2.5 && d > size * 0.2 {
        return Some(if dy.abs() > dx.abs() * 1.2 {
            if dy < 0.0 { Gaze::Up } else { Gaze::Down }
        } else if dx > 0.0 {
            Gaze::Right
        } else {
            Gaze::Left
        });
    }
    partner.map(toward)
}

/// 画面での見る向きを、絵に描いてある向きに直す（反転して描くときは左右が入れ替わる）。
fn drawn_gaze(g: Gaze, flip: bool) -> Gaze {
    match (g, flip) {
        (Gaze::Left, true) => Gaze::Right,
        (Gaze::Right, true) => Gaze::Left,
        _ => g,
    }
}

/// 動きに合わせた顔（`[faces.*]` の名前。無いパックはふだんの顔になる）。
/// 窓の上で構ってほしいときの顔の名前（パックの `[walk.faces.*]` にあれば使う。無ければ `act_mood` の近い表情）。
fn act_face(a: Act) -> Option<&'static str> {
    match a {
        Act::Eager => Some("eager"),
        Act::Peek => Some("peek"),
        Act::Pout => Some("pout"),
        Act::Dejected => Some("dejected"),
        Act::Watch => Some("watch"),
        _ => None,
    }
}

fn act_mood(a: Act) -> Option<&'static str> {
    match a {
        Act::Stand | Act::Walk | Act::Nod => None,
        Act::Land => Some("fun"),
        Act::Held => Some("surprised"),
        Act::Struggle => Some("sulky"),
        Act::Petted => Some("happy"),
        Act::Play => Some("fun"),
        Act::Dance => Some("happy"),
        // 構ってほしい: 跳ぶ・わくわく → 窓をのぞき込む → むくれる → しょんぼり。クリックされたら笑顔
        Act::Jump | Act::Eager => Some("fun"),
        Act::Peek => Some("listening"),
        Act::Pout => Some("sulky"),
        Act::Dejected => Some("sad"),
        Act::Joy => Some("happy"),
        // ゲームの観戦: 見入っている顔（パックに watch が無ければ）
        Act::Watch => Some("listening"),
        // 眠っているときは閉じ目（まばたきの目）にする。顔はふだんのまま
        Act::Sleep => None,
    }
}

/// 窓を歩き手の位置へ動かす（絵は送り直さない）。
fn move_to_pose(b: &Body) {
    let (Some((dx, dy, _, _)), Some(cur), Some(p)) =
        (b.surf.fig_off, current_figure(&b.surf), b.pose)
    else {
        return;
    };
    // 回した絵の範囲の左上（前に描いたときと同じ傾きなので、ずれも同じ）
    let (x, y) = (p.x + b.tf_off.0, p.y + b.tf_off.1);
    if (cur.x, cur.y) == (x, y) {
        return;
    }
    super::stats::MOVES.fetch_add(1, Relaxed);
    // 重ねた窓は UpdateLayeredWindow で位置だけ変えられる（絵は送り直さない）。SetWindowPos より軽い
    let pt = POINT {
        x: x - dx,
        y: y - dy,
    };
    // SAFETY: 自分の窓の位置だけを変える（大きさ・絵・重なり順・フォーカスはそのまま）。
    unsafe {
        UpdateLayeredWindow(
            b.surf.hwnd,
            std::ptr::null_mut(),
            &pt,
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
        );
    }
}

/// モニターの一覧（全体と作業領域）。
fn enum_screens() -> Vec<Screen> {
    unsafe extern "system" fn each(
        mon: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> windows_sys::core::BOOL {
        // SAFETY: data は enum_screens の Vec へのポインタ。cbSize を入れた構造体に書いてもらう。
        unsafe {
            let out = &mut *(data as *mut Vec<Screen>);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            if GetMonitorInfoW(mon, &mut mi) != 0 {
                out.push(Screen {
                    full: to_rect(mi.rcMonitor),
                    work: to_rect(mi.rcWork),
                });
            }
        }
        1
    }
    let mut out: Vec<Screen> = Vec::new();
    // SAFETY: コールバックはこの呼び出しの間だけ out を使う。
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(each),
            &mut out as *mut Vec<Screen> as LPARAM,
        );
    }
    out
}

/// 最後にキーボードかマウスを触ってからの時間（ms）。
/// 最後に入力（キー・マウス）があった時刻（起動からの ms）。
fn last_input_tick() -> u32 {
    let mut li = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: cbSize を入れた構造体に書いてもらうだけ。
    unsafe { GetLastInputInfo(&mut li) };
    li.dwTime
}

/// 作業のお供の立つ場所: 前面の窓（キーボードを打っている窓）のすぐ横の、窓の下端の高さ。
/// 窓の外に立ち絵の幅の余裕がある側（右を先に見る）。最大化している・余裕が無い・自分の窓・デスクトップなら None
/// （窓の中に立って作業の邪魔をしない）。戻り値は足元の真ん中と、そこで窓の方を向くと右向きか。
fn company_spot(own: HWND, w: i32, h: i32) -> Option<((f64, f64), bool)> {
    // SAFETY: 前面の窓の持ち主・種類・位置を聞くだけ。
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == own || IsIconic(fg) != 0 || IsZoomed(fg) != 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == GetCurrentProcessId() {
            return None; // 入力欄・会話窓（キャラに話しかけている）
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        // 見えている枠（Windows 11 の見えない影の分を除く）
        let mut rc: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(fg, &mut rc) == 0
        {
            return None;
        }
        let win = to_rect(rc);
        let work = monitor_work(win);
        let gap = 6;
        let feet = win.bottom().min(work.bottom());
        if feet - h < work.y {
            return None;
        }
        if win.right() + gap + w <= work.right() {
            Some((((win.right() + gap + w / 2) as f64, feet as f64), false))
        } else if win.x - gap - w >= work.x {
            Some((((win.x - gap - w / 2) as f64, feet as f64), true))
        } else {
            None
        }
    }
}

/// 休憩のすすめで出てくる所: 作業領域 `work` の真ん中の下（足元の真ん中と、向きは左）。頭が入らなければ None。
fn center_spot(work: Rect, _w: i32, h: i32) -> Option<((f64, f64), bool)> {
    let feet = work.bottom() - work.h / 6;
    (feet - h >= work.y).then_some((((work.x + work.w / 2) as f64, feet as f64), false))
}

/// ゲームの観戦で立つ所: 前面の窓（ゲーム）の横の、空いている方。横に入る余裕が無ければ（最大化・大きな窓）、
/// 窓の広い方の側の作業領域の下の隅。戻り値は足元の真ん中と、そこで窓の方を向くと右向きか。全画面なら隠れるので None。
fn game_spot(own: HWND, w: i32, h: i32) -> Option<((f64, f64), bool)> {
    // SAFETY: 前面の窓の持ち主・位置を聞くだけ。
    let win = unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == own || IsIconic(fg) != 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == GetCurrentProcessId() {
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(fg, &mut rc) == 0
        {
            return None;
        }
        to_rect(rc)
    };
    watch_spot(win, monitor_work(win), w, h)
}

/// `game_spot` の、窓 `win` と作業領域 `work` だけで決まる所。
fn watch_spot(win: Rect, work: Rect, w: i32, h: i32) -> Option<((f64, f64), bool)> {
    let gap = 6;
    let feet = win.bottom().min(work.bottom());
    if feet - h >= work.y {
        if win.right() + gap + w <= work.right() {
            return Some((((win.right() + gap + w / 2) as f64, feet as f64), false));
        }
        if win.x - gap - w >= work.x {
            return Some((((win.x - gap - w / 2) as f64, feet as f64), true));
        }
    }
    // 横に入らない: 窓の右と左で空いている方の、下の隅（窓の上に少しかかっても、隅なら遊ぶ邪魔になりにくい）
    let feet = work.bottom();
    if feet - h < work.y {
        return None;
    }
    let right = work.right() - win.right() >= win.x - work.x;
    let x = if right {
        work.right() - 8 - w / 2
    } else {
        work.x + 8 + w / 2
    };
    Some(((x as f64, feet as f64), !right))
}

/// 窓のふちを渡り歩く（1 秒ごと）: ふちの上ではときどき歩き、時間が来たら隣の窓へ跳び移るか降りる。
/// 誰も乗っていなくて間があいたら、近くの見えている窓のふちへ跳び乗る（1 人だけ。話している・作業のお供・観戦の間はしない）。
fn step_ledges(w: &mut WalkRun, own: HWND, now: Instant, busy: bool) {
    let rand01 = |rng: &mut u64| (next_rand(rng) % 1000) as f64 / 1000.0;
    let span = |rng: &mut u64, (lo, hi): (u64, u64)| {
        Duration::from_secs(lo + next_rand(rng) % (hi - lo + 1))
    };
    for i in 0..w.bodies.len() {
        let Some(pw) = w.bodies[i].perch.filter(|p| p.ledge) else {
            continue;
        };
        let s = &w.figures[w.bodies[i].who].sprite;
        let (sw, sh) = (s.w as i32, s.h as i32);
        let feet = w.bodies[i].walker.feet();
        if w.bodies[i].walker.ledge_done(now) {
            let next = (next_rand(&mut w.rng) % 100 < LEDGE_HOP_PCT)
                .then(|| ledge_target(feet, sw, sh, w.dpi, Some(pw.hwnd), true))
                .flatten();
            let stay = span(&mut w.rng, LEDGE_STAY);
            let b = &mut w.bodies[i];
            match next {
                Some((hwnd, r, spot)) if b.walker.ledge(spot, stay, now) => {
                    b.perch = Some(PerchWin {
                        hwnd,
                        rel: spot.0 - r.x as f64,
                        rect: r,
                        ledge: true,
                    });
                }
                _ => {
                    b.walker.unperch(&w.screens, now);
                    b.perch = None;
                }
            }
        } else if w.bodies[i].walker.ledge_idle()
            && next_rand(&mut w.rng) % 100 < LEDGE_STROLL_PCT
            && let Some((lo, hi)) = ledge_span(pw.rect, sw, sh, w.dpi)
        {
            let x = lo + (hi - lo) * rand01(&mut w.rng);
            let b = &mut w.bodies[i];
            if (x - feet.0).abs() > sw as f64 * 0.5 && b.walker.ledge_walk(x, now) {
                b.perch = Some(PerchWin {
                    rel: x - pw.rect.x as f64,
                    ..pw
                });
            }
        }
    }
    // 跳び乗りに行く
    if now < w.ledge_next
        || busy
        || w.away
        || w.homing
        || !w.blocked.is_empty()
        || w.post.is_some()
        || w.bodies
            .iter()
            .any(|b| b.walker.is_perched() || b.walker.has_company())
    {
        return;
    }
    let ready: Vec<usize> = (0..w.bodies.len())
        .filter(|&i| w.bodies[i].walker.can_perch())
        .collect();
    if ready.is_empty() {
        return;
    }
    let i = ready[(next_rand(&mut w.rng) % ready.len() as u64) as usize];
    let s = &w.figures[w.bodies[i].who].sprite;
    let target = ledge_target(
        w.bodies[i].walker.feet(),
        s.w as i32,
        s.h as i32,
        w.dpi,
        None,
        false,
    )
    .filter(|&(hwnd, _, _)| hwnd != own);
    let stay = span(&mut w.rng, LEDGE_STAY);
    let b = &mut w.bodies[i];
    match target {
        Some((hwnd, r, spot)) if b.walker.ledge(spot, stay, now) => {
            b.perch = Some(PerchWin {
                hwnd,
                rel: spot.0 - r.x as f64,
                rect: r,
                ledge: true,
            });
            eprintln!("[アバター] 窓のふちを渡り歩きに行きます");
            w.ledge_next = now + span(&mut w.rng, LEDGE_GAP);
        }
        _ => w.ledge_next = now + LEDGE_RETRY,
    }
}

/// 上から順の、トップレベルの窓。
fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `l` は下で渡した Vec へのポインター（EnumWindows の間だけ使う）。
        unsafe { (*(l as *mut Vec<HWND>)).push(h) };
        1
    }
    let mut v: Vec<HWND> = Vec::new();
    // SAFETY: コールバックは v に足すだけ。v は EnumWindows が返るまで生きている。
    unsafe { EnumWindows(Some(each), &mut v as *mut Vec<HWND> as LPARAM) };
    v
}

/// ふちを渡り歩ける窓の、見えている枠（見えていない・最小化・最大化・ほかのプロセスでない・小さい・
/// 名前の無い・ツールウィンドウ・デスクトップ・タスクバーは None）。前面でなくてもよい。
fn ledge_window(hwnd: HWND) -> Option<Rect> {
    // SAFETY: 窓の持ち主・種類・状態・位置を聞くだけ。
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() || GetWindowTextLengthW(hwnd) == 0 {
            return None;
        }
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
            return None;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        if matches!(
            String::from_utf16_lossy(&buf[..n]).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        ) == 0
            && cloaked != 0
        {
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(hwnd, &mut rc) == 0
        {
            return None;
        }
        let r = to_rect(rc);
        (r.w >= 300 && r.h >= 150).then_some(r)
    }
}

/// 窓 `hwnd` の上の辺（y）の、足元の真ん中 `x` のあたり（体の幅の半分 `half`）が、ほかの窓に隠れずに見えている。
fn edge_visible(hwnd: HWND, x: f64, y: i32, half: f64) -> bool {
    [-0.6, 0.0, 0.6].iter().all(|k| {
        let pt = POINT {
            x: (x + half * k).round() as i32,
            y: y + 3,
        };
        // SAFETY: その点の窓と、その持ち主を聞くだけ。
        unsafe {
            let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
            if root == hwnd {
                return true;
            }
            // 自分の窓（立ち絵・吹き出し）が重なっているのはよい
            let mut pid = 0u32;
            GetWindowThreadProcessId(root, &mut pid);
            pid == GetCurrentProcessId()
        }
    })
}

/// 窓の枠 `r` のふち（上の辺）で、立ち絵（幅 `w`・高さ `h`）の足元の真ん中が立てる範囲（右上のボタンの上は避ける）。
/// 頭が作業領域の上に出る・幅が足りないときは None。
fn ledge_span(r: Rect, w: i32, h: i32, dpi: u32) -> Option<(f64, f64)> {
    let work = monitor_work(r);
    if r.y - h < work.y || r.y >= work.bottom() {
        return None;
    }
    let buttons = (140 * dpi / 96) as f64;
    let half = w as f64 / 2.0;
    let lo = (r.x as f64 + half + 8.0).max(work.x as f64 + half);
    let hi = (r.right() as f64 - buttons - half).min(work.right() as f64 - half);
    (hi >= lo).then_some((lo, hi))
}

/// 足元 `from` から跳んで行ける、ふちの見えている窓（いちばん近いもの）と、その枠・跳ぶ先の足元の真ん中。
/// `hop` なら隣の窓へ跳び移る（横も高さも近い所だけ）、そうでなければ床から跳び乗る（上にある窓だけ）。
fn ledge_target(
    from: (f64, f64),
    w: i32,
    h: i32,
    dpi: u32,
    exclude: Option<HWND>,
    hop: bool,
) -> Option<(HWND, Rect, (f64, f64))> {
    let hf = h as f64;
    let mut best: Option<(f64, HWND, Rect, (f64, f64))> = None;
    for hwnd in top_windows() {
        if Some(hwnd) == exclude {
            continue;
        }
        let Some(r) = ledge_window(hwnd) else {
            continue;
        };
        let Some((lo, hi)) = ledge_span(r, w, h, dpi) else {
            continue;
        };
        let x = from.0.clamp(lo, hi);
        if let Some(cost) = ledge_cost(from, (x, r.y as f64), hf, hop)
            && best.as_ref().is_none_or(|b| cost < b.0)
            && edge_visible(hwnd, x, r.y, w as f64 / 2.0)
        {
            best = Some((cost, hwnd, r, (x, r.y as f64)));
        }
    }
    best.map(|(_, hwnd, r, spot)| (hwnd, r, spot))
}

/// 足元 `from` からふち `to` へ跳ぶ遠さ（近いほど小さい）。跳べない遠さ・向きなら None。`h` は背丈。
fn ledge_cost(from: (f64, f64), to: (f64, f64), h: f64, hop: bool) -> Option<f64> {
    let dx = (to.0 - from.0).abs();
    // 上にあるほど正
    let up = from.1 - to.1;
    let ok = if hop {
        dx <= h * 1.5 && up.abs() <= h && dx + up.abs() > 1.0
    } else {
        up >= h * 0.3 && up <= h * 3.0 && dx <= h * 2.5
    };
    ok.then_some(dx + up.abs() * 0.5)
}

/// 構ってほしいときに乗る窓: 前面の窓（自分・デスクトップ・タスクバー・ツールウィンドウ・見えていない窓は除く）と、その見えている枠。
fn perch_target(own: HWND) -> Option<(HWND, Rect)> {
    // SAFETY: 前面の窓の持ち主・種類・見た目を聞くだけ。
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == own {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == GetCurrentProcessId() {
            return None;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        if GetWindowLongW(fg, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
            return None;
        }
        // 別の仮想デスクトップなどで見えていない窓
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            fg,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        ) == 0
            && cloaked != 0
        {
            return None;
        }
        perch_rect(fg).map(|r| (fg, r))
    }
}

/// 乗っている（乗る）窓の見えている枠。前面でなくなった・最小化・最大化・見えなくなったら None（降りる）。
fn perch_rect(hwnd: HWND) -> Option<Rect> {
    // SAFETY: 窓の状態と位置を聞くだけ。
    unsafe {
        if GetForegroundWindow() != hwnd
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || IsZoomed(hwnd) != 0
        {
            return None;
        }
        // 見えている枠（Windows 11 の見えない影の分を除く）
        let mut rc: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(hwnd, &mut rc) == 0
        {
            return None;
        }
        Some(to_rect(rc))
    }
}

/// 窓の枠 `r` のタイトルバーの上に、立ち絵（幅 `w`・高さ `h`）を立たせる足元の真ん中。左寄り〜真ん中で、
/// 右上の最小化・最大化・閉じるボタンの上は避ける。`rel` があればその位置（窓の左端から）に近い所、無ければ `pick`（0〜1）で選ぶ。
/// 頭が画面の上に出る・窓の幅が足りないときは None。
fn perch_spot(
    r: Rect,
    w: i32,
    h: i32,
    dpi: u32,
    rel: Option<f64>,
    pick: f64,
) -> Option<(f64, f64)> {
    let (lo, hi) = perch_span(r, w, h, dpi)?;
    let x = match rel {
        Some(rel) => (r.x as f64 + rel).clamp(lo, hi),
        None => lo + (hi - lo) * pick,
    };
    Some((x, r.y as f64))
}

/// 窓の枠 `r` のタイトルバーの上で、立ち絵（幅 `w`・高さ `h`）の足元の真ん中が立てる範囲（左寄り〜真ん中、右上のボタンの上は避ける）。
/// 頭が画面の上に出る・窓の幅が足りないときは None。
fn perch_span(r: Rect, w: i32, h: i32, dpi: u32) -> Option<(f64, f64)> {
    let work = monitor_work(r);
    if r.y - h < work.y {
        return None;
    }
    span_in(r, w, dpi)
}

/// `perch_span` の、窓の幅だけで決まる所（モニターを聞かない）。
fn span_in(r: Rect, w: i32, dpi: u32) -> Option<(f64, f64)> {
    let buttons = (140 * dpi / 96) as f64;
    let half = w as f64 / 2.0;
    let lo = r.x as f64 + half + 8.0;
    let hi = (r.x as f64 + r.w as f64 / 2.0).min(r.right() as f64 - buttons - half);
    (hi >= lo).then_some((lo, hi))
}

/// 2 人が間隔 `gap` で並んで立つ足元の x（左の人・右の人）。左の人は範囲 `a`、右の人は範囲 `b` の中。
/// 並べる余地のどこにするかは `pick`（0〜1）。入らなければ None。
fn pair_spots(a: (f64, f64), b: (f64, f64), gap: f64, pick: f64) -> Option<[f64; 2]> {
    let lo = a.0.max(b.0 - gap);
    let hi = a.1.min(b.1 - gap);
    (hi >= lo).then(|| {
        let x = lo + (hi - lo) * pick;
        [x, x + gap]
    })
}

/// カーソル `cur` が、窓の上に立っている人（足元の真ん中 `feet`、体の幅の半分 `half`）の足元のタイトルバー（高さ `bar`）にある。
/// 体の上（クリック・なでる）は数えない。
fn under_feet(cur: (f64, f64), feet: (f64, f64), half: f64, bar: f64) -> bool {
    (cur.0 - feet.0).abs() < half && cur.1 >= feet.1 - 2.0 && cur.1 <= feet.1 + bar
}

/// 窓の上でカーソル（x が `cur`）を避けて立ち直す足元の x。カーソルから `clear` 以上離れ、範囲 `span` の中で、
/// `others`（同じ窓に乗っている人の足元の x と、あけておく間隔）と重ならない所のうち、今いる所（`cx`）に一番近い所。無ければ None。
fn dodge_x(cx: f64, cur: f64, clear: f64, span: (f64, f64), others: &[(f64, f64)]) -> Option<f64> {
    let mut cands = vec![cur - clear, cur + clear];
    for &(x, gap) in others {
        cands.extend([x - gap, x + gap]);
    }
    cands
        .into_iter()
        .filter(|&x| {
            x >= span.0 - 0.5
                && x <= span.1 + 0.5
                && (x - cur).abs() >= clear - 0.5
                && others.iter().all(|&(o, gap)| (x - o).abs() >= gap - 0.5)
        })
        .min_by(|a, b| (a - cx).abs().total_cmp(&(b - cx).abs()))
}

fn idle_ms() -> u32 {
    let mut li = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: cbSize を入れた構造体に書いてもらうだけ。
    unsafe {
        if GetLastInputInfo(&mut li) == 0 {
            return 0;
        }
        GetTickCount().wrapping_sub(li.dwTime)
    }
}

/// 前面の窓が全画面なら、そのモニター全体の範囲。
/// 窓がモニター全体を覆っている（最大化した窓はタイトルバーがあるので除く）か、Windows が「D3D の全画面・プレゼンテーション中」と言うとき。
/// デスクトップ自身・タスクバー・自分の窓は除く。
fn fullscreen_monitor(own: HWND) -> Option<Rect> {
    // SAFETY: 前面の窓とそのモニターを聞くだけ。
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == own {
            return None;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..std::mem::zeroed()
        };
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return None;
        }
        let m = mi.rcMonitor;
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(fg, &mut rc);
        let covers =
            rc.left <= m.left && rc.top <= m.top && rc.right >= m.right && rc.bottom >= m.bottom;
        if covers && IsZoomed(fg) == 0 {
            return Some(to_rect(m));
        }
        let mut st = 0;
        if SHQueryUserNotificationState(&mut st) >= 0
            && matches!(
                st,
                QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
            )
        {
            return Some(to_rect(m));
        }
        None
    }
}

/// 並べ方: 先頭のキャラを左・手前に、続くキャラを右・奥に少しずつ重ねる。足元（下端）をそろえる。
/// `figs` の立ち絵を `looks` の順に並べたときの幅・高さと、それぞれの位置。
fn layout_of(figs: &[Figure], overlap: f32, looks: &[Look]) -> (i32, i32, Vec<(usize, i32, i32)>) {
    let ws: Vec<(usize, i32, i32)> = looks
        .iter()
        .map(|l| {
            let s = &figs[l.who].sprite;
            (l.who, s.w as i32, s.h as i32)
        })
        .collect();
    let h = ws.iter().map(|w| w.2).max().unwrap_or(1);
    let mut x = 0;
    let mut placed = Vec::new();
    for (i, (who, w, sh)) in ws.iter().enumerate() {
        if i > 0 {
            x -= (*w as f32 * overlap) as i32;
        }
        placed.push((*who, x, h - sh));
        x += w;
    }
    (x.max(1), h, placed)
}

/// 吹き出しの寸法（窓の上端から）。
struct BubbleBox {
    /// 吹き出しと尻尾を合わせた高さ（この下から立ち絵）
    zone: i32,
    /// 本体（角丸の四角）の下端
    body_bottom: i32,
    name_h: i32,
    pad: i32,
    tail: i32,
    radius: i32,
}

const KEY: u32 = 0x00FF_00FF; // 吹き出しの外側（あとで透明にする目印の色）

fn bubble_fonts(cache: &mut Option<(u32, HFONT, HFONT)>, dpi: u32) -> (HFONT, HFONT) {
    if let Some((d, f, b)) = *cache
        && d == dpi
    {
        return (f, b);
    }
    // SAFETY: フォントを作り、古いものは消す。
    unsafe {
        if let Some((_, f, b)) = cache.take() {
            DeleteObject(f);
            DeleteObject(b);
        }
        let make = |weight: i32| {
            CreateFontW(
                -(10 * dpi as i32 / 72) - 2,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                wide("Yu Gothic UI").as_ptr(),
            )
        };
        let f = make(FW_NORMAL as i32);
        let b = make(FW_BOLD as i32);
        *cache = Some((dpi, f, b));
        (f, b)
    }
}

/// 吹き出しの名前と色（COLORREF 0x00BBGGRR。会話窓と同じ色）
fn char_label(who: &str) -> (&'static str, u32) {
    match crate::pack::cast().get(who) {
        Some(p) => (p.name.as_str(), p.colorref()),
        None => ("", 0x0033_3333),
    }
}

/// 吹き出しの大きさを測る（幅 `w` の窓に入れたとき）。
fn measure_bubble(dc: HDC, fonts: (HFONT, HFONT), b: &Bubble, w: i32, dpi: u32) -> BubbleBox {
    let s = |v: i32| v * dpi as i32 / 96;
    let (pad, tail, radius) = (s(9), s(10), s(14));
    // SAFETY: 測るだけ（描かない）。選んだフォントは戻す。
    unsafe {
        let old = SelectObject(dc, fonts.1);
        let mut name_h = 0;
        if let Some(who) = &b.who {
            let (label, _) = char_label(who);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: 0,
            };
            let t = wide(label);
            DrawTextW(
                dc,
                t.as_ptr(),
                -1,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            name_h = rc.bottom + s(2);
        }
        SelectObject(dc, fonts.0);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: (w - 2 * pad - 2).max(10),
            bottom: 0,
        };
        let t = wide(&b.text);
        DrawTextW(
            dc,
            t.as_ptr(),
            -1,
            &mut rc,
            DT_CALCRECT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        let body_bottom = pad + name_h + rc.bottom + pad + 2;
        BubbleBox {
            zone: body_bottom + tail,
            body_bottom,
            name_h,
            pad,
            tail,
            radius,
        }
    }
}

/// 吹き出しを DIB に描く（`buf` の `y0` 行目から `bx.zone` 行が吹き出しの場所）。
/// `below` なら立ち絵の下に出す（尻尾は上向き）。そうでなければ立ち絵の上（尻尾は下向き）。
/// GDI はアルファを書かないので、外側を目印の色で塗っておき、描いたあとで「目印＝透明、それ以外＝不透明」に直す。
#[allow(clippy::too_many_arguments)]
fn draw_bubble(
    dc: HDC,
    buf: &mut [u32],
    w: i32,
    fonts: (HFONT, HFONT),
    b: &Bubble,
    bx: &BubbleBox,
    tail_x: i32,
    y0: i32,
    below: bool,
) {
    let zone = (y0 * w) as usize..((y0 + bx.zone) * w) as usize;
    buf[zone.clone()].fill(KEY);
    // 本体（角丸の四角）の上端と下端。尻尾の付け根と先
    let body_top = y0 + if below { bx.tail } else { 0 };
    let body_bottom = body_top + bx.body_bottom;
    let (base_y, tip_y) = if below {
        (body_top + 2, y0)
    } else {
        (body_bottom - 2, y0 + bx.zone - 1)
    };
    // SAFETY: 自分の DC に描くだけ。作った GDI オブジェクトは消し、選んだものは戻す。
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, 0x00A0_A0A0);
        let brush = CreateSolidBrush(0x00FF_FFFF);
        let old_pen = SelectObject(dc, pen);
        let old_brush = SelectObject(dc, brush);
        let tx = tail_x.clamp(bx.radius + bx.tail, w - bx.radius - bx.tail);
        let tri = [
            POINT {
                x: tx - bx.tail,
                y: base_y,
            },
            POINT {
                x: tx + bx.tail / 2,
                y: base_y,
            },
            POINT { x: tx, y: tip_y },
        ];
        Polygon(dc, tri.as_ptr(), 3);
        RoundRect(dc, 0, body_top, w, body_bottom, bx.radius, bx.radius);
        // 尻尾の付け根に残る線を白で消す
        let base = RECT {
            left: tx - bx.tail + 1,
            top: if below { body_top } else { body_bottom - 3 },
            right: tx + bx.tail / 2,
            bottom: if below { body_top + 3 } else { body_bottom },
        };
        FillRect(dc, &base, brush);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut y = body_top + bx.pad;
        if let Some(who) = &b.who {
            let (label, color) = char_label(who);
            SelectObject(dc, fonts.1);
            SetTextColor(dc, color);
            let mut rc = RECT {
                left: bx.pad + 1,
                top: y,
                right: w - bx.pad,
                bottom: y + bx.name_h,
            };
            let t = wide(label);
            DrawTextW(dc, t.as_ptr(), -1, &mut rc, DT_SINGLELINE | DT_NOPREFIX);
            y += bx.name_h;
        }
        SelectObject(dc, fonts.0);
        SetTextColor(dc, 0x0022_2222);
        let mut rc = RECT {
            left: bx.pad + 1,
            top: y,
            right: w - bx.pad - 1,
            bottom: body_bottom - bx.pad,
        };
        let t = wide(&b.text);
        DrawTextW(
            dc,
            t.as_ptr(),
            -1,
            &mut rc,
            DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX,
        );
        GdiFlush();
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
    for p in &mut buf[zone] {
        *p = if *p & 0x00FF_FFFF == KEY {
            0
        } else {
            *p | 0xFF00_0000
        };
    }
}

/// いつもの窓に、キャラを並べて描く。
fn render_main(ui: &mut Ui, looks: &[Look], bubble: Option<&Bubble>) {
    let home_work = ui.home_work.take();
    let shared = &ui.shared;
    let reserve = ui.reserve;
    paint(
        &mut ui.main,
        &mut ui.fonts,
        &ui.figures,
        ui.overlap,
        looks,
        None,
        bubble,
        |s, w, h, _| figure_rect(shared, reserve, s, home_work, w, h),
    );
    publish_rect(ui);
}

/// 歩き回っているキャラ `w.bodies[i]` の窓に、その人（`looks` は 1 人分）を描く。
fn render_body(
    fonts: &mut Option<(u32, HFONT, HFONT)>,
    w: &mut WalkRun,
    i: usize,
    overlap: f32,
    looks: &[Look],
    bubble: Option<&Bubble>,
) {
    let WalkRun {
        figures, bodies, ..
    } = w;
    let b = &mut bodies[i];
    let Some(p) = b.pose else { return };
    let t = super::stats::cycles();
    // 歩き手が決めた位置（`off` は回した絵の範囲の左上の、回す前の立ち絵の左上からのずれ）
    b.tf_off = paint(
        &mut b.surf,
        fonts,
        figures,
        overlap,
        looks,
        Some(p),
        bubble,
        |_, w, h, off| Rect {
            x: p.x + off.0,
            y: p.y + off.1,
            w,
            h,
        },
    );
    super::stats::PAINTS.fetch_add(1, Relaxed);
    super::stats::add(&super::stats::PAINT_CY, t);
}

/// `figs` の立ち絵（`looks` の順に並べる）と吹き出しを、窓 `surf` に描いて送る。
/// `pose`: 歩き回る間の傾き・つぶし・脚のコマ。`place`: 立ち絵（回した範囲 sw×sh と、回す前の左上からのずれ off）を
/// 画面のどこに置くか。戻り値は off。
#[allow(clippy::too_many_arguments)]
fn paint(
    surf: &mut Surface,
    fonts_cache: &mut Option<(u32, HFONT, HFONT)>,
    figs: &[Figure],
    overlap: f32,
    looks: &[Look],
    pose: Option<Pose>,
    bubble: Option<&Bubble>,
    place: impl FnOnce(&Surface, i32, i32, (i32, i32)) -> Rect,
) -> (i32, i32) {
    // 並べた立ち絵（回す前）の大きさ cw×ch と、窓に描く範囲 sw×sh（傾けていれば回した絵が収まる大きさ）
    let (cw, ch, mut placed) = layout_of(figs, overlap, looks);
    let tf = pose.filter(|p| !p.is_plain()).map(|p| Tf::of(&p));
    let (off, sw, sh) = match &tf {
        Some(t) => {
            let (ox, oy, tw, th) = t.bounds(cw, ch);
            ((ox, oy), tw, th)
        }
        None => ((0, 0), cw, ch),
    };
    // SAFETY: 自分の窓の DPI を聞くだけ。
    let dpi = unsafe { GetDpiForWindow(surf.hwnd) }.max(96);
    // 吹き出しがあるときは、窓を上か下に広げる（幅は最低 260px 相当）
    let (w, bubble_box, fonts) = match bubble {
        Some(b) => {
            let w = sw.max(260 * dpi as i32 / 96);
            let fonts = bubble_fonts(fonts_cache, dpi);
            // SAFETY: 測るための一時的な DC。
            let bx = unsafe {
                let screen = GetDC(std::ptr::null_mut());
                let dc = CreateCompatibleDC(screen);
                let bx = measure_bubble(dc, fonts, b, w, dpi);
                DeleteDC(dc);
                ReleaseDC(std::ptr::null_mut(), screen);
                bx
            };
            (w, Some(bx), Some(fonts))
        }
        None => (sw, None, None),
    };
    let zone = bubble_box.as_ref().map_or(0, |b| b.zone);
    let h = sh + zone;
    // 立ち絵の置き場所を決める（立ち絵そのものを基準にし、吹き出しはその上か下に足す）
    let figure = place(surf, sw, sh, off);
    let work = monitor_work(figure);
    if !DRAGGING.get() {
        // ドラッグ中は向きを変えない（変えると窓の上端がずれて、ドラッグの途中で立ち絵が跳ぶ）。離したら決め直す
        surf.sides = place::sides(figure, work);
    }
    let (top, left) = surf.sides;
    let (dx, dy) = place::figure_offset(sw, w, zone, top, left);
    surf.fig_off = Some((dx, dy, sw, sh));
    // 傾けるときは、いったん回す前の大きさの画布に合成してから写す
    if tf.is_none() {
        for p in &mut placed {
            p.1 += dx;
            p.2 += dy;
        }
    }
    // SAFETY: Win32 の GDI 呼び出し。DIB の画素は dib.bits（w*h 個の u32）にだけ書く。
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if surf.dib.as_ref().is_none_or(|d| d.w != w || d.h != h) {
            surf.dib = None;
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // 上から下へ
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(
                screen,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bmp.is_null() || bits.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen);
                eprintln!("[アバター] 描画用のビットマップを作れませんでした");
                return off;
            }
            let dc = CreateCompatibleDC(screen);
            let old = SelectObject(dc, bmp);
            surf.dib = Some(Dib {
                dc,
                bmp,
                old,
                bits: bits as *mut u32,
                w,
                h,
            });
        }
        let dib = surf.dib.as_ref().unwrap();
        let t = super::stats::cycles();
        super::stats::AREA.fetch_add((w * h) as u64, Relaxed);
        let buf = std::slice::from_raw_parts_mut(dib.bits, (w * h) as usize);
        buf.fill(0);
        // 奥（右のキャラ）から描く
        // 脚・腕の周期はコマの頭にそろえる（同じコマは同じ絵になり、描き上がりを使い回せる）
        let stride = pose
            .and_then(|p| p.stride)
            .map(|s| (s * STRIDE_FRAMES as f64).floor() / STRIDE_FRAMES as f64);
        let mut order: Vec<&(usize, i32, i32)> = placed.iter().collect();
        order.sort_by_key(|p| std::cmp::Reverse(p.0));
        let mut canvas = match &tf {
            Some(_) => vec![0u32; (cw * ch) as usize],
            None => Vec::new(),
        };
        let (target, tw, th): (&mut [u32], i32, i32) = match &tf {
            Some(_) => (&mut canvas, cw, ch),
            None => (&mut *buf, w, h),
        };
        // 1 人だけなら、描き上がりを透明な画布にそのまま写せる
        let alone = order.len() == 1;
        for &&(who, ox, oy) in &order {
            let look = looks.iter().find(|l| l.who == who).unwrap();
            let fig = &figs[who];
            let mirror = look.flip.then_some(fig.sprite.w as i32);
            super::draw_figure(
                target,
                tw as usize,
                th as usize,
                ox,
                oy,
                fig,
                look,
                stride,
                mirror,
                alone,
            );
        }
        if let Some(t) = &tf {
            warp::warp(&canvas, cw, ch, t, off, buf, w, h, dx, dy, sw, sh);
        }
        super::stats::add(&super::stats::DRAW_CY, t);
        if let (Some(b), Some(bx), Some(fonts)) = (bubble, bubble_box.as_ref(), fonts) {
            // 尻尾は話している人の頭の上へ（状態の知らせは真ん中）
            let tail_x = b
                .who
                .as_deref()
                .and_then(|who| figs.iter().position(|f| f.id == who))
                .and_then(|i| placed.iter().find(|p| p.0 == i))
                .map(|p| p.1 + figs[p.0].sprite.w as i32 / 2)
                .unwrap_or(w / 2);
            // 上半分にいるときは立ち絵の下（尻尾は上向き）、そうでなければ上
            draw_bubble(
                dib.dc,
                buf,
                w,
                fonts,
                b,
                bx,
                tail_x,
                if top { sh } else { 0 },
                top,
            );
        }

        let dst = POINT {
            x: figure.x - dx,
            y: figure.y - dy,
        };
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let t = super::stats::cycles();
        UpdateLayeredWindow(
            surf.hwnd, screen, &dst, &size, dib.dc, &src, 0, &blend, ULW_ALPHA,
        );
        super::stats::add(&super::stats::SEND_CY, t);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
    off
}

const ID_CHAT: usize = 5;
const ID_HIDE: usize = 6;
const ID_TOPMOST: usize = 7;
const ID_WALK: usize = 8;
const ID_QUIT: usize = 9;
/// 立ち絵の位置（Corner::ALL の順）は ID_CORNER から
const ID_CORNER: usize = 20;
/// モード（全員・1 人ずつ）は ID_MODE から順に
const ID_MODE: usize = 100;
/// 立ち絵の大きさ（avatar/size.rs）は ID_SIZE から順に
const ID_SIZE: usize = 1000;

fn show_menu(hwnd: HWND) {
    let modes = crate::pack::cast().modes();
    let mode = UI.with(|u| {
        u.borrow()
            .as_ref()
            .map(|ui| ui.shared.lock().unwrap().mode.clone())
            .unwrap_or_default()
    });
    let (ids, sizes) = UI.with(|u| {
        u.borrow()
            .as_ref()
            .map(|ui| {
                let s = ui.shared.lock().unwrap();
                (s.ids.clone(), s.sizes.clone())
            })
            .unwrap_or_default()
    });
    // SAFETY: メニューはこの関数内で作って壊す。文字列は呼び出しの間生きている。
    let gui = ui_bridge::has_target();
    let cmd = unsafe {
        let menu = CreatePopupMenu();
        let mut keep: Vec<Vec<u16>> = Vec::new();
        if gui {
            keep.push(wide("会話の履歴を開く"));
            AppendMenuW(menu, MF_STRING, ID_CHAT, keep.last().unwrap().as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        }
        let texts: Vec<Vec<u16>> = modes.iter().map(|m| wide(&m.1)).collect();
        for (i, (m, t)) in modes.iter().zip(&texts).enumerate() {
            let flags = MF_STRING | if m.0 == mode { MF_CHECKED } else { 0 };
            AppendMenuW(menu, flags, ID_MODE + i, t.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let topmost = UI.with(|u| {
            u.borrow()
                .as_ref()
                .is_some_and(|ui| ui.shared.lock().unwrap().topmost)
        });
        keep.push(wide("常に前面に表示"));
        AppendMenuW(
            menu,
            MF_STRING | if topmost { MF_CHECKED } else { 0 },
            ID_TOPMOST,
            keep.last().unwrap().as_ptr(),
        );
        // 立ち絵の位置（隅）: 選ぶとすぐその隅へ。常駐版なら次の起動からもそこに置く
        let corner = UI.with(|u| {
            u.borrow()
                .as_ref()
                .map(|ui| ui.shared.lock().unwrap().corner)
                .unwrap_or_default()
        });
        let sub = CreatePopupMenu();
        for (i, c) in place::Corner::ALL.iter().enumerate() {
            keep.push(wide(c.label()));
            AppendMenuW(
                sub,
                MF_STRING | if *c == corner { MF_CHECKED } else { 0 },
                ID_CORNER + i,
                keep.last().unwrap().as_ptr(),
            );
        }
        keep.push(wide("立ち絵の位置"));
        AppendMenuW(menu, MF_POPUP, sub as usize, keep.last().unwrap().as_ptr());
        keep.push(wide("立ち絵の大きさ"));
        AppendMenuW(
            menu,
            MF_POPUP,
            size::menu(&sizes, &ids, ID_SIZE) as usize,
            keep.last().unwrap().as_ptr(),
        );
        let walking = UI.with(|u| {
            u.borrow()
                .as_ref()
                .is_some_and(|ui| ui.shared.lock().unwrap().walk)
        });
        keep.push(wide("歩き回る"));
        AppendMenuW(
            menu,
            MF_STRING | if walking { MF_CHECKED } else { 0 },
            ID_WALK,
            keep.last().unwrap().as_ptr(),
        );
        if gui {
            keep.push(wide("アバターを隠す（タスクトレイから戻せます）"));
            AppendMenuW(menu, MF_STRING, ID_HIDE, keep.last().unwrap().as_ptr());
        }
        // 声・立ち絵のクレジット（VOICEVOX などの規約で表示が要る）
        let credits: Vec<Vec<u16>> = crate::pack::cast()
            .credits()
            .iter()
            .map(|c| wide(c))
            .collect();
        for c in &credits {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, c.as_ptr());
        }
        if !credits.is_empty() {
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        }
        let quit = wide("終了");
        AppendMenuW(menu, MF_STRING, ID_QUIT, quit.as_ptr());
        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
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
    let new_mode = match cmd {
        c if (ID_MODE..ID_MODE + modes.len()).contains(&c) => modes[c - ID_MODE].0.as_str(),
        ID_CHAT => {
            ui_bridge::post(ui_bridge::WM_APP_OPEN_CHAT);
            return;
        }
        ID_HIDE => {
            UI.with(|u| {
                if let Some(ui) = u.borrow().as_ref() {
                    ui.shared.lock().unwrap().hidden = true;
                }
            });
            return;
        }
        c if (ID_CORNER..ID_CORNER + place::Corner::ALL.len()).contains(&c) => {
            UI.with(|u| {
                if let Some(ui) = u.borrow().as_ref() {
                    let mut s = ui.shared.lock().unwrap();
                    s.corner = place::Corner::ALL[c - ID_CORNER];
                    s.place_request = true;
                    s.corner_changed = true;
                }
            });
            // 常駐版なら state.json にも覚えてもらう
            ui_bridge::post(ui_bridge::WM_APP_AVATAR_CORNER);
            tick(true);
            return;
        }
        c if (ID_SIZE..ID_SIZE + size::id_count(ids.len())).contains(&c) => {
            let picked = size::choose(&ids, c - ID_SIZE);
            UI.with(|u| {
                if let Some(ui) = u.borrow().as_ref() {
                    let mut s = ui.shared.lock().unwrap();
                    s.sizes.extend(picked.clone());
                    s.sizes_picked.extend(picked);
                }
            });
            // 常駐版なら state.json にも覚えてもらう
            ui_bridge::post(ui_bridge::WM_APP_AVATAR_SIZE);
            tick(true);
            return;
        }
        ID_WALK => {
            UI.with(|u| {
                if let Some(ui) = u.borrow().as_ref() {
                    let mut s = ui.shared.lock().unwrap();
                    s.walk = !s.walk;
                    s.walk_changed = true;
                    s.hold_until = None;
                    if !s.walk {
                        // やめたらおうち（選んである隅）へ
                        s.place_request = true;
                        s.homing = true;
                    }
                }
            });
            // 常駐版なら入力欄と state.json にも反映してもらう
            ui_bridge::post(ui_bridge::WM_APP_AVATAR_WALK);
            tick(true);
            return;
        }
        ID_TOPMOST => {
            UI.with(|u| {
                if let Some(ui) = u.borrow().as_ref() {
                    let mut s = ui.shared.lock().unwrap();
                    s.topmost = !s.topmost;
                    s.topmost_changed = true;
                }
            });
            // 常駐版なら入力欄の重なり順と state.json にも反映してもらう
            ui_bridge::post(ui_bridge::WM_APP_AVATAR_TOPMOST);
            tick(true);
            return;
        }
        ID_QUIT => {
            // 常駐版なら UI スレッドに片付け（タスクトレイのアイコン削除など）を任せる
            if !ui_bridge::post(ui_bridge::WM_APP_QUIT) {
                std::process::exit(0);
            }
            return;
        }
        _ => return,
    };
    UI.with(|u| {
        if let Some(ui) = u.borrow().as_ref() {
            let mut s = ui.shared.lock().unwrap();
            s.mode = new_mode.to_string();
            s.mode_request = Some(new_mode.to_string());
        }
    });
    ui_bridge::post(ui_bridge::WM_APP_MODE_CHANGED);
    tick(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(act: Act, facing_right: bool) -> Pose {
        Pose {
            x: 0,
            y: 0,
            facing_right,
            moving: false,
            tilt: 0.0,
            pivot: (0.0, 0.0),
            squash: 1.0,
            act,
            stride: None,
        }
    }

    #[test]
    fn ledges_within_a_jump() {
        let h = 200.0;
        // 床から: 上にあって、高すぎず、横に遠すぎない窓だけ
        assert!(ledge_cost((500.0, 1000.0), (500.0, 800.0), h, false).is_some());
        assert!(
            ledge_cost((500.0, 1000.0), (500.0, 960.0), h, false).is_none(),
            "低すぎる"
        );
        assert!(
            ledge_cost((500.0, 1000.0), (500.0, 300.0), h, false).is_none(),
            "高すぎる"
        );
        assert!(
            ledge_cost((500.0, 1000.0), (1100.0, 800.0), h, false).is_none(),
            "遠すぎる"
        );
        // 近い方が小さい
        let near = ledge_cost((500.0, 1000.0), (520.0, 900.0), h, false).unwrap();
        let far = ledge_cost((500.0, 1000.0), (800.0, 700.0), h, false).unwrap();
        assert!(near < far);
        // 隣の窓へ: 横も高さも近い所だけ（下へも移れる）。同じ所へは跳ばない
        assert!(ledge_cost((500.0, 600.0), (750.0, 700.0), h, true).is_some());
        assert!(ledge_cost((500.0, 600.0), (900.0, 600.0), h, true).is_none());
        assert!(ledge_cost((500.0, 600.0), (550.0, 900.0), h, true).is_none());
        assert!(ledge_cost((500.0, 600.0), (500.0, 600.0), h, true).is_none());
    }

    #[test]
    fn night_hours_may_cross_midnight() {
        assert!(is_night(23, (23, 5)));
        assert!(is_night(0, (23, 5)));
        assert!(is_night(4, (23, 5)));
        assert!(!is_night(5, (23, 5)));
        assert!(!is_night(22, (23, 5)));
        assert!(is_night(1, (0, 6)));
        assert!(!is_night(6, (0, 6)));
    }

    #[test]
    fn watches_beside_the_game_or_from_the_roomier_corner() {
        let work = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        // 横に余裕がある: 右の外に立って、左（ゲーム）を向く
        let win = Rect {
            x: 200,
            y: 100,
            w: 1200,
            h: 800,
        };
        let ((x, y), right) = watch_spot(win, work, 120, 200).unwrap();
        assert!(x > 1400.0 && !right && y == 900.0);
        // 最大化に近い: 空いている方（左）の下の隅
        let win = Rect {
            x: 60,
            y: 0,
            w: 1840,
            h: 1040,
        };
        let ((x, y), right) = watch_spot(win, work, 120, 200).unwrap();
        assert!(x < 100.0 && right && y == 1040.0);
        // 休憩のすすめは真ん中の少し上
        let ((x, y), _) = center_spot(work, 120, 200).unwrap();
        assert_eq!(x, 960.0);
        assert!(y < 1040.0 && y > 800.0);
    }

    #[test]
    fn ticks_slow_down_when_still_and_stop_when_nobody_can_see() {
        // 見えない（ロック中・画面が消えている）なら、動いていても止める
        assert_eq!(tick_interval(true, false, false), 0);
        assert_eq!(tick_interval(true, true, true), 0);
        // 動いている間は省電力でも速く（つままれた・話しているなど、眠っていない間）
        assert_eq!(tick_interval(false, true, false), TICK_MS);
        assert_eq!(tick_interval(false, false, false), TICK_MS);
        assert_eq!(tick_interval(false, false, true), TICK_STILL_MS);
        assert_eq!(tick_interval(false, true, true), TICK_SAVER_MS);
    }

    #[test]
    fn two_stand_side_by_side_on_a_window_if_it_is_wide_enough() {
        // 幅 1000 の窓: 立てる範囲は左端＋半分＋8 〜 真ん中
        let r = Rect {
            x: 0,
            y: 500,
            w: 1000,
            h: 600,
        };
        let s = span_in(r, 200, 96).expect("立てる");
        assert_eq!(s, (108.0, 500.0));
        let [a, b] = pair_spots(s, s, 150.0, 0.0).expect("並べる");
        assert_eq!((a, b), (108.0, 258.0));
        let [a, b] = pair_spots(s, s, 150.0, 1.0).expect("並べる");
        assert_eq!((a, b), (350.0, 500.0));
        // 並ぶ幅が無い
        assert_eq!(pair_spots(s, s, 400.0, 0.5), None);
        // 狭い窓には 1 人も立てない
        let narrow = Rect { w: 300, ..r };
        assert_eq!(span_in(narrow, 200, 96), None);
    }

    #[test]
    fn dodges_the_cursor_on_the_title_bar() {
        // 足元 (300, 500)、体の幅の半分 80、タイトルバー 40
        let feet = (300.0, 500.0);
        assert!(
            under_feet((320.0, 510.0), feet, 80.0, 40.0),
            "足元のタイトルバー"
        );
        assert!(
            !under_feet((320.0, 450.0), feet, 80.0, 40.0),
            "体の上は避けない（クリック・なでる）"
        );
        assert!(
            !under_feet((420.0, 510.0), feet, 80.0, 40.0),
            "横に離れている"
        );
        assert!(
            !under_feet((320.0, 560.0), feet, 80.0, 40.0),
            "タイトルバーより下"
        );
        // カーソルが右寄り → 左へ（今いる所に近い方）
        let span = (100.0, 600.0);
        assert_eq!(dodge_x(300.0, 320.0, 100.0, span, &[]), Some(220.0));
        // 左が範囲の外 → 右へ
        assert_eq!(dodge_x(150.0, 160.0, 100.0, span, &[]), Some(260.0));
        // 右にもう 1 人（間隔 150）が立っていて重なる → その向こう側
        assert_eq!(
            dodge_x(150.0, 160.0, 100.0, span, &[(300.0, 150.0)]),
            Some(450.0)
        );
        // どこにも避けられない → None（降りる）
        assert_eq!(dodge_x(150.0, 160.0, 100.0, (100.0, 200.0), &[]), None);
    }

    #[test]
    fn looks_ahead_down_at_the_cursor_or_at_the_partner() {
        let head = (100.0, 100.0);
        let far = (5000.0, 5000.0);
        // 歩く・跳ぶ → 進む向き、のぞき込む → 下
        assert_eq!(
            screen_gaze(&pose(Act::Walk, true), head, 200.0, far, None, None),
            Some(Gaze::Right)
        );
        assert_eq!(
            screen_gaze(&pose(Act::Jump, false), head, 200.0, far, None, None),
            Some(Gaze::Left)
        );
        assert_eq!(
            screen_gaze(&pose(Act::Peek, false), head, 200.0, far, None, None),
            Some(Gaze::Down)
        );
        // 立ち止まっていて、カーソルが近い → その方（真上なら上）
        let stand = pose(Act::Stand, false);
        assert_eq!(
            screen_gaze(&stand, head, 200.0, (300.0, 120.0), None, None),
            Some(Gaze::Right)
        );
        assert_eq!(
            screen_gaze(&stand, head, 200.0, (110.0, -200.0), None, None),
            Some(Gaze::Up)
        );
        // 遠ければ正面、相手がいればその方
        assert_eq!(screen_gaze(&stand, head, 200.0, far, None, None), None);
        assert_eq!(
            screen_gaze(&stand, head, 200.0, far, None, Some(20.0)),
            Some(Gaze::Left)
        );
        // 眠っている・つままれている間は動かさない
        assert_eq!(
            screen_gaze(
                &pose(Act::Sleep, false),
                head,
                200.0,
                (150.0, 100.0),
                None,
                None
            ),
            None
        );
        // 掛け合いで相手が話している → カーソルが近くても相手の方
        assert_eq!(
            screen_gaze(&stand, head, 200.0, (300.0, 120.0), Some(20.0), None),
            Some(Gaze::Left)
        );
        // 歩いている間は話を聞いていても前を見る
        assert_eq!(
            screen_gaze(&pose(Act::Walk, true), head, 200.0, far, Some(20.0), None),
            Some(Gaze::Right)
        );
        // 反転して描くときは左右を入れ替えて選ぶ（右を見るには、描いてある「左」の目を反転する）
        assert_eq!(drawn_gaze(Gaze::Right, true), Gaze::Left);
        assert_eq!(drawn_gaze(Gaze::Right, false), Gaze::Right);
        assert_eq!(drawn_gaze(Gaze::Up, true), Gaze::Up);
    }
}
