//! 表情の対応表。キャラごとの pack.toml の `[face]` と `[faces.<表情>]` から読む（docs は client/packs/README.md）。
//!
//! キーは PSD の「グループ名/レイヤー名」（assets.rs）。候補を並べると、素材にある最初のものを使う。
//! `[faces.idle]` が土台で、ほかの表情は書かなかった項目を idle から受け継ぐ。
//! キーにグループ名だけを書くと、そのグループのレイヤーをまとめて 1 枚として描く（頬が 2 枚に分かれた素材など）。

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

/// 何の顔をするか。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mood<'a> {
    Idle,
    Listening,
    Thinking,
    /// AI の emotion（happy / fun / angry / sad / crying / sulky / neutral など）
    Emotion(&'a str),
}

impl Mood<'_> {
    fn key(&self) -> &str {
        match self {
            Mood::Idle => "idle",
            Mood::Listening => "listening",
            Mood::Thinking => "thinking",
            Mood::Emotion(e) => e,
        }
    }
}

/// 視線の向き（絵に描いてある向きでの左右上下。反転して描くときは、反転する前の向きで選ぶ）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gaze {
    Left,
    Right,
    Up,
    Down,
}

/// pack.toml の `[walk.gaze]`: 視線の差分の目（候補を並べると、素材にある最初のもの）。無い向きは動かさない。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GazeSpec {
    #[serde(default)]
    pub left: Vec<String>,
    #[serde(default)]
    pub right: Vec<String>,
    #[serde(default)]
    pub up: Vec<String>,
    #[serde(default)]
    pub down: Vec<String>,
}

impl GazeSpec {
    pub fn get(&self, g: Gaze) -> &[String] {
        match g {
            Gaze::Left => &self.left,
            Gaze::Right => &self.right,
            Gaze::Up => &self.up,
            Gaze::Down => &self.down,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.left.is_empty() && self.right.is_empty() && self.up.is_empty() && self.down.is_empty()
    }
}

/// 1 つの表情で使うパーツ。
pub struct Face<'a> {
    /// 顔の土台（目の形に合わせて顔の線も変わる素材向け。無ければ空）
    pub skin: &'a [String],
    pub brow: &'a [String],
    pub eyes: &'a [String],
    /// まばたきする目か（にっこり・>< は閉じているのでしない）
    pub blink: bool,
    /// 目が待機の顔のまま（視線の差分に替えてよい。驚いた目・にっこりなどは替えない）
    pub plain_eyes: bool,
    pub cheek: &'a [String],
    /// 口: 閉じ・半開き・開き（口パクの 3 段階）
    pub mouth: [&'a [String]; 3],
    pub extra: &'a [String],
}

/// pack.toml の `[faces.<表情>]`。書かなかった項目は idle のものを使う。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoodSpec {
    /// 顔の土台（目と組で切り替わる素材向け。例「顔差分/顔ジト目」）
    pub skin: Option<Vec<String>>,
    pub brow: Option<Vec<String>>,
    pub eyes: Option<Vec<String>>,
    /// まばたきするか（既定 true）
    pub can_blink: Option<bool>,
    pub cheek: Option<Vec<String>>,
    /// 口の候補を 3 段階（閉じ・半開き・開き）
    pub mouth: Option<[Vec<String>; 3]>,
    /// 表情に足すレイヤー（涙など）
    pub extra: Option<Vec<String>>,
}

/// pack.toml の `[face]`。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceBase {
    /// いつも描くレイヤー（体・前髪など）。PSD の重なり順で描く
    pub body: Vec<String>,
    /// まばたきで閉じた目
    #[serde(default)]
    pub blink: Vec<String>,
    /// まばたきのときの顔の土台（skin を使う素材だけ）
    #[serde(default)]
    pub blink_skin: Vec<String>,
}

/// キャラ 1 人分の表情表。
#[derive(Debug, Clone, Default)]
pub struct FaceMap {
    pub base: FaceBase,
    pub moods: BTreeMap<String, MoodSpec>,
    /// 視線の差分（歩くときの立ち絵だけ。`[walk.gaze]`）
    pub gaze: GazeSpec,
}

const EMPTY: &[String] = &[];

