//! 手元の記憶の置き場所と、ファイルの読み書き。

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// 置き場所（None ならファイルに残さない）。
#[derive(Debug, Clone, Default)]
pub struct Store(pub Option<PathBuf>);

impl Store {
    /// 読む。無ければ既定値。壊れていたら `.broken` に退けて、既定値から始める。
    pub fn load<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        let Some(p) = self.0.as_ref().map(|d| d.join(name)) else {
            return T::default();
        };
        let Ok(s) = std::fs::read_to_string(&p) else {
            return T::default();
        };
        serde_json::from_str(&s).unwrap_or_else(|_| {
            let _ = std::fs::rename(&p, p.with_extension("json.broken"));
            crate::eventlog::log(&format!(
                "[記憶] {name} が壊れていたので、退けて空から始めます"
            ));
            T::default()
        })
    }

    /// 書く（一時ファイルに書いてから置き換える）。
    pub fn save<T: Serialize>(&self, name: &str, v: &T) {
        let Some(dir) = &self.0 else { return };
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let p = dir.join(name);
            let tmp = p.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(v)?)?;
            std::fs::rename(&tmp, &p)
        };
        if let Err(e) = write() {
            crate::eventlog::log(&format!("[記憶] {name} を書けませんでした: {e}"));
        }
    }
}

/// いまの時刻（UNIX 秒）と時差（分）。試験では決めた時刻を渡す。
#[derive(Debug, Clone, Copy)]
pub struct At {
    pub now: i64,
    pub off: i64,
}

pub const DAY: i64 = 86_400;

impl At {
    pub fn now() -> Self {
        At {
            now: crate::sync::unix_secs(),
            off: crate::sync::local_offset_mins(),
        }
    }

    /// その土地の日付（`YYYY-MM-DD`）
    pub fn date(&self, t: i64) -> String {
        crate::sync::local_date(t, self.off)
    }

    /// 「今日」「昨日」「3 日前」（24 時間ごと）
    pub fn ago(&self, t: i64) -> String {
        match (self.now - t).max(0) / DAY {
            0 => "今日".into(),
            1 => "昨日".into(),
            n => format!("{n} 日前"),
        }
    }
}
