//! 診断（`desktop-ai-avatar-cli --doctor`）。セットアップのどこまで済んだか・何を直せばよいかを 1 項目ずつ出す。
//! 人が読んでも、セットアップを手伝う AI が読んでも分かる形にする。API キーの中身は出さない。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::backend;
use crate::config::{self, Config};
use crate::http::{self, Url};
use crate::pack::{self, Cast, VoiceSpec};
use crate::protocol::{ClientMsg, ServerMsg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    /// 動くが、見直したほうがよい
    Warn,
    /// 直さないと、その機能が使えない
    Ng,
    /// 使わない設定・今回は調べていない
    Skip,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub level: Level,
    pub item: &'static str,
    pub detail: String,
    /// 直し方（Ok と Skip では空）
    pub fix: String,
}

impl Check {
    fn new(level: Level, item: &'static str, detail: impl Into<String>) -> Self {
        Check {
            level,
            item,
            detail: detail.into(),
            fix: String::new(),
        }
    }

    fn fix(mut self, how: impl Into<String>) -> Self {
        self.fix = how.into();
        self
    }
}

impl std::fmt::Display for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mark = match self.level {
            Level::Ok => "[OK]  ",
            Level::Warn => "[注意]",
            Level::Ng => "[NG]  ",
            Level::Skip => "[--]  ",
        };
        write!(f, "{mark} {}: {}", self.item, self.detail)?;
        if !self.fix.is_empty() {
            write!(f, "\n       → {}", self.fix)?;
        }
        Ok(())
    }
}

/// 全部調べて、分かったものから出す。NG が無ければ true。`ask_ai` なら、AI に実際に 1 回話しかける。
pub fn run(path: Option<&Path>, ask_ai: bool) -> bool {
    let mut count = (0, 0);
    let mut show = |c: Check| {
        match c.level {
            Level::Ng => count.0 += 1,
            Level::Warn => count.1 += 1,
            _ => {}
        }
        // 途中で読むのをやめられても（| head など）落ちない
        let _ = writeln!(std::io::stdout(), "{c}");
    };
    let file = path.map_or_else(config::default_config_path, Path::to_path_buf);
    let mut cfg =
        match config::load(path) {
            Ok(c) => c,
            Err(e) => {
                show(Check::new(Level::Ng, "設定ファイル", e).fix(
                    "書き方を直してから、もう一度診断してください（見本は config.example.toml）",
                ));
                return false;
            }
        };
    if let Some(data) = crate::paths::portable() {
        show(check_portable(data));
    }
    check_config(&file).into_iter().for_each(&mut show);
    let warnings = pack::init(&mut cfg);
    let cast = pack::cast();
    check_cast(cast, &cfg, &warnings)
        .into_iter()
        .for_each(&mut show);
    show(check_key(&cfg));
    if ask_ai {
        eprintln!("（AI に話しかけています…）");
        show(check_ai(&cfg));
    } else {
        show(Check::new(
            Level::Skip,
            "AI の返事",
            "調べていません（--no-ai）",
        ));
    }
    check_voice(&cfg, cast).into_iter().for_each(&mut show);
    check_stt(&cfg).into_iter().for_each(&mut show);
    check_options(&cfg).into_iter().for_each(&mut show);
    let _ = writeln!(
        std::io::stdout(),
        "\n結果: {}（NG {} 件、注意 {} 件）",
        if count.0 == 0 {
            "使えます"
        } else {
            "直すところがあります"
        },
        count.0,
        count.1
    );
    count.0 == 0
}

/// ポータブル版の置き場所（設定や覚えたことを書けるか）
fn check_portable(data: &Path) -> Check {
    let probe = data.join(format!("write-test-{}.tmp", std::process::id()));
    let r = std::fs::create_dir_all(data).and_then(|()| std::fs::write(&probe, b""));
    let _ = std::fs::remove_file(&probe);
    match r {
        Ok(()) => Check::new(
            Level::Ok,
            "置き場所",
            format!("ポータブル版。設定も記録も {} に置きます", data.display()),
        ),
        Err(e) => Check::new(
            Level::Ng,
            "置き場所",
            format!("{} に書けません: {e}", data.display()),
        )
        .fix("アプリのフォルダごと、書き込める場所（書類の中など。Program Files 以外）に移してください"),
    }
}

// ── 設定ファイル ──

