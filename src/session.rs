//! 会話の進行（接続・質問・返事の受け取り・読み上げ・アバター・相づち）。
//!
//! 画面には直接書かず、起きたことを `Note` で知らせる。コンソール版は文字で表示し、常駐版は会話窓に出す。

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::avatar::AvatarHandle;
use crate::backend::{self, Event, Link};
use crate::config::Config;
use crate::pack;
use crate::protocol::{ClientMsg, ServerMsg};
use crate::reactions::Reactions;
use crate::voice::{Utterance, Voice};

/// 起きたことの知らせ。
#[derive(Debug, Clone)]
pub enum Note {
    Connecting(String),
    Connected(String),
    Status {
        phase: String,
        detail: Option<String>,
        elapsed: f64,
    },
    Turn {
        speaker: String,
        name: String,
        text: String,
        emotion: Option<String>,
    },
    Done {
        sources: Vec<String>,
        seconds: Option<f64>,
        context_reset: bool,
    },
    Memory {
        user: serde_json::Value,
        growth: serde_json::Value,
        /// 記録から自動で作る項目（friends のあるサーバーだけ）
        auto: Vec<crate::protocol::AutoItem>,
    },
    Info(String),
    Error(String),
    ModeChanged(String),
}

pub struct Session {
    cfg: Config,
    conn: Option<Box<dyn Link>>,
    voice: Option<Voice>,
    avatar: Option<AvatarHandle>,
    reactions: Option<Reactions>,
    mode: String,
    conversation_id: String,
    conversation_started: bool,
    next_id: u64,
    /// 話者 ID → 表示名（hello_ok の characters から）
    names: BTreeMap<String, String>,
    rng: u64,
}

/// 1 回の質問の間の相づちの状態。
struct ReactState {
    count: u32,
    last: Instant,
    searched: bool,
    answered: bool,
}

pub type Out<'a> = &'a mut dyn FnMut(Note);

impl Session {
    pub fn new(
        cfg: Config,
        voice: Option<Voice>,
        avatar: Option<AvatarHandle>,
        reactions: Option<Reactions>,
    ) -> Self {
        let mode = cfg.mode.clone();
        // 表示名はパックから（gateway なら hello_ok の名前で上書き）
        let names = pack::cast()
            .packs
            .iter()
            .map(|p| (p.id.clone(), p.full_name.clone()))
            .collect();
        Session {
            cfg,
            conn: None,
            voice,
            avatar,
            reactions,
            mode,
            conversation_id: new_conversation_id(),
            conversation_started: false,
            next_id: 0,
            names,
            rng: RandomState::new().hash_one(std::process::id()) | 1,
        }
    }

    pub fn mode(&self) -> &str {
        &self.mode
    }

    pub fn voice(&self) -> Option<&Voice> {
        self.voice.as_ref()
    }

    pub fn wait_voice(&self) {
        if let Some(v) = &self.voice {
            v.wait_idle();
        }
    }

    pub fn set_mode(&mut self, m: &str, out: Out) {
        if self.mode != m {
            self.mode = m.to_string();
            out(Note::ModeChanged(m.to_string()));
        }
        if let Some(a) = &self.avatar {
            a.set_mode(m);
        }
    }

    /// アバターの右クリックメニューで選ばれたモードを取り込む（コンソール版用。常駐版は UI から set_mode が来る）。
    pub fn apply_mode_request(&mut self, out: Out) {
        if let Some(m) = self
            .avatar
            .as_ref()
            .and_then(AvatarHandle::take_mode_request)
        {
            self.set_mode(&m, out);
        }
    }

    /// 接続が無いか切れていれば張り直す。gateway なら、host でだめなとき fallback_host を試す。
    pub fn ensure_conn(&mut self, out: Out) -> Result<(), String> {
        if self.conn.as_ref().is_some_and(|c| c.is_alive()) {
            return Ok(());
        }
        self.conn = None;
        let mut errors = Vec::new();
        for (i, host) in backend::targets(&self.cfg).into_iter().enumerate() {
            out(Note::Connecting(host.clone()));
            match backend::open(&self.cfg, i, &self.mode) {
                Ok(c) => {
                    for ch in c.characters() {
                        self.names.insert(ch.id.clone(), ch.name.clone());
                    }
                    self.conn = Some(c);
                    out(Note::Connected(host));
                    return Ok(());
                }
                Err(e) => errors.push(format!("{host}: {e}")),
            }
        }
        Err(errors.join(" / "))
    }

