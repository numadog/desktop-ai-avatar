//! 会話窓（Win32 の標準部品だけ。WebView2 などは使わない）。
//!
//! - 上: 会話の記録（RichEdit。話者ごとに色分け、URL はクリックでブラウザ）
//! - 下: 状態の 1 行、入力欄（Enter で送信。日本語入力の確定の Enter では送らない）と送信ボタン
//! - 閉じると窓は壊す（常駐はアバターとタスクトレイだけ。記録は App 側が持っていて、開き直すと描き直す）
//!
//! 窓の部品はこのスレッドの `CHAT` にだけ持つ。App（mod.rs）とは PostMessage でやり取りし、
//! 互いの状態を借りたまま相手を呼ばない（再入で RefCell が二重に借りられないように）。

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HFONT};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::UI::Controls::NMHDR;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateMenu, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetWindowTextLengthW, GetWindowTextW, HICON, ICON_BIG, ICON_SMALL, IDC_ARROW, LoadCursorW,
    MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MINMAXINFO, MoveWindow, PostMessageW,
    RegisterClassExW, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW,
    SetForegroundWindow, SetMenu, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CHAR,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_GETMINMAXINFO, WM_KEYDOWN, WM_NOTIFY,
    WM_SETFONT, WM_SETICON, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPEDWINDOW,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use super::{Entry, ID_MEMORY, ID_MODE_FIRST, ID_MODE_LAST, ID_NEW, WM_APP_SEND, wide};
use crate::ui_bridge;

// エディット・RichEdit のメッセージ（windows-sys に RichEdit が無いので自前で）
const WM_USER: u32 = 0x0400;
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_LIMITTEXT: u32 = 0x00C5;
const EM_SETBKGNDCOLOR: u32 = WM_USER + 67;
const EM_SETCHARFORMAT: u32 = WM_USER + 68;
const EM_SETEVENTMASK: u32 = WM_USER + 69;
const EM_GETTEXTRANGE: u32 = WM_USER + 75;
const EM_AUTOURLDETECT: u32 = WM_USER + 91;
const EM_GETTEXTLENGTHEX: u32 = WM_USER + 95;
const EM_SETTARGETDEVICE: u32 = WM_USER + 72;
const EN_LINK: u32 = 0x070B;
const ENM_LINK: u32 = 0x0400_0000;
const SCF_SELECTION: usize = 0x0001;
const SCF_ALL: usize = 0x0004;
const CFM_BOLD: u32 = 0x0000_0001;
const CFM_FACE: u32 = 0x2000_0000;
const CFM_COLOR: u32 = 0x4000_0000;
const CFM_SIZE: u32 = 0x8000_0000;
const CFE_BOLD: u32 = 0x0000_0001;
const GTL_PRECISE: u32 = 2;
const GTL_NUMCHARS: u32 = 8;
const WM_VSCROLL: u32 = 0x0115;
const SB_BOTTOM: usize = 7;
const WM_LBUTTONUP: u32 = 0x0202;
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_READONLY: u32 = 0x0800;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const SS_NOPREFIX: u32 = 0x0080;
const SS_ENDELLIPSIS: u32 = 0x4000;
const VK_RETURN: usize = 0x0D;
const WA_INACTIVE: usize = 0;

const ID_LOG: usize = 1;
const ID_INPUT: usize = 2;
const ID_SEND: usize = 3;
const ID_STATUS: usize = 4;
const ID_CLOSE: usize = 120;

/// 入力の上限（gateway の text は 4000 字まで）
const INPUT_LIMIT: usize = 4000;

#[repr(C)]
struct CharFormat2W {
    cb_size: u32,
    dw_mask: u32,
    dw_effects: u32,
    y_height: i32,
    y_offset: i32,
    cr_text_color: u32,
    b_char_set: u8,
    b_pitch_and_family: u8,
    sz_face_name: [u16; 32],
    w_weight: u16,
    s_spacing: i16,
    cr_back_color: u32,
    lcid: u32,
    dw_cookie: u32,
    s_style: i16,
    w_kerning: u16,
    b_underline_type: u8,
    b_animation: u8,
    b_rev_author: u8,
    b_underline_color: u8,
}

