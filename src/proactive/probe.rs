//! Windows から観察を取る: 時刻・キーボードとマウスに最後に触ってからの時間・前面の窓のゲーム。
//!
//! ゲームかどうかは exe の場所で決める（Steam のライブラリ・Epic・Xbox など）。名前は Steam なら
//! ライブラリの appmanifest_*.acf の "name"、それ以外は置き場所のフォルダ名。自動で分からないものは
//! 設定の `[proactive.games]` に書く。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::{Clock, Game};
use crate::config::ProactiveConfig;

pub fn clock() -> Clock {
    // SAFETY: 出力先の構造体を渡すだけ。
    let st = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        st
    };
    Clock {
        day: st.wYear as u32 * 10000 + st.wMonth as u32 * 100 + st.wDay as u32,
        hour: st.wHour as u8,
        minute: st.wMinute as u8,
    }
}

/// キーボードとマウスに最後に触ってからの秒（ゲームのコントローラーは入らない）。
pub fn idle_secs() -> u64 {
    let mut li = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: 出力先の構造体を渡すだけ。
    unsafe {
        if GetLastInputInfo(&mut li) == 0 {
            return 0;
        }
        // dwTime は GetTickCount（32 ビット、49 日で一周）の値
        let now = GetTickCount64() as u32;
        u64::from(now.wrapping_sub(li.dwTime)) / 1000
    }
}

/// 前面の窓の exe のフルパス。
pub fn foreground_exe() -> Option<PathBuf> {
    // SAFETY: 前面の窓のプロセスを、情報を読むだけの権限で開いて閉じる。
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// ゲームの置き場所の目印（小文字）。この次のフォルダ名がゲームの名前になる
const LIBRARIES: &[&str] = &[
    "\\steamapps\\common\\",
    "\\epic games\\",
    "\\xboxgames\\",
    "\\riot games\\",
    "\\gog galaxy\\games\\",
    "\\ubisoft game launcher\\games\\",
    "\\ea games\\",
];
/// 置き場所にあってもゲームでないフォルダ（ランチャー本体など。小文字）
const NOT_GAME_DIRS: &[&str] = &[
    "launcher",
    "riot client",
    "directxredist",
    "steamworks shared",
];

/// 前面の窓を見て、ゲームなら名前を付けて返す。Steam の名前の一覧は覚えておく。
pub struct GameFinder {
    cfg: ProactiveConfig,
    /// steamapps のフォルダ → (installdir の小文字 → (appid, 名前))
    steam: HashMap<PathBuf, HashMap<String, (String, String)>>,
}

impl GameFinder {
    pub fn new(cfg: ProactiveConfig) -> Self {
        GameFinder {
            cfg,
            steam: HashMap::new(),
        }
    }

    pub fn foreground_game(&mut self) -> Option<Game> {
        let exe = foreground_exe()?;
        self.classify(&exe)
    }

    pub fn classify(&mut self, exe: &Path) -> Option<Game> {
        let path = exe.to_string_lossy().to_string();
        let file = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
        if self
            .cfg
            .not_games
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&file))
        {
            return None;
        }
        let id = path.to_ascii_lowercase();
        if let Some((_, name)) = self
            .cfg
            .games
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&file))
        {
            return Some(Game {
                id,
                name: name.clone(),
            });
        }
        let (marker, dir) = library_dir(&path)?;
        let name = if marker == LIBRARIES[0] {
            // …\steamapps\common\<installdir>\… → …\steamapps の appmanifest を見る
            let lower = path.to_ascii_lowercase();
            let at = lower.find("\\common\\")?;
            let steamapps = PathBuf::from(&path[..at]);
            let names = self
                .steam
                .entry(steamapps.clone())
                .or_insert_with(|| read_steam_library(&steamapps));
            match names.get(&dir.to_lowercase()) {
                // appmanifest の名前は英語の表記が多いので、ストアの日本語名で読む（引いたら覚える）
                Some((appid, name)) => crate::steam::store::japanese_name(appid, name),
                None => dir.clone(),
            }
        } else {
            dir
        };
        Some(Game { id, name })
    }
}

/// パスがゲームの置き場所の下なら（目印, 置き場所の次のフォルダ名）。
fn library_dir(path: &str) -> Option<(&'static str, String)> {
    // ASCII だけ小文字にする（バイトの位置が元のパスと揃う）
    let lower = path.to_ascii_lowercase();
    for m in LIBRARIES {
        if let Some(i) = lower.find(m) {
            let rest = &path[i + m.len()..];
            let dir = rest.split('\\').next().filter(|d| !d.is_empty())?;
            // フォルダの直下の exe（置き場所そのものにあるもの）はゲームとみなさない
            if !rest.contains('\\') || NOT_GAME_DIRS.contains(&dir.to_lowercase().as_str()) {
                return None;
            }
            return Some((m, dir.to_string()));
        }
    }
    None
}

