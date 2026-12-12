//! 設定の画面（gui/setup.rs）から `config.toml` を書き換える。
//!
//! 変える項目の行だけを書き換えて、利用者のコメントやほかの項目はそのまま残す。
//! 書く前に読み直して、頼んだ所だけが変わったことを確かめる（確かめられない書き方のファイルには書かない）。

use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::config::Config;
use crate::http::Url;
use crate::state::State;

/// 1 項目の変更。`table` は "" なら最上位、`value` が None なら項目を消す（既定に戻す）。
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub table: &'static str,
    pub key: &'static str,
    pub value: Option<Value>,
}

impl Change {
    pub fn set(table: &'static str, key: &'static str, value: impl Into<Value>) -> Self {
        Change {
            table,
            key,
            value: Some(value.into()),
        }
    }

    pub fn remove(table: &'static str, key: &'static str) -> Self {
        Change {
            table,
            key,
            value: None,
        }
    }
}

/// 変更を入れた中身を作る。
pub fn apply(text: &str, changes: &[Change]) -> Result<String, String> {
    let cannot = || {
        "設定ファイルの書き方が特別なので、画面からは書き換えられません。config.toml をメモ帳で直してください"
            .to_string()
    };
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(t) => ("\u{feff}", t),
        None => ("", text),
    };
    let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut want: Table = toml::from_str(body).map_err(|_| cannot())?;
    let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
    for c in changes {
        edit(&mut lines, c);
        let t = if c.table.is_empty() {
            &mut want
        } else {
            want.entry(c.table)
                .or_insert_with(|| Value::Table(Table::new()))
                .as_table_mut()
                .ok_or_else(cannot)?
        };
        match &c.value {
            Some(v) => t.insert(c.key.into(), v.clone()),
            None => t.remove(c.key),
        };
    }
    let mut out = lines.join(nl);
    out.push_str(nl);
    let got: Table = toml::from_str(&out).map_err(|_| cannot())?;
    if without_empty(got) != without_empty(want) {
        return Err(cannot());
    }
    Ok(format!("{bom}{out}"))
}

/// 空の表は、書いてあっても無くても同じとみなす。
fn without_empty(mut t: Table) -> Table {
    t.retain(|_, v| v.as_table().is_none_or(|t| !t.is_empty()));
    t
}

/// `[table]` の見出しなら、その名前（`[[…]]` は名前を付けずに Some("[")）
fn header(line: &str) -> Option<&str> {
    let l = line.trim_start().strip_prefix('[')?;
    if l.starts_with('[') {
        return Some("[");
    }
    Some(l.split(']').next()?.trim())
}

fn is_key(line: &str, key: &str) -> bool {
    line.trim_start()
        .strip_prefix(key)
        .is_some_and(|r| r.trim_start().starts_with('='))
}

/// 1 行で読める項目の、後ろのコメント（`#` から）
fn comment(line: &str) -> Option<&str> {
    line.match_indices('#')
        .find(|(i, _)| toml::from_str::<Table>(&line[..*i]).is_ok_and(|t| !t.is_empty()))
        .map(|(i, _)| &line[i..])
}

fn edit(lines: &mut Vec<String>, c: &Change) {
    let start = if c.table.is_empty() {
        Some(0)
    } else {
        lines
            .iter()
            .position(|l| header(l) == Some(c.table))
            .map(|i| i + 1)
    };
    let new = c.value.as_ref().map(|v| format!("{} = {v}", c.key));
    let Some(start) = start else {
        if let Some(new) = new {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.extend([format!("[{}]", c.table), new]);
        }
        return;
    };
    let end = lines[start..]
        .iter()
        .position(|l| header(l).is_some())
        .map_or(lines.len(), |i| start + i);
    let at = (start..end).find(|i| is_key(&lines[*i], c.key));
    match (at, new) {
        (Some(i), Some(new)) => {
            lines[i] = match comment(&lines[i]) {
                Some(t) => format!("{new}   {t}"),
                None => new,
            }
        }
        (Some(i), None) => {
            lines.remove(i);
        }
        (None, None) => {}
        (None, Some(new)) => {
            // その表の、最後の項目のすぐ下に足す。項目が無ければ見出しの下（最上位なら、次の見出しに付いたコメントの上）
            let last = (start..end).rev().find(|i| {
                let l = lines[*i].trim_start();
                !l.is_empty() && !l.starts_with('#')
            });
            let i = match last {
                Some(i) => i + 1,
                None if c.table.is_empty() => {
                    let mut i = end;
                    while i > 0 && lines[i - 1].trim_start().starts_with('#') {
                        i -= 1;
                    }
                    i
                }
                None => start,
            };
            lines.insert(i, new);
        }
    }
}

