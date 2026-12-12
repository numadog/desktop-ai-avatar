//! 読み上げ。キャラごとにパックの `[voice]` でエンジンを選ぶ:
//! - VOICEPEAK の CLI（製品版を各自で入れる）
//! - VOICEVOX エンジンの HTTP API（各自で入れておく。この PC の中だけにつなぐ。起動は voicevox.rs）
//!
//! 発言を受け取った順に「声を作る（合成スレッド）→ 再生（再生スレッド）」の 2 段の列で回す。
//! 1 発言目を再生している間に次の発言を合成するので、2 発言目からは待たない。
//!
//! VOICEPEAK について実測で分かっていること（2026-12-06）:
//! - 同時に 1 本しか動かない（2 本同時だと片方が exit=1）→ 合成スレッドは 1 本
//! - 1 回 140 字まで（超えると exit=1）→ 句点で分けて詰め直す
//! - 1 回あたり約 4〜5 秒が起動時間 → 細かく分けすぎない（詰められるだけ詰める）
//! - 連続で呼ぶとまれに WAV ができない → 1 回だけやり直す
//! - 出力は PCM 16bit / 48kHz / モノラルの WAV

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::avatar::ENVELOPE_MS;
use crate::config::VoiceConfig;
use crate::http::{self, Url};
use crate::pack::{Cast, VoiceSpec};
use crate::sys::hide_window;

/// 読み上げる 1 発言。
pub struct Utterance {
    pub speaker: String,
    pub text: String,
    pub emotion: Option<String>,
    pub intensity: Option<u32>,
}

struct PlayItem {
    wav: Option<PathBuf>,
    /// 受け付けたときの世代。`interrupt` で世代が進むと、古い世代のものは鳴らさない。
    epoch: u64,
    speaker: String,
    /// 吹き出しに出す文（相づちは空）
    text: String,
    emotion: Option<String>,
    /// その発言の最後のかたまり（終わったら pending を 1 減らす）
    last: bool,
    /// 再生後に消す（合成した一時ファイル）。相づちの素材は消さない。
    temporary: bool,
}

/// 再生の始まりと終わりの知らせ（アバターの口パク用）。
pub enum VoiceEvent<'a> {
    /// `env` は ENVELOPE_MS ごとの音量（RMS、0〜1）
    Start {
        speaker: &'a str,
        emotion: Option<&'a str>,
        env: &'a [f32],
        /// 読み上げている文（相づちは空）
        text: &'a str,
    },
    End,
}

pub type VoiceHook = Arc<dyn Fn(VoiceEvent) + Send + Sync>;

/// 声を作れない状態か（直近の発言で失敗した）と、まだ見せていない理由
static FAILING: AtomicBool = AtomicBool::new(false);
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);

/// 声を作れなくなっているか（VOICEVOX が動いていないなど）。文字で見せるかを決めるのに使う。
pub fn failing() -> bool {
    FAILING.load(Ordering::SeqCst)
}

/// 声を作れなくなった理由（1 回だけ返す。続けて失敗しても 1 回、直ってからまた失敗したらもう 1 回）。
pub fn take_problem() -> Option<String> {
    PROBLEM.lock().unwrap().take()
}

fn note_result(ok: bool, why: &str) {
    if FAILING.swap(!ok, Ordering::SeqCst) || ok {
        return;
    }
    crate::eventlog::log(&format!("[声] 声を作れないので文字で見せる: {why}"));
    *PROBLEM.lock().unwrap() = Some(why.to_string());
    crate::ui_bridge::post(crate::ui_bridge::WM_APP_VOICE_PROBLEM);
}

/// 声の代わりに文字を見せておく長さ
fn reading_time(text: &str) -> Duration {
    Duration::from_millis((2000 + text.chars().count() as u64 * 120).min(12_000))
}

pub struct Voice {
    tx: mpsc::Sender<(Utterance, u64)>,
    ptx: mpsc::Sender<PlayItem>,
    /// 受け付けて、まだ再生し終えていない発言の数
    pending: Arc<(Mutex<usize>, Condvar)>,
    /// 消音中（合成も再生もしない）
    muted: Arc<AtomicBool>,
    /// 割り込み（マイクを押したとき）で進む世代
    epoch: Arc<AtomicU64>,
    /// 読み上げの音量（%）。再生する直前に WAV のサンプルにかける（次に鳴らすものから効く）
    volume: Arc<AtomicU32>,
}

/// キャラごとの声のうち、使えるものだけを集める。使えないものは理由を返す。
fn usable_voices(cfg: &VoiceConfig, cast: &Cast) -> (HashMap<String, VoiceSpec>, Vec<String>) {
    let mut ok = HashMap::new();
    let mut problems = Vec::new();
    for p in &cast.packs {
        let Some(v) = &p.voice else {
            continue;
        };
        let problem = match v {
            VoiceSpec::Voicepeak { .. } if !cfg.voicepeak_path.exists() => Some(format!(
                "VOICEPEAK が見つかりません: {}",
                cfg.voicepeak_path.display()
            )),
            VoiceSpec::Voicevox { .. } => match Url::parse(&cfg.voicevox_url) {
                Ok(u) if u.is_loopback() => None,
                Ok(_) => {
                    Some("voice.voicevox_url はこの PC の中（127.0.0.1）だけを指せます".into())
                }
                Err(e) => Some(format!("voice.voicevox_url: {e}")),
            },
            _ => None,
        };
        match problem {
            Some(e) => problems.push(format!("{}: {e}", p.name)),
            None => {
                ok.insert(p.id.clone(), v.clone());
            }
        }
    }
    (ok, problems)
}

