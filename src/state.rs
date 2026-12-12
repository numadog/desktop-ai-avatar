//! 常駐版でユーザーがメニューから選んだことを覚えておく小さなファイル
//! （`%APPDATA%\desktop-ai-avatar\state.json`）。設定ファイル（config.toml）はユーザーが書くもので、アプリは書き換えない。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// タスクトレイで選んだマイク。`Some("")` は「Windows の既定」を選んだ、`None` はまだ選んでいない（設定ファイルに従う）
    pub mic_device: Option<String>,
    /// タスクトレイの「自分から話す」。None はまだ選んでいない（設定ファイルに従う）
    pub proactive: Option<bool>,
    /// タスクトレイの「通知を読み上げる」。None はまだ選んでいない（設定ファイルに従う）
    pub notify: Option<bool>,
    /// タスクトレイの「Steam のフレンドを知らせる」。None はまだ選んでいない（設定ファイルに従う）
    pub steam: Option<bool>,
    /// タスクトレイの「天気のために位置情報を使う」。None はまだ選んでいない（設定ファイルに従う）
    pub location_windows: Option<bool>,
    /// 「常に前面に表示」（立ち絵・吹き出し・入力欄）。None はまだ選んでいない（設定ファイルに従う）
    pub avatar_topmost: Option<bool>,
    /// タスクトレイの「立ち絵の位置」で選んだ隅（`top-left` など）。None はまだ選んでいない（設定ファイルに従う）
    pub avatar_corner: Option<String>,
    /// タスクトレイ・立ち絵の右クリックの「立ち絵の大きさ」で選んだ大きさ（キャラの id → %）。無い人は設定ファイルに従う
    #[serde(skip_serializing_if = "crate::avatar::size::Sizes::is_empty")]
    pub avatar_sizes: crate::avatar::size::Sizes,
    /// タスクトレイの「読み上げの音量」で選んだ音量（%）。None はまだ選んでいない（設定ファイルに従う）
    pub voice_volume: Option<u32>,
    /// タスクトレイ・立ち絵の右クリックの「歩き回る」。None はまだ選んでいない（設定ファイルに従う）
    pub avatar_walk: Option<bool>,
    /// タスクトレイの「曲・動画の名前を送ってコメントしてもらう」。None はまだ選んでいない（設定ファイルに従う）
    pub media_titles: Option<bool>,
    /// このビルドが知らない項目（ほかのブランチ・新しい版が足したもの）。読んだまま書き戻して消さない
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

pub fn path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("desktop-ai-avatar")
        .join("state.json")
}

/// 読む（無い・壊れているときは空の状態）。
pub fn load() -> State {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(s: &State) -> Result<(), String> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} を作れません: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    // 途中で落ちても壊れないよう、一時ファイルに書いてから置き換える
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{} に書けません: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("{} を置き換えられません: {e}", p.display()))
}

impl State {
    /// 実際に使うマイク（None なら Windows の既定）。
    pub fn effective_mic(&self, config_device: Option<&str>) -> Option<String> {
        match self.mic_device.as_deref() {
            Some("") => None,
            Some(d) => Some(d.to_string()),
            None => config_device
                .filter(|d| !d.trim().is_empty())
                .map(str::to_string),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_choice_wins_over_config() {
        let mut s = State::default();
        assert_eq!(s.effective_mic(Some("USB")), Some("USB".into()));
        assert_eq!(s.effective_mic(None), None);
        s.mic_device = Some(String::new());
        assert_eq!(s.effective_mic(Some("USB")), None);
        s.mic_device = Some("NVIDIA Broadcast".into());
        assert_eq!(
            s.effective_mic(Some("USB")),
            Some("NVIDIA Broadcast".into())
        );
        let back: State = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.mic_device.as_deref(), Some("NVIDIA Broadcast"));
        s.avatar_sizes.insert("himari".into(), 80);
        let back: State = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.avatar_sizes, s.avatar_sizes);
    }

    #[test]
    fn unknown_fields_survive_a_save() {
        // ほかのブランチのビルドが足した項目（例: from_other_build）を、知らないビルドが保存し直しても消さない。
        // 例にはこのビルドが知らない名前を使う（知っている項目にすると、型が合わないときに読めない）
        let text = r#"{"proactive": true, "from_other_build": 0.6, "future": {"a": [1, 2]}}"#;
        let mut s: State = serde_json::from_str(text).unwrap();
        assert_eq!(s.proactive, Some(true));
        assert!(!s.extra.contains_key("proactive"));
        s.notify = Some(false);
        let saved: serde_json::Value =
            serde_json::from_str(&serde_json::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(saved["from_other_build"], serde_json::json!(0.6));
        assert_eq!(saved["future"], serde_json::json!({"a": [1, 2]}));
        assert_eq!(saved["proactive"], serde_json::json!(true));
        assert_eq!(saved["notify"], serde_json::json!(false));
        // もう一度読んでも同じ
        let back: State = serde_json::from_value(saved).unwrap();
        assert_eq!(back.extra.len(), 2);
        assert_eq!(back.notify, Some(false));
    }

    #[test]
    fn empty_or_broken_file_is_default() {
        let s: State = serde_json::from_str("{}").unwrap();
        assert!(s.proactive.is_none() && s.extra.is_empty());
        // 型の合わない既知の項目・壊れた JSON は、これまでどおり読めない（load() では空の状態になる）
        assert!(serde_json::from_str::<State>(r#"{"proactive": "yes"}"#).is_err());
        assert!(serde_json::from_str::<State>("not json").is_err());
    }
}