impl CharFormat2W {
    fn new(mask: u32) -> Self {
        // SAFETY: すべて数値の C 構造体なので 0 埋めで正しい初期値になる。
        let mut cf: Self = unsafe { std::mem::zeroed() };
        cf.cb_size = std::mem::size_of::<Self>() as u32;
        cf.dw_mask = mask;
        cf
    }
}

#[repr(C)]
struct GetTextLengthEx {
    flags: u32,
    codepage: u32,
}

// richedit.h は 4 バイト詰め（pshpack4）で決まっている
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct CharRange {
    cp_min: i32,
    cp_max: i32,
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct EnLink {
    nmhdr: NMHDR,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    chrg: CharRange,
}

// ENLINK の大きさ（64 ビット）: NMHDR 24 ＋ 4 ＋ 8 ＋ 8 ＋ 8
const _: () = assert!(std::mem::size_of::<EnLink>() == 52);

#[repr(C, packed(4))]
struct TextRangeW {
    chrg: CharRange,
    text: *mut u16,
}

struct Chat {
    hwnd: HWND,
    log: HWND,
    input: HWND,
    send: HWND,
    status: HWND,
    font: HFONT,
    dpi: u32,
}

thread_local! {
    static CHAT: RefCell<Option<Chat>> = const { RefCell::new(None) };
}

const CLASS: &str = "DesktopAiAvatarChat";

fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

/// 開く（開いていれば前に出す）。`entries` はこれまでの記録。
pub fn open(icons: (HICON, HICON), entries: &[Entry], status: &str, busy: bool, mode: &str) {
    if let Some(h) = CHAT.with(|c| c.borrow().as_ref().map(|c| c.hwnd)) {
        // SAFETY: 自分の窓を表示して前に出す。
        unsafe {
            ShowWindow(h, SW_SHOWNORMAL);
            SetForegroundWindow(h);
        }
        return;
    }
    // SAFETY: Win32 の窓と子部品を作る。文字列は呼び出しの間生きている。
    unsafe {
        // Windows のフォルダの物だけを読む（exe の隣に置かれた同名の DLL を読まない）
        LoadLibraryExW(
            wide("Msftedit.dll").as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (15 + 1) as _, // COLOR_BTNFACE + 1
            lpszClassName: class.as_ptr(),
            hIcon: icons.1,
            hIconSm: icons.0,
            ..Default::default()
        };
        RegisterClassExW(&wc); // 2 回目以降は失敗するが、登録済みなので問題ない
        let title = wide(&super::cast_title());
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            i32::MIN, // CW_USEDEFAULT
            i32::MIN,
            480,
            640,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icons.0 as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icons.1 as isize);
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
        let log = child(
            "RICHEDIT50W",
            "",
            WS_VSCROLL | ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL,
            WS_EX_CLIENTEDGE,
            ID_LOG,
        );
        let status_h = child("STATIC", status, SS_NOPREFIX | SS_ENDELLIPSIS, 0, ID_STATUS);
        let input = child(
            "EDIT",
            "",
            WS_TABSTOP | ES_AUTOHSCROLL,
            WS_EX_CLIENTEDGE,
            ID_INPUT,
        );
        let send = child("BUTTON", "送信", WS_TABSTOP | BS_DEFPUSHBUTTON, 0, ID_SEND);

        SendMessageW(input, EM_LIMITTEXT, INPUT_LIMIT, 0);
        SetWindowSubclass(input, Some(input_proc), 1, 0);
        SendMessageW(log, EM_SETBKGNDCOLOR, 0, rgb(0xFF, 0xFF, 0xFF) as isize);
        SendMessageW(log, EM_AUTOURLDETECT, 1, 0);
        SendMessageW(log, EM_SETEVENTMASK, 0, ENM_LINK as isize);
        SendMessageW(log, EM_SETTARGETDEVICE, 0, 0); // 窓の幅で折り返す
        let mut base = CharFormat2W::new(CFM_FACE | CFM_SIZE);
        base.y_height = 210; // 10.5pt（twip）
        set_face(&mut base, "Yu Gothic UI");
        SendMessageW(log, EM_SETCHARFORMAT, SCF_ALL, &base as *const _ as isize);

        SetMenu(hwnd, build_menu(mode));

        let font = make_font(dpi);
        for h in [status_h, input, send] {
            SendMessageW(h, WM_SETFONT, font as usize, 1);
        }
        CHAT.with(|c| {
            *c.borrow_mut() = Some(Chat {
                hwnd,
                log,
                input,
                send,
                status: status_h,
                font,
                dpi,
            })
        });
        // 既定の大きさを DPI に合わせる
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            scale(480, dpi),
            scale(640, dpi),
            0x0002 | SWP_NOZORDER | SWP_NOACTIVATE, // SWP_NOMOVE
        );
        for e in entries {
            append_entry(e);
        }
        set_status(status, busy);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(input);
    }
}

