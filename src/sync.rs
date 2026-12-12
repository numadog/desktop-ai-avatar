//! 出来事の記録と読み方の辞書を、AI サーバーと同期する（protocol.rs、`features` に `sync`）。
//!
//! ユーザーの PC が何台あっても同じように話せるよう、記録と辞書はサーバーに置いて共有する。
//! ここには、その部品を置く:
//! - 記録の 1 件（`history_add` の event）を作る。重複を落とす `eid` は中身だけから作る（SHA-256 の先頭 16 字。時刻は入れない）
//! - つながっていない間の記録の控え（`%LOCALAPPDATA%\desktop-ai-avatar\history_outbox.json`）
//! - 読み方の辞書の写し（`%LOCALAPPDATA%\desktop-ai-avatar\readings.json`）。読み上げ（voice.rs）が使う
//!
//! 通知の本文は記録に入れない（`eid` のハッシュにだけ使う）。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::notify::{Kind, Notice};

/// サーバーに送るこの PC の名前（`hello.device`。複数の PC のどれが話すかの判断にだけ使われる。認証には使わない）。
pub fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.chars().take(64).collect())
        .unwrap_or_else(|| "pc".to_string())
}

fn local_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("desktop-ai-avatar")
}

// ── 時刻 ──

/// 1970-01-01 からの日数（グレゴリオ暦）。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(windows)]
fn system_times() -> (
    windows_sys::Win32::Foundation::SYSTEMTIME,
    windows_sys::Win32::Foundation::SYSTEMTIME,
) {
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    // SAFETY: 出力先の構造体を渡すだけ。
    unsafe {
        let mut local = std::mem::zeroed();
        let mut utc = std::mem::zeroed();
        GetLocalTime(&mut local);
        GetSystemTime(&mut utc);
        (local, utc)
    }
}

/// 今の時刻を、時差付きの ISO 8601 で（例 `2026-12-06T21:03:00+09:00`）。
#[cfg(windows)]
pub fn now_iso() -> String {
    let (l, u) = system_times();
    let mins = |s: &windows_sys::Win32::Foundation::SYSTEMTIME| {
        days_from_civil(s.wYear as i64, s.wMonth as i64, s.wDay as i64) * 1440
            + s.wHour as i64 * 60
            + s.wMinute as i64
    };
    // 2 つを読む間に分が変わってもずれないよう、時差は 15 分単位に丸める
    let off = ((mins(&l) - mins(&u)) as f64 / 15.0).round() as i64 * 15;
    iso(
        (l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute, l.wSecond),
        off,
    )
}

