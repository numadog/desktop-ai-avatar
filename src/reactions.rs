//! 相づちの声（例: VOICEPEAK おまけの「ぴた声」）。パックの `aizuchi` にフォルダを書く。
//!
//! 合成せずにすぐ鳴らせる短い反応（「うんうん」「んー」「ほぉ」など）で、AI が考えている間を
//! 黙って待たせないようにする。素材のフォルダにある CSV（ファイル名, …, 分類, …）で分類から引く。
//! 素材の多くは再配布禁止なので git には入れない（パックには場所だけ書く）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::pack::Cast;

pub struct Reactions {
    /// キャラ → 分類（例「うんうん」）→ WAV
    by_char: HashMap<String, HashMap<String, Vec<PathBuf>>>,
}

impl Reactions {
    pub fn load(cast: &Cast) -> Reactions {
        let mut by_char = HashMap::new();
        for p in &cast.packs {
            let Some(dir) = &p.aizuchi else { continue };
            match load_dir(dir) {
                Ok(m) => {
                    by_char.insert(p.id.clone(), m);
                }
                Err(e) => eprintln!("[相づち] {}: {e}", p.id),
            }
        }
        Reactions { by_char }
    }

    pub fn is_empty(&self) -> bool {
        self.by_char.values().all(HashMap::is_empty)
    }

    /// 相づちの声があるキャラか
    pub fn has(&self, who: &str) -> bool {
        self.by_char.get(who).is_some_and(|m| !m.is_empty())
    }

    /// 分類の候補のうち、そのキャラにある最初のものから 1 つ選ぶ。`seed` で選ぶファイルを変える。
    pub fn pick(&self, who: &str, categories: &[&str], seed: u64) -> Option<&Path> {
        let m = self.by_char.get(who)?;
        let files = categories.iter().find_map(|c| m.get(*c))?;
        files.get(seed as usize % files.len()).map(PathBuf::as_path)
    }
}

fn load_dir(dir: &Path) -> Result<HashMap<String, Vec<PathBuf>>, String> {
    let csv = std::fs::read_dir(dir)
        .map_err(|e| format!("{} を開けません: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("csv")))
        .ok_or_else(|| format!("{} に CSV がありません", dir.display()))?;
    let text = std::fs::read_to_string(&csv)
        .map_err(|e| format!("{} を読めません: {e}", csv.display()))?;
    Ok(parse_csv(&text, dir))
}

fn parse_csv(text: &str, dir: &Path) -> HashMap<String, Vec<PathBuf>> {
    let mut m: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.trim_start_matches('\u{feff}').split(',').collect();
        if cols.len() < 3 {
            continue;
        }
        let path = dir.join(cols[0].trim());
        if path.exists() {
            m.entry(cols[2].trim().to_string()).or_default().push(path);
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_groups_existing_files_by_category() {
        let dir = std::env::temp_dir().join(format!("lc-react-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "011_うんうん_01.wav",
            "011_うんうん_02.wav",
            "013_ん？_01.wav",
        ] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let csv = "\u{feff}011_うんうん_01.wav,011_うんうん_01,うんうん,うんうん,クロ\n\
                   011_うんうん_02.wav,011_うんうん_02,うんうん,うんうん,クロ\n\
                   013_ん？_01.wav,013_ん？_01,ん？,ん？,クロ\n\
                   999_無い.wav,x,無い,無い,クロ\n";
        let m = parse_csv(csv, &dir);
        assert_eq!(m["うんうん"].len(), 2);
        assert_eq!(m["ん？"].len(), 1);
        assert!(!m.contains_key("無い"));
        let r = Reactions {
            by_char: HashMap::from([("kuro".to_string(), m)]),
        };
        assert!(r.pick("kuro", &["んー", "うんうん"], 3).is_some());
        assert!(r.pick("shiro", &["うんうん"], 0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
