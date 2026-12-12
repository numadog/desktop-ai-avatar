//! AI サーバーとの 2 本目の接続のスレッド: 反応（react）の依頼と、記録・読み方の辞書の同期（sync）。
//!
//! 1 つの接続で順に処理する（gateway の同時接続は 2 まで。1 本目は会話）。順番:
//! 1. AI を通さない依頼（記録の削除・読みの修正・ためた記録・presence・辞書の差分）。すぐ返る
//! 2. 立ち絵のクリック（作り置きの台本があればすぐそれを使う）
//! 3. 届いた通知・フレンドのゲーム（少し待ってまとめる。react2 なら 1 回で流れにコメント、フレンドはゲームごとにまとめる）
//! 4. 時々の雑談（いちばん新しいものだけ）
//! 5. 手が空いていたら、クリック用の台本の作り置き（裏の仕事。もっと大事な依頼が来たら譲る）

use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Msg, ReactWhat, WM_APP_NOTES};
use crate::config::Config;
use crate::notify::{Kind, Notice};
use crate::proactive::lines::Line;
use crate::protocol::{ClientMsg, Reading, ServerMsg, Word};
use crate::react::{Answer, Error, Reactor};
use crate::session::Note;
use crate::sync::{self, Outbox};
use crate::ui_bridge;

/// UI → このスレッド
pub(super) enum Job {
    /// 立ち絵のクリック（`clicks` はこのクリックを含めた直近 2 分の回数）
    Click {
        at: Instant,
        mode: String,
        clicks: u32,
    },
    /// 時々の雑談・決まり文句の無いパックの「自分から話す」
    Timer {
        at: Instant,
        mode: String,
        event: Value,
    },
    /// 鳴っている曲・動画へのコメント（ユーザーが名前を送ると選んだときだけ来る。サーバーが media に対応していなければ送らない）
    Media {
        at: Instant,
        mode: String,
        event: Value,
    },
    /// 読み上げた通知・フレンドのゲーム（コメントを頼む）
    Notice {
        at: Instant,
        mode: String,
        notice: Notice,
    },
    /// 出来事の記録（コメントを頼むかどうかに関係なく）
    History(Value),
    /// ユーザーがこの PC を使っている
    Presence,
    /// 読み方を直す（読みが空なら消す）
    SetReading { text: String, reading: String },
    /// 出来事の記録を全部消す（自作サーバーなら、すべての PC の分）
    ClearHistory,
    /// 読みを推定してもらう語（英字の名前・ゲーム名。辞書にあるものは除いて、手が空いたときにまとめて頼む）
    Words(Vec<Word>),
    /// 友達のメモ・自動の項目の操作（friends。AI を通さない）
    Friends(crate::friends::Op),
    /// 語録の辞書の操作（slang。AI を通さない）
    Slang(crate::slang::Op),
}

/// 読みの推定を 1 回で頼む語の数（サーバーは 50 まで）
const WORDS_BATCH: usize = 50;
/// 読めなかった語を、もう一度頼むまで
const WORDS_RETRY: Duration = Duration::from_secs(24 * 3600);
/// 推定を譲った・断られたあと、次に頼むまで
const WORDS_WAIT: Duration = Duration::from_secs(60);
const WORDS_BACKOFF: Duration = Duration::from_secs(600);

/// 通知が途切れてから、まとめて頼むまで
const GATHER_QUIET: Duration = Duration::from_secs(5);
/// 最初の通知から、これ以上は待たない
const GATHER_MAX: Duration = Duration::from_secs(20);
/// これだけたまったら待たない
const GATHER_COUNT: usize = 20;
/// 前の流れに入れる通知の古さの上限
const FLOW_WINDOW: Duration = Duration::from_secs(15 * 60);
/// 前の流れのためにメモリに持つ通知の数の上限
const SEEN_MAX: usize = 100;
/// 作り置きの台本を使える長さ
const PREFETCH_TTL: Duration = Duration::from_secs(2 * 3600);
/// 作り置きを頼むのは、ユーザーがこれより最近 PC に触っているときだけ
const PREFETCH_PRESENT_SECS: u64 = 300;
/// 作り置きを譲った・断られたあと、次に頼むまで
const PREFETCH_RETRY: Duration = Duration::from_secs(120);
const PREFETCH_BACKOFF: Duration = Duration::from_secs(600);
/// presence は 5 分に 1 回まで
const PRESENCE_EVERY: Duration = Duration::from_secs(300);
/// 辞書の差分をもらう間隔
const READINGS_EVERY: Duration = Duration::from_secs(600);
/// つながらなかったとき、AI を通さない依頼のために張り直すまで
const RECONNECT_EVERY: Duration = Duration::from_secs(60);

/// サーバーが対応していること（つながったときの features）
#[derive(Default, Clone, Copy)]
struct Caps {
    react2: bool,
    readings: bool,
    sync: bool,
    friends: bool,
    slang: bool,
    flow: bool,
    media: bool,
}

/// サーバーの friends の対応（0: まだ分からない、1: なし、2: あり）。観察のスレッドとトレイのメニューが読む
static FRIENDS: AtomicU8 = AtomicU8::new(0);

/// サーバーが friends（友達のメモ・操作の時間・起動のあいさつ）に対応しているか（まだつながっていなければ None）。
pub(super) fn friends_supported() -> Option<bool> {
    match FRIENDS.load(Ordering::SeqCst) {
        0 => None,
        v => Some(v == 2),
    }
}