/// 途中で止まっても半分だけ書かれたファイルが残らないように、別名で書いてから入れ替える。
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{} に書けません: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(e)
    })
}

// ── 画面に出す値 ──

/// AI のつなぎ先の候補（docs/connect-ai.md と合わせる）
pub struct Preset {
    pub label: &'static str,
    pub url: &'static str,
    pub model: &'static str,
    pub json_mode: bool,
    /// このつなぎ先の API キーの先頭の文字。キーを入れたときに、つなぎ先を選ぶのに使う
    pub key_heads: &'static [&'static str],
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        label: "この PC の llama-server（llama.cpp）",
        url: "http://127.0.0.1:8080/v1",
        model: "",
        json_mode: true,
        key_heads: &[],
    },
    Preset {
        label: "この PC の Ollama",
        url: "http://127.0.0.1:11434/v1",
        model: "",
        json_mode: true,
        key_heads: &[],
    },
    Preset {
        label: "Claude（Anthropic の API）",
        url: "https://api.anthropic.com/v1",
        model: "claude-haiku-5-5",
        json_mode: false,
        key_heads: &["sk-ant-"],
    },
    Preset {
        label: "Gemini（Google の API）",
        url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-3.5-flash-lite",
        json_mode: true,
        key_heads: &["AIza", "AQ."],
    },
];

/// API キーの形から、そのキーを作ったつなぎ先を見分ける。分からなければ None。
pub fn preset_for_key(key: &str) -> Option<&'static Preset> {
    PRESETS
        .iter()
        .find(|p| p.key_heads.iter().any(|h| key.starts_with(h)))
}

/// 画面で入れた API キーを書くファイル（設定ファイルの隣）
const KEY_FILE: &str = "openai_api_key.txt";

/// 画面に出す値。キーは入れ直すときだけ入る（保存してあるものは画面に出さない）。
/// 表示に混ざらないよう、Debug は付けない。
#[derive(Clone, PartialEq)]
pub struct Form {
    pub ai_url: String,
    pub ai_model: String,
    pub ai_json: bool,
    pub ai_key: String,
    pub assets: String,
    pub mode: String,
    pub voice: bool,
    pub stt: bool,
    pub hotkey: String,
    pub auto_send: bool,
    pub notify: bool,
    pub notices: bool,
    pub steam: bool,
    pub steam_key: String,
    pub region: String,
    pub feeds: Vec<String>,
}

/// 保存すること。
pub struct Plan {
    pub changes: Vec<Change>,
    /// 書くキーのファイル（場所, 中身）
    pub keys: Vec<(PathBuf, String)>,
}

