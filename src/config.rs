//! 設定。設定のフォルダ（paths.rs）に `config.toml` があれば読む（無ければ既定値）。
//! 例は config.example.toml。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::paths;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 設定ファイルのあるフォルダ（人格 persona\ と seeds.toml もここから読む）。`load` が入れる
    #[serde(skip)]
    pub dir: PathBuf,
    /// 会話の相手: `openai`（OpenAI 互換の API。`[openai]`）/ `gateway`（SSH の先の自作サーバー。protocol.rs）
    pub backend: String,
    pub openai: crate::backend::openai::OpenAiConfig,
    /// openai: 手元に覚えておくこと（記録・辞書・会話の記憶）
    pub local: crate::backend::local::LocalConfig,
    /// gateway: `~/.ssh/config` の Host 名
    pub host: String,
    /// gateway: `host` につながらないときに試す Host（家の中と外で宛先が違うときなど）。空なら試さない。
    pub fallback_host: Option<String>,
    /// gateway: `host` への接続を待つ秒数
    pub connect_timeout_secs: u64,
    pub ssh_path: PathBuf,
    /// `duo`（全員で）か、キャラの id（その人だけ）
    pub mode: String,
    /// キャラクターのパックを探すフォルダ（ほかの既定の場所より先に見る。pack.rs）
    pub packs_dir: Option<PathBuf>,
    /// 素材フォルダ。パックのパスの `%ASSETS%`（省略時 書類\desktop-ai-avatar\素材。pack.rs）
    pub assets_dir: Option<PathBuf>,
    /// 返事を待つ上限（何も届かない時間）。思考は 50〜80 秒かかる。
    pub answer_timeout_secs: u64,
    /// 常駐版の入力のしかた: `bar`（アバターの下に入力欄。履歴の窓はメニューから）/ `window`（起動時に会話窓を開く）
    pub input_style: String,
    pub voice: VoiceConfig,
    pub avatar: AvatarConfig,
    pub reactions: ReactionsConfig,
    pub stt: SttConfig,
    pub proactive: ProactiveConfig,
    pub notify: crate::notify::NotifyConfig,
    pub steam: crate::steam::SteamConfig,
    pub react: crate::react::ReactConfig,
    /// 天気の話題のための PC の位置
    pub location: crate::location::LocationConfig,
}

/// キャラが自分から話す（時報・ひとこと・おかえり・ゲームの遊びすぎ）。常駐版だけ。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ProactiveConfig {
    pub enabled: bool,
    /// 時報を言う時（0〜23）。席にいるときだけ言う
    pub time_signal_hours: Vec<u8>,
    /// ふと話しかける間隔（分）。この幅の中でランダム。0 なら話しかけない
    pub chatter_min_minutes: u64,
    pub chatter_max_minutes: u64,
    /// キーボードとマウスにこれだけ触らなかったら「席を外した」とみなす（分）。戻ったら「おかえり」
    pub away_minutes: u64,
    /// ゲームを始めたときにひとこと言う
    pub game_start: bool,
    /// 同じゲームをこれだけ続けたら休憩をすすめる（分）。0 ならすすめない
    pub game_first_reminder_minutes: u64,
    /// その後、何分ごとにすすめるか
    pub game_reminder_every_minutes: u64,
    /// ゲームの外（ほかの窓）にいてもこの分数までは「続けて遊んでいる」とみなす
    pub game_grace_minutes: u64,
    /// 自分から話す間を最低これだけ空ける（秒）
    pub min_gap_secs: u64,
    /// ゲームとみなす exe（自動では見つからないもの）。exe 名 → 呼び名。例 `"osu!.exe" = "osu!"`
    pub games: BTreeMap<String, String>,
    /// ゲームとみなさない exe（Steam のライブラリにあるがゲームでないものなど）
    pub not_games: Vec<String>,
}

