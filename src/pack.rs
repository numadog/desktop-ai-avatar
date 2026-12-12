//! キャラクターパック（`packs/<id>/pack.toml`）と、今回出す顔ぶれ（Cast）。
//!
//! パックはキャラ 1 人分: 名前・色・立ち絵（PSD の場所と表情表）・声（読み上げエンジンと話者）・相づちの声・
//! 決まり文句（lines.toml、任意）・人格（persona.md、任意）。書き方は packs/README.md。
//! 設定ファイルの隣の `persona\<id>.md` はパックの人格より優先し、`persona\common.md` は全員に共通の設定になる。
//! 素材（PSD・WAV）はパックに入れず、置き場所を書くだけ（素材の多くは再配布できないため）。
//!
//! パックを探す場所（先に見つかった id が優先）:
//! 1. 設定の `packs_dir`
//! 2. 実行ファイルの隣の `packs`（インストーラーが置く）
//! 3. `%APPDATA%\desktop-ai-avatar\packs`（ユーザーが足す）
//! 4. 開発中（debug ビルド）は client/packs
//!
//! 並び順と「みんなで」の呼び名は、最初に見つかった `cast.toml`（任意）か、各パックの `order` で決める。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::avatar::face::{FaceBase, FaceMap, GazeSpec, MoodSpec};
use crate::proactive::lines::Lines;

/// 全員で話すモードの名前（gateway の取り決めの "duo"）。
pub const ENSEMBLE: &str = "duo";

/// 読み上げのエンジンと話者。
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "engine", rename_all = "lowercase", deny_unknown_fields)]
pub enum VoiceSpec {
    /// VOICEPEAK の CLI（製品版を各自で入れる）
    Voicepeak {
        narrator: String,
        /// そのナレーターが受け付ける感情名（`voicepeak --list-emotion`）
        #[serde(default)]
        emotions: Vec<String>,
    },
    /// VOICEVOX エンジンの HTTP API（各自で入れて起動しておく。既定 127.0.0.1:50021）
    Voicevox {
        /// 話者（スタイル）の ID（`/speakers` で見られる）
        speaker: u32,
        /// 感情 → スタイル ID（無い感情は speaker のまま）
        #[serde(default)]
        styles: BTreeMap<String, u32>,
        /// 話す速さ（1.0 が標準）
        #[serde(default)]
        speed: Option<f32>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackFile {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    full_name: Option<String>,
    /// 吹き出しの名前・会話窓の色（"#RRGGBB"）
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    order: i32,
    /// 聞き取り（whisper）に先に教える呼び名
    #[serde(default)]
    stt_hint: Option<String>,
    /// アプリの中に出すクレジット（例「VOICEVOX:ずんだもん」「立ち絵: ○○」）
    #[serde(default)]
    credit: Vec<String>,
    /// 立ち絵の PSD（%USERPROFILE% などの環境変数・パックからの相対パスが使える）
    #[serde(default)]
    psd: Option<String>,
    /// 立ち絵の大きさの倍率（素材集ごとにキャンバスの大きさが違うときに合わせる）
    #[serde(default)]
    scale: Option<f32>,
    /// 相づちの声のフォルダ（CSV: ファイル名, …, 分類 の素材）
    #[serde(default)]
    aizuchi: Option<String>,
    #[serde(default)]
    voice: Option<VoiceSpec>,
    face: FaceBase,
    faces: BTreeMap<String, MoodSpec>,
    /// 決まり文句（既定: パックの lines.toml があれば）
    #[serde(default)]
    lines: Option<String>,
    /// 人格（既定: パックの persona.md があれば。OpenAI 互換の接続で使う）
    #[serde(default)]
    persona: Option<String>,
    /// 歩くときに動かすパーツ（`[[rig.arm]]`）
    #[serde(default)]
    rig: Rig,
    /// 歩くときの立ち絵（デフォルメなど。無ければいつもの立ち絵を縮めて使う）
    #[serde(default)]
    walk: Option<WalkFile>,
}

/// pack.toml の `[walk]`。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WalkFile {
    psd: String,
    /// 歩くときのキャンバスの高さ（画面の実ピクセル。省くと設定の avatar.walk.height）
    #[serde(default)]
    height: Option<u32>,
    /// 絵が向いている側: "left"（既定）/ "right" / "front"（反転しない）
    #[serde(default)]
    facing: Option<String>,
    face: FaceBase,
    faces: BTreeMap<String, MoodSpec>,
    #[serde(default)]
    gaze: GazeSpec,
    /// コマ素材のフォルダ（`<動作>/b_<ms>.png` など。省くとパックの walk-frames があれば）
    #[serde(default)]
    frames: Option<String>,
    /// 歩くときに動かす部品（書き方は `[rig]` と同じ）
    #[serde(default)]
    rig: Rig,
    /// 白いふち（縁取り）を部品の動きに合わせて描き直す
    #[serde(default)]
    outline: Option<Outline>,
}

/// `[walk.outline]`: 縁取りのレイヤーは描かず、描いた絵のまわりに白い帯と、その外に黒い線を引き直す（腕・脚を振っても
/// ふちがついてくる）。幅は PSD のキャンバスの画素。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outline {
    /// 描かないレイヤー（元の縁取り）
    pub layer: String,
    pub white: f64,
    pub black: f64,
    /// 外の線の色（既定 [12, 12, 12]）
    #[serde(default = "outline_black")]
    pub color: [u8; 3],
}