/// サーバーの slang（語録の辞書）の対応（0: まだ分からない、1: なし、2: あり）。トレイのメニューが読む
static SLANG: AtomicU8 = AtomicU8::new(0);

pub(super) fn slang_supported() -> Option<bool> {
    match SLANG.load(Ordering::SeqCst) {
        0 => None,
        v => Some(v == 2),
    }
}

/// 友達のことを覚える設定（サーバーの値。0: まだ分からない、1: オフ、2: オン）。トレイのチェックに使う
static FRIENDS_ENABLED: AtomicU8 = AtomicU8::new(0);

/// 友達のことを覚える設定がオンか（まだ分からなければ None）。
pub(super) fn friends_enabled() -> Option<bool> {
    match FRIENDS_ENABLED.load(Ordering::SeqCst) {
        0 => None,
        v => Some(v == 2),
    }
}

fn set_friends_enabled(on: bool) {
    FRIENDS_ENABLED.store(if on { 2 } else { 1 }, Ordering::SeqCst);
}

struct Worker {
    r: Reactor,
    queue: Arc<Mutex<VecDeque<Msg>>>,
    max_age: Duration,
    /// 作り置きを止める合図（UI がクリック・通知を送ったときに立てる）
    urgent: Arc<AtomicBool>,
    mode: String,
    caps: Option<Caps>,
    /// 最後につながらなかった時刻（張り直しの間隔をあける）
    failed_at: Option<Instant>,
    outbox: Outbox,
    readings_set: Vec<Reading>,
    clear: bool,
    presence_wanted: bool,
    presence_sent: Option<Instant>,
    readings_synced: Option<Instant>,
    click: Option<(Instant, String, u32)>,
    timer: Option<(Instant, String, Value)>,
    /// 曲・動画へのコメント（いちばん新しいものだけ）
    media: Option<(Instant, String, Value)>,
    /// サーバーが media に対応していないと記録に書いた
    media_noted: bool,
    /// まとめる前の通知（届いた時刻, 依頼の時刻のモード, 通知）
    notices: Vec<(Instant, String, Notice)>,
    last_notice: Option<Instant>,
    /// 作り置きの台本（できた時刻, そのときのモード, 台本）
    prefetched: Option<(Instant, String, Vec<Line>)>,
    /// 作り置きをするか（`[react] enabled`）
    prefetch_on: bool,
    prefetch_after: Instant,
    /// 読みを推定してもらう語（表記の決まりのキー → 語）と、頼んでも読めなかった語（キー → 頼んだ時刻）
    words: BTreeMap<String, Word>,
    words_tried: BTreeMap<String, Instant>,
    words_after: Instant,
    /// 友達のメモ・自動の項目の操作（届いた順）
    friends_ops: Vec<crate::friends::Op>,
    slang_ops: Vec<crate::slang::Op>,
    /// 読み上げた通知（前の流れ `earlier` に使う。メモリだけ、FLOW_WINDOW で捨てる）
    seen: Vec<(Instant, Notice)>,
    /// 直前に見せた友達の一覧（`forget 番号` の番号はこれ）
    friends_last: Vec<crate::protocol::Friend>,
    /// つながったあと、友達のことを覚える設定をもらったか
    friends_checked: bool,
}

pub(super) fn run(
    cfg: Config,
    max_age: Duration,
    rx: Receiver<Job>,
    queue: Arc<Mutex<VecDeque<Msg>>>,
    urgent: Arc<AtomicBool>,
) {
    let mut w = Worker {
        mode: cfg.mode.clone(),
        prefetch_on: cfg.react.enabled,
        r: Reactor::new(cfg),
        queue,
        max_age,
        urgent,
        caps: None,
        failed_at: None,
        outbox: Outbox::load(),
        readings_set: Vec::new(),
        clear: false,
        presence_wanted: false,
        presence_sent: None,
        readings_synced: None,
        click: None,
        timer: None,
        media: None,
        media_noted: false,
        notices: Vec::new(),
        last_notice: None,
        prefetched: None,
        // 起動してすぐは会話・通知のほうを先に
        prefetch_after: Instant::now() + Duration::from_secs(60),
        words: BTreeMap::new(),
        words_tried: BTreeMap::new(),
        words_after: Instant::now() + Duration::from_secs(30),
        friends_ops: Vec::new(),
        slang_ops: Vec::new(),
        seen: Vec::new(),
        friends_last: Vec::new(),
        friends_checked: false,
    };
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(job) => w.take(job),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(job) = rx.try_recv() {
            w.take(job);
        }
        w.step();
    }
}

impl Worker {
    fn push(&self, m: Msg) {
        self.queue.lock().unwrap().push_back(m);
        ui_bridge::post(WM_APP_NOTES);
    }

