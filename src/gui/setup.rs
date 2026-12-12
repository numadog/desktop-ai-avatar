//! 設定の画面（Win32 の標準部品だけ）。
//!
//! - 開くたびに設定ファイルを読み直す。「保存して再起動」で、変えた所だけを書く（settings.rs）
//! - 保存してある API キーは画面に出さない。入れたキーも、記録や表示に出さない
//! - 時間のかかること（AI に話しかける・聞き取りの用意）は別のスレッドで行い、`WM_JOB` で結果を受け取る
//!
//! 部品の置き場所は 96 DPI の座標で持ち、画面の DPI に合わせて置き直す。窓の大きさは変えられない。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, ICC_TAB_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, NMHDR, TCIF_TEXT,
    TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW, TCN_SELCHANGE,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::chat::make_font;
use super::wide;
use crate::backend::openai::{self, OpenAiConfig};
use crate::config::{self, Config};
use crate::settings::{self, Form, PRESETS};

/// 別のスレッドの仕事が終わった
const WM_JOB: u32 = WM_APP + 1;

const EM_SETCUEBANNER: u32 = 0x1501;
const EM_LIMITTEXT: u32 = 0x00C5;
const CB_SETMINVISIBLE: u32 = 0x1701;

/// 中身の大きさ（96 DPI）
const WIDTH: i32 = 620;
const HEIGHT: i32 = 470;

const PAGES: [&str; 4] = ["AI", "立ち絵と声", "聞き取り", "通知と話題"];
/// どのページでも見せる部品
const ALWAYS: usize = usize::MAX;

const ID_TABS: i32 = 10;
const ID_STATUS: i32 = 11;
const ID_SAVE: i32 = 12;
const ID_CLOSE: i32 = IDCANCEL; // Esc でも閉じる

const ID_PRESET: i32 = 20;
const ID_URL: i32 = 21;
const ID_MODEL: i32 = 22;
const ID_MODELS: i32 = 23;
const ID_KEY: i32 = 24;
const ID_KEY_NOTE: i32 = 25;
const ID_JSON: i32 = 26;
const ID_TRY: i32 = 27;
const ID_AI_HELP: i32 = 28;
const ID_RESULT: i32 = 29;

const ID_ASSETS: i32 = 40;
const ID_BROWSE: i32 = 41;
const ID_ART: i32 = 42;
const ID_PLACE: i32 = 43;
const ID_ART_HELP: i32 = 44;
const ID_MODE: i32 = 45;
const ID_VOICE: i32 = 46;
const ID_VOICEVOX: i32 = 47;
const ID_VOICE_ON: i32 = 48;

const ID_STT: i32 = 60;
const ID_STT_STATE: i32 = 61;
const ID_STT_GET: i32 = 62;
const ID_HOTKEY: i32 = 63;
const ID_AUTO_SEND: i32 = 64;

const ID_NOTIFY: i32 = 80;
const ID_NOTICES: i32 = 81;
const ID_STEAM: i32 = 82;
const ID_STEAM_KEY: i32 = 83;
const ID_STEAM_HELP: i32 = 84;
const ID_REGION: i32 = 85;
const ID_FEEDS: i32 = 86;

const REPO: &str = "https://github.com/numadog/desktop-ai-avatar/blob/main/docs";

struct Ctl {
    h: HWND,
    page: usize,
    rect: [i32; 4],
}

struct Setup {
    hwnd: HWND,
    ctls: Vec<Ctl>,
    font: HFONT,
    file: PathBuf,
    cfg: Config,
    /// 開いたときの値
    old: Form,
    /// 別のスレッドの仕事の数（0 でない間は、重ねて頼めない）
    working: bool,
}

thread_local! {
    static SETUP: RefCell<Option<Setup>> = const { RefCell::new(None) };
}

/// 別のスレッドの結果（窓を閉じたあとに届いたものは捨てる）
enum Done {
    Tried(String),
    Models(Result<Vec<String>, String>),
    Whisper(Result<(), String>),
}
static DONE: Mutex<Option<Done>> = Mutex::new(None);

/// 開く（開いていれば前に出す）。`config` は起動のときに指定した設定ファイル。
pub fn open(icons: (HICON, HICON), config: Option<&Path>) -> Result<(), String> {
    if let Some(h) = SETUP.with(|s| s.borrow().as_ref().map(|s| s.hwnd)) {
        // SAFETY: 自分の窓を表示して前に出す。
        unsafe {
            ShowWindow(h, SW_SHOWNORMAL);
            SetForegroundWindow(h);
        }
        return Ok(());
    }
    let cfg = config::load(config)?;
    let old = Form::new(&cfg, &crate::state::load());
    let file = config.map_or_else(config::default_config_path, Path::to_path_buf);
    // SAFETY: Win32 の窓と子部品を作る。文字列は呼び出しの間生きている。
    unsafe {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TAB_CLASSES,
        });
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("DesktopAiAvatarSetup");
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (15 + 1) as _, // COLOR_BTNFACE + 1
            lpszClassName: class.as_ptr(),
            hIcon: icons.1,
            hIconSm: icons.0,
            ..Default::default()
        }); // 2 回目以降は失敗するが、登録済みなので問題ない
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            wide("設定 - desktop-ai-avatar").as_ptr(),
            STYLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            WIDTH,
            HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err("設定の画面を開けませんでした".into());
        }
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icons.0 as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icons.1 as isize);
        let ctls = build(hwnd, &cfg);
        fill(hwnd, &old);
        SETUP.with(|s| {
            *s.borrow_mut() = Some(Setup {
                hwnd,
                ctls,
                font: std::ptr::null_mut(),
                file,
                cfg,
                old,
                working: false,
            })
        });
        let dpi = GetDpiForWindow(hwnd).max(96);
        let (w, h) = outer(dpi);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            w,
            h,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        layout(dpi);
        show_page(0);
        key_note(hwnd);
        art_status(hwnd);
        voice_status(hwnd);
        stt_status(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    Ok(())
}

