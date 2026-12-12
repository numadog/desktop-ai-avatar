//! gateway への接続。`ssh.exe -T <host>` を子プロセスで起動し、標準入出力で JSON Lines をやり取りする。
//! 鍵・ユーザー・宛先は `~/.ssh/config` の Host にまとめる（サーバー側は決まったコマンドだけを許す鍵にする想定）。

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::protocol::{Character, ClientMsg, PROTO, ServerMsg};
use crate::sys::hide_window;

pub enum Event {
    Msg(ServerMsg),
    /// JSON として読めなかった行（取り決め上は来ないはず）
    NonJson(String),
    /// ssh.exe の標準エラー（接続の失敗理由など）
    Stderr(String),
    Closed,
}

pub struct Connection {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Event>,
    alive: bool,
    pub characters: Vec<Character>,
    /// hello_ok の features（例 "react"）
    pub features: Vec<String>,
}

const HELLO_TIMEOUT: Duration = Duration::from_secs(20);

impl Connection {
    /// 接続して hello → hello_ok まで済ませる。
    /// gateway は「hello までに 10 秒以内に行が来なければ切断」なので、起動直後に hello を送る。
    pub fn open(
        ssh_path: &Path,
        host: &str,
        mode: &str,
        connect_timeout_secs: u64,
    ) -> Result<Self, String> {
        let mut cmd = Command::new(ssh_path);
        cmd.args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("ConnectTimeout={connect_timeout_secs}"),
            "-o",
            "ServerAliveInterval=30",
            // ホスト名を ssh の引数と取り違えない
            "--",
            host,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        hide_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("ssh を起動できません（{}）: {e}", ssh_path.display()))?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let stdin = child.stdin.take().expect("stdin is piped");

        let (tx, rx) = mpsc::channel();
        spawn_line_reader(stderr, tx.clone(), Event::Stderr, false);
        spawn_line_reader(
            stdout,
            tx,
            |line| match serde_json::from_str::<ServerMsg>(&line) {
                Ok(m) => Event::Msg(m),
                Err(_) => Event::NonJson(line),
            },
            true,
        );

        let mut conn = Connection {
            child,
            stdin,
            rx,
            alive: true,
            characters: Vec::new(),
            features: Vec::new(),
        };
        conn.send(&ClientMsg::Hello {
            proto: PROTO,
            client: concat!("desktop-ai-avatar/", env!("CARGO_PKG_VERSION")),
            mode,
            device: Some(&crate::sync::device_name()),
            location: crate::location::current(),
        })?;

        let deadline = Instant::now() + HELLO_TIMEOUT;
        let mut notes: Vec<String> = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match conn.rx.recv_timeout(left) {
                Ok(Event::Msg(ServerMsg::HelloOk {
                    proto,
                    characters,
                    features,
                })) => {
                    if proto != PROTO {
                        return Err(format!(
                            "サーバーのプロトコル版が違います（サーバー {proto} / クライアント {PROTO}）"
                        ));
                    }
                    conn.characters = characters;
                    conn.features = features;
                    return Ok(conn);
                }
                Ok(Event::Msg(ServerMsg::Error { code, message, .. })) => {
                    return Err(format!(
                        "サーバーが接続を断りました: {code} {}",
                        message.unwrap_or_default()
                    ));
                }
                Ok(Event::Msg(_)) => {}
                Ok(Event::Stderr(l)) => notes.push(l),
                Ok(Event::NonJson(l)) => notes.push(format!("(JSON でない行) {l}")),
                Ok(Event::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("接続できませんでした: {}", notes.join(" / ")));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!(
                        "{} 秒以内に hello_ok が届きませんでした: {}",
                        HELLO_TIMEOUT.as_secs(),
                        notes.join(" / ")
                    ));
                }
            }
        }
    }

    pub fn send(&mut self, msg: &ClientMsg) -> Result<(), String> {
        let mut line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
        line.push('\n');
        let r = self
            .stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush());
        r.map_err(|e| {
            self.alive = false;
            format!("送信できません（接続が切れています）: {e}")
        })
    }

    /// `d` の間に何も来なければ None。
    pub fn recv_timeout(&mut self, d: Duration) -> Option<Event> {
        match self.rx.recv_timeout(d) {
            Ok(Event::Closed) | Err(RecvTimeoutError::Disconnected) => {
                self.alive = false;
                Some(Event::Closed)
            }
            Ok(ev) => Some(ev),
            Err(RecvTimeoutError::Timeout) => None,
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 改行区切りで読み、壊れた UTF-8 も落とさずに渡す。`closes` が true なら EOF で Closed を送る。
fn spawn_line_reader<R, F>(src: R, tx: Sender<Event>, make: F, closes: bool)
where
    R: Read + Send + 'static,
    F: Fn(String) -> Event + Send + 'static,
{
    thread::spawn(move || {
        let mut r = BufReader::new(src);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match r.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if tx.send(make(line)).is_err() {
                        return;
                    }
                }
            }
        }
        if closes {
            let _ = tx.send(Event::Closed);
        }
    });
}