impl Default for ProactiveConfig {
    fn default() -> Self {
        ProactiveConfig {
            enabled: true,
            time_signal_hours: (0..24).collect(),
            chatter_min_minutes: 60,
            chatter_max_minutes: 120,
            away_minutes: 20,
            game_start: true,
            game_first_reminder_minutes: 120,
            game_reminder_every_minutes: 60,
            game_grace_minutes: 10,
            min_gap_secs: 120,
            games: BTreeMap::new(),
            not_games: [
                "wallpaper32.exe",
                "wallpaper64.exe",
                "unitycrashhandler64.exe",
                "unitycrashhandler32.exe",
                "crashreportclient.exe",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        }
    }
}

/// 音声の聞き取り（whisper.cpp）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SttConfig {
    pub enabled: bool,
    /// 使うマイクの名前（一部でよい。例「NVIDIA Broadcast」）。空なら Windows の既定のマイク。
    /// 常駐版ではタスクトレイの「マイク」で選んだものが優先される（state.json に保存）
    pub device: Option<String>,
    pub whisper_cli: PathBuf,
    pub model: PathBuf,
    pub language: String,
    /// 聞き間違えやすい言葉を先に教える（名前など）。空ならパックの呼び名（stt_hint）から作る
    pub prompt: String,
    /// フラッシュアテンション（速い。実測 2.6 秒 → 1.0 秒）
    pub flash_attn: bool,
    /// 話し終わったとみなす無音の長さ（ミリ秒）
    pub silence_ms: u64,
    /// 1 回の録音の上限（秒）
    pub max_secs: u64,
    /// 話し始めを待つ上限（秒）
    pub wait_start_secs: u64,
    /// 聞き取った文をそのまま送る（false なら入力欄に入れるだけ）
    pub auto_send: bool,
    /// どのアプリを使っていても押して話せるホットキー（🎤 と同じ動き）。空か "off" で使わない
    pub hotkey: String,
}

impl Default for SttConfig {
    fn default() -> Self {
        let dir = paths::local_dir().join("whisper");
        SttConfig {
            enabled: true,
            device: None,
            whisper_cli: dir.join("bin").join("Release").join("whisper-cli.exe"),
            model: dir.join("models").join("ggml-large-v3-turbo-q5_0.bin"),
            language: "ja".into(),
            prompt: String::new(),
            flash_attn: true,
            silence_ms: 1200,
            max_secs: 30,
            wait_start_secs: 8,
            auto_send: true,
            hotkey: "Ctrl+Alt+Space".into(),
        }
    }
}

/// 相づちの声（素材のフォルダはパックの `aizuchi`）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ReactionsConfig {
    pub enabled: bool,
    /// 1 回の質問で鳴らす相づちの上限
    pub max_per_answer: u32,
    /// 考え中が続いたとき、何秒ごとに「んー」を入れるか
    pub thinking_every_secs: u64,
}