/// Tab キーでの移動などを標準の動きに任せる。処理したら true。
pub fn handle_key(msg: &MSG) -> bool {
    let Some(h) = SETUP.with(|s| s.try_borrow().ok()?.as_ref().map(|s| s.hwnd)) else {
        return false;
    };
    // SAFETY: 自分の窓と、受け取ったばかりのメッセージを渡す。
    unsafe { IsDialogMessageW(h, msg) != 0 }
}

const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

/// 中身がちょうど入る窓の大きさ
fn outer(dpi: u32) -> (i32, i32) {
    let d = dpi as i32;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: WIDTH * d / 96,
        bottom: HEIGHT * d / 96,
    };
    // SAFETY: 手元の RECT を広げるだけ。
    unsafe { AdjustWindowRectExForDpi(&mut rc, STYLE, 0, WS_EX_CONTROLPARENT, dpi) };
    (rc.right - rc.left, rc.bottom - rc.top)
}

/// 部品を作る。
fn build(hwnd: HWND, cfg: &Config) -> Vec<Ctl> {
    let mut v: Vec<Ctl> = Vec::new();
    let mut add =
        |page: usize, class: &str, text: &str, style: u32, ex: u32, id: i32, rect: [i32; 4]| {
            // SAFETY: 子部品を作る。文字列は呼び出しの間生きている。
            let h = unsafe {
                CreateWindowExW(
                    ex,
                    wide(class).as_ptr(),
                    wide(text).as_ptr(),
                    WS_CHILD | style,
                    0,
                    0,
                    10,
                    10,
                    hwnd,
                    id as isize as _,
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                )
            };
            v.push(Ctl { h, page, rect });
            h
        };
    // ── 部品の種類 ──
    const EDGE: u32 = WS_EX_CLIENTEDGE;
    const EDIT: u32 = WS_TABSTOP | ES_AUTOHSCROLL as u32;
    const SECRET: u32 = EDIT | ES_PASSWORD as u32;
    const MULTI: u32 = WS_TABSTOP | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL) as u32;
    const PUSH: u32 = WS_TABSTOP | BS_PUSHBUTTON as u32;
    const CHECK: u32 = WS_TABSTOP | (BS_AUTOCHECKBOX | BS_MULTILINE) as u32;
    const PICK: u32 = WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
    const NOTE: u32 = 0x0080; // SS_NOPREFIX
    // 見出しの列と中身の列
    const X: i32 = 20;
    const CX: i32 = 140;
    const CW: i32 = WIDTH - CX - 20;

    let tabs = add(
        ALWAYS,
        "SysTabControl32",
        "",
        WS_TABSTOP,
        0,
        ID_TABS,
        [12, 10, WIDTH - 24, 30],
    );
    // SAFETY: タブに見出しを入れる。文字列は呼び出しの間生きている。
    unsafe {
        for (i, p) in PAGES.iter().enumerate() {
            let mut text = wide(p);
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: text.as_mut_ptr(),
                ..Default::default()
            };
            SendMessageW(tabs, TCM_INSERTITEMW, i, &raw const item as isize);
        }
    }

    // ── AI ──
    let p = 0;
    add(p, "STATIC", "つなぎ先", NOTE, 0, 0, [X, 59, 110, 20]);
    let preset = add(p, "COMBOBOX", "", PICK, 0, ID_PRESET, [CX, 55, CW, 200]);
    for t in PRESETS
        .iter()
        .map(|p| p.label)
        .chain(["そのほか（OpenAI 互換の API）"])
    {
        add_item(preset, t);
    }
    add(p, "STATIC", "URL", NOTE, 0, 0, [X, 95, 110, 20]);
    add(p, "EDIT", "", EDIT, EDGE, ID_URL, [CX, 91, CW, 26]);
    add(p, "STATIC", "モデル", NOTE, 0, 0, [X, 131, 110, 20]);
    let model = WS_TABSTOP | WS_VSCROLL | (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32;
    let model = add(
        p,
        "COMBOBOX",
        "",
        model,
        0,
        ID_MODEL,
        [CX, 127, CW - 130, 300],
    );
    add(
        p,
        "BUTTON",
        "一覧を取る",
        PUSH,
        0,
        ID_MODELS,
        [CX + CW - 120, 126, 120, 28],
    );
    add(p, "STATIC", "API キー", NOTE, 0, 0, [X, 167, 110, 20]);
    let key = add(p, "EDIT", "", SECRET, EDGE, ID_KEY, [CX, 163, CW, 26]);
    add(p, "STATIC", "", NOTE, 0, ID_KEY_NOTE, [CX, 194, CW, 20]);
    add(
        p,
        "BUTTON",
        "返事の形を JSON に指定する（状態 400 で失敗するなら外す）",
        CHECK,
        0,
        ID_JSON,
        [CX, 219, CW, 22],
    );
    add(
        p,
        "BUTTON",
        "つながるか試す",
        PUSH,
        0,
        ID_TRY,
        [CX, 252, 150, 30],
    );
    add(
        p,
        "BUTTON",
        "つなぎ方の説明を開く",
        PUSH,
        0,
        ID_AI_HELP,
        [CX + 160, 252, 180, 30],
    );
    add(
        p,
        "EDIT",
        "",
        MULTI | ES_READONLY as u32,
        EDGE,
        ID_RESULT,
        [CX, 292, CW, 110],
    );

    // ── 立ち絵と声 ──
    let p = 1;
    add(
        p,
        "STATIC",
        "立ち絵のフォルダ",
        NOTE,
        0,
        0,
        [X, 59, 115, 20],
    );
    add(p, "EDIT", "", EDIT, EDGE, ID_ASSETS, [CX, 55, CW - 100, 26]);
    add(
        p,
        "BUTTON",
        "参照…",
        PUSH,
        0,
        ID_BROWSE,
        [CX + CW - 90, 54, 90, 28],
    );
    let seen = MULTI | ES_READONLY as u32;
    add(p, "EDIT", "", seen, EDGE, ID_ART, [CX, 91, CW, 90]);
    add(
        p,
        "BUTTON",
        "立ち絵（PSD）を選んで置く…",
        PUSH,
        0,
        ID_PLACE,
        [CX, 191, 220, 30],
    );
    add(
        p,
        "BUTTON",
        "配布元と規約を開く",
        PUSH,
        0,
        ID_ART_HELP,
        [CX + 230, 191, 180, 30],
    );
    add(p, "STATIC", "話す相手", NOTE, 0, 0, [X, 245, 110, 20]);
    let mode = add(p, "COMBOBOX", "", PICK, 0, ID_MODE, [CX, 241, 220, 200]);
    for (_, label) in crate::pack::cast().modes() {
        add_item(mode, &label);
    }
    add(p, "STATIC", "声（VOICEVOX）", NOTE, 0, 0, [X, 291, 115, 20]);
    add(
        p,
        "BUTTON",
        "話すときに声を出す",
        CHECK,
        0,
        ID_VOICE_ON,
        [CX, 290, CW, 22],
    );
    add(p, "STATIC", "", NOTE, 0, ID_VOICE, [CX, 318, CW, 40]);
    add(
        p,
        "BUTTON",
        "VOICEVOX のページを開く",
        PUSH,
        0,
        ID_VOICEVOX,
        [CX, 364, 220, 30],
    );

    // ── 聞き取り ──
    let p = 2;
    add(
        p,
        "BUTTON",
        "マイクで話しかける",
        CHECK,
        0,
        ID_STT,
        [X, 55, WIDTH - 40, 22],
    );
    add(
        p,
        "STATIC",
        "",
        NOTE,
        0,
        ID_STT_STATE,
        [X, 90, WIDTH - 40, 60],
    );
    add(
        p,
        "BUTTON",
        "聞き取りを用意する…",
        PUSH,
        0,
        ID_STT_GET,
        [X, 155, 220, 30],
    );
    add(p, "STATIC", "押して話すキー", NOTE, 0, 0, [X, 214, 115, 20]);
    add(p, "EDIT", "", EDIT, EDGE, ID_HOTKEY, [CX, 210, 220, 26]);
    add(
        p,
        "STATIC",
        "空にすると使いません",
        NOTE,
        0,
        0,
        [CX + 232, 214, 200, 20],
    );
    add(
        p,
        "BUTTON",
        "聞き取った文をそのまま送る（外すと、入力欄に入れるだけ）",
        CHECK,
        0,
        ID_AUTO_SEND,
        [X, 252, WIDTH - 40, 22],
    );

    // ── 通知と話題 ──
    let p = 3;
    let apps: Vec<&str> = cfg.notify.apps.values().map(String::as_str).collect();
    let w = WIDTH - 40;
    let t = format!("届いた通知を読み上げる（{}）", apps.join("・"));
    add(p, "BUTTON", &t, CHECK, 0, ID_NOTIFY, [X, 55, w, 22]);
    let t = "読み上げたあと、キャラがひとこと言う（通知の中身を AI のつなぎ先に送ります）";
    add(p, "BUTTON", t, CHECK, 0, ID_NOTICES, [X, 85, w, 22]);
    let t = "Steam のフレンドがゲームを始めたら知らせる";
    add(p, "BUTTON", t, CHECK, 0, ID_STEAM, [X, 125, w, 22]);
    add(p, "STATIC", "Web API キー", NOTE, 0, 0, [X, 159, 110, 20]);
    let steam = add(
        p,
        "EDIT",
        "",
        SECRET,
        EDGE,
        ID_STEAM_KEY,
        [CX, 155, CW - 190, 26],
    );
    let t = "キーを作るページを開く";
    add(
        p,
        "BUTTON",
        t,
        PUSH,
        0,
        ID_STEAM_HELP,
        [CX + CW - 180, 154, 180, 28],
    );
    add(p, "STATIC", "天気の地域", NOTE, 0, 0, [X, 205, 110, 20]);
    let region = add(p, "COMBOBOX", "", PICK, 0, ID_REGION, [CX, 201, 220, 300]);
    add_item(region, "使わない");
    for r in crate::location::prefecture_names() {
        add_item(region, r);
    }
    add(p, "STATIC", "ニュースの RSS", NOTE, 0, 0, [X, 249, 110, 20]);
    let feeds = MULTI | ES_WANTRETURN as u32;
    add(p, "EDIT", "", feeds, EDGE, ID_FEEDS, [CX, 245, CW, 110]);
    let t = "1 行に 1 つ、URL を書きます。見出しを雑談の種にします";
    add(p, "STATIC", t, NOTE, 0, 0, [CX, 360, CW, 20]);

    // ── 下の段 ──
    add(ALWAYS, "STATIC", "", NOTE, 0, ID_STATUS, [X, 418, 320, 40]);
    add(
        ALWAYS,
        "BUTTON",
        "保存して再起動",
        PUSH,
        0,
        ID_SAVE,
        [WIDTH - 260, 422, 140, 32],
    );
    add(
        ALWAYS,
        "BUTTON",
        "閉じる",
        PUSH,
        0,
        ID_CLOSE,
        [WIDTH - 110, 422, 90, 32],
    );

    // SAFETY: 自分で作った部品への設定。文字列は呼び出しの間生きている。
    unsafe {
        for (h, has) in [
            (key, cfg.openai.api_key_file.is_some()),
            (steam, cfg.steam.read_key().is_ok()),
        ] {
            let cue = if has {
                "保存してあります（変えるときだけ入れる）"
            } else {
                ""
            };
            SendMessageW(h, EM_SETCUEBANNER, 1, wide(cue).as_ptr() as isize);
            SendMessageW(h, EM_LIMITTEXT, 500, 0);
        }
        SendMessageW(model, CB_SETMINVISIBLE, 12, 0);
        SendMessageW(region, CB_SETMINVISIBLE, 12, 0);
    }
    v
}