    fn take(&mut self, job: Job) {
        match job {
            Job::Click { at, mode, clicks } => self.click = Some((at, mode, clicks)),
            Job::Timer { at, mode, event } => self.timer = Some((at, mode, event)),
            Job::Media { at, mode, event } => self.media = Some((at, mode, event)),
            Job::Notice { at, mode, notice } => {
                self.notices.push((at, mode, notice));
                self.last_notice = Some(Instant::now());
            }
            Job::History(ev) => {
                if self.caps.is_none_or(|c| c.sync) {
                    self.outbox.push(ev);
                }
            }
            Job::Presence => self.presence_wanted = true,
            Job::SetReading { text, reading } => {
                self.readings_set.retain(|r| r.text != text);
                self.readings_set.push(Reading { text, reading });
            }
            Job::ClearHistory => {
                self.clear = true;
                self.outbox.clear();
            }
            Job::Friends(op) => self.friends_ops.push(op),
            Job::Slang(op) => self.slang_ops.push(op),
            Job::Words(words) => {
                for w in words {
                    let k = word_key(&w.text);
                    if self
                        .words_tried
                        .get(&k)
                        .is_some_and(|t| t.elapsed() < WORDS_RETRY)
                        || sync::known(&w.text)
                    {
                        // 頼まない語は読み上げを待たせない（送る側が先に待ちに入れている）
                        sync::set_pending(&w.text, false);
                        continue;
                    }
                    // 同じ語が名前とゲームの両方で来たら、ゲーム（検索してもらえる）を残す
                    match self.words.get(&k) {
                        Some(old) if old.hint == "game" => {}
                        _ => {
                            sync::set_pending(&w.text, true);
                            self.words.insert(k, w);
                        }
                    }
                }
            }
        }
    }

    /// つながっていなければ張る（失敗したら RECONNECT_EVERY あける。`force` なら待たずに張る）。
    fn connect(&mut self, force: bool) -> Option<Caps> {
        if !self.r.is_connected() {
            if !force
                && self
                    .failed_at
                    .is_some_and(|t| t.elapsed() < RECONNECT_EVERY)
            {
                return None;
            }
            // 張り直したら、辞書の差分と友達のことを覚える設定をもらい直す（ほかの PC で変わったかもしれない）
            self.readings_synced = None;
            self.friends_checked = false;
        }
        match self.r.features(&self.mode) {
            Ok(f) => {
                self.failed_at = None;
                let caps = Caps {
                    react2: f.iter().any(|x| x == "react2"),
                    sync: f.iter().any(|x| x == "sync"),
                    readings: f.iter().any(|x| x == "readings"),
                    friends: f.iter().any(|x| x == "friends"),
                    slang: f.iter().any(|x| x == "slang"),
                    flow: f.iter().any(|x| x == "flow"),
                    media: f.iter().any(|x| x == "media"),
                };
                FRIENDS.store(if caps.friends { 2 } else { 1 }, Ordering::SeqCst);
                SLANG.store(if caps.slang { 2 } else { 1 }, Ordering::SeqCst);
                if self.caps.is_none() && !caps.sync {
                    crate::eventlog::log(
                        "[同期] サーバーが記録・辞書の同期に対応していないので、記録をためない",
                    );
                    self.outbox.disable();
                }
                self.caps = Some(caps);
                Some(caps)
            }
            Err(e) => {
                if self.failed_at.is_none() {
                    crate::eventlog::log(&format!(
                        "[同期] つながりません: {}",
                        crate::eventlog::brief(&e.to_string())
                    ));
                }
                self.failed_at = Some(Instant::now());
                None
            }
        }
    }

    fn step(&mut self) {
        self.sync_step();
        if let Some((at, mode, clicks)) = self.click.take() {
            self.do_click(at, mode, clicks);
            return;
        }
        if self.notices_ready() {
            self.do_notices();
            return;
        }
        if let Some((at, mode, event)) = self.timer.take() {
            if at.elapsed() <= self.max_age {
                self.mode = mode.clone();
                let res = self.react(&event, &mode, at);
                self.answer(ReactWhat::Timer, at, res);
            }
            return;
        }
        if let Some((at, mode, event)) = self.media.take() {
            if at.elapsed() <= self.max_age {
                // 名前を送るのは、サーバーが media を知っているときだけ（知らなければ送らずに捨てる）
                match self.connect(false) {
                    Some(c) if c.media => {
                        self.mode = mode.clone();
                        let res = self.react(&event, &mode, at);
                        self.answer(ReactWhat::Media, at, res);
                    }
                    Some(_) if !self.media_noted => {
                        self.media_noted = true;
                        crate::eventlog::log(
                            "[反応] サーバーが曲・動画へのコメント（media）に対応していないので、名前は送りません",
                        );
                    }
                    _ => {}
                }
            }
            return;
        }
        // 手が空いていたら裏の仕事（読み方の推定が先、なければ作り置き）。
        // 推定は通知をまとめて待っている間にも頼む（数秒で済み、読み上げがその答えを待っている）
        if !self.maybe_estimate() && self.notices.is_empty() {
            self.maybe_prefetch();
        }
    }

    // ── 記録・辞書（AI を通さない） ──

