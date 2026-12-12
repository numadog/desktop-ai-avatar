//! ホットキーの文字列（例 "Ctrl+Alt+Space"）を、Windows の RegisterHotKey に渡す形にする。
//! 登録は Windows 標準の RegisterHotKey だけで行う（キーボード全体を監視するフックは使わない）。

/// RegisterHotKey の修飾キー（MOD_*）と仮想キーコード。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

/// 空・"off"・"none" なら Ok(None)（ホットキーを使わない）。
pub fn parse(s: &str) -> Result<Option<Hotkey>, String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let mut mods = 0;
    let mut vk = None;
    for part in s.split('+').map(str::trim) {
        let up = part.to_ascii_uppercase();
        match up.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "ALT" => mods |= MOD_ALT,
            "SHIFT" => mods |= MOD_SHIFT,
            "WIN" | "WINDOWS" => mods |= MOD_WIN,
            _ => {
                if vk.is_some() {
                    return Err(format!("ホットキー「{s}」にキーが 2 つあります"));
                }
                vk = Some(key_code(&up).ok_or_else(|| {
                    format!("ホットキー「{s}」の「{part}」が分かりません（例: Ctrl+Alt+Space、Ctrl+Shift+F9）")
                })?);
            }
        }
    }
    let vk = vk.ok_or_else(|| format!("ホットキー「{s}」に修飾キー以外のキーがありません"))?;
    // 修飾キーなしの 1 キーは、ふだんの入力を奪うので F キーと Pause などに限る
    let standalone_ok = (0x70..=0x87).contains(&vk) || matches!(vk, 0x13 | 0x91);
    if mods == 0 && !standalone_ok {
        return Err(format!(
            "ホットキー「{s}」は修飾キー（Ctrl / Alt / Shift / Win）と組み合わせてください"
        ));
    }
    Ok(Some(Hotkey { mods, vk }))
}

fn key_code(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(b[0] as u32); // A-Z・0-9 は文字コードと同じ
    }
    if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    Some(match k {
        "SPACE" => 0x20,
        "ENTER" | "RETURN" => 0x0D,
        "TAB" => 0x09,
        "PAUSE" => 0x13,
        "SCROLLLOCK" => 0x91,
        "INSERT" | "INS" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_hotkeys() {
        assert_eq!(
            parse("Ctrl+Alt+Space").unwrap(),
            Some(Hotkey {
                mods: MOD_CONTROL | MOD_ALT,
                vk: 0x20
            })
        );
        assert_eq!(
            parse(" ctrl + shift + f9 ").unwrap(),
            Some(Hotkey {
                mods: MOD_CONTROL | MOD_SHIFT,
                vk: 0x78
            })
        );
        assert_eq!(parse("Win+Alt+K").unwrap().unwrap().vk, 'K' as u32);
        assert_eq!(parse("Pause").unwrap().unwrap().mods, 0);
    }

    #[test]
    fn off_and_errors() {
        assert_eq!(parse("").unwrap(), None);
        assert_eq!(parse("off").unwrap(), None);
        assert!(parse("Ctrl+Alt").is_err());
        assert!(parse("Space").is_err()); // 修飾キーなしの Space は不可
        assert!(parse("Ctrl+Hoge").is_err());
        assert!(parse("Ctrl+A+B").is_err());
    }
}