/// 好きな名前を書ける表（中の項目は調べない）
const FREE_TABLES: [&str; 5] = [
    "avatar.sizes",
    "voice.readings",
    "proactive.games",
    "notify.apps",
    "steam.names",
];

/// 設定例に出てくる項目（コメントにしてある項目も）。表の名前 → 項目
fn known_keys(example: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut v: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut table = String::new();
    for line in example.lines() {
        let l = line.trim_start_matches('#').trim();
        if let Some(t) = l.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            table = t.to_string();
            v.entry(table.clone()).or_default();
        } else if let Some((k, _)) = l.split_once('=') {
            let k = k.trim();
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                v.entry(table.clone()).or_default().insert(k.to_string());
            }
        }
    }
    v
}

/// 設定例に無い項目（書き間違いは、黙って無視されるので）
fn unknown_keys(text: &str) -> Vec<String> {
    fn walk(
        t: &toml::Table,
        at: &str,
        known: &BTreeMap<String, BTreeSet<String>>,
        out: &mut Vec<String>,
    ) {
        for (k, v) in t {
            let path = if at.is_empty() {
                k.clone()
            } else {
                format!("{at}.{k}")
            };
            match v {
                toml::Value::Table(_) if FREE_TABLES.contains(&path.as_str()) => {}
                toml::Value::Table(sub) if known.contains_key(&path) => {
                    walk(sub, &path, known, out);
                }
                _ if known.get(at).is_some_and(|s| s.contains(k)) => {}
                _ => out.push(path),
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(t) = text.trim_start_matches('\u{feff}').parse::<toml::Table>() {
        let known = known_keys(include_str!("../config.example.toml"));
        walk(&t, "", &known, &mut out);
    }
    out
}

fn check_config(file: &Path) -> Vec<Check> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return vec![
            Check::new(
                Level::Warn,
                "設定ファイル",
                format!("{} がありません（既定値で調べます）", file.display()),
            )
            .fix("config.example.toml を見本に作ってください"),
        ];
    };
    let mut v = vec![Check::new(
        Level::Ok,
        "設定ファイル",
        file.display().to_string(),
    )];
    let unknown = unknown_keys(&text);
    if unknown.iter().any(|k| k.ends_with("api_key")) {
        v.push(
            Check::new(
                Level::Ng,
                "設定ファイル",
                "API キーが直接書かれているようです（この項目は使われません）",
            )
            .fix("キーの行を消し、キーだけを書いたファイルの場所を [openai] api_key_file に書いてください"),
        );
    } else if !unknown.is_empty() {
        v.push(
            Check::new(
                Level::Warn,
                "設定ファイル",
                format!(
                    "知らない項目があります（無視されます）: {}",
                    unknown.join("、")
                ),
            )
            .fix("名前と、入っている [表] を config.example.toml と見比べてください"),
        );
    }
    v
}

// ── キャラクター ──

fn check_cast(cast: &Cast, cfg: &Config, warnings: &[String]) -> Vec<Check> {
    let mut v = Vec::new();
    if cast.packs.is_empty() {
        v.push(
            Check::new(Level::Ng, "キャラクター", "パックが 1 つもありません")
                .fix("packs フォルダを、実行ファイルの隣か設定ファイルの隣に置いてください"),
        );
    } else {
        let names: Vec<String> = cast
            .packs
            .iter()
            .map(|p| format!("{}（{}）", p.full_name, p.id))
            .collect();
        v.push(Check::new(
            Level::Ok,
            "キャラクター",
            format!("{}。モード: {}", names.join("、"), cfg.mode),
        ));
    }
    if cfg.mode != pack::ENSEMBLE && !cast.packs.is_empty() && cast.get(&cfg.mode).is_none() {
        v.push(
            Check::new(
                Level::Warn,
                "キャラクター",
                format!(
                    "mode の「{}」というキャラはいません（全員で話します）",
                    cfg.mode
                ),
            )
            .fix("mode は duo（全員）か、キャラの id で書きます"),
        );
    }
    for id in cfg.avatar.sizes.keys().filter(|id| cast.get(id).is_none()) {
        v.push(
            Check::new(
                Level::Warn,
                "立ち絵",
                format!("[avatar.sizes] の「{id}」というキャラはいません（無視されます）"),
            )
            .fix("キャラの id（packs のフォルダ名）で書きます"),
        );
    }
    for w in warnings {
        v.push(
            Check::new(Level::Warn, "キャラクター", w.clone())
                .fix("書き方は packs\\README.md にあります"),
        );
    }
    // いまのモードで出すキャラだけ調べる
    for p in cast.members(&cfg.mode) {
        if let Some(psd) = p.psd.as_ref().filter(|_| cfg.avatar.enabled) {
            v.push(match crate::avatar::missing_parts(psd, &p.face) {
                _ if !psd.exists() => Check::new(
                    Level::Ng,
                    "立ち絵",
                    format!("{}: {} がありません", p.name, psd.display()),
                )
                .fix("docs\\characters.md の配布元から取得して、この場所に置いてください（フォルダは設定の assets_dir で変えられます）"),
                Ok(m) if m.is_empty() => {
                    Check::new(Level::Ok, "立ち絵", format!("{}: {}", p.name, psd.display()))
                }
                Ok(m) => Check::new(
                    Level::Warn,
                    "立ち絵",
                    format!("{}: 表情に使うレイヤーがありません: {}", p.name, m.join("、")),
                )
                .fix("別の版の立ち絵かもしれません。レイヤー名は desktop-ai-avatar-rig --layers <PSD> で見られます"),
                Err(e) => Check::new(Level::Ng, "立ち絵", format!("{}: {e}", p.name))
                    .fix("ファイルが壊れていないか、パックに合う立ち絵かを確かめてください"),
            });
        }
        // 人格の中身は書かない（長さだけ）
        v.push(match p.persona.as_ref().map(|t| t.chars().count()) {
            None => Check::new(
                Level::Skip,
                "人格",
                format!(
                    "{}: 書いていません（どのキャラにも使う汎用の話し方）",
                    p.name
                ),
            ),
            Some(n) if n > PERSONA_LONG => Check::new(
                Level::Warn,
                "人格",
                format!(
                    "{}: {n} 字。長いと、返事が遅くなり、決まりが効きにくくなります",
                    p.name
                ),
            )
            .fix("1000 字くらいまでに縮めてください"),
            Some(n) => Check::new(Level::Ok, "人格", format!("{}: {n} 字", p.name)),
        });
    }
    if let Some(c) = &cast.common {
        v.push(Check::new(
            Level::Ok,
            "人格",
            format!("全員に共通の設定: {} 字", c.chars().count()),
        ));
    }
    v
}

const PERSONA_LONG: usize = 3000;

// ── AI ──

fn check_key(cfg: &Config) -> Check {
    if cfg.backend != "openai" {
        return Check::new(Level::Skip, "API キー", "使いません（gateway）");
    }
    match crate::backend::openai::has_key(&cfg.openai) {
        Ok(true) => Check::new(Level::Ok, "API キー", "読めました"),
        Ok(false) => {
            let cloud = Url::parse(&cfg.openai.base_url).is_ok_and(|u| u.secure);
            let c = Check::new(
                if cloud { Level::Warn } else { Level::Skip },
                "API キー",
                "ありません",
            );
            if cloud {
                c.fix("docs\\connect-ai.md の「API キーの保存」の手順で、利用者がファイルに書いてください")
            } else {
                c
            }
        }
        Err(e) => Check::new(Level::Ng, "API キー", e)
            .fix("[openai] api_key_file の場所に、キーだけを 1 行書いたファイルを置いてください"),
    }
}

/// AI の API の失敗から、見るところを選ぶ
fn ai_hint(e: &str) -> &'static str {
    let has = |s: &str| e.contains(&format!("AI の API が {s}"));
    if has("400") {
        "json_mode = false にし、temperature の行を消してみてください。モデル名が要る相手なら model も"
    } else if has("401") || has("403") {
        "API キーと、そのキーを作った組織・プロジェクトを確かめてください"
    } else if has("404") {
        "base_url（多くは /v1 で終わる）と model の名前を確かめてください"
    } else if has("429") {
        "クレジットの残り・支出の上限・回数の制限を確かめてください"
    } else if has("3") || e.contains("JSON ではありません") {
        "AI の API ではない相手が返事をしています。base_url（多くは /v1 で終わる）を確かめてください"
    } else if has("5") {
        "相手の AI の側の失敗です。モデルが読み込めているか、相手の表示を確かめてください"
    } else if e.contains("gave_up") {
        "返事の形が崩れています。[openai] max_tokens を増やすか、json_mode を変えるか、別のモデルにしてください"
    } else {
        "AI（llama-server・Ollama など）を起動しているか、base_url が合っているかを確かめてください"
    }
}