impl Form {
    pub fn new(cfg: &Config, state: &State) -> Form {
        Form {
            ai_url: cfg.openai.base_url.clone(),
            ai_model: cfg.openai.model.clone(),
            ai_json: cfg.openai.json_mode,
            ai_key: String::new(),
            assets: cfg
                .assets_dir
                .clone()
                .unwrap_or_else(crate::paths::assets_dir)
                .to_string_lossy()
                .into_owned(),
            mode: cfg.mode.clone(),
            voice: cfg.voice.enabled,
            stt: cfg.stt.enabled,
            hotkey: cfg.stt.hotkey.clone(),
            auto_send: cfg.stt.auto_send,
            notify: state.notify.unwrap_or(cfg.notify.enabled),
            notices: cfg.react.enabled && cfg.react.notices,
            steam: cfg.steam.enabled && state.steam.unwrap_or(true),
            steam_key: String::new(),
            // 「大阪府」と書いてあっても、一覧の「大阪」にそろえる
            region: (cfg.location.region.as_deref())
                .and_then(crate::location::prefecture)
                .map(crate::location::nearest_prefecture)
                .unwrap_or_default()
                .to_string(),
            feeds: cfg.local.news_feeds.clone(),
        }
    }

    /// 入れたキーを、いまのつなぎ先へ送ってはいけない理由（無ければ None）
    pub fn key_trouble(&self) -> Option<String> {
        if !one_word(&self.ai_key) {
            return Some("API キーに空白や日本語が混ざっています".into());
        }
        // ほかの事業者のキーを送らない。自分で立てた中継サーバーなどは止めない
        let owner = preset_for_key(&self.ai_key)?;
        let to = PRESETS
            .iter()
            .find(|p| !p.key_heads.is_empty() && same_server(p.url, &self.ai_url))?;
        (owner.url != to.url).then(|| {
            format!(
                "これは{}のキーです。つなぎ先に合うキーを入れてください",
                owner.label
            )
        })
    }

    /// 画面のつなぎ先で話すための設定（保存する前に試すとき用）。
    pub fn trial(&self, cfg: &Config) -> Config {
        let mut c = cfg.clone();
        c.backend = "openai".into();
        if !same_server(&cfg.openai.base_url, &self.ai_url) {
            c.openai.api_key_file = None;
        }
        c.openai.base_url = self.ai_url.clone();
        c.openai.model = self.ai_model.clone();
        c.openai.json_mode = self.ai_json;
        c.openai.typed_key = crate::backend::openai::TypedKey(self.ai_key.clone());
        c
    }

