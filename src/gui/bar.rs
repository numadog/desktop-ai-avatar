//! 立ち絵のすぐ下に置く入力欄（常駐版の既定の話しかけ方）。
//!
//! - 立ち絵と同じ幅で、その真下に置く（立ち絵を画面の上半分に置いたときは真上）。アバターをドラッグすると一緒についてくる
//! - 入力欄が空のときは、薄い文字（キューバナー）で状態を出す（「話しかける…」「考え中…（12 秒）」）
//! - Enter で送信（日本語入力の変換確定の Enter では送らない）
//! - 会話の履歴はここには出さない（右クリックメニューから「会話の履歴を開く」）

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HFONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetForegroundWindow, GetWindowTextLengthW,
    GetWindowTextW, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IsWindowVisible, LoadCursorW,
    MoveWindow, RegisterClassExW, SPI_GETWORKAREA, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
    SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, WM_CHAR, WM_COMMAND,
    WM_DPICHANGED, WM_KEYDOWN, WM_SETFONT, WM_SIZE, WNDCLASSEXW, WS_BORDER, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};

use super::{WM_APP_SEND, wide};
use crate::avatar::place::{self, Placement};
use crate::ui_bridge;

const EM_LIMITTEXT: u32 = 0x00C5;
const EM_SETCUEBANNER: u32 = 0x1501;
const ES_AUTOHSCROLL: u32 = 0x0080;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const VK_RETURN: usize = 0x0D;
const ID_INPUT: usize = 2;
const ID_SEND: usize = 3;
const ID_MIC: usize = 4;
const CLASS: &str = "DesktopAiAvatarBar";
/// gateway の text は 4000 字まで
const INPUT_LIMIT: usize = 4000;
/// 入力欄の高さ（96 dpi のとき）と、立ち絵との間
pub const HEIGHT_96: i32 = 38;
pub const GAP_96: i32 = 4;
/// 入力欄の最小の幅（1 人モードで立ち絵が細いときも打ちやすく）
const MIN_WIDTH_96: i32 = 300;

struct Bar {
    hwnd: HWND,
    input: HWND,
    send: HWND,
    /// マイクのボタン（聞き取りが使えないときは無い）
    mic: Option<HWND>,
    font: HFONT,
    dpi: u32,
}

/// マイクのボタンの状態。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MicState {
    Idle,
    Listening,
    Working,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

fn make_font(dpi: u32) -> HFONT {
    // SAFETY: フォントを作るだけ。古いフォントは呼んだ側が消す。
    unsafe {
        CreateFontW(
            -(11 * dpi as i32 / 72) - 1,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            wide("Yu Gothic UI").as_ptr(),
        )
    }
}

pub fn exists() -> bool {
    BAR.with(|b| b.borrow().is_some())
}

/// 作る（まだ表示はしない）。`mic` なら聞き取りのボタンも付ける。
pub fn create(mic: bool) {
    if exists() {
        return;
    }
    // SAFETY: Win32 の窓と子部品を作る。文字列は呼び出しの間生きている。
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (5 + 1) as _, // COLOR_WINDOW + 1
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            wide(&format!("{}に話しかける", super::cast_title())).as_ptr(),
            WS_POPUP | WS_BORDER,
            0,
            0,
            MIN_WIDTH_96,
            HEIGHT_96,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        let dpi = GetDpiForWindow(hwnd).max(96);
        let child = |class: &str, text: &str, style: u32, ex: u32, id: usize| {
            CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                10,
                10,
                hwnd,
                id as _,
                hinst,
                std::ptr::null(),
            )
        };
        let input = child(
            "EDIT",
            "",
            WS_TABSTOP | ES_AUTOHSCROLL,
            WS_EX_CLIENTEDGE,
            ID_INPUT,
        );
        let send = child("BUTTON", "送信", WS_TABSTOP | BS_DEFPUSHBUTTON, 0, ID_SEND);
        let mic = mic.then(|| child("BUTTON", MIC_IDLE, WS_TABSTOP, 0, ID_MIC));
        SendMessageW(input, EM_LIMITTEXT, INPUT_LIMIT, 0);
        SetWindowSubclass(input, Some(input_proc), 1, 0);
        let font = make_font(dpi);
        for h in [Some(input), Some(send), mic].into_iter().flatten() {
            SendMessageW(h, WM_SETFONT, font as usize, 1);
        }
        BAR.with(|b| {
            *b.borrow_mut() = Some(Bar {
                hwnd,
                input,
                send,
                mic,
                font,
                dpi,
            })
        });
        // 置くときの大きさが作ったときと同じだと WM_SIZE が来ない（1 人だけのとき）ので、ここで 1 回並べる
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut r);
        BAR.with(|b| {
            if let Some(bar) = b.borrow().as_ref() {
                layout(bar, r.right, r.bottom);
            }
        });
        set_cue("話しかける（Enter で送信）");
    }
}