/// 実際に 1 回話しかける（何も覚えさせない）。
fn check_ai(cfg: &Config) -> Check {
    let mut cfg = cfg.clone();
    cfg.local.enabled = false;
    let target = backend::targets(&cfg).join("、");
    let model = match cfg.openai.model.as_str() {
        "" => "モデルは相手の既定",
        m => m,
    };
    let at = if cfg.backend == "openai" {
        format!("{target}（{model}）")
    } else {
        target
    };
    match ask_once(&cfg) {
        Ok((turns, secs)) => Check::new(
            Level::Ok,
            "AI の返事",
            format!("{at}、{secs:.1} 秒\n       {}", turns.join("\n       ")),
        ),
        Err(e) => {
            let hint = ai_hint(&e);
            Check::new(Level::Ng, "AI の返事", format!("{at}: {e}")).fix(hint)
        }
    }
}

fn ask_once(cfg: &Config) -> Result<(Vec<String>, f32), String> {
    let started = Instant::now();
    let limit = Duration::from_secs(cfg.answer_timeout_secs.clamp(10, 300));
    let mut link = backend::open(cfg, 0, &cfg.mode)?;
    link.send(&ClientMsg::Chat {
        id: "doctor",
        conversation_id: "doctor",
        text: "はじめまして。短くあいさつしてください。",
        mode: &cfg.mode,
        first: true,
        deep: false,
    })?;
    let mut turns = Vec::new();
    while started.elapsed() < limit {
        match link.recv_timeout(Duration::from_secs(1)) {
            Some(backend::Event::Msg(ServerMsg::Turn { speaker, text, .. })) => {
                let name = pack::cast().name(&speaker).to_string();
                turns.push(format!("{name}: {text}"));
            }
            Some(backend::Event::Msg(ServerMsg::Done { .. })) => {
                return Ok((turns, started.elapsed().as_secs_f32()));
            }
            Some(backend::Event::Msg(ServerMsg::Error { code, message, .. })) => {
                return Err(match message {
                    Some(m) if code == "backend_error" => m,
                    Some(m) => format!("{code}: {m}"),
                    None => code,
                });
            }
            Some(backend::Event::Closed) => return Err("接続が切れました".into()),
            _ => {}
        }
    }
    Err(format!("{} 秒待っても返事がありません", limit.as_secs()))
}