impl Default for ReactionsConfig {
    fn default() -> Self {
        ReactionsConfig {
            enabled: true,
            max_per_answer: 3,
            thinking_every_secs: 25,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AvatarConfig {
    pub enabled: bool,
    /// 立ち絵のキャンバスの高さ（画面の実ピクセル）。体はこれより少し小さく描かれる。
    pub height: u32,
    /// キャラごとの大きさ（%。id = 100 が `height` のまま）。歩くときの立ち絵にも効く。
    /// 常駐版ではタスクトレイ・立ち絵の右クリックの「立ち絵の大きさ」で選んだ方が優先
    pub sizes: crate::avatar::size::Sizes,
    /// キャラを並べるときの重なり（右側のキャラの幅に対する割合）
    pub overlap: f32,
    /// 頭の上に吹き出し（考え中・調べ中・話している発言）を出す
    pub bubble: bool,
    /// 立ち絵（と吹き出し・入力欄）をほかの窓より常に前に出す。常駐版ではタスクトレイ・立ち絵の右クリックで切り替えた方が優先
    pub topmost: bool,
    /// 起動時に立ち絵を置く画面の隅: `bottom-right`（既定）/ `bottom-left` / `top-right` / `top-left`（`右下` など日本語でも可）。
    /// 主モニターの作業領域（タスクバーを除いた範囲）の隅。常駐版ではタスクトレイの「立ち絵の位置」で選んだ方が優先
    pub corner: String,
    /// 初めて置くとき作業領域の上下の端から空ける高さ（常駐版が入力欄の分を入れる。設定ファイルからは読まない）
    #[serde(skip)]
    pub bottom_reserve: i32,
    /// 歩き回るモード
    pub walk: WalkConfig,
}

impl Default for AvatarConfig {
    fn default() -> Self {
        AvatarConfig {
            enabled: true,
            height: 400,
            sizes: Default::default(),
            overlap: 0.18,
            bubble: true,
            topmost: true,
            corner: "bottom-right".into(),
            bottom_reserve: 0,
            walk: WalkConfig::default(),
        }
    }
}

/// `[avatar.walk]`
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WalkConfig {
    /// 起動したときに歩き回るか。常駐版ではタスクトレイ・立ち絵の右クリックの「歩き回る」で選んだ方が優先
    pub enabled: bool,
    /// 歩くときの立ち絵のキャンバスの高さ（画面の実ピクセル。`avatar.height` と同じ扱い）
    pub height: u32,
    /// 動きの多さ: `calm`（控えめ・既定）/ `normal` / `lively`（`控えめ`・`ふつう`・`元気` でも可）
    pub activity: String,
    /// 鳴っている音（既定の出力の音量）に合わせて体を揺らす。音は手元で見るだけで、外へ送らない
    pub music: bool,
    /// キーボードを打っている間、使っている窓のそばへ行って一緒にうなずく（作業のお供）
    pub company: bool,
    /// 2 人のつきあい方: `mix`（一緒とばらばらを 5〜20 分ごとに切り替える・既定）/ `together`（いつも一緒）/ `apart`（いつもばらばら）
    pub pair: String,
    /// これだけ（分）構ってもらえない（クリック・なでる・会話・キャラが話す が無い）と、前面の窓の上に乗って構ってほしがる。
    /// 1 時間に 1 回まで。0 で乗らない
    pub attention_minutes: f64,
    /// 歩くときの立ち絵: `walk`（パックに歩き用の立ち絵 `[walk]` があればそれ。デフォルメなど・既定）/ `stand`（いつもの立ち絵を縮めて、腕・脚を振る）
    pub figure: String,
    /// 夜（この時から、この時の前まで。0〜23）は眠そうにする（休みが長く、ときどきうとうとする）。同じ数なら夜にしない
    pub night_from: u8,
    pub night_to: u8,
    /// 窓のふちを渡り歩く（ほかの窓の上に跳び乗って、ふちを歩き、隣の窓へ跳び移る・降りる）
    pub ledges: bool,
    /// 負荷を測るとき（`desktop-ai-avatar-cli --walk`）: 誰も見ていなくても眠らない。設定ファイルからは選べない
    #[serde(skip)]
    pub bench: bool,
}

impl Default for WalkConfig {
    fn default() -> Self {
        WalkConfig {
            enabled: false,
            height: 300,
            activity: "calm".into(),
            music: true,
            company: true,
            pair: "mix".into(),
            attention_minutes: 45.0,
            bench: false,
            figure: "walk".into(),
            night_from: 23,
            night_to: 5,
            ledges: true,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dir: PathBuf::new(),
            backend: "openai".into(),
            openai: Default::default(),
            local: Default::default(),
            host: String::new(),
            fallback_host: None,
            connect_timeout_secs: 5,
            ssh_path: PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe"),
            mode: "duo".into(),
            packs_dir: None,
            assets_dir: None,
            answer_timeout_secs: 600,
            input_style: "bar".into(),
            voice: VoiceConfig::default(),
            avatar: AvatarConfig::default(),
            reactions: ReactionsConfig::default(),
            stt: SttConfig::default(),
            proactive: ProactiveConfig::default(),
            notify: crate::notify::NotifyConfig::default(),
            steam: crate::steam::SteamConfig::default(),
            react: crate::react::ReactConfig::default(),
            location: crate::location::LocationConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
/// 読み上げ。キャラごとのエンジンと話者はパックの `[voice]`。
pub struct VoiceConfig {
    pub enabled: bool,
    pub voicepeak_path: PathBuf,
    /// VOICEVOX エンジン（各自で入れておく）。この PC の中だけを指す
    pub voicevox_url: String,
    /// エンジンが動いていなければ、窓なしで起動する（voicevox.rs）
    pub voicevox_start: bool,
    /// 起動するエンジンの run.exe。空なら VOICEVOX を入れた場所から探す
    pub voicevox_engine: PathBuf,
    /// 1 回に合成する字数の上限（VOICEPEAK の CLI は 140 字まで。2026-12-06 実測）
    pub max_chars: usize,
    /// AI が intensity を付けないときの感情の強さ（0〜100）。
    pub default_intensity: u32,
    /// 一時 WAV の置き場所（既定: 記録のフォルダの `tmp`）
    pub tmp_dir: Option<PathBuf>,
    /// 読み方（表記 → 読み）。英字のゲーム名などを VOICEPEAK にカタカナで読ませる。吹き出しは元の表記のまま。
    /// 英字の大文字・小文字は区別しない
    pub readings: BTreeMap<String, String>,
    /// 読み上げの音量（%）。100 で VOICEPEAK などが作ったそのままの大きさ。0〜200。
    /// 100 より上は音が割れない所までしか上がらない。常駐版ではタスクトレイの「読み上げの音量」で選んだ方が優先
    pub volume: u32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        VoiceConfig {
            enabled: true,
            voicepeak_path: PathBuf::from(r"C:\Program Files\VOICEPEAK\voicepeak.exe"),
            voicevox_url: "http://127.0.0.1:50021".into(),
            voicevox_start: true,
            voicevox_engine: PathBuf::new(),
            max_chars: 140,
            default_intensity: 50,
            tmp_dir: None,
            readings: BTreeMap::new(),
            volume: 100,
        }
    }
}

impl VoiceConfig {
    pub fn tmp_dir(&self) -> PathBuf {
        self.tmp_dir
            .clone()
            .unwrap_or_else(|| paths::local_dir().join("tmp"))
    }
}

pub fn default_config_path() -> PathBuf {
    paths::config_dir().join("config.toml")
}

/// ポータブル版を初めて動かしたときに `data\` に置く設定。
const PORTABLE_CONFIG: &str = include_str!("../installer/portable-config.toml");

/// すでにあれば触らない（エラーになる）。
fn write_first_config(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::io::Write::write_all(
        &mut std::fs::File::create_new(path)?,
        PORTABLE_CONFIG.as_bytes(),
    )
}

/// 設定に書いた相対パスは、設定ファイルのあるフォルダから見る（フォルダごと移しても使えるように）。
fn resolve_paths(c: &mut Config) {
    let dir = c.dir.clone();
    let fix = |p: &mut PathBuf| {
        if !p.as_os_str().is_empty() && p.is_relative() {
            *p = dir.join(&*p);
        }
    };
    [
        &mut c.packs_dir,
        &mut c.assets_dir,
        &mut c.openai.api_key_file,
        &mut c.voice.tmp_dir,
    ]
    .into_iter()
    .flatten()
    .for_each(fix);
    fix(&mut c.stt.whisper_cli);
    fix(&mut c.stt.model);
    fix(&mut c.voice.voicevox_engine);
    let key = c.steam.key_file.trim();
    if !key.is_empty() {
        c.steam.key_file = dir.join(key).to_string_lossy().into_owned();
    }
}

/// 読めなかった理由と行番号。その行の中身は見せない（キーを書いてしまっていることがある）。
fn why(s: &str, e: &toml::de::Error) -> String {
    let bom = s.len() - s.trim_start_matches('\u{feff}').len();
    match e.span().and_then(|r| s.get(..r.start + bom)) {
        Some(before) => format!("{} 行目: {}", before.matches('\n').count() + 1, e.message()),
        None => e.message().to_string(),
    }
}

/// `path` を指定したときはそのファイルが必須。指定なしなら既定の場所にあれば読み、無ければ既定値。
pub fn load(path: Option<&Path>) -> Result<Config, String> {
    let (path, required) = match path {
        Some(p) => (p.to_path_buf(), true),
        None => (default_config_path(), false),
    };
    // 書けない場所なら、既定値のまま動く（診断で知らせる）
    if !required && paths::portable().is_some() && !path.exists() {
        let _ = write_first_config(&path);
    }
    let mut c: Config = match std::fs::read_to_string(&path) {
        // メモ帳などが先頭に付ける BOM は読み飛ばす
        Ok(s) => toml::from_str(s.trim_start_matches('\u{feff}')).map_err(|e| {
            format!(
                "設定ファイル {} を読めません: {}",
                path.display(),
                why(&s, &e)
            )
        })?,
        Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(e) => return Err(format!("設定ファイル {} を開けません: {e}", path.display())),
    };
    c.dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    c.local.seeds = Some(c.dir.join("seeds.toml"));
    resolve_paths(&mut c);
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 書き間違えた行の中身（キーかもしれない）をエラー文に出さない
    #[test]
    fn errors_do_not_show_the_line() {
        let s = "mode = \"duo\"\napi_key = sk-himitsu\n";
        let e = toml::from_str::<Config>(s).unwrap_err();
        let w = why(s, &e);
        assert!(w.starts_with("2 行目: ") && !w.contains("himitsu"), "{w}");
    }

    #[test]
    fn example_file_parses() {
        let c: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(c.backend, "openai");
        assert_eq!(c.voice.voicevox_url, "http://127.0.0.1:50021");
        assert!(c.voice.voicevox_start && c.voice.voicevox_engine.as_os_str().is_empty());
    }

    #[test]
    fn portable_config_is_made_once_and_keeps_defaults() {
        let dir = std::env::temp_dir().join(format!("daa-first-{}", std::process::id()));
        let file = dir.join("data").join("config.toml");
        write_first_config(&file).unwrap();
        let c = load(Some(&file)).unwrap();
        assert_eq!(c.openai.base_url, Config::default().openai.base_url);
        // 利用者が書き換えたものは上書きしない
        std::fs::write(&file, "mode = \"himari\"\n").unwrap();
        assert!(write_first_config(&file).is_err());
        assert_eq!(load(Some(&file)).unwrap().mode, "himari");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_paths_start_at_the_config_file() {
        let mut c: Config = toml::from_str(
            "assets_dir = '素材'\n[openai]\napi_key_file = 'openai_api_key.txt'\n\
             [stt]\nmodel = 'D:\\m.bin'\n[steam]\nkey_file = 'steam.txt'\n",
        )
        .unwrap();
        c.dir = PathBuf::from(r"C:\app\data");
        resolve_paths(&mut c);
        assert_eq!(c.assets_dir.unwrap(), Path::new(r"C:\app\data\素材"));
        assert_eq!(
            c.openai.api_key_file.unwrap(),
            Path::new(r"C:\app\data\openai_api_key.txt")
        );
        assert_eq!(c.stt.model, Path::new(r"D:\m.bin"));
        assert_eq!(c.steam.key_file, r"C:\app\data\steam.txt");
        assert_eq!(c.packs_dir, None);
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let c: Config = toml::from_str("host = \"myserver\"\n[voice]\nenabled = false\n").unwrap();
        assert_eq!(c.host, "myserver");
        assert_eq!(c.mode, "duo");
        assert!(!c.voice.enabled);
        assert_eq!(c.voice.max_chars, 140);
        assert_eq!(c.voice.volume, 100);
        let c: Config = toml::from_str("[voice]\nvolume = 60\n").unwrap();
        assert_eq!(c.voice.volume, 60);
    }

    /// 前の版の設定（素材の場所を直接書いていた）も、そのまま読める（使わない項目は無視）
    #[test]
    fn old_keys_are_ignored() {
        let c: Config = toml::from_str(
            "[avatar]\nold_psd = 'C:\\x.psd'\n\
             [reactions]\nold_dir = 'C:\\a'\n\
             [voice]\nnarrators = { a = \"b\" }\n",
        )
        .unwrap();
        assert!(c.avatar.enabled && c.reactions.enabled && c.voice.enabled);
    }
}
