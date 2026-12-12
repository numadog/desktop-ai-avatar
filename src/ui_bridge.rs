//! 別スレッド（アバターの窓・会話スレッド）から、常駐版の UI スレッドへ知らせを送る小さな橋。
//! コンソール版では送り先が無いので、`post` は false を返す（呼ぶ側が代わりの動きをする）。

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};

/// WM_APP（0x8000）からの番号。
pub const WM_APP_BASE: u32 = 0x8000;
/// 会話窓を開く
pub const WM_APP_OPEN_CHAT: u32 = WM_APP_BASE + 10;
/// アプリを終える
pub const WM_APP_QUIT: u32 = WM_APP_BASE + 11;
/// 会話スレッドからの知らせ（キューに積んである）
pub const WM_APP_NOTES: u32 = WM_APP_BASE + 12;
/// アバターの右クリックでモードが変わった
pub const WM_APP_MODE_CHANGED: u32 = WM_APP_BASE + 13;
/// アバターの窓が動いた・大きさが変わった（入力欄をついていかせる）
pub const WM_APP_AVATAR_MOVED: u32 = WM_APP_BASE + 14;
/// アバター（立ち絵）が左クリックされた（ドラッグで動かしたときは来ない）
pub const WM_APP_AVATAR_CLICKED: u32 = WM_APP_BASE + 15;
/// 立ち絵の右クリックで「常に前面に表示」が切り替えられた
pub const WM_APP_AVATAR_TOPMOST: u32 = WM_APP_BASE + 16;
/// 立ち絵の右クリックで「立ち絵の位置」（隅）が選ばれた
pub const WM_APP_AVATAR_CORNER: u32 = WM_APP_BASE + 17;
/// 立ち絵の右クリックで「歩き回る」が切り替えられた
pub const WM_APP_AVATAR_WALK: u32 = WM_APP_BASE + 18;
/// 立ち絵の右クリックで「立ち絵の大きさ」が選ばれた
pub const WM_APP_AVATAR_SIZE: u32 = WM_APP_BASE + 19;
/// 声を作れなくなった（voice::take_problem で理由を受け取る）
pub const WM_APP_VOICE_PROBLEM: u32 = WM_APP_BASE + 24;

static TARGET: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_target(hwnd: *mut c_void) {
    TARGET.store(hwnd, Ordering::SeqCst);
}

pub fn has_target() -> bool {
    !TARGET.load(Ordering::SeqCst).is_null()
}

/// 送れたら true。
pub fn post(msg: u32) -> bool {
    let h = TARGET.load(Ordering::SeqCst);
    if h.is_null() {
        return false;
    }
    #[cfg(windows)]
    {
        // SAFETY: PostMessageW はどのスレッドからでも呼べる。窓が無くなっていれば失敗が返るだけ。
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h, msg, 0, 0) != 0 }
    }
    #[cfg(not(windows))]
    {
        let _ = msg;
        false
    }
}
