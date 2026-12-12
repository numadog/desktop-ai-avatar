//! VOICEVOX の音声エンジン（利用者が入れたもの）を、窓なしで起動する。
//!
//! - すでに動いていれば（VOICEVOX の画面を開いているときなど）、それをそのまま使う
//! - 自分で起動したエンジンだけを、アプリが終わるときに止める（強制終了でも残らないよう、ジョブに入れる）

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::config::VoiceConfig;
use crate::http::{self, Url};

/// VOICEVOX の公式エンジンの ID（engine_manifest.json の uuid）。ほかのエンジンを間違えて起動しないように見る
const ENGINE_ID: &str = "074fc39e-678b-4c13-8916-ffca8d505d1d";
/// 起動を待つ上限（ふだんは 5 秒ほど。入れた直後はウイルス対策ソフトの検査で長くかかることがある）
const START_WAIT: Duration = Duration::from_secs(60);
/// 起動に失敗したら、次に試すまで空ける時間
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Engine {
    child: Option<Child>,
    failed: Option<(Instant, String)>,
}

static ENGINE: Mutex<Engine> = Mutex::new(Engine {
    child: None,
    failed: None,
});

/// エンジンが使えるようにする。動いていなければ起動して、返事をするまで待つ。
pub fn ensure(cfg: &VoiceConfig) -> Result<(), String> {
    let url = Url::parse(&cfg.voicevox_url)?;
    if !url.is_loopback() {
        return Err("この PC の中の VOICEVOX にだけつなぎます".into());
    }
    let mut e = ENGINE.lock().unwrap_or_else(|p| p.into_inner());
    if answers(&url) {
        e.failed = None;
        return Ok(());
    }
    if !cfg.voicevox_start {
        return Err("VOICEVOX につながりません。VOICEVOX を起動すると声が出ます".into());
    }
    if let Some((at, why)) = &e.failed
        && at.elapsed() < RETRY_AFTER
    {
        return Err(why.clone());
    }
    let r = start(cfg, &url, &mut e.child);
    e.failed = r.as_ref().err().map(|why| (Instant::now(), why.clone()));
    r
}

/// 自分で起動したエンジンを止めて、もう起動しない（アプリを起動し直すとき）。
pub fn stop() {
    // 起動を待っている最中なら待たない（アプリが終われば、ジョブと一緒に止まる）
    if let Ok(mut e) = ENGINE.try_lock() {
        if let Some(mut c) = e.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        e.failed = Some((Instant::now(), "アプリを起動し直しています".into()));
    }
}

fn answers(url: &Url) -> bool {
    matches!(
        http::request("GET", &url.join("version"), &[], &[], 1500),
        Ok((200, _))
    )
}

fn start(cfg: &VoiceConfig, url: &Url, child: &mut Option<Child>) -> Result<(), String> {
    let exe = find(&cfg.voicevox_engine).ok_or(
        "VOICEVOX の音声エンジンが見つかりません。VOICEVOX を入れて、一度だけ起動してください",
    )?;
    // 前に起動したものが返事をしなくなっていたら、止めてから
    if let Some(mut old) = child.take() {
        let _ = old.kill();
        let _ = old.wait();
    }
    let mut cmd = Command::new(&exe);
    cmd.args(["--host", "127.0.0.1", "--port", &url.port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    crate::sys::hide_window(&mut cmd);
    let mut c = cmd
        .spawn()
        .map_err(|e| format!("VOICEVOX の音声エンジンを起動できません: {e}"))?;
    crate::sys::end_with_app(&c);
    let begun = Instant::now();
    let r = loop {
        if answers(url) {
            break Ok(());
        }
        if let Ok(Some(s)) = c.try_wait() {
            break Err(format!(
                "VOICEVOX の音声エンジンがすぐに終了しました（{s}）"
            ));
        }
        if begun.elapsed() > START_WAIT {
            let _ = c.kill();
            let _ = c.wait();
            break Err("VOICEVOX の音声エンジンを起動しましたが、返事がありません".into());
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    if r.is_ok() {
        crate::eventlog::log("[声] VOICEVOX の音声エンジンを起動した");
        *child = Some(c);
    }
    r
}

/// エンジンの場所。`configured`（設定）があればそれだけを見る。
pub fn find(configured: &Path) -> Option<PathBuf> {
    if !configured.as_os_str().is_empty() {
        return configured.is_file().then(|| configured.to_path_buf());
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    // いまの VOICEVOX は、初めて起動したときにここへ展開する
    let unpacked =
        env("APPDATA").and_then(|a| newest_engine(&a.join("voicevox").join("vvpp-engines")));
    // 前の版は、入れた場所の中にある
    unpacked.or_else(|| {
        [
            env("LOCALAPPDATA").map(|d| d.join("Programs")),
            env("ProgramFiles"),
        ]
        .into_iter()
        .flatten()
        .map(|d| d.join("VOICEVOX").join("vv-engine").join("run.exe"))
        .find(|p| p.is_file())
    })
}

/// 展開されたエンジンのうち、公式のもので、いちばん新しいもの（フォルダ名は「名前+ID」）。
fn newest_engine(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(ENGINE_ID))
        .map(|e| e.path().join("run.exe"))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_official_engine_is_picked() {
        let root = std::env::temp_dir().join(format!("daa-vv-{}", std::process::id()));
        let other = root.join("Other+11111111-2222-3333-4444-555555555555");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("run.exe"), "").unwrap();
        assert_eq!(newest_engine(&root), None);
        let official = root.join(format!("VOICEVOX_Engine+{ENGINE_ID}"));
        std::fs::create_dir_all(&official).unwrap();
        // まだ展開されていない
        assert_eq!(newest_engine(&root), None);
        std::fs::write(official.join("run.exe"), "").unwrap();
        assert_eq!(newest_engine(&root), Some(official.join("run.exe")));
        // 設定に書いた場所が無ければ、ほかを探さない
        assert_eq!(find(&root.join("none.exe")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn never_starts_for_another_pc_or_when_turned_off() {
        let mut cfg = VoiceConfig {
            voicevox_url: "http://192.0.2.1:50021".into(),
            ..Default::default()
        };
        assert!(ensure(&cfg).unwrap_err().contains("この PC の中"));
        // 動いているものは、そのまま使う
        let (port, _) = http::fake::serve(vec![(200, "application/json", b"\"0\"".to_vec())]);
        cfg.voicevox_url = format!("http://127.0.0.1:{port}");
        cfg.voicevox_start = false;
        assert!(ensure(&cfg).is_ok());
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        cfg.voicevox_url = format!("http://127.0.0.1:{}", free.local_addr().unwrap().port());
        drop(free);
        assert!(ensure(&cfg).unwrap_err().contains("つながりません"));
    }

    /// 実物のエンジンを窓なしで起動できるか（`cargo test -- --ignored real_engine`。VOICEVOX を入れておく）
    #[test]
    #[ignore]
    fn real_engine() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = VoiceConfig {
            voicevox_url: format!("http://127.0.0.1:{}", free.local_addr().unwrap().port()),
            ..Default::default()
        };
        drop(free);
        ensure(&cfg).unwrap();
        ensure(&cfg).unwrap();
        let mut c = ENGINE.lock().unwrap().child.take().unwrap();
        c.kill().unwrap();
        let _ = c.wait();
    }
}