    fn sync_step(&mut self) {
        let presence_due = self.presence_wanted
            && self
                .presence_sent
                .is_none_or(|t| t.elapsed() >= PRESENCE_EVERY);
        let readings_due = self
            .readings_synced
            .is_none_or(|t| t.elapsed() >= READINGS_EVERY);
        let friends_check = !self.friends_checked && self.caps.is_none_or(|c| c.friends);
        let work = self.clear
            || !self.friends_ops.is_empty()
            || !self.slang_ops.is_empty()
            || friends_check
            || !self.readings_set.is_empty()
            || !self.outbox.is_empty()
            || presence_due
            || readings_due;
        if !work {
            return;
        }
        let Some(caps) = self.connect(false) else {
            return;
        };
        self.friends_step(caps);
        self.slang_step(caps);
        if !caps.sync {
            self.clear = false;
            self.readings_set.clear();
            self.presence_wanted = false;
            self.readings_synced = Some(Instant::now());
            return;
        }
        let mode = self.mode.clone();
        if self.clear {
            self.clear = false;
            let cid = self.r.new_id("s");
            let res = self
                .r
                .call(&mode, &cid, &ClientMsg::HistoryClear { id: &cid });
            let note = match res {
                Ok(_) => "出来事の記録を消しました（読み方の辞書は残っています）".to_string(),
                Err(e) => format!("出来事の記録を消せませんでした: {e}"),
            };
            crate::eventlog::log(&format!("[同期] {note}"));
            self.push(Msg::Note(Note::Info(note)));
        }
        if !self.readings_set.is_empty() {
            let items = std::mem::take(&mut self.readings_set);
            let cid = self.r.new_id("s");
            match self.r.call(
                &mode,
                &cid,
                &ClientMsg::ReadingsSet {
                    id: &cid,
                    items: &items,
                },
            ) {
                Ok(_) => crate::eventlog::log(&format!("[同期] 読み方を {} 語直した", items.len())),
                Err(e) => {
                    crate::eventlog::log(&format!("[同期] 読み方を送れませんでした: {e}"));
                    // 切れていたなら、あとでもう一度
                    if !self.r.is_connected() {
                        self.readings_set = items;
                    }
                }
            }
        }
        while !self.outbox.is_empty() {
            let events = self.outbox.peek();
            if events.is_empty() {
                break;
            }
            let cid = self.r.new_id("s");
            match self.r.call(
                &mode,
                &cid,
                &ClientMsg::HistoryAdd {
                    id: &cid,
                    events: &events,
                },
            ) {
                Ok(ServerMsg::HistoryOk {
                    added,
                    duplicates,
                    invalid,
                    ..
                }) => {
                    crate::eventlog::log(&format!(
                        "[同期] 記録 {} 件（新しく {added}・重複 {duplicates}・不正 {invalid}）",
                        events.len()
                    ));
                    self.outbox.done(events.len());
                }
                Ok(_) => break,
                Err(e) => {
                    crate::eventlog::log(&format!(
                        "[同期] 記録を送れませんでした（あとで送る）: {e}"
                    ));
                    break;
                }
            }
        }
        if presence_due {
            self.presence_wanted = false;
            let location = crate::location::current();
            if self
                .r
                .notify(&mode, &ClientMsg::Presence { location })
                .is_ok()
            {
                self.presence_sent = Some(Instant::now());
            }
        }
        if readings_due {
            let since = sync::cursor();
            let cid = self.r.new_id("s");
            match self.r.call(
                &mode,
                &cid,
                &ClientMsg::ReadingsSync {
                    id: &cid,
                    since: since.as_deref(),
                },
            ) {
                Ok(ServerMsg::Readings {
                    cursor,
                    full,
                    items,
                    ..
                }) => {
                    let n = items.len();
                    let items: Vec<(String, String)> =
                        items.into_iter().map(|i| (i.text, i.reading)).collect();
                    sync::apply_sync(full, cursor.as_deref(), &items);
                    if n > 0 || full {
                        crate::eventlog::log(&format!(
                            "[同期] 読み方の辞書: {}{n} 語（手元 {} 語）",
                            if full { "全部で " } else { "差分 " },
                            sync::dictionary_len()
                        ));
                    }
                    self.readings_synced = Some(Instant::now());
                }
                Ok(_) => self.readings_synced = Some(Instant::now()),
                Err(e) => {
                    crate::eventlog::log(&format!("[同期] 読み方の辞書をもらえませんでした: {e}"));
                    self.readings_synced = Some(Instant::now());
                }
            }
        }
    }

    // ── 友達のメモ・自動の項目（AI を通さない、friends）──