impl Voice {
    /// 読み上げを始める。返す文字列の並びは、声の出ないキャラの理由（警告として見せる）。
    pub fn start(
        cfg: &VoiceConfig,
        cast: &Cast,
        hook: Option<VoiceHook>,
    ) -> Result<(Self, Vec<String>), String> {
        let (speakers, problems) = usable_voices(cfg, cast);
        if speakers.is_empty() {
            return Err(if problems.is_empty() {
                "声の設定のあるキャラがいません（パックの [voice]）".into()
            } else {
                problems.join(" / ")
            });
        }
        let tmp = cfg.tmp_dir();
        std::fs::create_dir_all(&tmp)
            .map_err(|e| format!("一時フォルダ {} を作れません: {e}", tmp.display()))?;

        let (tx, rx) = mpsc::channel::<(Utterance, u64)>();
        let (ptx, prx) = mpsc::channel::<PlayItem>();
        let pending = Arc::new((Mutex::new(0usize), Condvar::new()));

        let muted = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let volume = Arc::new(AtomicU32::new(clamp_volume(cfg.volume)));
        let synth_cfg = cfg.clone();
        let synth_ptx = ptx.clone();
        let (m, e) = (Arc::clone(&muted), Arc::clone(&epoch));
        thread::spawn(move || synth_loop(synth_cfg, speakers, tmp, rx, synth_ptx, m, e));
        let p = Arc::clone(&pending);
        let (m, e, vol) = (Arc::clone(&muted), Arc::clone(&epoch), Arc::clone(&volume));
        thread::spawn(move || play_loop(prx, p, hook, m, e, vol));
        Ok((
            Voice {
                tx,
                ptx,
                pending,
                muted,
                epoch,
                volume,
            },
            problems,
        ))
    }

    /// 読み上げを止めて、列に並んでいる発言も捨てる（マイクで話しかけたとき）。
    pub fn interrupt(&self) {
        interrupt(&self.epoch);
    }

    /// 別スレッド（常駐版の UI）から割り込むための関数。
    pub fn interrupt_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let e = Arc::clone(&self.epoch);
        Arc::new(move || interrupt(&e))
    }

    pub fn set_muted(&self, on: bool) {
        self.muted.store(on, Ordering::SeqCst);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }

    /// 別スレッド（常駐版の UI）から消音を切り替えるための共有フラグ。
    pub fn mute_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.muted)
    }

    /// 読み上げの音量（%）を変えるための共有値。次に鳴らすものから効く（合成し終えて待っている発言にも）。
    /// 入れる値は clamp_volume で 0〜200 に収める。
    pub fn volume_handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.volume)
    }

    pub fn speak(&self, u: Utterance) {
        *self.pending.0.lock().unwrap() += 1;
        if self
            .tx
            .send((u, self.epoch.load(Ordering::SeqCst)))
            .is_err()
        {
            done_one(&self.pending);
        }
    }

    /// 合成せずに、そのまま WAV を鳴らす（相づちの「ぴた声」）。読み上げの列の後ろに並ぶ。
    /// `mood` はアバターに伝える顔（例: 考え中の「んー」なら "thinking"）。
    pub fn play_file(&self, speaker: &str, wav: &Path, mood: Option<&str>) {
        let _ = self.ptx.send(PlayItem {
            wav: Some(wav.to_path_buf()),
            epoch: self.epoch.load(Ordering::SeqCst),
            speaker: speaker.to_string(),
            text: String::new(),
            emotion: mood.map(str::to_string),
            last: false,
            temporary: false,
        });
    }

    /// 受け付けた発言をすべて読み終えるまで待つ。
    pub fn wait_idle(&self) {
        let (m, cv) = &*self.pending;
        let mut n = m.lock().unwrap();
        while *n > 0 {
            n = cv.wait(n).unwrap();
        }
    }
}

/// 音量（%）の上限。VOICEPEAK の出力はピークが -5〜-6 dBFS ほど（2026-12-11 実測）なので、
/// 割れずに上げられるのは 1.7〜2 倍まで。それより上は頼まれても割れない所で止める（Pcm::scale）。
pub const MAX_VOLUME: u32 = 200;

pub fn clamp_volume(percent: u32) -> u32 {
    percent.min(MAX_VOLUME)
}

fn done_one(pending: &(Mutex<usize>, Condvar)) {
    let (m, cv) = pending;
    let mut n = m.lock().unwrap();
    *n = n.saturating_sub(1);
    cv.notify_all();
}

fn interrupt(epoch: &AtomicU64) {
    epoch.fetch_add(1, Ordering::SeqCst);
    stop_sound();
}

