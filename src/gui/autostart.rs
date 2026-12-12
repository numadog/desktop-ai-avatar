//! Windows の起動時に開始する設定（HKCU\...\Run の値）。ユーザーがタスクトレイのメニューで切り替える。
//! 管理者権限は要らない（自分のユーザーの設定だけ）。

use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

use super::wide;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "desktop-ai-avatar";

/// 登録する起動コマンド（この exe を `--autostart` 付きで）。
pub fn command_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("自分の場所が分かりません: {e}"))?;
    Ok(format!("\"{}\" --autostart", exe.display()))
}

/// 登録されている値（無ければ None）。
pub fn current() -> Option<String> {
    let key = wide(RUN_KEY);
    let name = wide(VALUE);
    let mut size: u32 = 0;
    // SAFETY: まず必要な大きさを聞き、その大きさのバッファで読み直す。
    unsafe {
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        ) != 0
        {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut size,
        ) != 0
        {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn is_enabled() -> bool {
    current().is_some()
}

pub fn set(on: bool) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let name = wide(VALUE);
    if !on {
        // SAFETY: 自分のユーザーの Run キーから、この値だけを消す。
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        return if r == 0 || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("自動起動の設定を消せませんでした（エラー {r}）"))
        };
    }
    let value = wide(&command_line()?);
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: 書き込み権限で開き、REG_SZ（NUL 込みのバイト数）を書いて閉じる。
    unsafe {
        let r = RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
        if r != 0 {
            return Err(format!("Run キーを開けませんでした（エラー {r}）"));
        }
        let r = RegSetValueExW(
            hkey,
            name.as_ptr(),
            0,
            REG_SZ,
            value.as_ptr() as *const u8,
            (value.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        if r != 0 {
            return Err(format!("自動起動を登録できませんでした（エラー {r}）"));
        }
    }
    Ok(())
}