    fn friends_step(&mut self, caps: Caps) {
        use crate::friends::Op;
        if !caps.friends {
            self.friends_checked = true;
            if !self.friends_ops.is_empty() {
                self.friends_ops.clear();
                self.push(Msg::Listing(
                    "いまのつなぎ先・設定では、友達のメモ・自動の項目を使えません".into(),
                ));
            }
            return;
        }
        if !self.friends_checked {
            self.friends_checked = true;
            // トレイのチェックのために、友達のことを覚える設定だけもらう（一覧は見せない）
            if let Ok((enabled, _, _)) = self.friends_list() {
                set_friends_enabled(enabled);
            }
        }
        for op in std::mem::take(&mut self.friends_ops) {
            let res = match &op {
                Op::List => self.friends_list().map(|(enabled, items, excluded)| {
                    set_friends_enabled(enabled);
                    let text = crate::friends::format_list(enabled, &items, &excluded);
                    self.friends_last = items;
                    text
                }),
                Op::Forget(target) => self.friends_forget(target),
                Op::Exclude { name, on } => {
                    let cid = self.r.new_id("f");
                    self.friends_call(&ClientMsg::FriendsExclude {
                        id: &cid,
                        name,
                        on: *on,
                    }, &cid)
                    .map(|_| {
                        self.friends_last.clear();
                        if *on {
                            format!("「{name}」のことは覚えないようにしました（出来事の記録からも消えました）")
                        } else {
                            format!("「{name}」を覚えない人から外しました（これからの出来事で、また覚えます）")
                        }
                    })
                }
                Op::Enable(on) => {
                    let cid = self.r.new_id("f");
                    self.friends_call(&ClientMsg::FriendsSet {
                        id: &cid,
                        enabled: *on,
                    }, &cid)
                    .map(|_| {
                        set_friends_enabled(*on);
                        if *on {
                            "友達のことを覚えるようにしました".to_string()
                        } else {
                            "友達のことを覚えるのをやめました（覚えていることは消していません。消すときは /friends clear）"
                                .to_string()
                        }
                    })
                }
                Op::Clear => {
                    let cid = self.r.new_id("f");
                    self.friends_call(&ClientMsg::FriendsClear { id: &cid }, &cid)
                        .map(|_| {
                            self.friends_last.clear();
                            "覚えている友達を全部消しました（覚えない人の一覧は残っています）"
                                .to_string()
                        })
                }
                Op::MemoryForget(item) => {
                    let cid = self.r.new_id("m");
                    let ids = [item.as_str()];
                    self.friends_call(
                        &ClientMsg::MemoryDelete {
                            id: &cid,
                            ids: &ids,
                        },
                        &cid,
                    )
                    .map(|_| "その項目を忘れました".to_string())
                }
                Op::MemoryClear => {
                    let cid = self.r.new_id("m");
                    self.friends_call(
                        &ClientMsg::MemoryClear {
                            id: &cid,
                            scope: "all",
                        },
                        &cid,
                    )
                    .map(|_| "会話から覚えたことを全部消しました".to_string())
                }
                Op::Auto { kind, on } => {
                    let cid = self.r.new_id("m");
                    let label = if *kind == "rhythm" {
                        "生活リズム"
                    } else {
                        "最近のゲーム"
                    };
                    let res = if *on {
                        self.friends_call(
                            &ClientMsg::MemoryAuto {
                                id: &cid,
                                kind,
                                on: true,
                            },
                            &cid,
                        )
                    } else {
                        let ids = [if *kind == "rhythm" {
                            "a-rhythm"
                        } else {
                            "a-games"
                        }];
                        self.friends_call(
                            &ClientMsg::MemoryDelete {
                                id: &cid,
                                ids: &ids,
                            },
                            &cid,
                        )
                    };
                    res.map(|_| {
                        if *on {
                            format!("自動の項目「{label}」を戻しました")
                        } else {
                            format!(
                                "自動の項目「{label}」を止めました（戻す: /memory resume {kind}）"
                            )
                        }
                    })
                }
            };
            // 名前は出さない（件数だけ）
            crate::eventlog::log(&format!(
                "[友達] {}: {}",
                op_name(&op),
                if res.is_ok() { "ok" } else { "失敗" }
            ));
            self.push(Msg::Listing(
                res.unwrap_or_else(|e| format!("できませんでした: {e}")),
            ));
        }
    }

    // ── 語録の辞書（AI を通さない、slang）──

    fn slang_step(&mut self, caps: Caps) {
        use crate::slang::Op;
        if self.slang_ops.is_empty() {
            return;
        }
        if !caps.slang {
            self.slang_ops.clear();
            self.push(Msg::Listing(
                "いまのつなぎ先・設定では、語録（/imi）を使えません".into(),
            ));
            return;
        }
        for op in std::mem::take(&mut self.slang_ops) {
            let res = match &op {
                Op::List(filter) => self
                    .slang_list()
                    .map(|items| crate::slang::format_list(&items, filter.as_deref())),
                Op::Set { text, meaning } => self.slang_set(text, meaning).map(|_| {
                    format!(
                        "「{text}」の意味を覚えました。通知や会話に出てきたら、この意味で読みます"
                    )
                }),
                Op::Forget(text) => self.slang_set(text, "").map(|n| {
                    if n > 0 {
                        format!("「{text}」を語録から消しました")
                    } else {
                        format!("「{text}」は語録にありませんでした")
                    }
                }),
            };
            // 語・意味はログに出さない
            crate::eventlog::log(&format!(
                "[語録] {}: {}",
                match op {
                    Op::List(_) => "一覧",
                    Op::Set { .. } => "教える",
                    Op::Forget(_) => "消す",
                },
                if res.is_ok() { "ok" } else { "失敗" }
            ));
            self.push(Msg::Listing(
                res.unwrap_or_else(|e| format!("できませんでした: {e}")),
            ));
        }
    }

    fn slang_list(&mut self) -> Result<Vec<crate::protocol::SlangEntry>, String> {
        let cid = self.r.new_id("s");
        match self.friends_call(&ClientMsg::SlangList { id: &cid }, &cid)? {
            ServerMsg::Slang { items, .. } => Ok(items),
            _ => Err("一覧が届きませんでした".into()),
        }
    }

    /// 教える・消す（`meaning` が空なら消す）。変わった件数を返す。
    fn slang_set(&mut self, text: &str, meaning: &str) -> Result<u32, String> {
        let cid = self.r.new_id("s");
        let items = [crate::protocol::SlangEntry {
            text: text.to_string(),
            meaning: meaning.to_string(),
            source: String::new(),
        }];
        match self.friends_call(
            &ClientMsg::SlangSet {
                id: &cid,
                items: &items,
            },
            &cid,
        )? {
            ServerMsg::SlangOk { n, .. } => Ok(n),
            _ => Err("返事が届きませんでした".into()),
        }
    }

    fn friends_call(&mut self, msg: &ClientMsg, cid: &str) -> Result<ServerMsg, String> {
        let mode = self.mode.clone();
        self.r.call(&mode, cid, msg).map_err(|e| e.to_string())
    }