fn outline_black() -> [u8; 3] {
    [12, 12, 12]
}

/// 絵が向いている側。進む向きと違うときに左右反転する。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Facing {
    #[default]
    Left,
    Right,
    /// 正面（反転しない）
    Front,
}

/// 歩くときの立ち絵（`[walk]`）。
#[derive(Debug, Clone)]
pub struct WalkLook {
    pub psd: PathBuf,
    pub height: Option<u32>,
    pub facing: Facing,
    pub face: FaceMap,
    /// コマ素材のフォルダ（あれば）
    pub frames: Option<PathBuf>,
    pub rig: Rig,
    pub outline: Option<Outline>,
}

/// 歩くときに動かすパーツ。座標は PSD のキャンバスの画素（左上が 0,0）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Rig {
    #[serde(default)]
    pub arm: Vec<ArmSpec>,
    /// 部品の PNG の名前の頭（`<parts>.胴.png`・`.腕1.png`・`.腕2.png`…・`.前.png`。`desktop-ai-avatar-rig` で作る。avatar/rig.rs）。
    /// 素材から作った絵なので素材と同じ所に置き、リポジトリには入れない（環境変数・パックからの相対パスが使える）。
    /// 無ければ体は 1 枚絵のまま、歩くときに全体を左右へゆらす（部品なし）
    #[serde(default)]
    pub parts: Option<String>,
    /// AI に描かせるときに渡した切り抜き [x, y, 一辺]（`desktop-ai-avatar-rig` が AI の絵を合わせる目安）
    #[serde(default)]
    pub crop: Option<[usize; 3]>,
    /// 部品にするレイヤー（省くと body の最初。縁取りが別のレイヤーの立ち絵では体の方を書く）
    #[serde(default)]
    pub layer: Option<String>,
    /// 脚の絵（`.脚`・`.脚なし`）を描かせたときの切り抜き（省くと `desktop-ai-avatar-rig` の脚入力＝腰から足先まで）
    #[serde(default)]
    pub legs_crop: Option<[usize; 3]>,
}

/// 腕 1 本: `pivot`（肩）を軸に振る。`shape`（腕を囲む多角形）は `desktop-ai-avatar-rig` で部品を作るときに使う。
#[derive(Debug, Clone, Deserialize)]
pub struct ArmSpec {
    pub pivot: [f64; 2],
    pub shape: Vec<[f64; 2]>,
    /// `desktop-ai-avatar-rig` で部品を作るとき、腕の隠れた所（と腕の前にある物）をこの高さより上に限り、下では `shape` の中の
    /// 元の絵をそのまま腕にする。AI の腕が元の絵より太いと、腕の横の物（スカートなど）を「腕の前にある物」と取り違えるため
    #[serde(default)]
    pub hidden_above: Option<f64>,
    /// `desktop-ai-avatar-rig` で部品を作るとき、AI の腕をまるごと使う（元の絵の腕は使わず、胴の元絵で消す）。AI の腕の傾きが
    /// 元の絵と違って、見えている所と隠れていた所がつながらない（手が切れる）ときに。傾きと位置は元の腕に合わせる
    #[serde(default)]
    pub whole_ai: bool,
}