fn synth_loop(
    cfg: VoiceConfig,
    speakers: HashMap<String, VoiceSpec>,
    tmp: PathBuf,
    rx: mpsc::Receiver<(Utterance, u64)>,
    ptx: mpsc::Sender<PlayItem>,
    muted: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
) {
    // 最初の一言を待たせないよう、先にエンジンを起動しておく（失敗は、話すときに知らせる）
    if cfg.voicevox_start
        && !muted.load(Ordering::SeqCst)
        && speakers
            .values()
            .any(|v| matches!(v, VoiceSpec::Voicevox { .. }))
    {
        let _ = crate::voicevox::ensure(&cfg);
    }
    let mut counter: u64 = 0;
    for (u, ep) in rx {
        let stale = || ep != epoch.load(Ordering::SeqCst);
        let chunks = if muted.load(Ordering::SeqCst) || stale() {
            Vec::new() // 消音中・割り込まれた発言は合成しない（1 回 5 秒かかるので）
        } else {
            split_for_voicepeak(&u.text, cfg.max_chars)
        };
        let skip = PlayItem {
            wav: None,
            epoch: ep,
            speaker: u.speaker.clone(),
            text: String::new(),
            emotion: None,
            last: true,
            temporary: true,
        };
        let Some(spec) = speakers.get(&u.speaker) else {
            // 声の無いキャラの発言は、文字だけ見せる（消音中は、頼んだ側が吹き出しを出している）
            let _ = ptx.send(PlayItem {
                text: if muted.load(Ordering::SeqCst) {
                    String::new()
                } else {
                    u.text.clone()
                },
                emotion: u.emotion.clone(),
                ..skip
            });
            continue;
        };
        if chunks.is_empty() {
            let _ = ptx.send(skip);
            continue;
        }
        let n = chunks.len();
        // 初めての英単語・名前は、頼んだ読みの推定が届くまで少し待つ（スペル読みにしないため）
        crate::sync::wait_readings(&u.text, READINGS_WAIT, &stale);
        // 読み方の表: 設定の [voice.readings]（この PC で手書き）を、サーバーと同期した辞書の上に重ねる
        let readings = crate::sync::merged_readings(&cfg.readings);
        for (i, chunk) in chunks.iter().enumerate() {
            counter += 1;
            let out = tmp.join(format!("vp-{}-{counter}.wav", std::process::id()));
            // 全角英数字・「ｗｗｗ」を整えてから読み方の表を当てる
            // （長くなりすぎたら元のまま。VOICEPEAK は 140 字を超えると失敗する）
            let spoken = apply_readings(&readings, &tidy_for_speech(chunk));
            let spoken = if spoken.chars().count() <= cfg.max_chars {
                spoken
            } else {
                chunk.clone()
            };
            let run = || match spec {
                VoiceSpec::Voicepeak { narrator, emotions } => synth(
                    &cfg.voicepeak_path,
                    &spoken,
                    narrator,
                    emotion_arg(emotions, cfg.default_intensity, &u).as_deref(),
                    &out,
                ),
                VoiceSpec::Voicevox {
                    speaker,
                    styles,
                    speed,
                } => {
                    let style = u
                        .emotion
                        .as_deref()
                        .and_then(|e| styles.get(e))
                        .copied()
                        .unwrap_or(*speaker);
                    synth_voicevox(&cfg.voicevox_url, &spoken, style, *speed, &out)
                }
            };
            // 失敗したら 1 回だけやり直す（VOICEVOX が動いていなければ、起動してから）。割り込まれていたら作らない。
            let mut why = match spec {
                VoiceSpec::Voicepeak { .. } => "VOICEPEAK で声を作れません",
                VoiceSpec::Voicevox { .. } => "VOICEVOX で声を作れません",
            }
            .to_string();
            let mut ok = !stale() && run();
            if !ok && !stale() {
                let ready = match spec {
                    VoiceSpec::Voicepeak { .. } => Ok(()),
                    VoiceSpec::Voicevox { .. } => crate::voicevox::ensure(&cfg),
                };
                match ready {
                    Ok(()) => ok = !stale() && run(),
                    Err(e) => why = e,
                }
            }
            if ok || !stale() {
                note_result(ok, &why);
            }
            let _ = ptx.send(PlayItem {
                wav: ok.then_some(out),
                epoch: ep,
                speaker: u.speaker.clone(),
                text: chunk.clone(),
                emotion: u.emotion.clone(),
                last: i + 1 == n,
                temporary: true,
            });
        }
    }
}

/// 読み上げる文に推定待ちの語があるとき、答えを待つ長さ（推定はふだん 3〜4 秒）
const READINGS_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// 全角の英数字・記号（！〜～）を半角に、全角の空白を半角にする（辞書の表記と当たるように）。
pub fn halfwidth(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            _ => c,
        })
        .collect()
}

