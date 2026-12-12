//! コマ素材（任意・個人利用のみ）: パックの `[walk] frames`（省くとパックの `walk-frames`）の下に、動作ごとのフォルダ
//! `<動作>/` を作り、連番の PNG を置くと、計算の動き（傾き・つぶし・脚の振り）の上に、その動作の間はそのコマを描く。
//!
//! - ファイル名: `a_…`＝始めに 1 回、`b_…`＝くり返し（VPet と同じ）。名前の最後の数字がそのコマを見せる ms（無ければ 125）。
//!   名前の順に並べる（例 `b_01_120.png`・`b_02_120.png`）。`c_…`（終わり）は今は使わない
//! - 絵: 立ち絵の PSD と同じ大きさのキャンバスに描いた PNG なら、そのまま同じ所に重なる。大きさが違えば、高さをキャンバスに
//!   合わせて横は真ん中に置く。立ち絵の範囲からはみ出した所は切れる
//! - 動作の名前は [`act_name`]（stand・walk・held・sleep など）
//! - 素材から作った絵なので git にもインストーラーにも入れない

use std::collections::HashMap;
use std::path::Path;

use super::assets::{Part, Sprite};
use super::walk::Act;

/// コマ 1 つを見せる時間の既定（ms）
const DEFAULT_MS: u32 = 125;

/// 1 つの動作のコマ: (parts の番号, 見せる ms)
#[derive(Debug, Default, PartialEq)]
struct Set {
    start: Vec<(usize, u32)>,
    looped: Vec<(usize, u32)>,
}

/// 動作ごとのコマ。
pub struct Frames {
    sets: HashMap<String, Set>,
    pub parts: Vec<Part>,
}

/// 動作のフォルダ名。
pub fn act_name(a: Act) -> &'static str {
    match a {
        Act::Stand => "stand",
        Act::Walk => "walk",
        Act::Held => "held",
        Act::Struggle => "struggle",
        Act::Land => "land",
        Act::Petted => "petted",
        Act::Sleep => "sleep",
        Act::Play => "play",
        Act::Dance => "dance",
        Act::Nod => "nod",
        Act::Jump => "jump",
        Act::Eager => "eager",
        Act::Peek => "peek",
        Act::Pout => "pout",
        Act::Dejected => "dejected",
        Act::Joy => "joy",
        Act::Watch => "watch",
    }
}

/// ファイル名（拡張子なし）から、始め（`a_`）かくり返し（`b_`）かと、見せる ms。使わない名前なら None。
fn parse_name(stem: &str) -> Option<(bool, u32)> {
    let start = match stem.get(..2)? {
        "a_" | "A_" => true,
        "b_" | "B_" => false,
        _ => return None,
    };
    // 最後の数字のかたまり
    let digits: String = stem
        .chars()
        .rev()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let ms = digits
        .parse::<u32>()
        .ok()
        .filter(|&m| (16..=10_000).contains(&m))
        .unwrap_or(DEFAULT_MS);
    Some((start, ms))
}

impl Frames {
    /// `dir` の下の動作ごとのフォルダを読む。1 コマも無ければ None。読めない PNG は飛ばして知らせる。
    pub fn load(dir: &Path, sprite: &Sprite) -> Option<Frames> {
        let mut sets = HashMap::new();
        let mut parts = Vec::new();
        let rd = std::fs::read_dir(dir).ok()?;
        for e in rd.flatten() {
            let path = e.path();
            if !path.is_dir() {
                continue;
            }
            let Some(act) = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let mut files: Vec<_> = match std::fs::read_dir(&path) {
                Ok(rd) => rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
                    .collect(),
                Err(_) => continue,
            };
            files.sort();
            let mut set = Set::default();
            for f in files {
                let Some((start, ms)) = f.file_stem().and_then(|s| s.to_str()).and_then(parse_name)
                else {
                    continue;
                };
                match sprite.frame_from_png(&f) {
                    Ok(p) => {
                        parts.push(p);
                        let k = (parts.len() - 1, ms);
                        if start {
                            set.start.push(k);
                        } else {
                            set.looped.push(k);
                        }
                    }
                    Err(e) => eprintln!("[アバター] コマ素材: {e}"),
                }
            }
            if !set.start.is_empty() || !set.looped.is_empty() {
                sets.insert(act, set);
            }
        }
        (!parts.is_empty()).then_some(Frames { sets, parts })
    }

    /// 動作 `act` を始めてから `ms` たったときに描くコマ（parts の番号）。その動作のコマが無ければ None。
    pub fn pick(&self, act: &str, ms: u64) -> Option<usize> {
        pick(self.sets.get(act)?, ms)
    }

    /// 読んだ動作の名前（知らせる用）。
    pub fn acts(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.sets.keys().map(String::as_str).collect();
        v.sort();
        v
    }
}

fn pick(set: &Set, ms: u64) -> Option<usize> {
    let mut t = ms;
    for &(i, d) in &set.start {
        if t < d as u64 {
            return Some(i);
        }
        t -= d as u64;
    }
    let total: u64 = set.looped.iter().map(|&(_, d)| d as u64).sum();
    if total == 0 {
        // くり返しが無ければ、始めの最後のコマのまま
        return set.start.last().map(|&(i, _)| i);
    }
    let mut t = t % total;
    for &(i, d) in &set.looped {
        if t < d as u64 {
            return Some(i);
        }
        t -= d as u64;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_tell_start_or_loop_and_the_time() {
        assert_eq!(parse_name("a_01_200"), Some((true, 200)));
        assert_eq!(parse_name("b_03_80"), Some((false, 80)));
        assert_eq!(parse_name("b_7"), Some((false, DEFAULT_MS)));
        assert_eq!(parse_name("b_frame"), Some((false, DEFAULT_MS)));
        assert_eq!(parse_name("c_01_100"), None);
        assert_eq!(parse_name("walk"), None);
        // 速すぎ・遅すぎは既定に
        assert_eq!(parse_name("b_01_5"), Some((false, DEFAULT_MS)));
    }

    #[test]
    fn plays_the_start_once_then_loops() {
        let set = Set {
            start: vec![(0, 100), (1, 100)],
            looped: vec![(2, 50), (3, 50)],
        };
        let seq: Vec<_> = [0, 99, 100, 199, 200, 250, 300, 350, 1000]
            .iter()
            .map(|&t| pick(&set, t))
            .collect();
        assert_eq!(
            seq,
            [0, 0, 1, 1, 2, 3, 2, 3, 2].map(Some).to_vec(),
            "{seq:?}"
        );
        // くり返しが無ければ最後のコマのまま、始めが無ければすぐくり返し
        let only_start = Set {
            start: vec![(5, 100)],
            looped: vec![],
        };
        assert_eq!(pick(&only_start, 5000), Some(5));
        let only_loop = Set {
            start: vec![],
            looped: vec![(7, 100), (8, 100)],
        };
        assert_eq!(pick(&only_loop, 150), Some(8));
    }
}