// ── 部品の小物 ──

fn item(hwnd: HWND, id: i32) -> HWND {
    // SAFETY: 無ければ null が返るだけ。
    unsafe { GetDlgItem(hwnd, id) }
}

fn add_item(combo: HWND, text: &str) {
    // SAFETY: 文字列は呼び出しの間生きている（中で写される）。
    unsafe { SendMessageW(combo, CB_ADDSTRING, 0, wide(text).as_ptr() as isize) };
}

fn send(hwnd: HWND, id: i32, msg: u32, wp: usize) -> isize {
    // SAFETY: 数だけを渡すメッセージに使う。
    unsafe { SendMessageW(item(hwnd, id), msg, wp, 0) }
}

fn text(hwnd: HWND, id: i32) -> String {
    let h = item(hwnd, id);
    // SAFETY: 長さを聞いてから、その分の入れ物を渡す。
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn set_text(hwnd: HWND, id: i32, s: &str) {
    // 複数行の欄の改行は CRLF
    let s = s.replace("\r\n", "\n").replace('\n', "\r\n");
    // SAFETY: 文字列は呼び出しの間生きている。
    unsafe { SetWindowTextW(item(hwnd, id), wide(&s).as_ptr()) };
}

fn checked(hwnd: HWND, id: i32) -> bool {
    send(hwnd, id, BM_GETCHECK, 0) == BST_CHECKED as isize
}

fn enable(hwnd: HWND, id: i32, on: bool) {
    // SAFETY: 自分の部品の入り切り。
    unsafe { EnableWindow(item(hwnd, id), on as i32) };
}

fn open_url(url: &str) {
    // SAFETY: 決まった https の URL を既定のブラウザで開く。
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}

fn ask(hwnd: HWND, text: &str, style: MESSAGEBOX_STYLE) -> bool {
    // SAFETY: 文字列は呼び出しの間生きている。
    let r = unsafe { MessageBoxW(hwnd, wide(text).as_ptr(), wide("設定").as_ptr(), style) };
    r == IDYES
}

fn with<R>(f: impl FnOnce(&mut Setup) -> R) -> Option<R> {
    SETUP.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// 部品を DPI に合わせて置き直す。
fn layout(dpi: u32) {
    with(|s| {
        let font = make_font(dpi);
        let px = |v: i32| v * dpi as i32 / 96;
        for c in &s.ctls {
            let [x, y, w, h] = c.rect;
            // SAFETY: 自分で作った部品を動かして、フォントを付ける。
            unsafe {
                SendMessageW(c.h, WM_SETFONT, font as usize, 1);
                MoveWindow(c.h, px(x), px(y), px(w), px(h), 1);
            }
        }
        // SAFETY: どの部品も使わなくなった古いフォントを消す。
        unsafe { DeleteObject(std::mem::replace(&mut s.font, font)) };
    });
}

fn show_page(page: usize) {
    with(|s| {
        for c in &s.ctls {
            let on = c.page == ALWAYS || c.page == page;
            // SAFETY: 自分で作った部品の出し入れ。
            unsafe { ShowWindow(c.h, if on { SW_SHOWNA } else { SW_HIDE }) };
        }
    });
}

// ── 値の出し入れ ──

fn fill(hwnd: HWND, f: &Form) {
    set_text(hwnd, ID_URL, &f.ai_url);
    set_text(hwnd, ID_MODEL, &f.ai_model);
    select_preset(hwnd, &f.ai_url);
    set_text(hwnd, ID_ASSETS, &f.assets);
    set_text(hwnd, ID_HOTKEY, &f.hotkey);
    set_text(hwnd, ID_FEEDS, &f.feeds.join("\n"));
    for (id, on) in [
        (ID_JSON, f.ai_json),
        (ID_VOICE_ON, f.voice),
        (ID_STT, f.stt),
        (ID_AUTO_SEND, f.auto_send),
        (ID_NOTIFY, f.notify),
        (ID_NOTICES, f.notices),
        (ID_STEAM, f.steam),
    ] {
        send(hwnd, id, BM_SETCHECK, on as usize);
    }
    let modes = crate::pack::cast().modes();
    let i = modes.iter().position(|m| m.0 == f.mode);
    send(hwnd, ID_MODE, CB_SETCURSEL, i.unwrap_or(usize::MAX));
    let i = crate::location::prefecture_names().position(|r| r == f.region);
    send(hwnd, ID_REGION, CB_SETCURSEL, i.map_or(0, |i| i + 1));
}

/// 画面の値。決めていない欄（一覧に無い相手など）は `old` のまま。
fn read(hwnd: HWND, old: &Form) -> Form {
    let line = |id: i32| text(hwnd, id).trim().to_string();
    let picked = |id: i32| usize::try_from(send(hwnd, id, CB_GETCURSEL, 0)).ok();
    Form {
        ai_url: line(ID_URL),
        ai_model: line(ID_MODEL),
        ai_json: checked(hwnd, ID_JSON),
        ai_key: line(ID_KEY),
        assets: line(ID_ASSETS),
        mode: picked(ID_MODE)
            .and_then(|i| crate::pack::cast().modes().into_iter().nth(i))
            .map_or_else(|| old.mode.clone(), |m| m.0),
        voice: checked(hwnd, ID_VOICE_ON),
        stt: checked(hwnd, ID_STT),
        hotkey: line(ID_HOTKEY),
        auto_send: checked(hwnd, ID_AUTO_SEND),
        notify: checked(hwnd, ID_NOTIFY),
        notices: checked(hwnd, ID_NOTICES),
        steam: checked(hwnd, ID_STEAM),
        steam_key: line(ID_STEAM_KEY),
        region: picked(ID_REGION)
            .filter(|i| *i > 0)
            .and_then(|i| crate::location::prefecture_names().nth(i - 1))
            .unwrap_or_default()
            .to_string(),
        feeds: text(hwnd, ID_FEEDS)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

/// いまの画面の値と、開いたときの値・設定
fn current(hwnd: HWND) -> Option<(Form, Form, Config)> {
    let (old, cfg) = with(|s| (s.old.clone(), s.cfg.clone()))?;
    Some((read(hwnd, &old), old, cfg))
}

/// URL に合うつなぎ先の候補を選んでおく。
fn select_preset(hwnd: HWND, url: &str) {
    let i = PRESETS.iter().position(|p| p.url == url);
    send(hwnd, ID_PRESET, CB_SETCURSEL, i.unwrap_or(PRESETS.len()));
}

/// つなぎ先の候補の値を、画面に入れる。
fn use_preset(hwnd: HWND, p: &settings::Preset) {
    set_text(hwnd, ID_URL, p.url);
    send(hwnd, ID_MODEL, CB_RESETCONTENT, 0);
    set_text(hwnd, ID_MODEL, p.model);
    send(hwnd, ID_JSON, BM_SETCHECK, p.json_mode as usize);
}

/// 入れたキーの形でつなぎ先が分かれば、URL・モデルなどを合わせる。
fn follow_key(hwnd: HWND) {
    let Some(p) = settings::preset_for_key(text(hwnd, ID_KEY).trim()) else {
        return;
    };
    // もう合っているなら、自分で選んだモデルを変えない
    if !settings::same_server(p.url, text(hwnd, ID_URL).trim())
        || text(hwnd, ID_MODEL).trim().is_empty()
    {
        use_preset(hwnd, p);
        select_preset(hwnd, p.url);
    }
}

// ── 様子の表示 ──

/// API キーが要るか・あるか
fn key_note(hwnd: HWND) {
    let Some((now, old, cfg)) = current(hwnd) else {
        return;
    };
    let local = crate::http::Url::parse(&now.ai_url).is_ok_and(|u| u.is_loopback());
    let trial = now.trial(&cfg).openai;
    let owner =
        settings::preset_for_key(&now.ai_key).filter(|p| settings::same_server(p.url, &now.ai_url));
    let trouble = now.key_trouble();
    let matched = owner.map(|p| format!("{}のキーなので、つなぎ先を合わせました", p.label));
    let note = if let Some(t) = trouble.as_deref().or(matched.as_deref()) {
        t
    } else if !now.ai_key.is_empty() {
        "保存すると、設定のフォルダの openai_api_key.txt に書きます"
    } else if openai::has_key(&trial).unwrap_or(false) {
        "保存してあるキーを使います"
    } else if local {
        "この PC の中の AI なら要りません"
    } else if cfg.openai.api_key_file.is_some() && !settings::same_server(&old.ai_url, &now.ai_url)
    {
        "つなぎ先を変えたので、新しいつなぎ先のキーを入れてください"
    } else {
        "つなぎ先で作ったキーを入れてください"
    };
    set_text(hwnd, ID_KEY_NOTE, note);
}

/// 立ち絵のフォルダを変えたときの、キャラごとの PSD の場所
fn art_files(folder: &Path, cfg: &Config) -> Vec<(String, PathBuf)> {
    let dirs = crate::pack::search_dirs(cfg.packs_dir.as_deref());
    let (cast, _) = crate::pack::load_cast(&dirs, &crate::pack::path_vars(Some(folder)));
    cast.packs
        .into_iter()
        .filter_map(|p| Some((p.full_name, p.psd?)))
        .collect()
}

fn art_status(hwnd: HWND) {
    let Some((now, _, cfg)) = current(hwnd) else {
        return;
    };
    let lines: Vec<String> = art_files(Path::new(&now.assets), &cfg)
        .iter()
        .map(|(name, psd)| {
            let mark = if psd.is_file() {
                "○"
            } else {
                "× まだありません →"
            };
            let file = psd.strip_prefix(&now.assets).unwrap_or(psd);
            format!("{name}  {mark} {}", file.display())
        })
        .collect();
    set_text(hwnd, ID_ART, &lines.join("\n"));
}

fn voice_status(hwnd: HWND) {
    let Some((_, _, cfg)) = current(hwnd) else {
        return;
    };
    let t = if crate::voicevox::find(&cfg.voice.voicevox_engine).is_some() {
        "音声エンジンがあります。話すときに、窓を出さずに起動します"
    } else {
        "見つかりません。VOICEVOX を入れて、一度だけ起動してください。そのあとは閉じていてかまいません"
    };
    set_text(hwnd, ID_VOICE, t);
}

/// 聞き取りを用意するスクリプト（配布物に添えてある）
fn whisper_script() -> Option<PathBuf> {
    crate::paths::tool("whisper.ps1")
}

/// このスクリプトが取得する大きさ（NVIDIA の GPU があれば CUDA 版）
fn whisper_size() -> &'static str {
    let sys = std::env::var_os("SystemRoot").unwrap_or_default();
    if Path::new(&sys).join(r"System32\nvcuda.dll").exists() {
        "約 1.3GB"
    } else {
        "約 0.6GB"
    }
}

fn stt_status(hwnd: HWND) {
    let Some((_, _, cfg)) = current(hwnd) else {
        return;
    };
    let stt = config::SttConfig {
        enabled: true,
        ..cfg.stt
    };
    let d = config::SttConfig::default();
    // 置き場所を自分で決めている人の分は、画面からは用意しない
    let usual = stt.whisper_cli == d.whisper_cli && stt.model == d.model;
    let ready = crate::stt::check(&stt);
    let can = ready.is_err() && usual && whisper_script().is_some();
    let t = match &ready {
        Ok(()) => "用意できています。使うマイクは、タスクトレイの「マイク」で選べます".to_string(),
        Err(_) if can => format!(
            "まだ用意していません。聞き取りの部品とモデル（{}）を公式の配布元から取得します",
            whisper_size()
        ),
        Err(e) => e.clone(),
    };
    set_text(hwnd, ID_STT_STATE, &t);
    enable(hwnd, ID_STT_GET, can);
}

// ── 別のスレッドの仕事 ──

fn job(hwnd: HWND, status: &str, f: impl FnOnce() -> Done + Send + 'static) {
    if with(|s| std::mem::replace(&mut s.working, true)) != Some(false) {
        return;
    }
    buttons(hwnd, false);
    set_text(hwnd, ID_STATUS, status);
    let h = hwnd as usize;
    std::thread::spawn(move || {
        let done = f();
        *DONE.lock().unwrap_or_else(|p| p.into_inner()) = Some(done);
        // SAFETY: どのスレッドからでも呼べる。窓が閉じていれば失敗が返るだけ。
        unsafe { PostMessageW(h as HWND, WM_JOB, 0, 0) };
    });
}

/// 仕事の間に押せないようにする部品
fn buttons(hwnd: HWND, on: bool) {
    for id in [ID_TRY, ID_MODELS, ID_STT_GET, ID_SAVE] {
        enable(hwnd, id, on);
    }
}

fn job_done(hwnd: HWND) {
    let Some(done) = DONE.lock().unwrap_or_else(|p| p.into_inner()).take() else {
        return;
    };
    with(|s| s.working = false);
    buttons(hwnd, true);
    set_text(hwnd, ID_STATUS, "");
    match done {
        Done::Tried(t) => set_text(hwnd, ID_RESULT, &t),
        Done::Models(Ok(names)) if !names.is_empty() => {
            let now = text(hwnd, ID_MODEL);
            send(hwnd, ID_MODEL, CB_RESETCONTENT, 0);
            names.iter().for_each(|n| add_item(item(hwnd, ID_MODEL), n));
            set_text(hwnd, ID_MODEL, &now);
            set_text(
                hwnd,
                ID_RESULT,
                &format!(
                    "モデルが {} 個あります。「モデル」の欄で選べます",
                    names.len()
                ),
            );
            send(hwnd, ID_MODEL, CB_SHOWDROPDOWN, 1);
        }
        Done::Models(Ok(_)) => set_text(hwnd, ID_RESULT, "使えるモデルがありませんでした"),
        Done::Models(Err(e)) => set_text(hwnd, ID_RESULT, &format!("一覧を取れませんでした: {e}")),
        Done::Whisper(r) => {
            let t = match r {
                Ok(()) => "聞き取りを用意できました。「保存して再起動」で使えます".to_string(),
                Err(e) => e,
            };
            set_text(hwnd, ID_STATUS, &t);
        }
    }
    stt_status(hwnd);
}

/// 試すための設定（キーの書き間違いはここで断る）
fn trial(hwnd: HWND) -> Option<Config> {
    let (now, _, cfg) = current(hwnd)?;
    if let Some(e) = now.key_trouble() {
        set_text(hwnd, ID_RESULT, &e);
        return None;
    }
    set_text(hwnd, ID_RESULT, "");
    Some(now.trial(&cfg))
}

fn get_whisper(hwnd: HWND) {
    let Some(script) = whisper_script() else {
        return;
    };
    let to = crate::paths::local_dir().join("whisper");
    let q = format!(
        "聞き取りの部品とモデル（{}）をダウンロードします。\n\n配布元: whisper.cpp（GitHub）とモデル（Hugging Face）\n置き場所: {}\n\n進み具合は黒い窓に出ます。始めますか？",
        whisper_size(),
        to.display()
    );
    if !ask(hwnd, &q, MB_YESNO | MB_ICONQUESTION) {
        return;
    }
    job(hwnd, "聞き取りを用意しています…", move || {
        Done::Whisper(run_whisper(&script, &to))
    });
}

fn run_whisper(script: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let sys = std::env::var_os("SystemRoot").ok_or("Windows のフォルダが分かりません")?;
    let status = std::process::Command::new(
        Path::new(&sys).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    )
    .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
    .arg(script)
    .arg("-To")
    .arg(to)
    .arg("-Pause")
    .creation_flags(CREATE_NEW_CONSOLE)
    .status()
    .map_err(|e| format!("PowerShell を起動できません: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("聞き取りを用意できませんでした。もう一度押すと、足りない分だけ取得します".into())
    }
}

// ── 立ち絵 ──

/// フォルダか PSD を選ぶ窓を出す。
fn pick(hwnd: HWND, folder: bool) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::w;
    // SAFETY: COM の決まりどおりに作って使う。返ってきた文字列は写してから解放する。
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let d: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let o = d.GetOptions().ok()? | FOS_FORCEFILESYSTEM;
        if folder {
            d.SetOptions(o | FOS_PICKFOLDERS).ok()?;
        } else {
            d.SetOptions(o).ok()?;
            d.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("立ち絵（PSD）"),
                pszSpec: w!("*.psd"),
            }])
            .ok()?;
        }
        d.Show(Some(windows::Win32::Foundation::HWND(hwnd))).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.as_ptr() as _));
        path
    }
}