    /// 送る。切れていたら 1 回だけ張り直して送り直す。
    fn send(&mut self, msg: &ClientMsg, out: Out) -> Result<(), String> {
        self.ensure_conn(out)?;
        if self.conn.as_mut().expect("connected").send(msg).is_ok() {
            return Ok(());
        }
        self.conn = None;
        self.ensure_conn(out)?;
        self.conn.as_mut().expect("connected").send(msg)
    }

    pub fn new_conversation(&mut self) {
        let old = std::mem::replace(&mut self.conversation_id, new_conversation_id());
        if self.conversation_started
            && let Some(c) = self.conn.as_mut()
        {
            // サーバー側の文脈を片付けるだけ。reset_ok は ask の中で読み捨てる。
            let _ = c.send(&ClientMsg::Reset {
                conversation_id: &old,
            });
        }
        self.conversation_started = false;
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// 相づちを 1 つ鳴らす（上限・素材が無ければ何もしない）。全員のモードなら、声のある誰かがランダムに。
    fn react(&mut self, st: &mut ReactState, categories: &[&str]) {
        if st.answered || st.count >= self.cfg.reactions.max_per_answer {
            return;
        }
        let seed = self.next_rand();
        let (Some(r), Some(v)) = (&self.reactions, &self.voice) else {
            return;
        };
        if v.is_muted() {
            return;
        }
        let who: Vec<&str> = pack::cast()
            .member_ids(&self.mode)
            .into_iter()
            .filter(|id| r.has(id))
            .collect();
        if who.is_empty() {
            return;
        }
        let who = who[(seed >> 8) as usize % who.len()];
        if let Some(wav) = r.pick(who, categories, seed >> 16) {
            v.play_file(who, wav, Some("thinking"));
            st.count += 1;
            st.last = Instant::now();
        }
    }

    pub fn ask(&mut self, text: &str, deep: bool, out: Out) -> Result<(), String> {
        self.apply_mode_request(out);
        self.next_id += 1;
        let id = format!("c-{}", self.next_id);
        let first = !self.conversation_started;
        let conversation_id = self.conversation_id.clone();
        let mode = self.mode.clone();
        self.send(
            &ClientMsg::Chat {
                id: &id,
                conversation_id: &conversation_id,
                text,
                mode: &mode,
                first,
                deep,
            },
            out,
        )?;
        self.conversation_started = true;
        if let Some(a) = &self.avatar {
            a.set_aside(false);
            a.set_thinking(true);
            a.set_bubble(None, "考え中…", None);
        }
        let r = self.wait_answer(&id, out);
        if let Some(a) = &self.avatar {
            a.set_thinking(false);
            if r.is_err() {
                a.set_bubble(
                    None,
                    "うまくいきませんでした…",
                    Some(Duration::from_secs(5)),
                );
            }
        }
        r
    }

    /// 読み上げで聞かせられるか（VOICEPEAK があって消音していない）。
    fn speaking_aloud(&self) -> bool {
        self.voice.as_ref().is_some_and(|v| !v.is_muted())
    }

    fn wait_answer(&mut self, id: &str, out: Out) -> Result<(), String> {
        let started = Instant::now();
        let timeout = Duration::from_secs(self.cfg.answer_timeout_secs);
        let think_every = Duration::from_secs(self.cfg.reactions.thinking_every_secs.max(5));
        let mut st = ReactState {
            count: 0,
            last: Instant::now(),
            searched: false,
            answered: false,
        };
        self.react(&mut st, &["うんうん", "ふんふん"]);
        let mut last_event = Instant::now();
        loop {
            // 1 秒ごとに起きて、考え中が長ければ相づちを入れる
            let ev = self
                .conn
                .as_mut()
                .expect("sent on it")
                .recv_timeout(Duration::from_secs(1));
            let Some(ev) = ev else {
                if last_event.elapsed() >= timeout {
                    if let Some(c) = self.conn.as_mut() {
                        let _ = c.send(&ClientMsg::Cancel { id });
                    }
                    return Err(format!(
                        "{} 秒間なにも届かなかったので取り消しました",
                        timeout.as_secs()
                    ));
                }
                if st.last.elapsed() >= think_every {
                    self.react(&mut st, &["んー", "ん－", "ん？"]);
                }
                continue;
            };
            last_event = Instant::now();
            match ev {
                Event::Msg(ServerMsg::Status {
                    id: sid,
                    phase,
                    detail,
                }) => {
                    if sid.as_deref().is_none_or(|s| s == id) {
                        if phase == "searching" && !st.searched {
                            st.searched = true;
                            self.react(&mut st, &["ほぉ", "へー"]);
                        }
                        if !st.answered
                            && let Some(a) = &self.avatar
                        {
                            a.set_bubble(None, &bubble_status(&phase, detail.as_deref()), None);
                        }
                        out(Note::Status {
                            phase,
                            detail,
                            elapsed: started.elapsed().as_secs_f64(),
                        });
                    }
                }
                Event::Msg(ServerMsg::Turn {
                    id: tid,
                    speaker,
                    text,
                    emotion,
                    intensity,
                }) if tid == id => {
                    let name = self
                        .names
                        .get(&speaker)
                        .cloned()
                        .unwrap_or_else(|| speaker.clone());
                    if let Some(a) = &self.avatar {
                        a.note_emotion(&speaker, emotion.as_deref());
                        if self.speaking_aloud() {
                            // 声ができるまで（1 発言目は約 5 秒）の間の吹き出し。話し始めたら発言に替わる
                            if !st.answered {
                                a.set_bubble(None, "お返事を用意しています…", None);
                            }
                        } else {
                            // 読み上げなし: 発言を順番に吹き出しで見せる
                            a.queue_bubble(Some(&speaker), &text);
                        }
                    }
                    st.answered = true;
                    out(Note::Turn {
                        speaker: speaker.clone(),
                        name,
                        text: text.clone(),
                        emotion: emotion.clone(),
                    });
                    if let Some(v) = &self.voice {
                        v.speak(Utterance {
                            speaker,
                            text,
                            emotion,
                            intensity,
                        });
                    }
                }
                Event::Msg(ServerMsg::Done {
                    id: did,
                    sources,
                    seconds,
                    context_reset,
                    ..
                }) if did == id => {
                    out(Note::Done {
                        sources,
                        seconds,
                        context_reset,
                    });
                    return Ok(());
                }
                Event::Msg(ServerMsg::Error {
                    id: eid,
                    code,
                    message,
                }) if eid.as_deref().is_none_or(|e| e == id) => {
                    return Err(server_error(&code, message.as_deref()));
                }
                Event::Msg(_) => {}
                Event::NonJson(l) => out(Note::Info(format!("[JSON でない行] {l}"))),
                Event::Stderr(l) => out(Note::Info(format!("[ssh] {l}"))),
                Event::Closed => {
                    return Err("返事の途中で接続が切れました。もう一度送ってください".into());
                }
            }
        }
    }

    pub fn show_memory(&mut self, out: Out) -> Result<(), String> {
        self.send(&ClientMsg::MemoryList, out)?;
        let conn = self.conn.as_mut().expect("sent on it");
        loop {
            match conn.recv_timeout(Duration::from_secs(20)) {
                Some(Event::Msg(ServerMsg::Memory { user, growth, auto })) => {
                    out(Note::Memory { user, growth, auto });
                    return Ok(());
                }
                Some(Event::Msg(ServerMsg::Error { code, message, .. })) => {
                    return Err(server_error(&code, message.as_deref()));
                }
                Some(Event::Closed) => return Err("接続が切れました".into()),
                Some(_) => {}
                None => return Err("記憶の一覧が 20 秒以内に届きませんでした".into()),
            }
        }
    }

    /// 往復の時間（ミリ秒）。
    pub fn ping(&mut self, out: Out) -> Result<u128, String> {
        let started = Instant::now();
        self.send(&ClientMsg::Ping { id: "p" }, out)?;
        let conn = self.conn.as_mut().expect("sent on it");
        loop {
            match conn.recv_timeout(Duration::from_secs(10)) {
                Some(Event::Msg(ServerMsg::Pong { .. })) => {
                    return Ok(started.elapsed().as_millis());
                }
                Some(Event::Closed) => return Err("接続が切れました".into()),
                Some(_) => {}
                None => return Err("10 秒以内に pong が届きませんでした".into()),
            }
        }
    }
}

fn server_error(code: &str, message: Option<&str>) -> String {
    let hint = match code {
        "busy" => "（前の質問に答えている途中です）",
        "gave_up" => "（答えがまとまりませんでした。聞き方を変えてみてください）",
        "too_many_connections" => "（同時接続の上限です。少し待ってください）",
        _ => "",
    };
    format!(
        "サーバーのエラー: {code} {}{hint}",
        message.unwrap_or_default()
    )
}

/// 吹き出し用の短い状態の文。
fn bubble_status(phase: &str, detail: Option<&str>) -> String {
    let d = detail.filter(|d| !d.is_empty());
    match phase {
        "queued" => "順番待ち…".into(),
        "loading_model" => "準備しています…".into(),
        "searching" => match d {
            Some(q) => format!("調べています…\n「{q}」"),
            None => "調べています…".into(),
        },
        "fetching" => match d {
            Some(site) => format!("ページを読んでいます…\n{site}"),
            None => "ページを読んでいます…".into(),
        },
        "writing" => "お返事をまとめています…".into(),
        "generating_image" => "絵を描いています…".into(),
        _ => "考え中…".into(),
    }
}

pub fn phase_text(phase: &str, detail: Option<&str>) -> String {
    let base = match phase {
        "queued" => "順番待ち",
        "loading_model" => "モデルを読み込み中",
        "thinking" => "考え中",
        "searching" => "検索中",
        "fetching" => "ページを読んでいます",
        "writing" => "返事を書いています",
        "generating_image" => "画像を作っています",
        other => other,
    };
    match detail {
        Some(d) if !d.is_empty() => format!("{base}: {d}"),
        _ => base.to_string(),
    }
}

/// 会話の ID。サーバーはこの ID ごとに短期の文脈を持つ。
fn new_conversation_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let r = RandomState::new().hash_one((nanos, std::process::id()));
    format!("{:x}-{r:016x}", nanos as u64)
}