    fn friends_list(
        &mut self,
    ) -> Result<(bool, Vec<crate::protocol::Friend>, Vec<String>), String> {
        let cid = self.r.new_id("f");
        match self.friends_call(&ClientMsg::FriendsList { id: &cid }, &cid)? {
            ServerMsg::Friends {
                enabled,
                items,
                excluded,
                ..
            } => Ok((enabled, items, excluded)),
            _ => Err("一覧が届きませんでした".into()),
        }
    }

    /// `forget 番号|名前`: 直前の一覧から探す（無ければ一覧をもらい直して名前で探す）。
    fn friends_forget(&mut self, target: &str) -> Result<String, String> {
        let mut found = crate::friends::resolve(target, &self.friends_last).cloned();
        if found.is_none() && target.trim().parse::<usize>().is_err() {
            let (_, items, _) = self.friends_list()?;
            found = crate::friends::resolve(target, &items).cloned();
        }
        let Some(f) = found else {
            return Err(if target.trim().parse::<usize>().is_ok() {
                "その番号の人がいません（/friends で一覧を出してから番号を指定してください）".into()
            } else {
                format!("「{}」は覚えている友達にいません", target.trim())
            });
        };
        let cid = self.r.new_id("f");
        let ids = [f.id.clone()];
        self.friends_call(
            &ClientMsg::FriendsDelete {
                id: &cid,
                ids: &ids,
            },
            &cid,
        )?;
        self.friends_last.clear();
        Ok(format!(
            "「{}」のメモを消しました（これからの出来事で、また覚えることがあります。二度と覚えないときは /friends ignore 名前）",
            f.name
        ))
    }

    // ── 反応 ──

    /// react を頼む（答えの読みは辞書の写しに足す。この回の読み上げにも効く）。
    fn react(&mut self, event: &Value, mode: &str, at: Instant) -> Result<Vec<Line>, Error> {
        let max_age = self.max_age;
        let res = self.r.run(event, mode, &|| at.elapsed() > max_age);
        self.after_run();
        res.map(|a| self.learn(a))
    }

    fn after_run(&mut self) {
        // つながり直したなら features を見直す
        if self.r.is_connected() {
            self.connect(true);
        }
    }

    fn learn(&self, a: Answer) -> Vec<Line> {
        if !a.readings.is_empty() {
            crate::eventlog::log(&format!("[同期] 読み方を {} 語おぼえた", a.readings.len()));
            sync::learn(&a.readings);
        }
        a.lines
    }

    fn answer(&self, what: ReactWhat, at: Instant, res: Result<Vec<Line>, Error>) {
        let unsupported = matches!(res, Err(Error::Unsupported));
        let skipped = matches!(res, Err(Error::Skipped(_) | Error::Cancelled));
        self.push(Msg::React {
            what,
            at,
            result: res.map_err(|e| e.to_string()),
            unsupported,
            skipped,
        });
    }

    fn do_click(&mut self, at: Instant, mode: String, clicks: u32) {
        self.mode = mode.clone();
        // 1 回目のクリックは作り置きがあればすぐ（2 回目からは「またつついた？」を書いてもらう）
        if clicks <= 1
            && let Some((made, made_for, lines)) = self.prefetched.take()
            && made.elapsed() < PREFETCH_TTL
            // 話すキャラを切り替えたあとは、前の顔ぶれの台本を使わない
            && made_for == mode
            && !lines.is_empty()
        {
            crate::eventlog::log("[雑談] 作り置きの台本を使う");
            // この PC が使われていることはサーバーにも知らせる（presence。5 分に 1 回まで）
            self.presence_wanted = true;
            self.answer(ReactWhat::Click, at, Ok(lines));
            return;
        }
        let c = crate::proactive::probe::clock();
        let mut ev =
            crate::react::chatter_event("click", &format!("{}:{:02}", c.hour, c.minute), None);
        if self.caps.is_some_and(|c| c.react2) {
            ev["clicks"] = json!(clicks.clamp(1, 99));
        }
        let res = self.react(&ev, &mode, at);
        self.answer(ReactWhat::Click, at, res);
    }

    fn notices_ready(&self) -> bool {
        let Some(first) = self.notices.first().map(|n| n.0) else {
            return false;
        };
        self.notices.len() >= GATHER_COUNT
            || first.elapsed() >= GATHER_MAX
            || self.last_notice.is_none_or(|t| t.elapsed() >= GATHER_QUIET)
    }