/// 選んだ PSD を、同じ名前のファイルを使うキャラの場所に写す。
fn place_art(hwnd: HWND) {
    let Some(from) = pick(hwnd, false) else {
        return;
    };
    let Some((now, _, cfg)) = current(hwnd) else {
        return;
    };
    let files = art_files(Path::new(&now.assets), &cfg);
    let Some((name, to)) = files.iter().find(|(_, p)| same_name(p, &from)) else {
        let names: Vec<String> = files
            .iter()
            .filter_map(|(n, p)| Some(format!("{}（{n}）", p.file_name()?.to_string_lossy())))
            .collect();
        ask(
            hwnd,
            &format!("使えるのは、次の名前の PSD です。\n\n{}", names.join("\n")),
            MB_OK | MB_ICONINFORMATION,
        );
        return;
    };
    if *to != from {
        if to.exists()
            && !ask(
                hwnd,
                &format!(
                    "{name}の立ち絵はもうあります。置き換えますか？\n\n{}",
                    to.display()
                ),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        {
            return;
        }
        let r = to
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(&from, to));
        if let Err(e) = r {
            ask(
                hwnd,
                &format!("置けませんでした: {e}"),
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        set_text(
            hwnd,
            ID_STATUS,
            "立ち絵を置きました。「保存して再起動」で出てきます",
        );
    }
    art_status(hwnd);
}

fn same_name(a: &Path, b: &Path) -> bool {
    match (a.file_name(), b.file_name()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

// ── 保存 ──

fn save(hwnd: HWND) {
    let Some((now, old, cfg)) = current(hwnd) else {
        return;
    };
    let Some(file) = with(|s| s.file.clone()) else {
        return;
    };
    let r = now.plan(&old, &cfg).and_then(|p| settings::save(&file, &p));
    if let Err(e) = r {
        ask(hwnd, &e, MB_OK | MB_ICONWARNING);
        return;
    }
    if let Err(e) = super::save_choices(
        (now.notify != old.notify).then_some(now.notify),
        (now.steam != old.steam).then_some(now.steam),
    ) {
        ask(hwnd, &e, MB_OK | MB_ICONWARNING);
        return;
    }
    super::restart();
}

/// 閉じてよいか（保存していない変更があれば確かめる）
fn may_close(hwnd: HWND) -> bool {
    current(hwnd).is_none_or(|(now, old, _)| now == old)
        || ask(
            hwnd,
            "保存していない変更があります。保存せずに閉じますか？",
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
}

fn on_command(hwnd: HWND, id: i32, code: u32) {
    match (id, code) {
        (ID_PRESET, CBN_SELCHANGE) => {
            let i = send(hwnd, ID_PRESET, CB_GETCURSEL, 0);
            if let Some(p) = usize::try_from(i).ok().and_then(|i| PRESETS.get(i)) {
                use_preset(hwnd, p);
            }
            key_note(hwnd);
        }
        (ID_URL, EN_KILLFOCUS) => {
            select_preset(hwnd, text(hwnd, ID_URL).trim());
            key_note(hwnd);
        }
        (ID_KEY, EN_CHANGE) => {
            follow_key(hwnd);
            key_note(hwnd);
        }
        (ID_ASSETS, EN_KILLFOCUS) => art_status(hwnd),
        (_, BN_CLICKED) => match id {
            ID_MODELS => {
                if let Some(c) = trial(hwnd) {
                    let o: OpenAiConfig = c.openai;
                    job(
                        hwnd,
                        "モデルの一覧を聞いています…",
                        move || Done::Models(openai::models(&o)),
                    );
                }
            }
            ID_TRY => {
                if let Some(c) = trial(hwnd) {
                    job(hwnd, "AI に話しかけています…", move || {
                        Done::Tried(crate::doctor::check_ai(&c).to_string())
                    });
                }
            }
            ID_AI_HELP => open_url(&format!("{REPO}/connect-ai.md")),
            ID_BROWSE => {
                if let Some(p) = pick(hwnd, true) {
                    set_text(hwnd, ID_ASSETS, &p.to_string_lossy());
                    art_status(hwnd);
                }
            }
            ID_PLACE => place_art(hwnd),
            ID_ART_HELP => open_url(&format!("{REPO}/characters.md")),
            ID_VOICEVOX => open_url("https://voicevox.hiroshiba.jp/"),
            ID_STT_GET => get_whisper(hwnd),
            ID_STEAM_HELP => open_url("https://steamcommunity.com/dev/apikey"),
            ID_SAVE => save(hwnd),
            // SAFETY: 自分の窓に「閉じる」を送る。
            ID_CLOSE => unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            },
            _ => {}
        },
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            on_command(hwnd, (wp & 0xFFFF) as i32, (wp >> 16) as u32);
            0
        }
        WM_NOTIFY => {
            // SAFETY: lParam は NMHDR で始まる構造体を指す。
            let hdr = unsafe { &*(lp as *const NMHDR) };
            if hdr.idFrom == ID_TABS as usize && hdr.code == TCN_SELCHANGE {
                show_page(send(hwnd, ID_TABS, TCM_GETCURSEL, 0).max(0) as usize);
            }
            0
        }
        WM_JOB => {
            job_done(hwnd);
            0
        }
        WM_DPICHANGED => {
            // SAFETY: lParam は新しい大きさの提案（RECT）を指す。
            let rc = unsafe { &*(lp as *const RECT) };
            layout((wp & 0xFFFF) as u32);
            // SAFETY: 提案された場所へ動かす。
            unsafe {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            0
        }
        WM_CLOSE => {
            if may_close(hwnd) {
                // SAFETY: 窓を壊す（WM_DESTROY で片付ける）。
                unsafe { DestroyWindow(hwnd) };
            }
            0
        }
        WM_DESTROY => {
            if let Some(s) = SETUP.with(|s| s.borrow_mut().take()) {
                // SAFETY: 自分で作ったフォントを消す。
                unsafe { DeleteObject(s.font) };
            }
            0
        }
        // SAFETY: 既定の処理に任せる。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