/// steamapps フォルダの appmanifest_*.acf から installdir → (appid, name) を作る。
fn read_steam_library(steamapps: &Path) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    let Ok(rd) = std::fs::read_dir(steamapps) else {
        return map;
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !(n.starts_with("appmanifest_") && n.ends_with(".acf")) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(e.path())
            && let Some((appid, dir, name)) = parse_acf(&text)
        {
            map.insert(dir.to_lowercase(), (appid, name));
        }
    }
    map
}

/// appmanifest の "appid"・"installdir"・"name"（最上位の AppState の中の値）。
fn parse_acf(text: &str) -> Option<(String, String, String)> {
    let (mut appid, mut dir, mut name) = (None, None, None);
    for line in text.lines() {
        let tokens: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
        match tokens.as_slice() {
            [k, v] if k.eq_ignore_ascii_case("appid") && appid.is_none() => {
                appid = Some(v.to_string())
            }
            [k, v] if k.eq_ignore_ascii_case("installdir") && dir.is_none() => {
                dir = Some(v.to_string())
            }
            [k, v] if k.eq_ignore_ascii_case("name") && name.is_none() => {
                name = Some(v.to_string())
            }
            _ => {}
        }
    }
    Some((appid.unwrap_or_default(), dir?, name?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_paths() {
        assert_eq!(
            library_dir(r"D:\SteamLibrary\steamapps\common\ELDEN RING\Game\eldenring.exe"),
            Some((LIBRARIES[0], "ELDEN RING".into()))
        );
        assert_eq!(
            library_dir(r"C:\Program Files\Epic Games\Fortnite\FortniteGame\Binaries\x.exe")
                .map(|x| x.1),
            Some("Fortnite".into())
        );
        assert_eq!(
            library_dir(r"C:\Riot Games\VALORANT\live\VALORANT.exe").map(|x| x.1),
            Some("VALORANT".into())
        );
        assert_eq!(
            library_dir(r"C:\Riot Games\Riot Client\RiotClientServices.exe"),
            None
        );
        assert_eq!(
            library_dir(r"C:\Program Files (x86)\Epic Games\Launcher\Portal\x.exe"),
            None
        );
        assert_eq!(library_dir(r"C:\Program Files\Discord\Discord.exe"), None);
    }

    #[test]
    fn acf() {
        let t = "\"AppState\"\n{\n\t\"appid\"\t\t\"1245620\"\n\t\"name\"\t\t\"ELDEN RING\"\n\t\"installdir\"\t\t\"ELDEN RING\"\n\t\"UserConfig\"\n\t{\n\t\t\"name\"\t\t\"x\"\n\t}\n}\n";
        assert_eq!(
            parse_acf(t),
            Some(("1245620".into(), "ELDEN RING".into(), "ELDEN RING".into()))
        );
    }

    #[test]
    fn config_lists() {
        let mut cfg = ProactiveConfig::default();
        cfg.games.insert("osu!.exe".into(), "オス".into());
        let mut f = GameFinder::new(cfg);
        let g = f.classify(Path::new(r"C:\Users\x\AppData\Local\osu!\osu!.exe"));
        assert_eq!(g.map(|g| g.name), Some("オス".into()));
        let w = f.classify(Path::new(
            r"D:\SteamLibrary\steamapps\common\wallpaper_engine\wallpaper32.exe",
        ));
        assert_eq!(w, None);
        // appmanifest が無い（読めない）ときはフォルダ名
        let g = f.classify(Path::new(
            r"Z:\nowhere\steamapps\common\Some Game\bin\game.exe",
        ));
        assert_eq!(g.map(|g| g.name), Some("Some Game".into()));
    }

    /// 実機の Steam ライブラリで名前を引く（`DAA_TEST_EXE=<exe のパス> cargo test -- --ignored real_steam`）
    #[test]
    #[ignore]
    fn real_steam() {
        let exe = std::env::var("DAA_TEST_EXE").expect("DAA_TEST_EXE");
        let g = GameFinder::new(ProactiveConfig::default()).classify(Path::new(&exe));
        println!("{exe} → {g:?}");
        assert!(g.is_some());
    }
}