fn build_menu(mode: &str) -> windows_sys::Win32::UI::WindowsAndMessaging::HMENU {
    // SAFETY: メニューを作って窓に付ける（窓が壊れるときに一緒に壊れる）。
    unsafe {
        let bar = CreateMenu();
        let conv = CreatePopupMenu();
        let t = |s: &str| wide(s);
        AppendMenuW(conv, MF_STRING, ID_NEW, t("新しい会話(&N)").as_ptr());
        AppendMenuW(
            conv,
            MF_STRING,
            ID_MEMORY,
            t("覚えていることを見る(&M)").as_ptr(),
        );
        AppendMenuW(conv, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(conv, MF_STRING, ID_CLOSE, t("閉じる(&C)").as_ptr());
        AppendMenuW(bar, MF_POPUP, conv as usize, t("会話(&C)").as_ptr());
        let modes = CreatePopupMenu();
        for (i, (m, label)) in crate::pack::cast().modes().iter().enumerate() {
            let flags = MF_STRING | if mode == *m { MF_CHECKED } else { 0 };
            AppendMenuW(modes, flags, ID_MODE_FIRST + i, t(label).as_ptr());
        }
        AppendMenuW(bar, MF_POPUP, modes as usize, t("モード(&M)").as_ptr());
        bar
    }
}

/// モードが変わったらメニューのチェックを付け直す。
pub fn set_mode(mode: &str) {
    CHAT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            // SAFETY: 古いメニューを外して新しいものに替える（古いメニューは SetMenu の後に消す）。
            unsafe {
                let old = windows_sys::Win32::UI::WindowsAndMessaging::GetMenu(c.hwnd);
                SetMenu(c.hwnd, build_menu(mode));
                if !old.is_null() {
                    windows_sys::Win32::UI::WindowsAndMessaging::DestroyMenu(old);
                }
            }
        }
    });
}

fn set_face(cf: &mut CharFormat2W, face: &str) {
    for (d, s) in cf
        .sz_face_name
        .iter_mut()
        .zip(face.encode_utf16().chain([0]))
    {
        *d = s;
    }
}

pub(super) fn make_font(dpi: u32) -> HFONT {
    // SAFETY: フォントを作るだけ。古いフォントは呼んだ側が消す。
    unsafe {
        CreateFontW(
            -(10 * dpi as i32 / 72) - 1,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            wide("Yu Gothic UI").as_ptr(),
        )
    }
}

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

/// 話者の名前の色（パックの color）
fn color_of(speaker: &str) -> u32 {
    crate::pack::cast()
        .get(speaker)
        .map_or(rgb(0x33, 0x33, 0x33), |p| p.colorref())
}

fn emotion_label(e: &str) -> Option<&'static str> {
    Some(match e {
        "happy" => "うれしい",
        "fun" => "たのしい",
        "angry" => "おこ",
        "sad" => "かなしい",
        "crying" => "なきそう",
        "sulky" => "すね",
        _ => return None,
    })
}

/// 記録の最後に色付きの文字を足す。
fn append(log: HWND, text: &str, color: u32, bold: bool) {
    let len = GetTextLengthEx {
        flags: GTL_NUMCHARS | GTL_PRECISE,
        codepage: 1200,
    };
    // SAFETY: RichEdit へのメッセージ。構造体と文字列は呼び出しの間生きている。
    unsafe {
        let n = SendMessageW(log, EM_GETTEXTLENGTHEX, &len as *const _ as usize, 0);
        SendMessageW(log, EM_SETSEL, n as usize, n);
        let mut cf = CharFormat2W::new(CFM_COLOR | CFM_BOLD);
        cf.cr_text_color = color;
        cf.dw_effects = if bold { CFE_BOLD } else { 0 };
        SendMessageW(
            log,
            EM_SETCHARFORMAT,
            SCF_SELECTION,
            &cf as *const _ as isize,
        );
        let w = wide(text);
        SendMessageW(log, EM_REPLACESEL, 0, w.as_ptr() as isize);
        SendMessageW(log, WM_VSCROLL, SB_BOTTOM, 0);
    }
}