#[cfg(not(windows))]
pub fn now_iso() -> String {
    let s = unix_secs();
    let days = s.div_euclid(86_400);
    let rem = s.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    iso(
        (
            y as u16,
            m as u16,
            d as u16,
            (rem / 3600) as u16,
            (rem % 3600 / 60) as u16,
            (rem % 60) as u16,
        ),
        0,
    )
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn iso((y, mo, d, h, mi, s): (u16, u16, u16, u16, u16, u16), off_mins: i64) -> String {
    let sign = if off_mins < 0 { '-' } else { '+' };
    let a = off_mins.abs();
    format!(
        "{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}{sign}{:02}:{:02}",
        a / 60,
        a % 60
    )
}

pub fn unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 今の時差（分。日本なら 540）。
#[cfg(windows)]
pub fn local_offset_mins() -> i64 {
    let (l, u) = system_times();
    let mins = |s: &windows_sys::Win32::Foundation::SYSTEMTIME| {
        days_from_civil(s.wYear as i64, s.wMonth as i64, s.wDay as i64) * 1440
            + s.wHour as i64 * 60
            + s.wMinute as i64
    };
    // 2 つを読む間に分が変わってもずれないよう、15 分単位に丸める
    ((mins(&l) - mins(&u)) as f64 / 15.0).round() as i64 * 15
}

#[cfg(not(windows))]
pub fn local_offset_mins() -> i64 {
    0
}

/// UNIX 秒を、時差付きの ISO 8601 に（記録の `t` 用。少し前の時刻を送るとき）。
pub fn iso_at(unix: i64, off_mins: i64) -> String {
    let local = unix + off_mins * 60;
    let (y, m, d) = civil_from_days(local.div_euclid(86_400));
    let rem = local.rem_euclid(86_400);
    iso(
        (
            y as u16,
            m as u16,
            d as u16,
            (rem / 3600) as u16,
            (rem % 3600 / 60) as u16,
            (rem % 60) as u16,
        ),
        off_mins,
    )
}

/// 時差付きの ISO 8601（`iso_at`・`now_iso` の形）を UNIX 秒に。形が違えば None。
pub fn parse_iso(s: &str) -> Option<i64> {
    let s = s.trim();
    let num = |a: usize, b: usize| -> Option<i64> {
        let t = s.get(a..b)?;
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let b = s.as_bytes();
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if marks.iter().any(|(i, c)| b.get(*i) != Some(c)) {
        return None;
    }
    let (mo, d, h, mi, sec) = (
        num(5, 7)?,
        num(8, 10)?,
        num(11, 13)?,
        num(14, 16)?,
        num(17, 19)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let off = match *b.get(19)? {
        b'Z' if b.len() == 20 => 0,
        c @ (b'+' | b'-') if b.len() == 25 && b[22] == b':' => {
            let m = num(20, 22)? * 60 + num(23, 25)?;
            if c == b'-' { -m } else { m }
        }
        _ => return None,
    };
    Some(days_from_civil(num(0, 4)?, mo, d) * 86_400 + h * 3600 + mi * 60 + sec - off * 60)
}

/// UNIX 秒の、その土地の（年, 月, 日）。
pub fn local_ymd(unix: i64, off_mins: i64) -> (i64, i64, i64) {
    civil_from_days((unix + off_mins * 60).div_euclid(86_400))
}

/// 日付の通し番号（1970-01-01 が 0）。
pub fn day_number(y: i64, m: i64, d: i64) -> i64 {
    days_from_civil(y, m, d)
}

/// UNIX 秒の、その土地の日付（`YYYY-MM-DD`）。
pub fn local_date(unix: i64, off_mins: i64) -> String {
    iso_at(unix, off_mins)[..10].to_string()
}

// ── eid ──

/// SHA-256（Windows の CNG。ライブラリを足さないため）。
#[cfg(windows)]
fn sha256(data: &[u8]) -> [u8; 32] {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut out = [0u8; 32];
    // SAFETY: 入力と出力のバッファの長さをそのまま渡す。疑似ハンドル（BCRYPT_SHA256_ALG_HANDLE）は開け閉め不要。
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            data.len() as u32,
            out.as_mut_ptr(),
            out.len() as u32,
        )
    };
    debug_assert_eq!(status, 0, "BCryptHash failed");
    out
}

#[cfg(not(windows))]
fn sha256(data: &[u8]) -> [u8; 32] {
    // Windows 以外はビルドだけ通す（クライアントは Windows 専用）
    let mut out = [0u8; 32];
    for (i, b) in data.iter().enumerate() {
        out[i % 32] = out[i % 32].wrapping_mul(31).wrapping_add(*b);
    }
    out
}

/// 中身だけから作る重複よけの値（SHA-256 の先頭 16 字）。2 台の PC が同じ通知を見たら同じ値になる。
pub fn eid(parts: &[&str]) -> String {
    let joined = parts.join("\u{1f}");
    sha256(joined.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// PC ごとの乱数の eid（ユーザーが遊んだ記録。同じゲームを 2 台で遊ぶことはまずないので重複は気にしない）。
pub fn random_eid() -> String {
    let seed = std::hash::BuildHasher::hash_one(
        &std::collections::hash_map::RandomState::new(),
        (device_name(), SystemTime::now()),
    );
    format!("p{seed:016x}")
}

/// 通知の場所（eid と記録に使う）: 場所の種類と、グループ名・チャンネル名・サーバー名（無ければ空）。
struct Place<'a> {
    kind: &'static str,
    group: &'a str,
    channel: &'a str,
    server: &'a str,
}

fn place_of(n: &Notice) -> Place<'_> {
    let mut p = Place {
        kind: "other",
        group: "",
        channel: "",
        server: "",
    };
    match &n.kind {
        Kind::Direct => p.kind = "dm",
        Kind::Group { name } => {
            p.kind = "group";
            p.group = name;
        }
        Kind::Channel { channel, server } => {
            p.kind = "channel";
            p.channel = channel;
            p.server = server;
        }
        Kind::Announce => p.kind = "announce",
        Kind::Other { .. } | Kind::Playing { .. } => {}
    }
    p
}

/// 通知・フレンドの開始の eid（react の event と history_add の両方に付ける）。
pub fn notice_eid(n: &Notice) -> String {
    match &n.kind {
        Kind::Playing { game, .. } => eid(&["friend_playing", &n.sender, game]),
        kind => {
            let p = place_of(n);
            let title = match kind {
                Kind::Other { title, .. } => title.as_str(),
                _ => "",
            };
            eid(&[
                "notice",
                &n.app,
                &n.sender,
                p.kind,
                p.group,
                p.channel,
                p.server,
                title,
                &n.full_body,
            ])
        }
    }
}

/// 通知 1 件を記録の 1 件にする（本文は入れない）。
pub fn history_of(n: &Notice) -> Value {
    let t = now_iso();
    let id = notice_eid(n);
    if let Kind::Playing { game, .. } = &n.kind {
        return json!({"eid": id, "t": t, "k": "friend_playing", "friend": n.sender, "game": game, "app": n.app});
    }
    let p = place_of(n);
    let mut ev = json!({"eid": id, "t": t, "k": "notice", "app": n.app, "place": p.kind, "sender": n.sender});
    if p.kind == "group" {
        ev["group"] = json!(p.group);
    }
    if p.kind == "channel" {
        ev["channel"] = json!(p.channel);
        ev["server"] = json!(p.server);
    }
    ev
}

/// ユーザーがこの PC でゲームを遊んだ記録。
pub fn user_played(game: &str, minutes: u64) -> Value {
    json!({"eid": random_eid(), "t": now_iso(), "k": "user_played", "game": game, "minutes": minutes.clamp(1, 1440)})
}

/// PC を操作していたまとまり（friends。生活リズムにだけ使われる。何のアプリかは送らない）。`start` は UNIX 秒。
pub fn active(start: i64, minutes: u32) -> Value {
    json!({"eid": random_eid(), "t": iso_at(start, local_offset_mins()), "k": "active", "minutes": minutes.clamp(1, 1440)})
}

// ── 送れなかった記録の控え ──

/// 30 日より古い記録はサーバーが捨てるので、送らない
const OUTBOX_MAX_AGE_SECS: i64 = 30 * 86_400;
/// 控えておく上限（古いものから捨てる）
const OUTBOX_MAX: usize = 2000;
/// 1 回の history_add で送る数
pub const HISTORY_BATCH: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Queued {
    /// 控えた時刻（UNIX 秒。古すぎるものを捨てる用）
    at: i64,
    ev: Value,
}

/// まだサーバーに届いていない記録。ファイルに控えるので、アプリを閉じても残る。
#[derive(Default)]
pub struct Outbox {
    items: Vec<Queued>,
    path: Option<PathBuf>,
}

impl Outbox {
    /// ファイルから読む（無ければ空）。
    pub fn load() -> Self {
        let path = local_dir().join("history_outbox.json");
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut o = Outbox {
            items,
            path: Some(path),
        };
        o.expire();
        o
    }

    /// ファイルに書かない（試験用・同期しないとき）。
    pub fn in_memory() -> Self {
        Outbox::default()
    }

    fn expire(&mut self) {
        let now = unix_secs();
        self.items.retain(|q| now - q.at < OUTBOX_MAX_AGE_SECS);
        if self.items.len() > OUTBOX_MAX {
            let cut = self.items.len() - OUTBOX_MAX;
            self.items.drain(..cut);
        }
    }

    pub fn push(&mut self, ev: Value) {
        self.items.push(Queued {
            at: unix_secs(),
            ev,
        });
        self.expire();
        self.save();
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 次に送る分（古い順に最大 HISTORY_BATCH 件）。
    pub fn peek(&mut self) -> Vec<Value> {
        self.expire();
        self.items
            .iter()
            .take(HISTORY_BATCH)
            .map(|q| q.ev.clone())
            .collect()
    }

    /// 先頭から `n` 件をサーバーに届いたので消す。
    pub fn done(&mut self, n: usize) {
        let n = n.min(self.items.len());
        self.items.drain(..n);
        self.save();
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.save();
    }

    /// 同期しないとき（サーバーが sync を知らない）: 控えを消し、以後ファイルに書かない。
    pub fn disable(&mut self) {
        self.clear();
        self.path = None;
    }

    fn save(&self) {
        let Some(p) = &self.path else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if self.items.is_empty() {
            let _ = std::fs::remove_file(p);
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.items) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, p);
            }
        }
    }
}