/// キャラ 1 人分。
#[derive(Debug, Clone)]
pub struct Pack {
    pub id: String,
    /// 短い呼び名（吹き出し）
    pub name: String,
    /// 会話の履歴に出す名前
    pub full_name: String,
    /// (R, G, B)
    pub color: (u8, u8, u8),
    pub order: i32,
    pub stt_hint: Option<String>,
    pub credit: Vec<String>,
    pub dir: PathBuf,
    pub psd: Option<PathBuf>,
    pub scale: f32,
    pub aizuchi: Option<PathBuf>,
    pub voice: Option<VoiceSpec>,
    pub face: FaceMap,
    pub lines: Option<Lines>,
    pub persona: Option<String>,
    pub rig: Rig,
    pub walk: Option<WalkLook>,
}

impl Pack {
    /// COLORREF（0x00BBGGRR）
    pub fn colorref(&self) -> u32 {
        let (r, g, b) = self.color;
        u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CastFile {
    /// 出すキャラの id（この順に並べる）。空ならパックをすべて
    #[serde(default)]
    characters: Vec<String>,
    /// 全員で話すモードの呼び名（メニュー用）
    #[serde(default)]
    label: Option<String>,
}

/// 今回出す顔ぶれ（並び順どおり）。
#[derive(Debug, Clone, Default)]
pub struct Cast {
    pub packs: Vec<Pack>,
    /// 全員で話すモードの呼び名
    pub label: String,
    /// 全員に共通の設定（ユーザーの呼び方・お互いの関係など。persona\common.md）
    pub common: Option<String>,
}

impl Cast {
    pub fn get(&self, id: &str) -> Option<&Pack> {
        self.packs.iter().find(|p| p.id == id)
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.packs.iter().position(|p| p.id == id)
    }

    pub fn ids(&self) -> Vec<&str> {
        self.packs.iter().map(|p| p.id.as_str()).collect()
    }

    /// 表示名（知らない話者は id のまま）
    pub fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.get(id).map_or(id, |p| p.name.as_str())
    }

    pub fn full_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.get(id).map_or(id, |p| p.full_name.as_str())
    }

    /// そのモードで話すキャラ（1 人のモードならその人、全員のモードなら全員）
    pub fn members(&self, mode: &str) -> Vec<&Pack> {
        match self.get(mode) {
            Some(p) => vec![p],
            None => self.packs.iter().collect(),
        }
    }

    pub fn member_ids(&self, mode: &str) -> Vec<&str> {
        self.members(mode).iter().map(|p| p.id.as_str()).collect()
    }

    /// 使えるモード（全員・1 人ずつ）。1 人しかいなければ全員のモードだけ
    pub fn modes(&self) -> Vec<(String, String)> {
        let mut v = vec![(ENSEMBLE.to_string(), self.label.clone())];
        if self.packs.len() > 1 {
            for p in &self.packs {
                v.push((p.id.clone(), format!("{}だけ", p.name)));
            }
        }
        v
    }

    pub fn is_mode(&self, m: &str) -> bool {
        m == ENSEMBLE || self.get(m).is_some()
    }

    /// 聞き取りに先に教える呼び名（例「クロ、シロ。」）
    pub fn stt_prompt(&self) -> String {
        let hints: Vec<&str> = self
            .packs
            .iter()
            .filter_map(|p| p.stt_hint.as_deref())
            .filter(|h| !h.is_empty())
            .collect();
        if hints.is_empty() {
            String::new()
        } else {
            format!("{}。", hints.join("、"))
        }
    }

    /// アプリの中に出すクレジット
    pub fn credits(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for c in self.packs.iter().flat_map(|p| p.credit.iter()) {
            if !v.contains(c) {
                v.push(c.clone());
            }
        }
        v
    }
}