    /// 開いたときの値（`old`）から変わった所だけを、設定ファイルの変更にする。
    pub fn plan(&self, old: &Form, cfg: &Config) -> Result<Plan, String> {
        let mut changes = Vec::new();
        let mut keys = Vec::new();
        let ai_changed = (&self.ai_url, &self.ai_model, self.ai_json)
            != (&old.ai_url, &old.ai_model, old.ai_json)
            || !self.ai_key.is_empty();
        if ai_changed {
            let url = Url::parse(&self.ai_url).map_err(|e| format!("AI の URL: {e}"))?;
            if cfg.backend != "openai" {
                changes.push(Change::set("", "backend", "openai"));
            }
            if self.ai_url != old.ai_url {
                changes.push(Change::set("openai", "base_url", self.ai_url.as_str()));
            }
            if self.ai_model != old.ai_model {
                changes.push(Change::set("openai", "model", self.ai_model.as_str()));
            }
            if self.ai_json != old.ai_json {
                changes.push(Change::set("openai", "json_mode", self.ai_json));
            }
            if !self.ai_key.is_empty() {
                if let Some(e) = self.key_trouble() {
                    return Err(e);
                }
                if !url.secure && !url.is_loopback() {
                    return Err(
                        "API キーを使うつなぎ先は https:// で始まる URL にしてください".into(),
                    );
                }
                keys.push((cfg.dir.join(KEY_FILE), self.ai_key.clone()));
                changes.push(Change::set("openai", "api_key_file", KEY_FILE));
            } else if cfg.openai.api_key_file.is_some() && !same_server(&old.ai_url, &self.ai_url) {
                // 前のつなぎ先のキーを、別の相手へ送らない
                changes.push(Change::remove("openai", "api_key_file"));
            }
        }
        if self.assets != old.assets {
            let p = Path::new(&self.assets);
            if !p.is_absolute() {
                return Err("立ち絵のフォルダは「参照…」で選んでください".into());
            }
            // 設定のフォルダの中なら相対パスで書く（ポータブル版をフォルダごと移しても使える）
            let p = p.strip_prefix(&cfg.dir).unwrap_or(p);
            changes.push(Change::set("", "assets_dir", p.to_string_lossy().as_ref()));
        }
        if self.mode != old.mode {
            changes.push(Change::set("", "mode", self.mode.as_str()));
        }
        if self.voice != old.voice {
            changes.push(Change::set("voice", "enabled", self.voice));
        }
        if self.stt != old.stt {
            changes.push(Change::set("stt", "enabled", self.stt));
        }
        if self.hotkey != old.hotkey {
            crate::hotkey::parse(&self.hotkey)?;
            changes.push(Change::set("stt", "hotkey", self.hotkey.as_str()));
        }
        if self.auto_send != old.auto_send {
            changes.push(Change::set("stt", "auto_send", self.auto_send));
        }
        if self.notices != old.notices {
            changes.push(Change::set("react", "notices", self.notices));
            if self.notices && !cfg.react.enabled {
                changes.push(Change::set("react", "enabled", true));
            }
        }
        if !self.steam_key.is_empty() {
            if !crate::steam::is_key(&self.steam_key) {
                return Err("Steam の Web API キーは、0〜9 と A〜F の 32 文字です".into());
            }
            keys.push((cfg.steam.key_path(), self.steam_key.clone()));
        } else if self.steam && !old.steam && cfg.steam.read_key().is_err() {
            return Err("Steam のフレンドを知らせるには、Web API キーを入れてください".into());
        }
        if self.steam != old.steam && self.steam != cfg.steam.enabled {
            changes.push(Change::set("steam", "enabled", self.steam));
        }
        if self.region != old.region {
            changes.push(if self.region.is_empty() {
                Change::remove("location", "region")
            } else {
                Change::set("location", "region", self.region.as_str())
            });
        }
        if self.feeds != old.feeds {
            for f in &self.feeds {
                Url::parse(f).map_err(|e| format!("ニュースの RSS「{f}」: {e}"))?;
            }
            changes.push(Change::set("local", "news_feeds", self.feeds.clone()));
        }
        Ok(Plan { changes, keys })
    }
}

/// 空白や日本語が混ざっていないか
pub fn one_word(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_graphic())
}

/// 同じサーバーか（違うなら、保存してあるキーを送らない）
pub fn same_server(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Ok(a), Ok(b)) => {
            a.secure == b.secure && a.port == b.port && a.host.eq_ignore_ascii_case(&b.host)
        }
        _ => false,
    }
}

/// 設定ファイルとキーのファイルに書く。
pub fn save(file: &Path, plan: &Plan) -> Result<(), String> {
    if !plan.changes.is_empty() {
        let old = match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{} を読めません: {e}", file.display())),
        };
        let new = apply(&old, &plan.changes)?;
        toml::from_str::<Config>(new.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("この値では保存できません: {}", e.message()))?;
        // キーを先に書く（設定だけ変わって、キーが無い状態を残さない）
        write_keys(plan)?;
        write(file, &new)
    } else {
        write_keys(plan)
    }
}

fn write_keys(plan: &Plan) -> Result<(), String> {
    plan.keys
        .iter()
        .try_for_each(|(p, k)| write(p, &format!("{k}\n")))
}