// ── 読み方の辞書 ──

/// 読み方の辞書の写し（サーバーの辞書を `readings_sync` で写したもの）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dictionary {
    /// 前回の readings_sync の cursor（次はこれより後の差分だけ）
    pub cursor: Option<String>,
    /// 表記 → 読み
    pub items: BTreeMap<String, String>,
}

fn dict() -> &'static Mutex<Dictionary> {
    static D: OnceLock<Mutex<Dictionary>> = OnceLock::new();
    D.get_or_init(|| {
        let d = std::fs::read_to_string(dict_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Mutex::new(d)
    })
}

fn dict_path() -> PathBuf {
    local_dir().join("readings.json")
}

fn save_dict(d: &Dictionary) {
    let p = dict_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(d) {
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

/// 読みとして使える文字か（カタカナ・ひらがな・ー・空白・中黒だけ。サーバーと同じ決まり）。
pub fn valid_reading(r: &str) -> bool {
    !r.trim().is_empty()
        && r.chars().all(|c| {
            matches!(c, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' | 'ー' | '・' | ' ' | '　' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ')
        })
}

/// 表記の決まり（大文字・小文字と空白の違いは同じ語とみなす。サーバーと同じ）。
fn key_of(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// 1 件を写しに当てる（読みが空なら消す）。
fn put(d: &mut Dictionary, text: &str, reading: &str) {
    let k = key_of(text);
    if k.is_empty() {
        return;
    }
    // 表記の違い（大文字・小文字・空白）で同じ語が並ばないように、前の表記を消してから入れる
    d.items.retain(|t, _| key_of(t) != k);
    if !reading.is_empty() {
        d.items.insert(
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            reading.to_string(),
        );
    }
}

/// `readings_sync` の返事を写しに当てる。`full` なら置き換える。
pub fn apply_sync(full: bool, cursor: Option<&str>, items: &[(String, String)]) {
    let mut d = dict().lock().unwrap();
    if full {
        d.items.clear();
    }
    for (t, r) in items {
        put(&mut d, t, r);
    }
    if let Some(c) = cursor {
        d.cursor = Some(c.to_string());
    }
    save_dict(&d);
}

/// 読みを写しに足す（react の done.readings・/yomi で直したもの）。読みの形が不正なものは足さない（空は消す）。
pub fn learn(items: &[(String, String)]) {
    let mut d = dict().lock().unwrap();
    let mut changed = false;
    for (t, r) in items {
        if r.is_empty() || valid_reading(r) {
            put(&mut d, t, r);
            changed = true;
        }
    }
    if changed {
        save_dict(&d);
    }
}

/// 辞書の写しにもうある語か（大文字・小文字と空白の違いは同じとみなす）。
pub fn known(text: &str) -> bool {
    let k = key_of(text);
    dict().lock().unwrap().items.keys().any(|t| key_of(t) == k)
}

/// 推定を頼んで答えを待っている語（表記の決まりでそろえた形）。読み上げはこれが文に入っていたら少し待つ。
fn pending() -> &'static Mutex<std::collections::BTreeSet<String>> {
    static P: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// 推定待ちに入れる・外す（裏の仕事の係が呼ぶ）。
pub fn set_pending(text: &str, on: bool) {
    let k = key_of(&crate::voice::halfwidth(text));
    if k.is_empty() {
        return;
    }
    let mut p = pending().lock().unwrap();
    if on {
        p.insert(k);
    } else {
        p.remove(&k);
    }
}

/// 推定待ちを全部外す。
pub fn clear_pending() {
    pending().lock().unwrap().clear();
}

/// 文の中に推定待ちの語があるか。
pub fn has_pending(text: &str) -> bool {
    let p = pending().lock().unwrap();
    if p.is_empty() {
        return false;
    }
    let t = key_of(&crate::voice::halfwidth(text));
    p.iter().any(|k| t.contains(k.as_str()))
}

/// 文の中の語の推定が届くまで待つ（`max` まで。`stop` が true になったらやめる）。待ったら true。
pub fn wait_readings(text: &str, max: std::time::Duration, stop: &dyn Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    let mut waited = false;
    while has_pending(text) && start.elapsed() < max && !stop() {
        waited = true;
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    waited
}

/// 読みを推定してもらう語か: 英字を含み、80 字まで（サーバーと同じ決まり）。辞書にあるかは見ない。
pub fn estimable(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().count() <= 80 && t.chars().any(|c| c.is_ascii_alphabetic())
}

/// 通知の本文から拾う英単語・略語の数（1 件の通知で）
const BODY_WORDS_MAX: usize = 5;

/// 通知・フレンドのゲームから、読みを推定してもらう語を拾う（送り主は name、ゲームは game、
/// グループ・チャンネル・サーバー名と本文の英単語・略語は word）。全角の英数字は半角にそろえる（読み上げと同じ）。
/// Claude などの見出しは文なので拾わない。お知らせ（announce）の本文も拾わない（ボットの定型文が多い）。
pub fn words_of(n: &Notice) -> Vec<crate::protocol::Word> {
    let mut out: Vec<(String, &'static str)> = vec![(n.sender.clone(), "name")];
    let mut body = true;
    match &n.kind {
        Kind::Playing { game, .. } => out.push((game.clone(), "game")),
        Kind::Group { name } => out.push((name.clone(), "word")),
        Kind::Channel { channel, server } => {
            out.push((channel.clone(), "word"));
            out.push((server.clone(), "word"));
        }
        Kind::Direct => {}
        Kind::Announce => body = false,
        Kind::Other { .. } => {
            out.clear();
            body = false;
        }
    }
    if body {
        out.extend(
            body_words(&n.body)
                .into_iter()
                .map(|w| (w, "word"))
                .take(BODY_WORDS_MAX),
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    out.into_iter()
        .map(|(t, hint)| (crate::voice::halfwidth(t.trim()), hint))
        .filter(|(t, _)| estimable(t) && seen.insert(key_of(t)))
        .map(|(text, hint)| crate::protocol::Word { text, hint })
        .collect()
}

/// キャラのセリフ（会話の返事・通知へのコメント）から、読みを推定してもらう英単語・略語（「NAS」など。1 つのセリフで 5 語まで）。
/// 辞書にもうある語は除く。
pub fn line_words(text: &str) -> Vec<crate::protocol::Word> {
    body_words(text)
        .into_iter()
        .filter(|w| estimable(w) && !known(w))
        .take(BODY_WORDS_MAX)
        .map(|text| crate::protocol::Word { text, hint: "word" })
        .collect()
}

/// 本文（読み上げる文）の中の英単語・略語（「gg」「OW2」「can't」）。URL・ドメイン・数字だけのもの・1 文字は拾わない。
fn body_words(body: &str) -> Vec<String> {
    let text = crate::voice::halfwidth(body);
    let mut out: Vec<String> = Vec::new();
    for raw in text.split(|c: char| !(c.is_ascii_alphanumeric() || "_-'.".contains(c))) {
        let w = raw.trim_matches(|c: char| "_-'.".contains(c));
        if w.len() < 2
            || w.len() > 30
            || w.contains('.')
            || !w.chars().any(|c| c.is_ascii_alphabetic())
            // 笑い（www）は読み上げで「わら」にする
            || w.chars().all(|c| c == 'w' || c == 'W')
        {
            continue;
        }
        if !out.iter().any(|o| key_of(o) == key_of(w)) {
            out.push(w.to_string());
        }
    }
    out
}

/// 前回の cursor（無ければ全部をもらう）。
pub fn cursor() -> Option<String> {
    dict().lock().unwrap().cursor.clone()
}

/// 写しの語数。
pub fn dictionary_len() -> usize {
    dict().lock().unwrap().items.len()
}

/// 読み上げに当てる表: 辞書の写しに、設定の `[voice.readings]`（手書き。PC ごと）を上書きしたもの。
/// 一覧に出す数の上限（会話の履歴が長くなりすぎないように）
const LIST_MAX: usize = 500;

/// `/yomi` だけのとき: 読み方の辞書の一覧（サーバーと同期した辞書 ＋ 設定の [voice.readings]）。
/// `config` は設定の手書きの表（この PC だけ・辞書より優先）。
pub fn format_readings(config: &BTreeMap<String, String>) -> String {
    let dict = dict().lock().unwrap().items.clone();
    format_readings_of(&dict, config)
}

fn format_readings_of(
    dict: &BTreeMap<String, String>,
    config: &BTreeMap<String, String>,
) -> String {
    // 設定の表と同じ語は設定のほうを出す（読み上げもそちらを使う）
    let mut rows: Vec<(String, String, bool)> = dict
        .iter()
        .filter(|(t, _)| !config.keys().any(|k| key_of(k) == key_of(t)))
        .map(|(t, r)| (t.clone(), r.clone(), false))
        .chain(config.iter().map(|(t, r)| (t.clone(), r.clone(), true)))
        .collect();
    if rows.is_empty() {
        return "読み方の辞書はまだ空です。/yomi 言葉 よみ で読み方を教えられます".into();
    }
    rows.sort_by_key(|(t, _, _)| key_of(&crate::voice::halfwidth(t)));
    let mut out = format!("■ 読み方の辞書（{} 語）", rows.len());
    for (t, r, local) in rows.iter().take(LIST_MAX) {
        let mark = if *local {
            "（この PC の設定）"
        } else {
            ""
        };
        out.push_str(&format!("\n・{t} → {r}{mark}"));
    }
    if rows.len() > LIST_MAX {
        out.push_str(&format!("\n…ほか {} 語", rows.len() - LIST_MAX));
    }
    out.push_str(
        "\n間違いは /yomi 言葉 よみ で直せます。/yomi 言葉 で読みを消すと、AI の推定に戻ります",
    );
    out
}

pub fn merged_readings(config: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let d = dict().lock().unwrap();
    if d.items.is_empty() {
        return config.clone();
    }
    let mut out = d.items.clone();
    for (k, v) in config {
        out.retain(|t, _| key_of(t) != key_of(k));
        out.insert(k.clone(), v.clone());
    }
    out
}

/// `/yomi 言葉 よみ` の中身を分ける（最後の語が読み。読みを省くと消す）。
pub fn parse_yomi(arg: &str) -> Result<(String, String), String> {
    let arg = crate::voice::halfwidth(arg);
    let arg = arg.trim();
    if arg.is_empty() {
        return Err("使い方: /yomi 言葉 よみ（読みを省くと、その言葉の読みを消します。漢字の名前や「草」などにも使えます）".into());
    }
    match arg.rsplit_once(char::is_whitespace) {
        Some((word, reading)) if valid_reading(reading) => {
            Ok((word.trim().to_string(), reading.trim().to_string()))
        }
        // 1 語だけなら、その言葉の読みを消す（英字の無い言葉も）
        None => Ok((arg.to_string(), String::new())),
        _ if !arg.chars().any(|c| c.is_ascii_alphabetic()) => Err(
            "読みはカタカナかひらがなで書きます（例: /yomi RAIN CODE レインコード、/yomi 神楽 かぐら）".into(),
        ),
        _ => Ok((arg.to_string(), String::new())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eid_is_stable_and_short() {
        let a = eid(&["friend_playing", "たろう", "ほしぞらクエスト"]);
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(a, eid(&["friend_playing", "たろう", "ほしぞらクエスト"]));
        assert_ne!(a, eid(&["friend_playing", "はなこ", "ほしぞらクエスト"]));
        // 区切りが違えば別の値（"ab"+"c" と "a"+"bc"）
        assert_ne!(eid(&["ab", "c"]), eid(&["a", "bc"]));
        // SHA-256("abc") の先頭 8 バイト
        assert_eq!(eid(&["abc"]), "ba7816bf8f01cfea");
    }

    #[test]
    fn iso_time_has_offset() {
        let t = now_iso();
        assert_eq!(t.len(), 25, "{t}");
        assert_eq!(&t[10..11], "T");
        assert!(t[19..].starts_with('+') || t[19..].starts_with('-'), "{t}");
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 6), 20_793);
        assert_eq!(
            iso((2026, 12, 6, 21, 3, 0), 540),
            "2026-12-06T21:03:00+09:00"
        );
        assert_eq!(
            iso((2026, 1, 2, 3, 4, 5), -150),
            "2026-01-02T03:04:05-02:30"
        );
        // 2026-12-06T12:03:00Z を日本時間で
        let t = days_from_civil(2026, 12, 6) * 86_400 + 12 * 3600 + 3 * 60;
        assert_eq!(iso_at(t, 540), "2026-12-06T21:03:00+09:00");
        // 日付をまたぐ
        assert_eq!(iso_at(t + 3 * 3600, 540), "2026-12-07T00:03:00+09:00");
        assert_eq!(local_date(t + 3 * 3600, 540), "2026-12-07");
        assert_eq!(iso_at(t, -150), "2026-12-06T09:33:00-02:30");
        let a = active(t, 0);
        assert_eq!(
            (a["k"].as_str(), a["minutes"].as_u64()),
            (Some("active"), Some(1))
        );
        assert!(a.get("app").is_none());
    }

    #[test]
    fn history_has_no_body() {
        let n = Notice {
            app: "Discord".into(),
            kind: Kind::Channel {
                channel: "雑談".into(),
                server: "ためしの家".into(),
            },
            sender: "はなこ".into(),
            body: "ひみつの話".into(),
            full_body: "ひみつの話".into(),
            urls: Vec::new(),
        };
        let h = history_of(&n);
        assert_eq!(h["k"], "notice");
        assert_eq!(h["place"], "channel");
        assert_eq!(h["channel"], "雑談");
        assert!(!h.to_string().contains("ひみつ"));
        // 本文が違えば別の通知
        let mut m = n.clone();
        m.full_body = "別の話".into();
        assert_ne!(notice_eid(&n), notice_eid(&m));
        let p = Notice {
            app: "Steam".into(),
            kind: Kind::Playing {
                game: "ほしぞらクエスト".into(),
                appid: "1".into(),
            },
            sender: "たろう".into(),
            body: String::new(),
            full_body: String::new(),
            urls: Vec::new(),
        };
        let h = history_of(&p);
        assert_eq!(h["k"], "friend_playing");
        assert_eq!(
            h["eid"],
            eid(&["friend_playing", "たろう", "ほしぞらクエスト"])
        );
        let u = user_played("ほしぞらクエスト", 0);
        assert_eq!(u["minutes"], 1);
    }

    #[test]
    fn outbox_batches() {
        let mut o = Outbox::in_memory();
        for i in 0..60 {
            o.push(json!({"n": i}));
        }
        let first = o.peek();
        assert_eq!(first.len(), HISTORY_BATCH);
        assert_eq!(first[0]["n"], 0);
        o.done(first.len());
        assert_eq!(o.len(), 10);
        assert_eq!(o.peek()[0]["n"], 50);
    }

    #[test]
    fn words_to_estimate() {
        let n = Notice {
            app: "Discord".into(),
            kind: Kind::Channel {
                channel: "雑談".into(),
                server: "Test House".into(),
            },
            sender: "taro_123".into(),
            body: "ひみつ".into(),
            full_body: "ひみつ".into(),
            urls: Vec::new(),
        };
        let w = words_of(&n);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].text.as_str(), w[0].hint), ("taro_123", "name"));
        assert_eq!((w[1].text.as_str(), w[1].hint), ("Test House", "word"));
        let p = Notice {
            app: "Steam".into(),
            kind: Kind::Playing {
                game: "MECCHA CHAMELEON".into(),
                appid: "1".into(),
            },
            sender: "たろう".into(),
            body: String::new(),
            full_body: String::new(),
            urls: Vec::new(),
        };
        let w = words_of(&p);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].hint, "game");
        let c = Notice {
            app: "クロード".into(),
            kind: Kind::Other {
                title: "Fix the build".into(),
                needs_reply: false,
            },
            sender: "Claude".into(),
            body: String::new(),
            full_body: String::new(),
            urls: Vec::new(),
        };
        assert!(words_of(&c).is_empty());
        // 本文の英単語・略語も（全角は半角に。URL・数字・笑いは拾わない）
        let d = Notice {
            app: "Discord".into(),
            kind: Kind::Direct,
            sender: "ＴＡＲＯ".into(),
            body: "gg ｗｗ OW2 やろ リンク 2026 can't www.example.com nice. GG".into(),
            full_body: String::new(),
            urls: Vec::new(),
        };
        let w: Vec<(String, &str)> = words_of(&d).into_iter().map(|w| (w.text, w.hint)).collect();
        assert_eq!(
            w,
            vec![
                ("TARO".to_string(), "name"),
                ("gg".to_string(), "word"),
                ("OW2".to_string(), "word"),
                ("can't".to_string(), "word"),
                ("nice".to_string(), "word"),
            ]
        );
        // お知らせの本文は拾わない
        let a = Notice {
            kind: Kind::Announce,
            ..d.clone()
        };
        assert_eq!(words_of(&a).len(), 1);
        assert!(!estimable("あいう"));
        assert!(!estimable(&"a".repeat(81)));
    }

    #[test]
    fn readings_rules() {
        assert!(valid_reading("レインコード"));
        assert!(valid_reading("ほしぞら クエスト"));
        assert!(!valid_reading("RAIN"));
        assert!(!valid_reading(""));
        assert_eq!(key_of("RAIN  Code"), "rain code");
        let mut d = Dictionary::default();
        put(&mut d, "RAIN CODE", "レインコード");
        put(&mut d, "rain  code", "レインコウド");
        assert_eq!(d.items.len(), 1);
        assert_eq!(
            d.items.get("rain code").map(String::as_str),
            Some("レインコウド")
        );
        put(&mut d, "Rain Code", "");
        assert!(d.items.is_empty());
        assert_eq!(
            parse_yomi("RAIN CODE レインコード").unwrap(),
            ("RAIN CODE".to_string(), "レインコード".to_string())
        );
        assert_eq!(
            parse_yomi("taro_123").unwrap(),
            ("taro_123".to_string(), String::new())
        );
        assert!(parse_yomi("").is_err());
        assert!(parse_yomi("あいう えお").is_ok());
        assert!(parse_yomi("あいう 漢字").is_err());
        // 英字の無い言葉・全角の英字も
        assert_eq!(
            parse_yomi("神楽 かぐら").unwrap(),
            ("神楽".to_string(), "かぐら".to_string())
        );
        assert_eq!(parse_yomi("草").unwrap(), ("草".to_string(), String::new()));
        assert_eq!(
            parse_yomi("ＯＷ２ オーバーウォッチツー").unwrap(),
            ("OW2".to_string(), "オーバーウォッチツー".to_string())
        );
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pending_words_hold_speech() {
        set_pending("ＮＡＳ", true);
        assert!(has_pending("NASの容量が"));
        assert!(has_pending("nas って"));
        assert!(!has_pending("関係ない文"));
        // 待っても届かなければ max で抜ける・stop で抜ける
        assert!(wait_readings("NAS", Duration::from_millis(250), &|| false));
        assert!(!wait_readings("NAS", Duration::from_secs(5), &|| true));
        set_pending("nas", false);
        assert!(!has_pending("NASの容量が"));
        assert!(!wait_readings("NAS", Duration::from_secs(5), &|| false));
        // セリフの英単語（辞書にあるものは除く）
        let w: Vec<String> = line_words("QZXVのXQWZを組もう www")
            .into_iter()
            .map(|w| w.text)
            .collect();
        assert!(w.contains(&"QZXV".to_string()) && w.contains(&"XQWZ".to_string()));
        assert!(!w.iter().any(|x| x == "www"));
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;

    #[test]
    fn readings_list() {
        let dict = BTreeMap::from([
            ("NAS".to_string(), "えーえるえす".to_string()),
            ("app".to_string(), "アプリ".to_string()),
        ]);
        let config = BTreeMap::from([("nas".to_string(), "ナス".to_string())]);
        let s = format_readings_of(&dict, &config);
        assert!(s.starts_with("■ 読み方の辞書（2 語）"), "{s}");
        // 設定と同じ語は設定のほうだけ。並びは表記の順
        assert!(
            s.contains("・app → アプリ\n・nas → ナス（この PC の設定）"),
            "{s}"
        );
        assert!(!s.contains("えーえるえす"));
        assert!(format_readings_of(&BTreeMap::new(), &BTreeMap::new()).contains("まだ空"));
    }
}