// ── 声・聞き取り ──

/// VOICEVOX の話者一覧から、スタイル ID → 「名前（スタイル）」
fn style_names(v: &serde_json::Value) -> BTreeMap<u64, String> {
    let mut m = BTreeMap::new();
    for s in v.as_array().into_iter().flatten() {
        for st in s["styles"].as_array().into_iter().flatten() {
            if let Some(id) = st["id"].as_u64() {
                let (n, t) = (s["name"].as_str(), st["name"].as_str());
                m.insert(id, format!("{}（{}）", n.unwrap_or("?"), t.unwrap_or("?")));
            }
        }
    }
    m
}

fn voicevox_styles(base: &str) -> Result<BTreeMap<u64, String>, String> {
    let u = Url::parse(base)?;
    if !u.is_loopback() {
        return Err("voice.voicevox_url はこの PC の中（127.0.0.1）だけを指せます".into());
    }
    let (status, body) = http::request("GET", &u.join("speakers"), &[], &[], 3000)?;
    if status != 200 {
        return Err(format!("状態 {status} が返りました"));
    }
    serde_json::from_slice(&body)
        .map(|v| style_names(&v))
        .map_err(|_| "VOICEVOX の返事ではありません".into())
}

fn check_voice(cfg: &Config, cast: &Cast) -> Vec<Check> {
    if !cfg.voice.enabled {
        return vec![Check::new(Level::Skip, "声", "使わない設定です")];
    }
    let mut styles = None;
    let mut v = Vec::new();
    for p in cast.members(&cfg.mode) {
        v.push(match &p.voice {
            None => Check::new(Level::Skip, "声", format!("{}: パックに声がありません", p.name)),
            Some(VoiceSpec::Voicepeak { narrator, .. }) if cfg.voice.voicepeak_path.exists() => {
                Check::new(Level::Ok, "声", format!("{}: VOICEPEAK（{narrator}）", p.name))
            }
            Some(VoiceSpec::Voicepeak { .. }) => Check::new(
                Level::Ng,
                "声",
                format!(
                    "{}: VOICEPEAK が {} にありません",
                    p.name,
                    cfg.voice.voicepeak_path.display()
                ),
            )
            .fix("[voice] voicepeak_path を直してください"),
            Some(VoiceSpec::Voicevox {
                speaker, styles: s, ..
            }) => {
                let known = styles.get_or_insert_with(|| {
                    voicevox_styles(&cfg.voice.voicevox_url).or_else(|e| {
                        if !cfg.voice.voicevox_start {
                            return Err(e);
                        }
                        eprintln!("（VOICEVOX の音声エンジンを起動しています…）");
                        crate::voicevox::ensure(&cfg.voice)?;
                        voicevox_styles(&cfg.voice.voicevox_url)
                    })
                });
                let mut ids = std::iter::once(speaker).chain(s.values()).map(|i| u64::from(*i));
                match known {
                    Err(e) => Check::new(
                        Level::Ng,
                        "声",
                        format!("{}: VOICEVOX（{}）を使えません: {e}", p.name, cfg.voice.voicevox_url),
                    )
                    .fix("VOICEVOX を入れて（https://voicevox.hiroshiba.jp/）、一度だけ起動してください（音声エンジンの用意のため。そのあとは閉じてかまいません）"),
                    Ok(known) => match ids.find(|i| !known.contains_key(i)) {
                        Some(i) => Check::new(
                            Level::Ng,
                            "声",
                            format!("{}: VOICEVOX にスタイル ID {i} がありません", p.name),
                        )
                        .fix("VOICEVOX を新しくするか、pack.toml の [voice] の ID を直してください"),
                        None => Check::new(
                            Level::Ok,
                            "声",
                            format!("{}: VOICEVOX {}", p.name, known[&u64::from(*speaker)]),
                        ),
                    },
                }
            }
        });
    }
    v
}