/// 読み上げる前に整える: 全角の英数字を半角に、笑いの「ｗｗｗ」「w」を「わら」に。
/// 「www.」「wow」「2w」のような英数字の一部は変えない。
pub fn tidy_for_speech(text: &str) -> String {
    let chars: Vec<char> = halfwidth(text).chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == 'w' || c == 'W' {
            let mut j = i;
            while j < chars.len() && (chars[j] == 'w' || chars[j] == 'W') {
                j += 1;
            }
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(j).copied();
            let starts_word = prev.is_none_or(|p| !p.is_ascii_alphanumeric());
            let ends_word = next.is_none_or(|n| !n.is_ascii_alphanumeric() && n != '.');
            // 1 文字の w は日本語の直後だけ（「マジかw」）。2 文字以上なら単独でも（「www」）
            let laugh = j - i >= 2 || prev.is_some_and(|p| !p.is_ascii());
            if starts_word && ends_word && laugh {
                out.push_str("わら");
                i = j;
                continue;
            }
            out.extend(&chars[i..j]);
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// 読み方の表（表記 → 読み）を当てる。長い表記から先に、英字の大文字・小文字と全角・半角を区別せずに置き換える。
pub fn apply_readings(readings: &BTreeMap<String, String>, text: &str) -> String {
    if readings.is_empty() {
        return text.to_string();
    }
    // 表記は全角を半角にそろえる（読み上げる文は tidy_for_speech で半角になっている）
    let normalized: Vec<(String, &String)> = readings
        .iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (halfwidth(k), v))
        .collect();
    let mut keys: Vec<(&String, &String)> = normalized.iter().map(|(k, v)| (k, *v)).collect();
    keys.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    // 置き換えた部分をもう一度置き換えないよう、左から 1 回だけなめる
    let text = halfwidth(text);
    let text = text.as_str();
    let lower = text.to_ascii_lowercase();
    let lkeys: Vec<String> = keys.iter().map(|(k, _)| k.to_ascii_lowercase()).collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some(j) = lkeys
            .iter()
            .position(|k| lower[i..].starts_with(k.as_str()))
        {
            out.push_str(keys[j].1);
            i += lkeys[j].len();
        } else {
            let c = text[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// AI の emotion を VOICEPEAK の `-e 名前=値` にする。neutral や、そのナレーターに無い感情なら付けない。
fn emotion_arg(allowed: &[String], default_intensity: u32, u: &Utterance) -> Option<String> {
    let e = u.emotion.as_deref()?;
    if !allowed.iter().any(|a| a == e) {
        return None;
    }
    let v = u.intensity.unwrap_or(default_intensity).min(100);
    Some(format!("{e}={v}"))
}

/// URL のクエリに入れる形にする（UTF-8 のバイトを %XX に）。
fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// VOICEVOX エンジン: audio_query で読み方を作り、synthesis で WAV にする。
fn synth_voicevox(base: &str, text: &str, style: u32, speed: Option<f32>, out: &Path) -> bool {
    let _ = std::fs::remove_file(out);
    let r = (|| -> Result<Vec<u8>, String> {
        let base = Url::parse(base)?;
        if !base.is_loopback() {
            return Err("この PC の中の VOICEVOX にだけつなぎます".into());
        }
        let q = base.join(&format!(
            "audio_query?text={}&speaker={style}",
            query_escape(text)
        ));
        let (status, body) = http::request("POST", &q, &[], &[], 30_000)?;
        if status != 200 {
            return Err(format!("audio_query が {status} を返しました"));
        }
        let mut query: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| format!("audio_query の返事が読めません: {e}"))?;
        if let Some(sp) = speed {
            query["speedScale"] = serde_json::json!(sp.clamp(0.5, 2.0));
        }
        let s = base.join(&format!("synthesis?speaker={style}"));
        let body = serde_json::to_vec(&query).map_err(|e| e.to_string())?;
        let (status, wav) = http::request(
            "POST",
            &s,
            &[("Content-Type", "application/json")],
            &body,
            60_000,
        )?;
        if status != 200 {
            return Err(format!("synthesis が {status} を返しました"));
        }
        Ok(wav)
    })();
    match r.and_then(|wav| std::fs::write(out, wav).map_err(|e| e.to_string())) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[声] VOICEVOX で作れませんでした: {e}");
            false
        }
    }
}

fn synth(exe: &Path, text: &str, narrator: &str, emotion: Option<&str>, out: &Path) -> bool {
    let _ = std::fs::remove_file(out);
    let mut cmd = Command::new(exe);
    cmd.arg("-s")
        .arg(text)
        .arg("-n")
        .arg(narrator)
        .arg("-o")
        .arg(out);
    if let Some(e) = emotion {
        cmd.arg("-e").arg(e);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);
    match cmd.output() {
        Ok(o) if o.status.success() && out.exists() => true,
        Ok(o) => {
            eprintln!(
                "[声] VOICEPEAK が失敗しました（{}）: {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            );
            false
        }
        Err(e) => {
            eprintln!("[声] VOICEPEAK を起動できません: {e}");
            false
        }
    }
}

fn play_loop(
    rx: mpsc::Receiver<PlayItem>,
    pending: Arc<(Mutex<usize>, Condvar)>,
    hook: Option<VoiceHook>,
    muted: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    volume: Arc<AtomicU32>,
) {
    for item in rx {
        let playable = !muted.load(Ordering::SeqCst) && item.epoch == epoch.load(Ordering::SeqCst);
        if let Some(wav) = item.wav.as_ref().filter(|_| playable) {
            match std::fs::read(wav).ok().and_then(|b| Pcm::decode(&b)) {
                Some(mut pcm) => {
                    // 口パクは音量を変える前の音で（小さくしても口の動きは同じ）
                    if let Some(h) = &hook {
                        let env = pcm.envelope(ENVELOPE_MS);
                        h(VoiceEvent::Start {
                            speaker: &item.speaker,
                            text: &item.text,
                            emotion: item.emotion.as_deref(),
                            env: &env,
                        });
                    }
                    pcm.scale(volume.load(Ordering::SeqCst));
                    if !play_mem_sync(&pcm.to_wav16()) {
                        eprintln!("[声] 再生できませんでした: {}", wav.display());
                    }
                    if let Some(h) = &hook {
                        h(VoiceEvent::End);
                    }
                }
                None => eprintln!("[声] 読めない WAV です: {}", wav.display()),
            }
        } else if playable
            && !item.text.trim().is_empty()
            && let Some(h) = &hook
        {
            // 声が無い（作れなかった・声の無いキャラ）→ 読めるくらいの間、文字だけ見せる
            h(VoiceEvent::Start {
                speaker: &item.speaker,
                text: &item.text,
                emotion: item.emotion.as_deref(),
                env: &[],
            });
            let until = Instant::now() + reading_time(&item.text);
            while Instant::now() < until
                && item.epoch == epoch.load(Ordering::SeqCst)
                && !muted.load(Ordering::SeqCst)
            {
                thread::sleep(Duration::from_millis(50));
            }
            h(VoiceEvent::End);
        }
        if item.temporary
            && let Some(wav) = &item.wav
        {
            let _ = std::fs::remove_file(wav);
        }
        if item.last {
            done_one(&pending);
        }
    }
}

/// 読み込んだ音声（16bit に揃えたもの）。
/// VOICEPEAK の出力は 16bit、ぴた声（相づち）は 24bit。PlaySound は 24bit の PCM を再生できない
/// （2026-12-06 実機で失敗）ので、どちらも 16bit の WAV をメモリ上に作り直して鳴らす。
pub struct Pcm {
    channels: u16,
    rate: u32,
    samples: Vec<i16>,
}

impl Pcm {
    /// WAV（PCM 16bit / 24bit。JUNK・bext など余分なチャンク付きでもよい）を読む。形式が違えば None。
    pub fn decode(wav: &[u8]) -> Option<Pcm> {
        let (channels, rate, bits, data) = parse_wav(wav)?;
        let samples = match bits {
            16 => data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect(),
            24 => data
                .as_chunks::<3>()
                .0
                .iter()
                .map(|b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 16) as i16)
                .collect(),
            _ => return None,
        };
        Some(Pcm {
            channels,
            rate,
            samples,
        })
    }

    /// `ms` ごとに区切った音量（RMS、0〜1、チャンネルは平均）。
    pub fn envelope(&self, ms: u64) -> Vec<f32> {
        let ch = self.channels as usize;
        let per = ((self.rate as u64 * ms / 1000) as usize).max(1);
        let frames: Vec<f64> = self
            .samples
            .chunks_exact(ch)
            .map(|f| f.iter().map(|&s| s as f64 / 32768.0).sum::<f64>() / ch as f64)
            .collect();
        frames
            .chunks(per)
            .map(|w| (w.iter().map(|v| v * v).sum::<f64>() / w.len() as f64).sqrt() as f32)
            .collect()
    }

    /// 音量を `percent`（%）にする。100 ならそのまま。100 より上は、いちばん大きい音が
    /// 16bit の上限を超えない所までしか上げない（割れて「バリッ」と鳴らないように）。
    pub fn scale(&mut self, percent: u32) {
        if percent == 100 {
            return;
        }
        let mut gain = percent as f64 / 100.0;
        if gain > 1.0 {
            let peak = self
                .samples
                .iter()
                .map(|&s| (s as i32).unsigned_abs())
                .max()
                .unwrap_or(0);
            if peak > 0 {
                gain = gain.min(i16::MAX as f64 / peak as f64).max(1.0);
            }
        }
        for s in &mut self.samples {
            *s = (*s as f64 * gain)
                .round()
                .clamp(i16::MIN as f64, i16::MAX as f64) as i16;
        }
    }

    /// 最小限の 16bit PCM の WAV。
    pub fn to_wav16(&self) -> Vec<u8> {
        let data_len = (self.samples.len() * 2) as u32;
        let block = self.channels * 2;
        let mut w = Vec::with_capacity(44 + data_len as usize);
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data_len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&self.channels.to_le_bytes());
        w.extend_from_slice(&self.rate.to_le_bytes());
        w.extend_from_slice(&(self.rate * block as u32).to_le_bytes());
        w.extend_from_slice(&block.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data_len.to_le_bytes());
        for s in &self.samples {
            w.extend_from_slice(&s.to_le_bytes());
        }
        w
    }
}