pub fn append_entry(e: &Entry) {
    let Some(log) = CHAT.with(|c| c.borrow().as_ref().map(|c| c.log)) else {
        return;
    };
    let gray = rgb(0x77, 0x77, 0x77);
    match e {
        Entry::User(t) => {
            append(log, "あなた\n", rgb(0x55, 0x55, 0x55), true);
            append(log, &format!("{t}\n\n"), rgb(0x22, 0x22, 0x22), false);
        }
        Entry::Sister {
            speaker,
            name,
            text,
            emotion,
        } => {
            let label = emotion.as_deref().and_then(emotion_label);
            let head = match label {
                Some(l) => format!("{name}（{l}）\n"),
                None => format!("{name}\n"),
            };
            append(log, &head, color_of(speaker), true);
            append(log, &format!("{text}\n\n"), rgb(0x22, 0x22, 0x22), false);
        }
        Entry::Footer(t) => append(log, &format!("{t}\n\n"), gray, false),
        Entry::Info(t) => append(log, &format!("{t}\n\n"), gray, false),
        Entry::Error(t) => append(log, &format!("{t}\n\n"), rgb(0xC0, 0x20, 0x20), false),
    }
}

/// 状態の 1 行と、送信できるか（考え中は送れない）。
pub fn set_status(text: &str, busy: bool) {
    CHAT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            // SAFETY: 自分の子部品の文字と有効・無効を変えるだけ。
            unsafe {
                SetWindowTextW(c.status, wide(text).as_ptr());
                EnableWindow(c.send, (!busy) as i32);
            }
        }
    });
}