fn check_stt(cfg: &Config) -> Vec<Check> {
    if !cfg.stt.enabled {
        return vec![Check::new(Level::Skip, "聞き取り", "使わない設定です")];
    }
    let mut v = vec![match crate::stt::check(&cfg.stt) {
        Ok(()) => Check::new(Level::Ok, "聞き取り", "whisper とモデルがあります"),
        Err(e) => Check::new(
            Level::Warn,
            "聞き取り",
            format!("{e}（文字での会話はできます）"),
        )
        .fix(if crate::paths::portable().is_some() {
            "アプリのフォルダの tools\\whisper.ps1 で用意できます。使わないなら [stt] enabled = false"
        } else {
            "setup.ps1 -Stt か、インストーラーの「聞き取り」で用意できます。使わないなら [stt] enabled = false"
        }),
    }];
    let mics = crate::mic::list_devices();
    let wanted = cfg.stt.device.as_deref().filter(|d| !d.trim().is_empty());
    v.push(match wanted {
        _ if mics.is_empty() => {
            Check::new(Level::Warn, "マイク", "つながっていません").fix("マイクをつないでください")
        }
        Some(d) if crate::mic::find_device(&mics, d).is_none() => Check::new(
            Level::Warn,
            "マイク",
            format!("設定の「{d}」が見つかりません"),
        )
        .fix("desktop-ai-avatar-cli --list-mics の名前を [stt] device に書いてください"),
        Some(d) => Check::new(Level::Ok, "マイク", d),
        None => Check::new(Level::Ok, "マイク", "Windows の既定のマイク"),
    });
    v
}

// ── 任意の機能 ──