/// まだ何も用意していないようなら true（初めて起動したときに、設定の画面を開く）。
pub fn looks_new(cfg: &Config) -> bool {
    let d = crate::backend::openai::OpenAiConfig::default();
    let ai = cfg.backend == "openai"
        && cfg.openai.base_url == d.base_url
        && cfg.openai.model.is_empty()
        && cfg.openai.api_key_file.is_none();
    let art = crate::pack::cast()
        .packs
        .iter()
        .filter_map(|p| p.psd.as_ref())
        .all(|p| !p.exists());
    ai || (cfg.avatar.enabled && art)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTABLE: &str = include_str!("../installer/portable-config.toml");

    #[test]
    fn only_the_asked_lines_change() {
        let out = apply(
            PORTABLE,
            &[
                Change::set("openai", "base_url", "https://api.example.com/v1"),
                Change::set("openai", "json_mode", false),
                Change::set("openai", "api_key_file", "openai_api_key.txt"),
                Change::set("", "assets_dir", r"D:\立ち絵"),
                Change::set("stt", "enabled", false),
                Change::set("stt", "hotkey", "off"),
            ],
        )
        .unwrap();
        let c: Config = toml::from_str(&out).unwrap();
        assert_eq!(c.openai.base_url, "https://api.example.com/v1");
        assert!(!c.openai.json_mode && !c.stt.enabled);
        assert_eq!(c.assets_dir.as_deref(), Some(Path::new(r"D:\立ち絵")));
        assert_eq!(c.stt.hotkey, "off");
        // もとの行は、変えた 1 行のほかは全部残る
        let lost: Vec<&str> = PORTABLE
            .lines()
            .filter(|l| !out.lines().any(|o| o == *l))
            .collect();
        assert_eq!(lost, ["base_url = \"http://127.0.0.1:8080/v1\""]);
        // 元に戻す
        let back = apply(&out, &[Change::remove("openai", "api_key_file")]).unwrap();
        let c: Config = toml::from_str(&back).unwrap();
        assert_eq!(c.openai.api_key_file, None);
    }

    #[test]
    fn comments_newlines_and_bom_stay() {
        let t = "\u{feff}# 自分用\r\n[openai]\r\nmodel = \"a#b\"  # お気に入り\r\n\r\n[openai.x]\r\ny = 1\r\n";
        let out = apply(t, &[Change::set("openai", "model", "c")]).unwrap();
        assert_eq!(
            out,
            "\u{feff}# 自分用\r\n[openai]\r\nmodel = \"c\"   # お気に入り\r\n\r\n[openai.x]\r\ny = 1\r\n"
        );
        // 最上位に足す項目は、最初の見出しより上に入る
        let out = apply(t, &[Change::set("", "mode", "himari")]).unwrap();
        assert!(out.starts_with("\u{feff}mode = \"himari\"\r\n# 自分用\r\n[openai]"));
        assert_eq!(
            apply("", &[Change::set("a", "b", true)]).unwrap(),
            "[a]\nb = true\n"
        );
    }

    /// 1 行ずつでは直せない書き方なら、壊さずに断る
    #[test]
    fn unusual_files_are_left_alone() {
        for t in [
            "openai = { model = \"a\" }\n",
            "openai.model = \"a\"\n",
            "[openai]\nmodel = \"\"\"\na\n\"\"\"\n",
            "[openai]\nsystem_extra = \"\"\"\nmodel = 1\n\"\"\"\nmodel = \"a\"\n",
            "[openai\n",
        ] {
            assert!(
                apply(t, &[Change::set("openai", "model", "b")]).is_err(),
                "{t}"
            );
        }
    }
    fn form() -> (Config, Form) {
        let cfg = Config {
            dir: PathBuf::from(r"D:\app\data"),
            ..Default::default()
        };
        let f = Form::new(&cfg, &State::default());
        (cfg, f)
    }

    /// 前のつなぎ先のキーは、つなぎ先を変えたら使わない
    #[test]
    fn a_key_never_goes_to_another_server() {
        let (mut cfg, _) = form();
        cfg.openai.base_url = "https://a.example/v1".into();
        cfg.openai.api_key_file = Some("k.txt".into());
        let old = Form::new(&cfg, &State::default());
        let mut f = old.clone();
        f.ai_model = "m".into();
        assert!(f.trial(&cfg).openai.api_key_file.is_some());
        assert_eq!(
            f.plan(&old, &cfg).unwrap().changes,
            [Change::set("openai", "model", "m")]
        );
        f.ai_url = "https://b.example/v1".into();
        assert!(f.trial(&cfg).openai.api_key_file.is_none());
        assert!(
            f.plan(&old, &cfg)
                .unwrap()
                .changes
                .contains(&Change::remove("openai", "api_key_file"))
        );
        // 入れ直したキーは設定ファイルではなく、隣のファイルへ
        f.ai_key = "sk-test".into();
        let p = f.plan(&old, &cfg).unwrap();
        assert_eq!(p.keys[0].0, Path::new(r"D:\app\data\openai_api_key.txt"));
        assert!(!format!("{:?}", p.changes).contains("sk-test"));
        assert!(!format!("{:?}", f.trial(&cfg)).contains("sk-test"));
        // 暗号化なしで PC の外へは送らない
        f.ai_url = "http://192.168.0.2/v1".into();
        assert!(f.plan(&old, &cfg).is_err());
    }

    /// キーの形でつなぎ先を選び、別の事業者へは送らない
    #[test]
    fn a_key_tells_its_server() {
        let host = |k: &str| preset_for_key(k).map(|p| p.url);
        assert_eq!(host("sk-ant-api03-x"), Some("https://api.anthropic.com/v1"));
        for k in ["AIzaSyX", "AQ.Ab8"] {
            assert!(host(k).unwrap().contains("googleapis"), "{k}");
        }
        for k in ["", "sk-", "sk-proj-x", "himitsu"] {
            assert_eq!(host(k), None, "{k}");
        }
        let (cfg, old) = form();
        let mut f = old.clone();
        f.ai_key = "sk-ant-x".into();
        f.ai_url = PRESETS[3].url.into();
        assert!(f.key_trouble().is_some_and(|e| !e.contains("sk-ant-x")));
        assert!(f.plan(&old, &cfg).is_err());
        // 合っている相手と、自分で立てた中継サーバーは止めない
        for url in [PRESETS[2].url, "https://proxy.example/v1", PRESETS[0].url] {
            f.ai_url = url.into();
            assert!(f.plan(&old, &cfg).is_ok(), "{url}");
        }
    }

    #[test]
    fn nothing_changed_means_nothing_to_write() {
        let (cfg, f) = form();
        let p = f.plan(&f, &cfg).unwrap();
        assert!(p.changes.is_empty() && p.keys.is_empty());
    }

    #[test]
    fn wrong_values_are_refused() {
        let (cfg, old) = form();
        let bad = |edit: fn(&mut Form)| {
            let mut f = old.clone();
            edit(&mut f);
            f.plan(&old, &cfg).is_err()
        };
        assert!(bad(|f| f.ai_url = "example".into()));
        assert!(bad(|f| f.hotkey = "A".into()));
        assert!(bad(|f| f.steam_key = "himitsu".into()));
        assert!(bad(|f| f.feeds = vec!["news".into()]));
        assert!(bad(|f| f.assets = "a".into()));
        // 設定のフォルダの中は相対パスで書く
        let mut f = old.clone();
        f.assets = r"D:\app\data\絵".into();
        assert_eq!(
            f.plan(&old, &cfg).unwrap().changes,
            [Change::set("", "assets_dir", "絵")]
        );
    }

    #[test]
    fn saved_files_can_be_read_back() {
        let dir = std::env::temp_dir().join(format!("daa-settings-{}", std::process::id()));
        let file = dir.join("config.toml");
        let cfg = Config {
            dir: dir.clone(),
            ..Default::default()
        };
        let old = Form::new(&cfg, &State::default());
        let mut f = old.clone();
        f.ai_url = PRESETS[2].url.into();
        f.ai_json = false;
        f.ai_key = "sk-test".into();
        f.region = "大阪".into();
        f.feeds = vec!["https://example.com/rss".into()];
        save(&file, &f.plan(&old, &cfg).unwrap()).unwrap();
        let c = crate::config::load(Some(&file)).unwrap();
        assert!(crate::backend::openai::has_key(&c.openai).unwrap());
        assert!(!std::fs::read_to_string(&file).unwrap().contains("sk-test"));
        f.ai_key.clear();
        assert!(Form::new(&c, &State::default()) == f);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