/// WAV のチャンクをたどって (チャンネル数, サンプリング周波数, ビット数, data) を返す。PCM 以外は None。
fn parse_wav(wav: &[u8]) -> Option<(u16, u32, u16, &[u8])> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let le16 = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let le32 = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (mut channels, mut rate, mut bits, mut data) = (0u16, 0u32, 0u16, None);
    let mut i = 12;
    while i + 8 <= wav.len() {
        let id = &wav[i..i + 4];
        let len = le32(wav, i + 4) as usize;
        let body = i + 8;
        let end = (body + len).min(wav.len());
        if id == b"fmt " && len >= 16 && end >= body + 16 {
            if le16(wav, body) != 1 {
                return None; // PCM 以外
            }
            channels = le16(wav, body + 2);
            rate = le32(wav, body + 4);
            bits = le16(wav, body + 14);
        } else if id == b"data" {
            data = Some(&wav[body..end]);
        }
        i = body + len + (len & 1);
    }
    let data = data?;
    if channels == 0 || rate == 0 {
        return None;
    }
    Some((channels, rate, bits, data))
}

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
}

/// メモリ上の WAV を鳴らす。再生し終えるまで戻らない。
#[cfg(windows)]
fn play_mem_sync(wav: &[u8]) -> bool {
    const SND_SYNC: u32 = 0x0000;
    const SND_NODEFAULT: u32 = 0x0002;
    const SND_MEMORY: u32 = 0x0004;
    // SAFETY: SND_MEMORY では第 1 引数を WAV の先頭として読む。wav は呼び出しの間生きていて、
    // SND_SYNC なので戻った後には参照されない。
    unsafe {
        PlaySoundW(
            wav.as_ptr() as *const u16,
            std::ptr::null_mut(),
            SND_SYNC | SND_NODEFAULT | SND_MEMORY,
        ) != 0
    }
}