fn check_options(cfg: &Config) -> Vec<Check> {
    let mut v = Vec::new();
    let mut off = Vec::new();
    // タスクトレイで選んでいれば、そちらが優先
    if !crate::state::load().notify.unwrap_or(cfg.notify.enabled) {
        off.push("通知の読み上げ（タスクトレイの「自分から話す」から入れられます）");
    } else {
        v.push(match crate::notify::wpn::list_apps() {
            Ok(_) => Check::new(Level::Ok, "通知の読み上げ", "Windows の通知を読めます"),
            Err(e) => Check::new(Level::Ng, "通知の読み上げ", e).fix(
                "使わないなら、タスクトレイの「自分から話す」→「通知を読み上げる」を外してください",
            ),
        });
    }
    if !cfg.steam.enabled {
        off.push("Steam");
    } else {
        let ready = cfg
            .steam
            .read_key()
            .and_then(|_| crate::steam::my_steam_id(&cfg.steam));
        v.push(match ready {
            Ok(_) => Check::new(Level::Ok, "Steam", "キーと SteamID を読めました"),
            Err(e) => Check::new(Level::Ng, "Steam", e)
                .fix("config.example.toml の [steam] の説明を見てください"),
        });
    }
    if !cfg.location.windows && crate::location::configured(&cfg.location).is_none() {
        off.push("天気の話題");
    }
    if cfg.backend == "openai" && cfg.local.news_feeds.is_empty() {
        off.push("ニュースの話題");
    }
    if !off.is_empty() {
        v.push(Check::new(
            Level::Skip,
            "任意の機能",
            format!("使わない設定: {}", off.join("、")),
        ));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::tests::test_cast;

    #[test]
    fn misspelled_keys_are_found() {
        // 設定例そのものに、知らない項目は無い
        assert!(unknown_keys(include_str!("../config.example.toml")).is_empty());
        let u = unknown_keys(
            "mode = \"duo\"\nassets_dir = 'C:\\a'\nbase_url = \"x\"\n[openai]\nbase_url = \"x\"\napi_key = \"sk\"\n\
             temperature = 1\n[openapi]\nmodel = \"x\"\n[voice.readings]\n\"NAS\" = \"ナス\"\n[avatar.walk]\nenable = true\n",
        );
        assert_eq!(
            u,
            [
                "avatar.walk.enable",
                "base_url",
                "openai.api_key",
                "openapi"
            ]
        );
    }

    #[test]
    fn hints_follow_the_error() {
        assert!(ai_hint("AI の API が 401 を返しました: bad").contains("API キー"));
        assert!(ai_hint("AI の API が 400 を返しました: ").contains("json_mode"));
        assert!(ai_hint("AI の API が 503 を返しました: ").contains("相手の AI"));
        assert!(ai_hint("つながりません").contains("起動しているか"));
    }

    #[cfg(windows)]
    #[test]
    fn voicevox_styles_are_checked() {
        let body = r#"[{"name":"クロ","styles":[{"name":"ノーマル","id":3}]}]"#;
        let (port, _) =
            crate::http::fake::serve(vec![(200, "application/json", body.as_bytes().to_vec())]);
        let mut cfg = Config::default();
        cfg.voice.voicevox_url = format!("http://127.0.0.1:{port}");
        let mut cast = test_cast();
        let voice = |id| {
            Some(VoiceSpec::Voicevox {
                speaker: id,
                styles: BTreeMap::new(),
                speed: None,
            })
        };
        (cast.packs[0].voice, cast.packs[1].voice) = (voice(3), voice(99));
        let v = check_voice(&cfg, &cast);
        assert_eq!((v[0].level, v[1].level), (Level::Ok, Level::Ng));
        assert!(v[0].detail.contains("クロ（ノーマル）") && v[1].detail.contains("99"));
        cfg.voice.voicevox_url = "http://192.0.2.1:50021".into();
        assert_eq!(check_voice(&cfg, &cast)[0].level, Level::Ng);
    }

    #[test]
    fn missing_art_is_reported_with_its_place() {
        let mut cast = test_cast();
        cast.packs[0].psd = Some("C:\\no\\such.psd".into());
        cast.packs[0].persona = Some("あ".repeat(PERSONA_LONG + 1));
        cast.packs[1].psd = None;
        let v = check_cast(&cast, &Config::default(), &[]);
        let art = v.iter().find(|c| c.item == "立ち絵").unwrap();
        assert!(art.level == Level::Ng && art.detail.contains("such.psd"));
        assert!(v.iter().any(|c| c.item == "人格" && c.level == Level::Warn));
        // 1 人だけのモードなら、使わないキャラは調べない。知らないモードは知らせる
        let mut cfg = Config {
            mode: "shiro".into(),
            ..Config::default()
        };
        let v = check_cast(&cast, &cfg, &[]);
        assert!(
            v.iter()
                .all(|c| c.level != Level::Ng && c.level != Level::Warn)
        );
        cfg.mode = "siro".into();
        let v = check_cast(&cast, &cfg, &[]);
        assert!(v.iter().any(|c| c.detail.contains("「siro」")));
    }
}