    fn do_notices(&mut self) {
        let max_age = self.max_age;
        let mut got = std::mem::take(&mut self.notices);
        got.retain(|(at, _, _)| at.elapsed() <= max_age);
        let Some((at, mode, _)) = got.last().cloned() else {
            return;
        };
        self.mode = mode.clone();
        let caps = self.caps.or_else(|| self.connect(true)).unwrap_or_default();
        if !caps.react2 {
            // 古いサーバー: 1 回に 1 件（リンクのあるものを優先）
            let pick = got
                .iter()
                .rev()
                .find(|(_, _, n)| !n.urls.is_empty())
                .or(got.last());
            if let Some(ev) = pick.and_then(|(_, _, n)| crate::react::notice_event(n)) {
                let res = self.react(&ev, &mode, at);
                self.answer(ReactWhat::Notice, at, res);
            }
            return;
        }
        // フレンドはゲームごとにまとめる（届いた順）
        let mut games: BTreeMap<(String, String), (Instant, Vec<String>)> = BTreeMap::new();
        let mut order: Vec<(String, String)> = Vec::new();
        let mut rest: Vec<(Instant, &Notice)> = Vec::new();
        for (t, _, n) in &got {
            match &n.kind {
                Kind::Playing { game, appid } => {
                    let k = (game.clone(), appid.clone());
                    let e = games.entry(k.clone()).or_insert_with(|| {
                        order.push(k);
                        (*t, Vec::new())
                    });
                    if !e.1.contains(&n.sender) {
                        e.1.push(n.sender.clone());
                    }
                }
                _ => rest.push((*t, n)),
            }
        }
        for k in order {
            let (t, friends) = &games[&k];
            if let Some(ev) = crate::react::friends_event(&k.0, &k.1, friends) {
                let res = self.react(&ev, &mode, *t);
                self.answer(ReactWhat::Notice, *t, res);
            }
        }
        if !rest.is_empty() {
            let now = Instant::now();
            let items: Vec<(u64, &Notice)> = rest
                .iter()
                .map(|(t, n)| (now.duration_since(*t).as_secs(), *n))
                .collect();
            let mut ev = crate::react::notices_event(&items);
            // 前の流れ: 同じ場所に 15 分以内に届いて、もう読み上げた通知（サーバーが flow に対応しているときだけ）
            self.seen.retain(|(t, _)| t.elapsed() <= FLOW_WINDOW);
            if let Some(ev) = ev.as_mut().filter(|_| caps.flow) {
                let places: Vec<String> = rest
                    .iter()
                    .filter_map(|(_, n)| crate::react::place_key(n))
                    .collect();
                let earlier: Vec<(u64, &Notice)> = self
                    .seen
                    .iter()
                    .filter(|(_, n)| {
                        crate::react::place_key(n).is_some_and(|p| places.contains(&p))
                    })
                    .map(|(t, n)| (now.duration_since(*t).as_secs(), n))
                    .collect();
                let earlier = crate::react::earlier_items(&earlier);
                if !earlier.is_empty() {
                    crate::eventlog::log(&format!("[反応] 前の流れ {} 件を添える", earlier.len()));
                    ev["earlier"] = serde_json::Value::Array(earlier);
                }
            }
            // 今回の分を、次の回の前の流れに入れる（コメントがうまくいかなくても、読み上げは済んでいる）
            for (t, n) in &rest {
                if crate::react::place_key(n).is_some() {
                    self.seen.push((*t, (*n).clone()));
                }
            }
            if self.seen.len() > SEEN_MAX {
                self.seen.drain(..self.seen.len() - SEEN_MAX);
            }
            if let Some(ev) = ev {
                if items.len() > 1 {
                    crate::eventlog::log(&format!(
                        "[反応] 通知 {} 件をまとめてコメントを頼む",
                        items.len()
                    ));
                }
                let first = rest[0].0;
                let res = self.react(&ev, &mode, first);
                self.answer(ReactWhat::Notice, at, res);
            }
        }
    }

    // ── 読み方の推定（裏の仕事） ──

    /// 推定してもらう語があれば頼む（頼んだら true。作り置きより先）。
    fn maybe_estimate(&mut self) -> bool {
        if self.words.is_empty() || Instant::now() < self.words_after {
            return false;
        }
        let Some(caps) = self.connect(false) else {
            return false;
        };
        if !caps.readings {
            // まだ対応していないサーバー: 溜めずに捨て、しばらく見ない（つなぎ直したら見直す）
            self.words.clear();
            sync::clear_pending();
            self.words_after = Instant::now() + WORDS_BACKOFF;
            return false;
        }
        // 待っている間に、ほかの PC や react の答えで辞書に入った語は除く
        self.words.retain(|_, w| {
            let keep = !sync::known(&w.text);
            if !keep {
                sync::set_pending(&w.text, false);
            }
            keep
        });
        let words: Vec<Word> = self.words.values().take(WORDS_BATCH).cloned().collect();
        if words.is_empty() {
            return false;
        }
        self.urgent.store(false, Ordering::SeqCst);
        let urgent = Arc::clone(&self.urgent);
        let mode = self.mode.clone();
        let started = Instant::now();
        let res = self
            .r
            .estimate(&mode, &words, &|| urgent.load(Ordering::SeqCst));
        self.after_run();
        match res {
            Ok(items) => {
                sync::learn(&items);
                let now = Instant::now();
                for w in &words {
                    let k = word_key(&w.text);
                    self.words.remove(&k);
                    sync::set_pending(&w.text, false);
                    if !items.iter().any(|(t, _)| word_key(t) == k) {
                        self.words_tried.insert(k, now);
                    }
                }
                crate::eventlog::log(&format!(
                    "[同期] 読み方の推定: {} 語のうち {} 語（{:.0} 秒）",
                    words.len(),
                    items.len(),
                    started.elapsed().as_secs_f32()
                ));
                self.words_after = Instant::now();
            }
            Err(e) => {
                let wait = match e {
                    Error::Cancelled | Error::Retry(_) => WORDS_WAIT,
                    _ => WORDS_BACKOFF,
                };
                crate::eventlog::log(&format!(
                    "[同期] 読み方の推定は見送り: {}",
                    crate::eventlog::brief(&e.to_string())
                ));
                // 読み上げを待たせない（次に頼むときにまた待ちに入れる）
                for w in &words {
                    sync::set_pending(&w.text, false);
                }
                self.words_after = Instant::now() + wait;
            }
        }
        true
    }

    // ── 作り置き（裏の仕事） ──

