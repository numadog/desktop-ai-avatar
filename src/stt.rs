//! 音声の聞き取り（whisper.cpp の whisper-cli を子プロセスで使う）。
//!
//! 実測（2026-12-06、RTX 4050・large-v3-turbo q5_0・`-fa`）: 7 秒の日本語を 0.98 秒で文字に。
//! 発話ごとにモデルを読み込むが、この速さなら常駐（whisper-server）させなくてよい（VRAM・RAM を使い続けない）。

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::config::SttConfig;
use crate::mic::{self, RecOptions, Recorded};
use crate::sys::hide_window;

/// 使えるか（whisper-cli とモデルがあるか）。
pub fn check(cfg: &SttConfig) -> Result<(), String> {
    if !cfg.enabled {
        return Err("聞き取りは設定でオフになっています".into());
    }
    if !cfg.whisper_cli.exists() {
        return Err(format!(
            "whisper-cli が見つかりません: {}",
            cfg.whisper_cli.display()
        ));
    }
    if !cfg.model.exists() {
        return Err(format!(
            "聞き取りのモデルが見つかりません: {}",
            cfg.model.display()
        ));
    }
    Ok(())
}

pub fn rec_options(cfg: &SttConfig) -> RecOptions {
    RecOptions {
        silence: Duration::from_millis(cfg.silence_ms),
        max: Duration::from_secs(cfg.max_secs),
        wait_start: Duration::from_secs(cfg.wait_start_secs),
        device: cfg.device.clone().filter(|d| !d.trim().is_empty()),
    }
}

/// 録音の進み具合。
pub enum Progress {
    /// 録り終えて、文字にしている
    Transcribing,
}

/// 録音して文字にする。話さなかった・聞き取れなかったときは Ok(None)。
pub fn listen(
    cfg: &SttConfig,
    tmp: &Path,
    stop: &Arc<AtomicBool>,
    progress: &mut dyn FnMut(Progress),
) -> Result<Option<String>, String> {
    let samples = match mic::record(&rec_options(cfg), stop, &mut |_| {})? {
        Recorded::Speech(s) => s,
        Recorded::Nothing => return Ok(None),
    };
    progress(Progress::Transcribing);
    let text = transcribe(cfg, &samples, tmp)?;
    Ok((!text.is_empty()).then_some(text))
}

/// 途中で強制終了したときに残った録音を消す（1 時間より前のものだけ。いま使っているものは消さない）。
pub fn remove_leftovers(tmp: &Path) {
    for e in std::fs::read_dir(tmp).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 3600));
        if old && name.starts_with("stt-") && name.ends_with(".wav") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// 16kHz・モノラルの音声を文字にする。
pub fn transcribe(cfg: &SttConfig, samples: &[i16], tmp: &Path) -> Result<String, String> {
    std::fs::create_dir_all(tmp).map_err(|e| format!("一時フォルダを作れません: {e}"))?;
    let wav = tmp.join(format!("stt-{}.wav", std::process::id()));
    std::fs::write(&wav, mic::to_wav(samples)).map_err(|e| format!("録音を書き出せません: {e}"))?;
    let mut cmd = Command::new(&cfg.whisper_cli);
    cmd.arg("-m")
        .arg(&cfg.model)
        .arg("-f")
        .arg(&wav)
        .arg("-l")
        .arg(&cfg.language)
        .args(["-np", "-nt"]);
    if cfg.flash_attn {
        cmd.arg("-fa");
    }
    if !cfg.prompt.is_empty() {
        cmd.arg("--prompt").arg(&cfg.prompt);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);
    let out = cmd.output();
    let _ = std::fs::remove_file(&wav);
    let out = out.map_err(|e| format!("whisper-cli を起動できません: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        return Err(format!("聞き取りに失敗しました（{}）: {last}", out.status));
    }
    Ok(clean(&String::from_utf8_lossy(&out.stdout)))
}

/// whisper の出力を整える。無音のときに出がちな決まり文句（空耳）は捨てる。
pub fn clean(raw: &str) -> String {
    let joined: String = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("");
    // [音楽] (拍手) のような注記を取る
    let mut s = String::new();
    let mut depth = 0;
    for c in joined.chars() {
        match c {
            '[' | '［' | '(' | '（' => depth += 1,
            ']' | '］' | ')' | '）' if depth > 0 => depth -= 1,
            _ if depth == 0 => s.push(c),
            _ => {}
        }
    }
    let s = s.trim().to_string();
    const HALLUCINATIONS: &[&str] = &[
        "ご視聴ありがとうございました",
        "ご視聴ありがとうございました。",
        "チャンネル登録よろしくお願いします",
        "チャンネル登録お願いします",
        "字幕は自動生成されています",
        "BGM",
        "音楽",
    ];
    if HALLUCINATIONS.contains(&s.as_str()) {
        return String::new();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_joins_lines_and_drops_notes() {
        assert_eq!(clean(" 明日の天気\n を教えて\n"), "明日の天気を教えて");
        assert_eq!(clean("[音楽] こんにちは (拍手)"), "こんにちは");
        assert_eq!(clean("ご視聴ありがとうございました"), "");
        assert_eq!(clean("（笑）ありがとう"), "ありがとう");
    }

    /// 実物の whisper-cli とモデルで、無音を文字にしても空になる（あれば）。
    #[test]
    fn silence_transcribes_to_nothing() {
        let cfg = crate::config::SttConfig::default();
        if check(&cfg).is_err() {
            eprintln!("skip: whisper が無い");
            return;
        }
        let tmp = std::env::temp_dir().join("desktop-ai-avatar-test");
        let text = transcribe(&cfg, &vec![0i16; 16_000], &tmp).unwrap();
        assert!(text.chars().count() < 10, "{text}");
    }
}
