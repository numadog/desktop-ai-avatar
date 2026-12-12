//! 設定と記録の置き場所。
//!
//! - 入れて使う版: 設定は `%APPDATA%\desktop-ai-avatar`、記録は `%LOCALAPPDATA%\desktop-ai-avatar`
//! - ポータブル版: どちらも exe の隣の `data\`。exe の隣に `portable.txt` があるとこちらになる
//!
//! アプリの中で置き場所を決めるのはここだけ（ほかの所で環境変数を見ない）。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// exe の隣にあるとポータブル版になるファイル
pub const MARKER: &str = "portable.txt";
const APP: &str = "desktop-ai-avatar";

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

fn portable_data(exe_dir: &Path) -> Option<PathBuf> {
    exe_dir.join(MARKER).is_file().then(|| exe_dir.join("data"))
}

/// ポータブル版なら、設定も記録も入れるフォルダ。
pub fn portable() -> Option<&'static Path> {
    static DATA: OnceLock<Option<PathBuf>> = OnceLock::new();
    DATA.get_or_init(|| portable_data(&exe_dir()?)).as_deref()
}

fn under(var: &str) -> PathBuf {
    match portable() {
        Some(data) => data.to_path_buf(),
        None => std::env::var_os(var)
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(APP),
    }
}

/// 利用者が書くもの・選んだこと（config.toml・persona\・packs\・state.json・鍵のファイル）。
pub fn config_dir() -> PathBuf {
    under("APPDATA")
}

/// アプリが書くもの（覚えたこと・動作の記録・一時ファイル・聞き取りのモデル）。
pub fn local_dir() -> PathBuf {
    under("LOCALAPPDATA")
}

/// 素材フォルダの既定の場所。
pub fn assets_dir() -> PathBuf {
    match portable() {
        Some(data) => data.join("素材"),
        None => std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Documents")
            .join(APP)
            .join("素材"),
    }
}

/// exe の隣の `packs`
pub fn bundled_packs() -> Option<PathBuf> {
    Some(exe_dir()?.join("packs"))
}

/// アプリに添えた道具（exe の隣の `tools`）。無ければ None。
pub fn tool(name: &str) -> Option<PathBuf> {
    Some(exe_dir()?.join("tools").join(name)).filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_next_to_the_exe_makes_it_portable() {
        let dir = std::env::temp_dir().join(format!("daa-portable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // data\ があるだけでは変わらない
        std::fs::create_dir_all(dir.join("data")).unwrap();
        assert_eq!(portable_data(&dir), None);
        std::fs::write(dir.join(MARKER), "").unwrap();
        assert_eq!(portable_data(&dir), Some(dir.join("data")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