#[cfg(not(windows))]
fn play_mem_sync(_wav: &[u8]) -> bool {
    false
}

/// 鳴っている音を止める（PlaySound の同期再生も途中で戻る）。
#[cfg(windows)]
fn stop_sound() {
    // SAFETY: NULL を渡すと、このプロセスで鳴っている PlaySound の音が止まる。
    unsafe { PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0) };
}

#[cfg(not(windows))]
fn stop_sound() {}

/// VOICEPEAK の 1 回の上限（`max` 字）に収まるように分ける。
/// 文（。！？!? 改行）で区切り、上限まで詰め直す（呼び出し回数＝起動時間を減らすため）。
/// 1 文だけで上限を超えるときは、読点などの区切りで、無ければ上限ちょうどで切る。
pub fn split_for_voicepeak(text: &str, max: usize) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() || max == 0 {
        return Vec::new();
    }
    if text.chars().count() <= max {
        return vec![text.to_string()];
    }

    let mut sentences = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c == '\n' {
            push_trimmed(&mut sentences, &mut cur);
            continue;
        }
        cur.push(c);
        if matches!(c, '。' | '！' | '？' | '!' | '?') {
            push_trimmed(&mut sentences, &mut cur);
        }
    }
    push_trimmed(&mut sentences, &mut cur);

    let mut pieces = Vec::new();
    for s in sentences {
        if s.chars().count() <= max {
            pieces.push(s);
        } else {
            hard_split(&s, max, &mut pieces);
        }
    }

    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut cur_n = 0;
    for p in pieces {
        let n = p.chars().count();
        if cur_n + n > max && !cur.is_empty() {
            chunks.push(std::mem::take(&mut cur));
            cur_n = 0;
        }
        cur.push_str(&p);
        cur_n += n;
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

fn push_trimmed(out: &mut Vec<String>, cur: &mut String) {
    let t = cur.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    cur.clear();
}

fn hard_split(s: &str, max: usize, out: &mut Vec<String>) {
    let chars: Vec<char> = s.chars().collect();
    let mut start = 0;
    while start < chars.len() {
        let end = (start + max).min(chars.len());
        let mut cut = end;
        if end < chars.len()
            && let Some(pos) = chars[start..end]
                .iter()
                .rposition(|&c| matches!(c, '、' | '，' | ',' | ' ' | '　'))
            && pos > 0
        {
            cut = start + pos + 1;
        }
        out.push(chars[start..cut].iter().collect());
        start = cut;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readings() {
        let r = BTreeMap::from([
            ("CHAOS;CHILD".to_string(), "カオスチャイルド".to_string()),
            ("CHAOS".to_string(), "カオス".to_string()),
            ("OMORI".to_string(), "オモリ".to_string()),
        ]);
        assert_eq!(
            apply_readings(&r, "chaos;child と OMORI と CHAOS;HEAD"),
            "カオスチャイルド と オモリ と カオス;HEAD"
        );
        assert_eq!(apply_readings(&BTreeMap::new(), "そのまま"), "そのまま");
        assert_eq!(apply_readings(&r, "日本語だけ"), "日本語だけ");
        // 全角の英字にも当たる（表記が全角でも）
        assert_eq!(apply_readings(&r, "ＯＭＯＲＩ楽しい"), "オモリ楽しい");
        let jp = BTreeMap::from([
            ("神楽".to_string(), "かぐら".to_string()),
            ("ＧＧ".to_string(), "ジージー".to_string()),
        ]);
        assert_eq!(apply_readings(&jp, "神楽さん gg"), "かぐらさん ジージー");
    }

    #[test]
    fn tidy() {
        assert_eq!(halfwidth("ＡＢＣ１２３　！"), "ABC123 !");
        assert_eq!(tidy_for_speech("マジかｗｗｗ"), "マジかわら");
        assert_eq!(tidy_for_speech("マジかw"), "マジかわら");
        assert_eq!(tidy_for_speech("それなwww 次いこ"), "それなわら 次いこ");
        assert_eq!(tidy_for_speech("www"), "わら");
        assert_eq!(tidy_for_speech("WWW!"), "わら!");
        // 英数字の一部は変えない
        assert_eq!(tidy_for_speech("wow nice"), "wow nice");
        assert_eq!(tidy_for_speech("www.example.com"), "www.example.com");
        assert_eq!(tidy_for_speech("2w で勝ち"), "2w で勝ち");
        assert_eq!(tidy_for_speech("w"), "w");
        assert_eq!(tidy_for_speech("ok w"), "ok w");
        assert_eq!(tidy_for_speech("草ｗ"), "草わら");
    }

    fn lens(v: &[String]) -> Vec<usize> {
        v.iter().map(|s| s.chars().count()).collect()
    }

    #[test]
    fn short_text_is_one_chunk() {
        assert_eq!(
            split_for_voicepeak("  こんにちは。 ", 140),
            vec!["こんにちは。"]
        );
        assert!(split_for_voicepeak("   ", 140).is_empty());
    }

    #[test]
    fn long_text_is_packed_by_sentence_under_the_limit() {
        let unit = "今日はとても良い天気なので、少し遠くまで散歩に出かけてみようと思います。"; // 36 字
        let text = unit.repeat(6); // 216 字
        let chunks = split_for_voicepeak(&text, 140);
        assert_eq!(lens(&chunks), vec![108, 108]);
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn overlong_sentence_is_cut_at_a_comma() {
        let s = format!("{}、{}。", "あ".repeat(100), "い".repeat(60));
        let chunks = split_for_voicepeak(&s, 140);
        assert_eq!(lens(&chunks), vec![101, 61]);
        assert!(chunks.iter().all(|c| c.chars().count() <= 140));
    }

    #[test]
    fn no_delimiters_falls_back_to_hard_cut() {
        let s = "あ".repeat(300);
        let chunks = split_for_voicepeak(&s, 140);
        assert_eq!(lens(&chunks), vec![140, 140, 20]);
    }

    fn wav(bits: u16, samples: &[i32]) -> Vec<u8> {
        let bps = bits as usize / 8;
        let mut data = Vec::new();
        for &s in samples {
            data.extend_from_slice(&s.to_le_bytes()[..bps]);
        }
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&1u16.to_le_bytes()); // mono
        w.extend_from_slice(&1000u32.to_le_bytes()); // 1kHz（1ms = 1 サンプル）
        w.extend_from_slice(&(1000 * bps as u32).to_le_bytes());
        w.extend_from_slice(&(bps as u16).to_le_bytes());
        w.extend_from_slice(&bits.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data.len() as u32).to_le_bytes());
        w.extend_from_slice(&data);
        w
    }

    #[test]
    fn envelope_of_16_and_24_bit() {
        // 30ms ごと: 無音 30 サンプル → 半分の振幅 30 サンプル
        let mut s16 = vec![0i32; 30];
        s16.extend(std::iter::repeat_n(16384, 30));
        let env = Pcm::decode(&wav(16, &s16)).unwrap().envelope(30);
        assert_eq!(env.len(), 2);
        assert!(env[0] < 0.001 && (env[1] - 0.5).abs() < 0.01, "{env:?}");

        let mut s24 = vec![0i32; 30];
        s24.extend(std::iter::repeat_n(-4_194_304, 30)); // -0.5
        let pcm = Pcm::decode(&wav(24, &s24)).unwrap();
        let env = pcm.envelope(30);
        assert!((env[1] - 0.5).abs() < 0.01, "{env:?}");
        assert!(Pcm::decode(b"not a wav").is_none());

        // 24bit → 16bit の WAV に作り直しても、同じ音として読める
        let again = Pcm::decode(&pcm.to_wav16()).unwrap();
        assert_eq!(again.samples, pcm.samples);
        assert_eq!(again.samples[45], -16384);
    }

    #[test]
    fn volume_scales_samples_without_clipping() {
        let pcm = |s: &[i32]| Pcm::decode(&wav(16, s)).unwrap();
        // 半分に
        let mut p = pcm(&[1000, -1000, 16000, 0]);
        p.scale(50);
        assert_eq!(p.samples, vec![500, -500, 8000, 0]);
        // 100 はそのまま
        let mut p = pcm(&[1234, -5678]);
        p.scale(100);
        assert_eq!(p.samples, vec![1234, -5678]);
        // 0 は無音
        let mut p = pcm(&[1234, -5678]);
        p.scale(0);
        assert_eq!(p.samples, vec![0, 0]);
        // 余裕があれば頼んだとおり上がる
        let mut p = pcm(&[10000, -8000]);
        p.scale(150);
        assert_eq!(p.samples, vec![15000, -12000]);
        // 割れる所までは上げない（ピークが上限で止まり、形は保つ）
        let mut p = pcm(&[20000, -10000]);
        p.scale(200);
        assert_eq!(p.samples[0], i16::MAX);
        assert!((p.samples[1] as i32 + i16::MAX as i32 / 2).abs() <= 1);
        // もとから上限いっぱいなら変えない
        let mut p = pcm(&[-32768, 32767]);
        p.scale(150);
        assert_eq!(p.samples, vec![-32768, 32767]);
        assert_eq!(clamp_volume(500), MAX_VOLUME);
    }

    /// 実物のぴた声（24bit・余分なチャンク付き）を読めるか（素材があるときだけ）。
    #[test]
    fn real_pita_voice_decodes() {
        let cast = crate::pack::tests::repo_cast();
        let Some(dir) = cast.packs.iter().find_map(|p| p.aizuchi.clone()) else {
            eprintln!("skip: 相づちの声のあるパックが無い");
            return;
        };
        let Some(f) = std::fs::read_dir(&dir).ok().and_then(|mut d| {
            d.find_map(|e| {
                let p = e.ok()?.path();
                p.extension().is_some_and(|x| x == "wav").then_some(p)
            })
        }) else {
            eprintln!("skip: {} が無い", dir.display());
            return;
        };
        let pcm = Pcm::decode(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!((pcm.channels, pcm.rate), (1, 48000));
        assert!(!pcm.envelope(30).is_empty());
    }

    #[test]
    fn emotion_is_dropped_when_the_narrator_lacks_it() {
        let cast = crate::pack::tests::test_cast();
        let emotions = |id: &str| match &cast.get(id).unwrap().voice {
            Some(VoiceSpec::Voicepeak { emotions, .. }) => emotions.clone(),
            v => panic!("{v:?}"),
        };
        let (kuro, shiro) = (emotions("kuro"), emotions("shiro"));
        let u = |speaker: &str, e: &str| Utterance {
            speaker: speaker.into(),
            text: String::new(),
            emotion: Some(e.into()),
            intensity: None,
        };
        assert_eq!(
            emotion_arg(&kuro, 50, &u("kuro", "crying")),
            Some("crying=50".into())
        );
        assert_eq!(emotion_arg(&shiro, 50, &u("shiro", "crying")), None);
        assert_eq!(emotion_arg(&shiro, 50, &u("shiro", "neutral")), None);
        let mut strong = u("shiro", "sulky");
        strong.intensity = Some(250);
        assert_eq!(emotion_arg(&shiro, 50, &strong), Some("sulky=100".into()));
    }

    #[test]
    fn voices_are_checked_per_character() {
        let cast = crate::pack::tests::test_cast();
        let cfg = VoiceConfig {
            voicepeak_path: PathBuf::from(r"C:\no\such\voicepeak.exe"),
            ..Default::default()
        };
        let (ok, problems) = usable_voices(&cfg, &cast);
        assert!(ok.is_empty());
        assert_eq!(problems.len(), 2);
        assert_eq!(
            query_escape("ずん だ!"),
            "%E3%81%9A%E3%82%93%20%E3%81%A0%21"
        );
    }

    /// VOICEVOX の取り決め（audio_query → synthesis）どおりに頼めるか（偽のエンジンで）
    #[cfg(windows)]
    #[test]
    fn voicevox_protocol_with_a_fake_engine() {
        let mut s16 = vec![0i32; 30];
        s16.extend(std::iter::repeat_n(16384, 30));
        let (port, seen) = crate::http::fake::serve(vec![
            (
                200,
                "application/json",
                br#"{"accent_phrases":[],"speedScale":1.0}"#.to_vec(),
            ),
            (200, "audio/wav", wav(16, &s16)),
        ]);
        let out = std::env::temp_dir().join(format!("lc-vv-{}.wav", std::process::id()));
        assert!(synth_voicevox(
            &format!("http://127.0.0.1:{port}"),
            "つむぎ",
            3,
            Some(1.2),
            &out
        ));
        assert!(Pcm::decode(&std::fs::read(&out).unwrap()).is_some());
        let _ = std::fs::remove_file(&out);
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen[0].0,
            "POST /audio_query?text=%E3%81%A4%E3%82%80%E3%81%8E&speaker=3 HTTP/1.1"
        );
        assert_eq!(seen[1].0, "POST /synthesis?speaker=3 HTTP/1.1");
        let q: serde_json::Value = serde_json::from_slice(&seen[1].2).unwrap();
        assert!((q["speedScale"].as_f64().unwrap() - 1.2).abs() < 1e-6);
        // PC の外の VOICEVOX にはつながない
        assert!(!synth_voicevox(
            "http://192.0.2.5:50021",
            "a",
            3,
            None,
            &out
        ));
    }

    /// VOICEVOX が動いていない・声の設定が無いキャラでも、発言は文字で届く
    #[test]
    fn text_is_shown_when_there_is_no_voice() {
        let mut cast = crate::pack::tests::test_cast();
        cast.packs[0].voice = Some(VoiceSpec::Voicevox {
            speaker: 1,
            styles: BTreeMap::new(),
            speed: None,
        });
        cast.packs[1].voice = None;
        // 空いているポートを調べてすぐ閉じる（誰も聞いていない）
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let cfg = VoiceConfig {
            voicevox_url: format!("http://127.0.0.1:{port}"),
            voicevox_start: false,
            tmp_dir: Some(std::env::temp_dir().join(format!("daa-novoice-{port}"))),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let hook: VoiceHook = Arc::new(move |e| {
            let s = match e {
                VoiceEvent::Start { speaker, text, .. } => format!("{speaker}:{text}"),
                VoiceEvent::End => "end".into(),
            };
            let _ = tx.lock().unwrap().send(s);
        });
        let (v, _) = Voice::start(&cfg, &cast, Some(hook)).unwrap();
        for p in &cast.packs {
            v.speak(Utterance {
                speaker: p.id.clone(),
                text: "やあ".into(),
                emotion: None,
                intensity: None,
            });
        }
        let next = || rx.recv_timeout(Duration::from_secs(30)).unwrap();
        for p in &cast.packs {
            assert_eq!(next(), format!("{}:やあ", p.id));
            assert_eq!(next(), "end");
        }
        assert!(failing());
        assert!(take_problem().unwrap().contains("VOICEVOX"));
        assert!(take_problem().is_none());
        let _ = std::fs::remove_dir_all(cfg.tmp_dir());
    }

    /// 実際の VOICEVOX エンジンで作れるか（`cargo test -- --ignored real_voicevox`。起動しておく）
    #[test]
    #[ignore]
    fn real_voicevox() {
        let out = std::env::temp_dir().join("lc-voicevox-test.wav");
        assert!(synth_voicevox(
            "http://127.0.0.1:50021",
            "こんにちは。",
            3,
            Some(1.1),
            &out
        ));
        let pcm = Pcm::decode(&std::fs::read(&out).unwrap()).unwrap();
        assert!(pcm.rate > 0 && !pcm.envelope(30).is_empty());
        let _ = std::fs::remove_file(&out);
    }
}