static CAST: OnceLock<Cast> = OnceLock::new();

/// 起動時に 1 回だけ。2 回目以降は無視する。
pub fn set_cast(c: Cast) {
    let _ = CAST.set(c);
}

/// 今回の顔ぶれ（起動時に set_cast する前は空）。
pub fn cast() -> &'static Cast {
    static EMPTY: OnceLock<Cast> = OnceLock::new();
    CAST.get()
        .unwrap_or_else(|| EMPTY.get_or_init(Cast::default))
}

/// 起動時に 1 回: パックを読んで顔ぶれを決め、設定のモードと聞き取りの呼び名を合わせる。返すのは警告。
pub fn init(cfg: &mut crate::config::Config) -> Vec<String> {
    let dirs = search_dirs(cfg.packs_dir.as_deref());
    let vars = path_vars(cfg.assets_dir.as_deref());
    let (mut cast, mut warnings) = load_cast(&dirs, &vars);
    warnings.extend(load_personas(&cfg.dir.join("persona"), &mut cast));
    if cast.packs.is_empty() {
        warnings.push(format!(
            "キャラクターのパックが見つかりません（探した場所: {}）",
            dirs.iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    if cfg.stt.prompt.is_empty() {
        cfg.stt.prompt = cast.stt_prompt();
    }
    if !cast.is_mode(&cfg.mode) {
        warnings.push(format!(
            "モード「{}」のキャラがいないので、{}で話します",
            cfg.mode, cast.label
        ));
        cfg.mode = ENSEMBLE.into();
    }
    set_cast(cast);
    warnings
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// パックのパスに書ける変数（環境変数より先に見る）。名前と値。
pub type PathVars = Vec<(&'static str, String)>;

/// `%ASSETS%` = 素材フォルダ（設定の `assets_dir`。省略時は 書類\desktop-ai-avatar\素材）
pub fn path_vars(assets_dir: Option<&Path>) -> PathVars {
    let assets = match assets_dir {
        Some(p) => p.to_path_buf(),
        // 部品を作る道具や試験で、別の素材フォルダを使うとき
        None => env_dir("DESKTOP_AI_AVATAR_ASSETS").unwrap_or_else(|| {
            env_dir("USERPROFILE")
                .unwrap_or_default()
                .join("Documents")
                .join("desktop-ai-avatar")
                .join("素材")
        }),
    };
    vec![("ASSETS", assets.to_string_lossy().into_owned())]
}

/// パックを探す場所（優先順）。
pub fn search_dirs(configured: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = configured {
        v.push(p.to_path_buf());
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        v.push(dir.join("packs"));
    }
    if let Some(a) = env_dir("APPDATA") {
        v.push(a.join("desktop-ai-avatar").join("packs"));
    }
    if cfg!(debug_assertions) {
        v.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("packs"));
    }
    v
}

/// パックを読み、顔ぶれを決める。読めなかったパックは警告にして飛ばす。
pub fn load_cast(dirs: &[PathBuf], vars: &[(&str, String)]) -> (Cast, Vec<String>) {
    let mut warnings = Vec::new();
    let mut packs: Vec<Pack> = Vec::new();
    let mut cast_file: Option<CastFile> = None;
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        if cast_file.is_none() {
            let cf = dir.join("cast.toml");
            if cf.exists() {
                match read_toml::<CastFile>(&cf) {
                    Ok(c) => cast_file = Some(c),
                    Err(e) => warnings.push(e),
                }
            }
        }
        let mut subdirs: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.join("pack.toml").is_file())
            .collect();
        subdirs.sort();
        for d in subdirs {
            match load_pack(&d, vars) {
                Ok(p) if packs.iter().any(|q| q.id == p.id) => {}
                Ok(p) => packs.push(p),
                Err(e) => warnings.push(e),
            }
        }
    }
    let cf = cast_file.unwrap_or_default();
    if !cf.characters.is_empty() {
        let mut ordered = Vec::new();
        for id in &cf.characters {
            match packs.iter().position(|p| &p.id == id) {
                Some(i) => ordered.push(packs.remove(i)),
                None => warnings.push(format!("cast.toml の {id} のパックが見つかりません")),
            }
        }
        packs = ordered;
    } else {
        packs.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    }
    let label = cf.label.unwrap_or_else(|| match packs.len() {
        0 | 1 => "いつもの".to_string(),
        _ => "みんなで".to_string(),
    });
    (
        Cast {
            packs,
            label,
            common: None,
        },
        warnings,
    )
}

/// 人格の文章を、AI に渡す形にする: `<!-- -->` の説明、書いていない項目（「- 一人称:」だけの行）、中身の無い見出しを
/// 除き、見出しは【】にする（プロンプト全体の見出しと混ざらないように）。
pub fn tidy_persona(s: &str) -> String {
    let mut text = s.trim_start_matches('\u{feff}').to_string();
    while let Some(a) = text.find("<!--") {
        let end = text[a..].find("-->").map_or(text.len(), |b| a + b + 3);
        text.replace_range(a..end, "");
    }
    let mut out: Vec<String> = Vec::new();
    let mut heading: Option<String> = None;
    for line in text.lines().map(str::trim_end) {
        let t = line.trim();
        let empty_item = t.starts_with(['-', '*']) && t.ends_with([':', '：']) || t == "-";
        if t.is_empty() || empty_item {
            continue;
        }
        if t.starts_with('#') {
            heading = Some(format!("【{}】", t.trim_start_matches('#').trim()));
            continue;
        }
        out.extend(heading.take());
        out.push(line.to_string());
    }
    out.join("\n")
}

/// 利用者の人格のフォルダを読む（無ければ何もしない）。返すのは警告。
fn load_personas(dir: &Path, cast: &mut Cast) -> Vec<String> {
    let mut warnings = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return warnings;
    };
    for p in rd.filter_map(Result::ok).map(|e| e.path()) {
        if p.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let id = p.file_stem().unwrap_or_default().to_string_lossy();
        let text = match std::fs::read_to_string(&p) {
            Ok(s) => Some(tidy_persona(&s)).filter(|s| !s.is_empty()),
            Err(e) => {
                warnings.push(format!("{} を読めません: {e}", p.display()));
                continue;
            }
        };
        if id == "common" {
            cast.common = text;
        } else if let Some(c) = cast.packs.iter_mut().find(|c| c.id == *id) {
            c.persona = text.or(c.persona.take());
        } else {
            warnings.push(format!(
                "人格のファイル {} に当たるキャラがいません（ファイル名はパックの id か common）",
                p.display()
            ));
        }
    }
    warnings
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let s = std::fs::read_to_string(path)
        .map_err(|e| format!("{} を読めません: {e}", path.display()))?;
    toml::from_str(s.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{} の書き方が違います: {e}", path.display()))
}

fn resolve_rig(rig: Rig, dir: &Path, vars: &[(&str, String)]) -> Result<Rig, String> {
    Ok(Rig {
        parts: rig
            .parts
            .as_deref()
            .map(|p| resolve_path(dir, p, vars).map(|p| p.to_string_lossy().into_owned()))
            .transpose()?,
        ..rig
    })
}

/// パックのパスで使える環境変数。ほかの変数（API キーなどが入っていることがある）は置き換えない
const PATH_ENV: [&str; 3] = ["USERPROFILE", "PUBLIC", "OneDrive"];

/// `%NAME%` を変数（`vars`、無ければ `PATH_ENV` の環境変数）に置き換え、相対パスならパックのフォルダから見る。
/// ほかの PC の場所（`\\\\…`）は、利用者が素材フォルダ（`%ASSETS%`）に選んだときだけ使える。
pub fn resolve_path(dir: &Path, s: &str, vars: &[(&str, String)]) -> Result<PathBuf, String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => {
                let name = &after[..j];
                let var = vars
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone());
                match var.ok_or(()).or_else(|_| {
                    PATH_ENV
                        .iter()
                        .find(|k| k.eq_ignore_ascii_case(name))
                        .and_then(|k| std::env::var(k).ok())
                        .ok_or(())
                }) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let remote = |s: &str| s.replace('/', "\\").starts_with("\\\\");
    let assets = s
        .get(.."%ASSETS%".len())
        .is_some_and(|h| h.eq_ignore_ascii_case("%ASSETS%"));
    if remote(&out) && !assets {
        return Err(format!(
            "「{s}」は使えません（ほかの PC の場所は書けません）"
        ));
    }
    let p = PathBuf::from(out);
    Ok(if p.is_absolute() { p } else { dir.join(p) })
}

/// パックのフォルダの中のファイルだけを指せるパス（中身を AI に渡す・読み上げるもの用）。
fn resolve_inside(dir: &Path, s: &str, vars: &[(&str, String)]) -> Result<PathBuf, String> {
    let p = resolve_path(dir, s, vars)?;
    let real = |p: &Path| {
        p.canonicalize()
            .map_err(|e| format!("{} を読めません: {e}", p.display()))
    };
    if real(&p)?.starts_with(real(dir)?) {
        Ok(p)
    } else {
        Err(format!(
            "「{s}」は使えません（パックのフォルダの中のファイルだけ）"
        ))
    }
}

fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// id に使える文字（設定・ファイル名・gateway の speaker に使うので、英小文字・数字・`-` `_` だけ）
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != ENSEMBLE
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub fn load_pack(dir: &Path, vars: &[(&str, String)]) -> Result<Pack, String> {
    let file = dir.join("pack.toml");
    let at = |e: String| format!("{}: {e}", file.display());
    let f: PackFile = read_toml(&file)?;
    let id = match f.id {
        Some(id) => id,
        None => dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    if !valid_id(&id) {
        return Err(format!(
            "{}: id「{id}」は使えません（英小文字・数字・- _ だけ。duo は不可）",
            file.display()
        ));
    }
    let face = FaceMap::new(f.face, f.faces).map_err(|e| format!("{}: {e}", file.display()))?;
    let color = match f.color.as_deref() {
        Some(c) => parse_color(c)
            .ok_or_else(|| format!("{}: color は \"#RRGGBB\" で書きます", file.display()))?,
        None => (0x33, 0x33, 0x33),
    };
    let lines_path = match &f.lines {
        Some(p) => Some(resolve_inside(dir, p, vars).map_err(at)?),
        None => Some(dir.join("lines.toml")).filter(|p| p.is_file()),
    };
    let lines = match lines_path {
        Some(p) => Some(read_toml::<Lines>(&p).and_then(|l| {
            l.check()
                .map(|_| l)
                .map_err(|e| format!("{}: {e}", p.display()))
        })?),
        None => None,
    };
    let persona_path = match &f.persona {
        Some(p) => Some(resolve_inside(dir, p, vars).map_err(at)?),
        None => Some(dir.join("persona.md")).filter(|p| p.is_file()),
    };
    let persona = match persona_path {
        Some(p) => Some(tidy_persona(
            &std::fs::read_to_string(&p)
                .map_err(|e| format!("{} を読めません: {e}", p.display()))?,
        ))
        .filter(|s| !s.is_empty()),
        None => None,
    };
    let walk = match f.walk {
        Some(w) => {
            let mut face = FaceMap::new(w.face, w.faces)
                .map_err(|e| format!("{}: [walk] {e}", file.display()))?;
            face.gaze = w.gaze;
            let facing = match w.facing.as_deref() {
                None | Some("left") => Facing::Left,
                Some("right") => Facing::Right,
                Some("front") => Facing::Front,
                Some(o) => {
                    return Err(format!(
                        "{}: [walk] facing「{o}」は left / right / front のどれかです",
                        file.display()
                    ));
                }
            };
            let frames = match &w.frames {
                Some(p) => Some(resolve_path(dir, p, vars).map_err(at)?),
                None => Some(dir.join("walk-frames")).filter(|p| p.is_dir()),
            };
            Some(WalkLook {
                psd: resolve_path(dir, &w.psd, vars).map_err(at)?,
                height: w.height,
                facing,
                face,
                frames,
                rig: resolve_rig(w.rig, dir, vars).map_err(at)?,
                outline: w.outline,
            })
        }
        None => None,
    };
    let rig = resolve_rig(f.rig, dir, vars).map_err(at)?;
    let path = |p: &Option<String>| {
        p.as_deref()
            .map(|p| resolve_path(dir, p, vars).map_err(at))
            .transpose()
    };
    let (psd, aizuchi) = (path(&f.psd)?, path(&f.aizuchi)?);
    Ok(Pack {
        full_name: f.full_name.unwrap_or_else(|| f.name.clone()),
        name: f.name,
        id,
        color,
        order: f.order,
        stt_hint: f.stt_hint,
        credit: f.credit,
        psd,
        scale: f.scale.unwrap_or(1.0).clamp(0.1, 10.0),
        aizuchi,
        voice: f.voice,
        face,
        lines,
        persona,
        rig,
        walk,
        dir: dir.to_path_buf(),
    })
}

/// 表情表に出てくるレイヤーのキー（立ち絵を読むときに使う）
pub fn face_keys(p: &Pack) -> HashSet<String> {
    p.face.all_keys()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// リポジトリの packs（配るパック。素材のある PC での試験に使う）
    pub fn repo_cast() -> Cast {
        let (c, w) = load_cast(
            &[Path::new(env!("CARGO_MANIFEST_DIR")).join("packs")],
            &path_vars(None),
        );
        assert!(w.is_empty(), "{w:?}");
        c
    }

    /// 試験用の架空の 2 人（testdata/packs: kuro・shiro。決まり文句・VOICEPEAK の声つき）
    pub fn test_cast() -> Cast {
        let (c, w) = load_cast(
            &[Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join("packs")],
            &Vec::new(),
        );
        assert!(w.is_empty(), "{w:?}");
        c
    }

    #[test]
    fn personas_next_to_the_config_win() {
        let dir = std::env::temp_dir().join(format!("daa-persona-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, s: &str| std::fs::write(dir.join(name), s).unwrap();
        write(
            "kuro.md",
            "\u{feff}# 話し方\n<!-- 例: ぼく\n二行目 -->\n- 一人称: ぼく\n- 語尾:\n\n## 好きなもの\n- \n",
        );
        write(
            "shiro.md",
            "<!-- まだ書いていない -->\n## 話し方\n- 一人称:\n",
        );
        write("common.md", "- ユーザーの呼び方: 先輩\n");
        write("dare.md", "x");
        write("memo.txt", "x");
        let mut c = test_cast();
        let before = Some("パックの人格".to_string());
        c.packs.iter_mut().for_each(|p| p.persona = before.clone());
        let w = load_personas(&dir, &mut c);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("dare.md"));
        assert_eq!(
            c.get("kuro").unwrap().persona.as_deref(),
            Some("【話し方】\n- 一人称: ぼく")
        );
        // ひな形のままなら、パックの人格を使う
        assert_eq!(c.get("shiro").unwrap().persona, before);
        assert_eq!(c.common.as_deref(), Some("- ユーザーの呼び方: 先輩"));
        // 配るひな形は、書くまでは何も渡さない
        for t in [
            include_str!("../packs/persona-template/character.md"),
            include_str!("../packs/persona-template/common.md"),
        ] {
            assert_eq!(tidy_persona(t), "");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_expand_env_and_relative() {
        let resolve_path = |d: &Path, s: &str, v: &PathVars| resolve_path(d, s, v).unwrap();
        let dir = Path::new(r"C:\packs\a");
        let none: PathVars = Vec::new();
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        let p = resolve_path(dir, r"%USERPROFILE%\x.psd", &none);
        assert_eq!(p, PathBuf::from(format!(r"{home}\x.psd")));
        assert_eq!(resolve_path(dir, "x.psd", &none), dir.join("x.psd"));
        assert_eq!(
            resolve_path(dir, r"C:\a%NO_SUCH_VAR_123%b", &none),
            PathBuf::from(r"C:\a%NO_SUCH_VAR_123%b")
        );
        assert_eq!(resolve_path(dir, "100%.psd", &none), dir.join("100%.psd"));
        // 素材フォルダの変数は環境変数より先
        let vars = path_vars(Some(Path::new(r"D:\素材")));
        assert_eq!(
            resolve_path(dir, r"%ASSETS%\b\c.psd", &vars),
            PathBuf::from(r"D:\素材\b\c.psd")
        );
    }

    #[test]
    fn packs_cannot_reach_secrets_or_outside_files() {
        let root = std::env::temp_dir().join(format!("daa-inside-{}", std::process::id()));
        let dir = root.join("a");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join("key.txt"), "secret").unwrap();
        std::fs::write(dir.join("persona.md"), "x").unwrap();
        let none: PathVars = Vec::new();
        // 決めた環境変数のほかは、置き換えない
        assert_eq!(
            resolve_path(&dir, r"%PATH%.psd", &none).unwrap(),
            dir.join("%PATH%.psd")
        );
        for s in [r"\\evil\s\a.psd", "//evil/s/a.psd", r"\\?\C:\a.psd"] {
            assert!(resolve_path(&dir, s, &none).is_err(), "{s}");
        }
        // 利用者が素材フォルダにほかの PC を選んだときは使える
        let nas: PathVars = vec![("ASSETS", r"\\nas\素材".into())];
        assert!(resolve_path(&dir, r"%ASSETS%\a.psd", &nas).is_ok());
        assert!(resolve_inside(&dir, "persona.md", &none).is_ok());
        assert!(resolve_inside(&dir, r"..\key.txt", &none).is_err());
        std::fs::write(
            dir.join("pack.toml"),
            "name = \"a\"\npersona = '..\\key.txt'\n",
        )
        .unwrap();
        assert!(load_pack(&dir, &none).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn colors_and_ids() {
        assert_eq!(parse_color("#C83E74"), Some((0xC8, 0x3E, 0x74)));
        assert_eq!(parse_color("C83E74"), None);
        assert!(valid_id("zundamon"));
        assert!(!valid_id("duo"));
        assert!(!valid_id("ずんだもん"));
    }

    #[test]
    fn minimal_pack_and_cast() {
        let root = std::env::temp_dir().join(format!("lc-pack-{}", std::process::id()));
        let d = root.join("alice");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("pack.toml"),
            "name = \"アリス\"\ncolor = \"#102030\"\npsd = \"a.psd\"\n\
             [voice]\nengine = \"voicevox\"\nspeaker = 3\n\
             [face]\nbody = [\"体\"]\n[faces.idle]\neyes = [\"目/普通\"]\n",
        )
        .unwrap();
        let (c, w) = load_cast(std::slice::from_ref(&root), &Vec::new());
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.ids(), vec!["alice"]);
        let p = c.get("alice").unwrap();
        assert_eq!(p.colorref(), 0x0030_2010);
        assert_eq!(p.psd.as_deref(), Some(d.join("a.psd").as_path()));
        assert!(p.lines.is_none());
        assert!(matches!(
            p.voice,
            Some(VoiceSpec::Voicevox { speaker: 3, .. })
        ));
        // 1 人なら「だけ」のモードは出さない
        assert_eq!(c.modes().len(), 1);
        assert_eq!(c.member_ids(ENSEMBLE), vec!["alice"]);
        // 書き間違いは警告
        std::fs::write(d.join("pack.toml"), "name = \"x\"\nnmae = 1\n").unwrap();
        let (c, w) = load_cast(std::slice::from_ref(&root), &Vec::new());
        assert!(c.packs.is_empty() && w.len() == 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repo_packs_load() {
        // 配るパックは警告なしで読める
        let r = repo_cast();
        assert!(!r.packs.is_empty());
        let c = test_cast();
        assert_eq!(c.ids(), vec!["kuro", "shiro"]);
        assert_eq!(c.stt_prompt(), "クロ、シロ。");
        assert_eq!(c.get("kuro").unwrap().colorref(), 0x0074_3EC8);
        assert_eq!(c.get("shiro").unwrap().colorref(), 0x008C_4C2B);
        assert_eq!(c.member_ids("shiro"), vec!["shiro"]);
        assert_eq!(c.modes().len(), 3);
        assert_eq!(c.label, "ふたりの掛け合い");
    }
}