/// 立ち絵のすぐ下（立ち絵が画面の上半分にあるときはすぐ上）に置く（avatar/place.rs の `bar_rect`）。
/// アバターが無ければ主モニターの作業領域の右下。
pub fn place(avatar: Option<Placement>) {
    BAR.with(|b| {
        let Some(bar) = b.borrow().as_ref().map(|b| (b.hwnd, b.dpi)) else {
            return;
        };
        let (hwnd, dpi) = bar;
        let h = scale(HEIGHT_96, dpi);
        let gap = scale(GAP_96, dpi);
        let min_w = scale(MIN_WIDTH_96, dpi);
        let r = match avatar {
            Some(p) => place::bar_rect(&p, h, gap, min_w),
            None => {
                let mut wa: RECT = Default::default();
                // SAFETY: 作業領域を読むだけ。
                unsafe {
                    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut RECT as *mut _, 0)
                };
                place::Rect {
                    x: wa.right - min_w - 16,
                    y: wa.bottom - h - gap,
                    w: min_w,
                    h,
                }
            }
        };
        // SAFETY: 自分の窓を動かすだけ。
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    });
}

/// 「常に前面に表示」を立ち絵とそろえる。
pub fn set_topmost(on: bool) {
    BAR.with(|b| {
        if let Some(bar) = b.borrow().as_ref() {
            // SAFETY: 自分の窓の重なり順を変えるだけ。
            unsafe {
                SetWindowPos(
                    bar.hwnd,
                    if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    });
}

/// 表示する。`activate` なら前に出して入力欄にフォーカス。
pub fn show(activate: bool) {
    BAR.with(|b| {
        if let Some(bar) = b.borrow().as_ref() {
            // SAFETY: 自分の窓を表示するだけ。
            unsafe {
                if activate {
                    ShowWindow(bar.hwnd, SW_SHOW);
                    SetForegroundWindow(bar.hwnd);
                    SetFocus(bar.input);
                } else {
                    ShowWindow(bar.hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
    });
}

/// 隠す（歩き回っている間）。
pub fn hide() {
    BAR.with(|b| {
        if let Some(bar) = b.borrow().as_ref() {
            // SAFETY: 自分の窓を隠すだけ。
            unsafe { ShowWindow(bar.hwnd, SW_HIDE) };
        }
    });
}

/// 画面に出ている。
pub fn is_visible() -> bool {
    BAR.with(|b| {
        b.borrow()
            .as_ref()
            // SAFETY: 表示中かを聞くだけ。
            .is_some_and(|bar| unsafe { IsWindowVisible(bar.hwnd) } != 0)
    })
}

/// 入力欄（とボタン）が今キーボードの入力を受けている。
pub fn has_focus() -> bool {
    BAR.with(|b| {
        b.borrow().as_ref().is_some_and(|bar| {
            // SAFETY: 前面の窓を聞くだけ。
            let fg = unsafe { GetForegroundWindow() };
            fg == bar.hwnd
        })
    })
}

/// 入力欄が空のときに出す薄い文字。
pub fn set_cue(text: &str) {
    BAR.with(|b| {
        if let Some(bar) = b.borrow().as_ref() {
            let w = wide(text);
            // SAFETY: wParam=1 でフォーカス中も表示。文字列は呼び出しの間生きている。
            unsafe { SendMessageW(bar.input, EM_SETCUEBANNER, 1, w.as_ptr() as isize) };
        }
    });
}

/// 考え中は送信ボタンを押せなくする（入力は続けられる）。
pub fn set_busy(busy: bool) {
    BAR.with(|b| {
        if let Some(bar) = b.borrow().as_ref() {
            // SAFETY: 子部品の有効・無効を変えるだけ。
            unsafe { EnableWindow(bar.send, (!busy) as i32) };
        }
    });
}

/// 入力欄の文字を取り出して空にする。
pub fn take_input() -> String {
    BAR.with(|b| {
        let Some(input) = b.borrow().as_ref().map(|b| b.input) else {
            return String::new();
        };
        // SAFETY: 長さを聞いてから、その長さ＋NUL のバッファに読む。
        unsafe {
            let n = GetWindowTextLengthW(input);
            let mut buf = vec![0u16; n as usize + 1];
            let got = GetWindowTextW(input, buf.as_mut_ptr(), buf.len() as i32);
            SetWindowTextW(input, wide("").as_ptr());
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    })
}

const MIC_IDLE: &str = "🎤";
const MIC_LISTENING: &str = "■";
const MIC_WORKING: &str = "…";

/// マイクのボタンの見た目（聞いている間は「■」で止める、文字にしている間は押せない）。
pub fn set_mic(state: MicState) {
    BAR.with(|b| {
        if let Some(mic) = b.borrow().as_ref().and_then(|b| b.mic) {
            let label = match state {
                MicState::Idle => MIC_IDLE,
                MicState::Listening => MIC_LISTENING,
                MicState::Working => MIC_WORKING,
            };
            // SAFETY: 自分の子部品の文字と有効・無効を変えるだけ。
            unsafe {
                SetWindowTextW(mic, wide(label).as_ptr());
                EnableWindow(mic, (state != MicState::Working) as i32);
            }
        }
    });
}

/// 入力欄に文字を入れる（聞き取った文を送らずに置くとき）。
pub fn set_input(text: &str) {
    BAR.with(|b| {
        if let Some(bar) = b.borrow().as_ref() {
            // SAFETY: 自分の入力欄の文字を替えるだけ。
            unsafe { SetWindowTextW(bar.input, wide(text).as_ptr()) };
        }
    });
}

fn layout(bar: &Bar, w: i32, h: i32) {
    let m = scale(3, bar.dpi);
    let btn_w = scale(64, bar.dpi);
    let mic_w = if bar.mic.is_some() {
        scale(36, bar.dpi)
    } else {
        0
    };
    let input_w = (w - 3 * m - btn_w - if mic_w > 0 { mic_w + m } else { 0 }).max(10);
    // SAFETY: 自分の子部品を並べるだけ。
    unsafe {
        MoveWindow(bar.input, m, m, input_w, h - 2 * m, 1);
        if let Some(mic) = bar.mic {
            MoveWindow(mic, m + input_w + m, m, mic_w, h - 2 * m, 1);
        }
        MoveWindow(bar.send, w - m - btn_w, m, btn_w, h - 2 * m, 1);
    }
}

unsafe extern "system" fn input_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if (msg == WM_KEYDOWN || msg == WM_CHAR) && wp == VK_RETURN {
        if msg == WM_KEYDOWN {
            ui_bridge::post(WM_APP_SEND);
        }
        return 0; // 単一行エディットの「ポン」という音を鳴らさない
    }
    // SAFETY: それ以外はエディット本来の処理に任せる。
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            let (w, h) = ((lp & 0xFFFF) as i32, ((lp >> 16) & 0xFFFF) as i32);
            BAR.with(|b| {
                if let Some(bar) = b.borrow().as_ref() {
                    layout(bar, w, h);
                }
            });
            0
        }
        WM_COMMAND => {
            match wp & 0xFFFF {
                ID_SEND => {
                    ui_bridge::post(WM_APP_SEND);
                }
                ID_MIC => {
                    ui_bridge::post(super::WM_APP_MIC);
                }
                _ => {}
            }
            0
        }
        WM_DPICHANGED => {
            let dpi = (wp & 0xFFFF) as u32;
            BAR.with(|b| {
                if let Some(bar) = b.borrow_mut().as_mut() {
                    let old = bar.font;
                    bar.dpi = dpi;
                    bar.font = make_font(dpi);
                    // SAFETY: フォントを替えてから古いものを消す。
                    unsafe {
                        for h in [Some(bar.input), Some(bar.send), bar.mic].into_iter().flatten() {
                            SendMessageW(h, WM_SETFONT, bar.font as usize, 1);
                        }
                        DeleteObject(old);
                    }
                }
            });
            // 位置はアバターに合わせ直す
            ui_bridge::post(ui_bridge::WM_APP_AVATAR_MOVED);
            0
        }
        // 閉じるボタンは無いが、Alt+F4 などで閉じられても壊さず隠すだけ（トレイから戻せる）
        0x0010 /* WM_CLOSE */ => {
            // SAFETY: 隠すだけ。
            unsafe { ShowWindow(hwnd, 0) };
            0
        }
        // SAFETY: 既定の処理に任せる。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 送信ボタン・Enter の知らせが、会話窓と入力欄のどちらから来たかを区別せずに済むよう、
/// 呼ぶ側は「入力欄に文字があればこちら、なければ会話窓」を見る。
pub fn has_text() -> bool {
    BAR.with(|b| {
        b.borrow()
            .as_ref()
            // SAFETY: 長さを聞くだけ。
            .is_some_and(|bar| unsafe { GetWindowTextLengthW(bar.input) } > 0)
    })
}