impl FaceMap {
    pub fn new(base: FaceBase, moods: BTreeMap<String, MoodSpec>) -> Result<Self, String> {
        if base.body.is_empty() {
            return Err("[face] の body が空です（いつも描くレイヤーを 1 つ以上）".into());
        }
        if !moods.contains_key("idle") {
            return Err("[faces.idle]（待機の顔）がありません".into());
        }
        Ok(FaceMap {
            base,
            moods,
            gaze: GazeSpec::default(),
        })
    }

    pub fn face(&self, mood: Mood) -> Face<'_> {
        let idle = &self.moods["idle"];
        let m = self.moods.get(mood.key()).unwrap_or(idle);
        let pick = |f: fn(&MoodSpec) -> Option<&Vec<String>>| -> &[String] {
            f(m).or_else(|| f(idle)).map(Vec::as_slice).unwrap_or(EMPTY)
        };
        let mouth = m.mouth.as_ref().or(idle.mouth.as_ref());
        Face {
            skin: pick(|s| s.skin.as_ref()),
            brow: pick(|s| s.brow.as_ref()),
            eyes: pick(|s| s.eyes.as_ref()),
            blink: m.can_blink.or(idle.can_blink).unwrap_or(true),
            plain_eyes: m.eyes.is_none() || std::ptr::eq(m, idle),
            cheek: pick(|s| s.cheek.as_ref()),
            mouth: match mouth {
                Some([a, b, c]) => [a.as_slice(), b.as_slice(), c.as_slice()],
                None => [EMPTY, EMPTY, EMPTY],
            },
            extra: pick(|s| s.extra.as_ref()),
        }
    }

    /// 表情表に出てくるレイヤーのキーをすべて（PSD から読むものを絞るため）。
    pub fn all_keys(&self) -> HashSet<String> {
        let mut keys: HashSet<String> = self.base.body.iter().cloned().collect();
        keys.extend(self.base.blink.iter().cloned());
        keys.extend(self.base.blink_skin.iter().cloned());
        for g in [Gaze::Left, Gaze::Right, Gaze::Up, Gaze::Down] {
            keys.extend(self.gaze.get(g).iter().cloned());
        }
        for m in self.moods.values() {
            for v in [&m.skin, &m.brow, &m.eyes, &m.cheek, &m.extra]
                .into_iter()
                .flatten()
            {
                keys.extend(v.iter().cloned());
            }
            if let Some(mouth) = &m.mouth {
                keys.extend(mouth.iter().flatten().cloned());
            }
        }
        keys
    }

    /// 表情の名前（idle などを含む）。
    pub fn mood_names(&self) -> impl Iterator<Item = &str> {
        self.moods.keys().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn moods_inherit_from_idle() {
        let idle = MoodSpec {
            brow: Some(v(&["眉/普通"])),
            eyes: Some(v(&["目/普通"])),
            mouth: Some([v(&["口/閉"]), v(&["口/半"]), v(&["口/開"])]),
            ..Default::default()
        };
        let happy = MoodSpec {
            eyes: Some(v(&["目/笑"])),
            can_blink: Some(false),
            ..Default::default()
        };
        let m = FaceMap::new(
            FaceBase {
                body: v(&["体"]),
                blink: v(&["目/閉"]),
                blink_skin: v(&["顔/閉"]),
            },
            BTreeMap::from([("idle".into(), idle), ("happy".into(), happy)]),
        )
        .unwrap();
        let f = m.face(Mood::Emotion("happy"));
        assert_eq!(f.eyes, v(&["目/笑"]));
        assert_eq!(f.brow, v(&["眉/普通"]));
        assert_eq!(f.mouth[2], v(&["口/開"]));
        assert!(!f.blink);
        // 知らない感情・neutral は待機の顔
        let f = m.face(Mood::Emotion("surprised"));
        assert_eq!(f.eyes, v(&["目/普通"]));
        assert!(f.blink);
        assert!(f.cheek.is_empty());
        assert!(f.skin.is_empty());
        let keys = m.all_keys();
        assert!(keys.contains("体") && keys.contains("目/閉") && keys.contains("口/半"));
        assert!(keys.contains("顔/閉"));
        assert!(FaceMap::new(FaceBase::default(), BTreeMap::new()).is_err());
    }
}