    fn maybe_prefetch(&mut self) {
        if !self.prefetch_on
            || Instant::now() < self.prefetch_after
            || self
                .prefetched
                .as_ref()
                .is_some_and(|(t, _, _)| t.elapsed() < PREFETCH_TTL)
            || crate::proactive::probe::idle_secs() >= PREFETCH_PRESENT_SECS
        {
            return;
        }
        let Some(caps) = self.connect(false) else {
            return;
        };
        if !caps.react2 {
            self.prefetch_after = Instant::now() + Duration::from_secs(24 * 3600);
            return;
        }
        let c = crate::proactive::probe::clock();
        let mut ev =
            crate::react::chatter_event("click", &format!("{}:{:02}", c.hour, c.minute), None);
        ev["clicks"] = json!(1);
        ev["prefetch"] = json!(true);
        self.urgent.store(false, Ordering::SeqCst);
        let urgent = Arc::clone(&self.urgent);
        let mode = self.mode.clone();
        let started = Instant::now();
        let res = self.r.run(&ev, &mode, &|| urgent.load(Ordering::SeqCst));
        self.after_run();
        match res {
            Ok(a) => {
                let lines = self.learn(a);
                crate::eventlog::log(&format!(
                    "[雑談] クリック用の台本を作り置き（{} 発言、{:.0} 秒）",
                    lines.len(),
                    started.elapsed().as_secs_f32()
                ));
                self.prefetched = Some((Instant::now(), mode, lines));
                self.prefetch_after = Instant::now() + PREFETCH_RETRY;
            }
            Err(e) => {
                let wait = match e {
                    // クリック・通知が来たので譲った → 手が空いたらまた
                    Error::Cancelled => PREFETCH_RETRY,
                    Error::Retry(_) => PREFETCH_RETRY,
                    _ => PREFETCH_BACKOFF,
                };
                crate::eventlog::log(&format!(
                    "[雑談] 作り置きは見送り: {}",
                    crate::eventlog::brief(&e.to_string())
                ));
                self.prefetch_after = Instant::now() + wait;
            }
        }
    }
}

/// 語の重複を見るキー（大文字・小文字と空白の違いは同じ語）
fn word_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// ユーザーがこの PC で遊んだゲームを数える（遊び終えたとき・30 分ごとに記録にする）。
pub(super) struct PlayTracker {
    /// （ゲーム名, この区切りの始まり, 最後に前面で見た時刻）
    cur: Option<(String, Instant, Instant)>,
}

/// 前面から離れても、これより短ければ遊び続けているとみなす（Discord を見に行った間など）
const PLAY_GAP: Duration = Duration::from_secs(180);
/// 長く遊んでいるときは、この長さごとに記録する
const PLAY_CHUNK: Duration = Duration::from_secs(30 * 60);

impl PlayTracker {
    pub(super) fn new() -> Self {
        PlayTracker { cur: None }
    }

    /// 前面のゲーム（無ければ None）を渡す。記録にする分があれば（ゲーム名, 分）。
    pub(super) fn step(&mut self, game: Option<&str>, now: Instant) -> Option<(String, u64)> {
        let mut out = None;
        if let Some((name, start, seen)) = &mut self.cur {
            let same = game == Some(name.as_str());
            if same {
                *seen = now;
                if now.duration_since(*start) >= PLAY_CHUNK {
                    out = Some((name.clone(), PLAY_CHUNK.as_secs() / 60));
                    *start = now;
                }
                return out;
            }
            // 別のゲームに変わった・しばらく前面に無い → ここまでで区切る
            if game.is_some() || now.duration_since(*seen) >= PLAY_GAP {
                let mins = seen.duration_since(*start).as_secs() / 60;
                if mins >= 1 {
                    out = Some((name.clone(), mins));
                }
                self.cur = None;
            } else {
                return None;
            }
        }
        if let Some(g) = game {
            self.cur = Some((g.to_string(), now, now));
        }
        out
    }
}

/// ログ用の操作の名前（名前・中身は出さない）。
fn op_name(op: &crate::friends::Op) -> &'static str {
    use crate::friends::Op;
    match op {
        Op::List => "一覧",
        Op::Forget(_) => "メモを消す",
        Op::Exclude { on: true, .. } => "覚えない",
        Op::Exclude { on: false, .. } => "覚えない人から外す",
        Op::Enable(_) => "オン・オフ",
        Op::Clear => "全部消す",
        Op::Auto { .. } => "自動の項目",
        Op::MemoryForget(_) => "記憶の項目を消す",
        Op::MemoryClear => "記憶を全部消す",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_tracker() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut p = PlayTracker::new();
        assert_eq!(p.step(Some("A"), at(0)), None);
        assert_eq!(p.step(Some("A"), at(600)), None);
        // 少し離れても続き
        assert_eq!(p.step(None, at(660)), None);
        assert_eq!(p.step(Some("A"), at(700)), None);
        // 30 分ごとに記録
        assert_eq!(p.step(Some("A"), at(1800)), Some(("A".into(), 30)));
        // 3 分以上離れたら、最後に見たところまでで終わり
        assert_eq!(p.step(Some("A"), at(2400)), None);
        assert_eq!(p.step(None, at(2500)), None);
        assert_eq!(p.step(None, at(2600)), Some(("A".into(), 10)));
        // 別のゲームに変わったら区切る（1 分未満は記録しない）
        assert_eq!(p.step(Some("B"), at(3000)), None);
        assert_eq!(p.step(Some("C"), at(3030)), None);
        assert_eq!(p.step(Some("C"), at(3150)), None);
        assert_eq!(p.step(Some("B"), at(3160)), Some(("C".into(), 2)));
    }
}