/// 入力欄の文字を取り出して空にする。
pub fn take_input() -> String {
    CHAT.with(|c| {
        let Some(c) = c.borrow().as_ref().map(|c| c.input) else {
            return String::new();
        };
        // SAFETY: 長さを聞いてから、その長さ＋NUL のバッファに読む。
        unsafe {
            let n = GetWindowTextLengthW(c);
            let mut buf = vec![0u16; n as usize + 1];
            let got = GetWindowTextW(c, buf.as_mut_ptr(), buf.len() as i32);
            SetWindowTextW(c, wide("").as_ptr());
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    })
}

fn layout(c: &Chat, w: i32, h: i32) {
    let d = c.dpi;
    let m = scale(8, d);
    let row = scale(30, d);
    let status_h = scale(22, d);
    let btn_w = scale(76, d);
    // SAFETY: 自分の子部品を並べ直すだけ。
    unsafe {
        let input_y = h - m - row;
        let status_y = input_y - m / 2 - status_h;
        MoveWindow(
            c.log,
            m,
            m,
            (w - 2 * m).max(10),
            (status_y - m - m / 2).max(10),
            1,
        );
        MoveWindow(c.status, m, status_y, (w - 2 * m).max(10), status_h, 1);
        MoveWindow(c.input, m, input_y, (w - 3 * m - btn_w).max(10), row, 1);
        MoveWindow(c.send, w - m - btn_w, input_y, btn_w, row, 1);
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
    // Enter で送信。日本語入力の変換中の Enter は IME が先に受け取るので、ここには確定後の Enter だけが来る。
    if (msg == WM_KEYDOWN || msg == WM_CHAR) && wp == VK_RETURN {
        if msg == WM_KEYDOWN {
            let parent = CHAT.with(|c| c.borrow().as_ref().map(|c| c.hwnd));
            if let Some(p) = parent {
                // SAFETY: 自分の親窓に「送信ボタンが押された」と同じ知らせを送る。
                unsafe { PostMessageW(p, WM_COMMAND, ID_SEND, 0) };
            }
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
            CHAT.with(|c| {
                if let Some(c) = c.borrow().as_ref() {
                    layout(c, w, h);
                }
            });
            0
        }
        WM_GETMINMAXINFO => {
            let dpi = CHAT
                .with(|c| c.borrow().as_ref().map(|c| c.dpi))
                .unwrap_or(96);
            // SAFETY: lParam は MINMAXINFO を指す（Windows の約束）。
            let mm = unsafe { &mut *(lp as *mut MINMAXINFO) };
            mm.ptMinTrackSize.x = scale(320, dpi);
            mm.ptMinTrackSize.y = scale(300, dpi);
            0
        }
        WM_DPICHANGED => {
            let dpi = (wp & 0xFFFF) as u32;
            // SAFETY: lParam は新しい大きさの提案（RECT）を指す。
            let rc = unsafe { &*(lp as *const RECT) };
            CHAT.with(|c| {
                if let Some(c) = c.borrow_mut().as_mut() {
                    let old = c.font;
                    c.dpi = dpi;
                    c.font = make_font(dpi);
                    // SAFETY: 子部品のフォントを替えてから古いフォントを消す。
                    unsafe {
                        for h in [c.status, c.input, c.send] {
                            SendMessageW(h, WM_SETFONT, c.font as usize, 1);
                        }
                        DeleteObject(old);
                    }
                }
            });
            // SAFETY: 提案どおりの位置・大きさにする（WM_SIZE で並べ直される）。
            unsafe {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            0
        }
        WM_ACTIVATE => {
            if wp & 0xFFFF != WA_INACTIVE
                && let Some(input) = CHAT.with(|c| c.borrow().as_ref().map(|c| c.input))
            {
                // SAFETY: 入力欄にフォーカスを移すだけ。
                unsafe { SetFocus(input) };
            }
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            match id {
                ID_SEND => {
                    ui_bridge::post(WM_APP_SEND);
                }
                ID_CLOSE => {
                    // SAFETY: 自分に閉じる知らせを送る。
                    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                }
                id if id == ID_NEW
                    || id == ID_MEMORY
                    || (ID_MODE_FIRST..=ID_MODE_LAST).contains(&id) =>
                {
                    super::post_menu(id);
                }
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            // SAFETY: lParam は NMHDR で始まる構造体を指す。EN_LINK なら ENLINK。
            let hdr = unsafe { &*(lp as *const NMHDR) };
            if hdr.code == EN_LINK {
                // SAFETY: EN_LINK の lParam は ENLINK。詰めた並びなので、そろえずに写す。
                let link = unsafe { std::ptr::read_unaligned(lp as *const EnLink) };
                if link.msg == WM_LBUTTONUP {
                    open_link(hdr.hwndFrom, link.chrg);
                }
            }
            0
        }
        WM_CLOSE => {
            // SAFETY: 窓を壊す（WM_DESTROY で片付ける）。
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            if let Some(c) = CHAT.with(|c| c.borrow_mut().take()) {
                // SAFETY: 自分で作ったフォントを消す。
                unsafe { DeleteObject(c.font) };
            }
            0
        }
        // SAFETY: 既定の処理に任せる。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// クリックされた URL をブラウザで開く（http / https だけ）。
fn open_link(log: HWND, r: CharRange) {
    let n = r.cp_max.saturating_sub(r.cp_min).clamp(0, 4096);
    if r.cp_min < 0 || n == 0 {
        return;
    }
    // 範囲も、用意した長さに収める（RichEdit は範囲の分だけ書く）
    let chrg = CharRange {
        cp_min: r.cp_min,
        cp_max: r.cp_min + n,
    };
    let n = n as usize;
    let mut buf = vec![0u16; n + 1];
    let mut tr = TextRangeW {
        chrg,
        text: buf.as_mut_ptr(),
    };
    // SAFETY: バッファは範囲の長さ＋NUL。RichEdit がそこに書く。
    unsafe { SendMessageW(log, EM_GETTEXTRANGE, 0, &mut tr as *mut _ as isize) };
    let end = buf.iter().position(|&c| c == 0).unwrap_or(n);
    let url = String::from_utf16_lossy(&buf[..end]);
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    // SAFETY: 既定のブラウザで開く。
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(&url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}