/// 設定から、アバター・読み上げ・相づちを用意して Session を作る（両方の実行ファイルで共通）。
pub fn build(cfg: Config) -> (Session, Vec<String>) {
    use crate::voice::{VoiceEvent, VoiceHook};
    use std::sync::Arc;

    let mut warnings = Vec::new();
    let avatar = if cfg.avatar.enabled {
        match AvatarHandle::start(&cfg.avatar, pack::cast(), &cfg.mode) {
            Ok((a, problems)) => {
                for p in problems {
                    warnings.push(format!("[アバター] {p}（このキャラは立ち絵なし）"));
                }
                Some(a)
            }
            Err(e) => {
                warnings.push(format!("[アバター] 出さずに続けます: {e}"));
                None
            }
        }
    } else {
        None
    };
    let voice = if cfg.voice.enabled {
        let hook: Option<VoiceHook> = avatar.clone().map(|a| {
            Arc::new(move |ev: VoiceEvent| match ev {
                VoiceEvent::Start {
                    speaker,
                    emotion,
                    env,
                    text,
                } => a.speak_start(speaker, emotion, env, text),
                VoiceEvent::End => a.speak_end(),
            }) as VoiceHook
        });
        match Voice::start(&cfg.voice, pack::cast(), hook) {
            Ok((v, problems)) => {
                for p in problems {
                    warnings.push(format!("[声] {p}（このキャラは読み上げなし）"));
                }
                Some(v)
            }
            Err(e) => {
                warnings.push(format!("[声] 読み上げなしで続けます: {e}"));
                None
            }
        }
    } else {
        None
    };
    let reactions = if voice.is_some() && cfg.reactions.enabled {
        let r = Reactions::load(pack::cast());
        (!r.is_empty()).then_some(r)
    } else {
        None
    };
    (Session::new(cfg, voice, avatar, reactions), warnings)
}

impl Session {
    pub fn avatar(&self) -> Option<&AvatarHandle> {
        self.avatar.as_ref()
    }

    /// キャラが自分から話す（時報など。サーバーには送らない）。読み上げなしなら吹き出しだけ。
    pub fn speak_lines(&mut self, lines: &[crate::proactive::lines::Line]) {
        let aloud = self.speaking_aloud();
        if let Some(a) = &self.avatar {
            a.set_aside(true);
        }
        for l in lines {
            if let Some(a) = &self.avatar {
                a.note_emotion(&l.speaker, l.emotion.as_deref());
                if !aloud {
                    a.queue_bubble(Some(&l.speaker), &l.text);
                }
            }
            if let Some(v) = &self.voice {
                v.speak(Utterance {
                    speaker: l.speaker.clone(),
                    text: l.text.clone(),
                    emotion: l.emotion.clone(),
                    intensity: None,
                });
            }
        }
    }
}
