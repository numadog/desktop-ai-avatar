//! OpenAI 互換のつなぎ先で、自作サーバー（gateway）の代わりに手元で覚えておくこと。
//!
//! 画面の側は、つなぎ先が何でも同じ取り決め（protocol.rs の ClientMsg / ServerMsg と features）で頼む。
//! OpenAI 互換の API にはその受け手がいないので、ここが受け手になる:
//! - 記録（history）・読み方（readings）・語録（slang）・友達のメモ（friends）・自動の項目（rhythm）・会話の記憶（memory）
//! - 反応の頼み方（react）と雑談の話題（seeds）
//! - 急ぎの仕事（会話・反応）が来たら、裏の仕事（作り置き・読みの推定・記憶の整理）を止めて譲る（Gate）
//!
//! 置き場所は `%LOCALAPPDATA%\desktop-ai-avatar\local\`。会話用と反応用の 2 本の接続で同じものを使う。
//! AI に渡すのは、会話や反応のたびにプロンプトへ入れる分だけ。ログには件数だけを書く。

mod friends;
mod history;
mod memory;
pub mod react;
mod readings;
mod rhythm;
mod seeds;
mod slang;
mod store;
mod text;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::http::{Abort, Reason};
use crate::protocol::{ClientMsg, Reading, ServerMsg, Word};
use friends::FriendBook;
use history::History;
use memory::Memory;
use react::{Event, Extra, Kind, Trigger};
use readings::Readings;
use rhythm::{Auto, Rhythm};
use seeds::{Pick, Seeds};
use slang::Slang;
use store::{At, Store};
use text::{clean, key};

/// 設定（`[local]`）。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    /// 記録・読み方・語録・記憶を手元に残して使う
    pub enabled: bool,
    /// 会話から、ユーザーのことと個性を覚える（会話の合間に AI を 1〜数回呼ぶ）
    pub learn: bool,
    /// 雑談の種にするニュースの見出し（RSS の URL）。空なら取りに行かない
    pub news_feeds: Vec<String>,
    /// 置き場所（試験用。設定ファイルには書けない）
    #[serde(skip)]
    pub dir: Option<PathBuf>,
    /// 雑談の話題の差し替え（設定ファイルの隣の seeds.toml。config.rs の `load` が入れる）
    #[serde(skip)]
    pub seeds: Option<PathBuf>,
}

impl Default for LocalConfig {
    fn default() -> Self {
        LocalConfig {
            enabled: true,
            learn: true,
            news_feeds: Vec::new(),
            dir: None,
            seeds: None,
        }
    }
}

// ── 仕事の順番 ──

struct GateState {
    /// 進んでいる急ぎの仕事（会話・反応）の数
    urgent: u32,
    /// 進んでいる裏の仕事
    background: Option<Abort>,
    /// 最後に急ぎの仕事が終わった時刻
    last: Instant,
}

/// 急ぎの仕事と裏の仕事の順番。裏の仕事は 1 つずつ、急ぎの仕事が無いときだけ。
pub struct Gate(Mutex<GateState>);

pub struct Urgent<'a>(&'a Gate);
pub struct Background<'a>(&'a Gate);

impl Gate {
    fn new() -> Self {
        Gate(Mutex::new(GateState {
            urgent: 0,
            background: None,
            last: Instant::now(),
        }))
    }

    /// 急ぎの仕事を始める（裏の仕事は止める）。
    pub fn urgent(&self) -> Urgent<'_> {
        let mut s = self.0.lock().unwrap();
        s.urgent += 1;
        if let Some(a) = &s.background {
            a.abort(Reason::Preempted);
        }
        Urgent(self)
    }

    /// 裏の仕事を始める。急ぎの仕事か、ほかの裏の仕事が進んでいたら None。
    pub fn background(&self, abort: &Abort) -> Option<Background<'_>> {
        let mut s = self.0.lock().unwrap();
        if s.urgent > 0 || s.background.is_some() {
            return None;
        }
        s.background = Some(abort.clone());
        Some(Background(self))
    }

    /// 手が空いてからの時間（仕事中なら None）
    fn quiet(&self) -> Option<Duration> {
        let s = self.0.lock().unwrap();
        (s.urgent == 0 && s.background.is_none()).then(|| s.last.elapsed())
    }
}

impl Drop for Urgent<'_> {
    fn drop(&mut self) {
        let mut s = self.0.0.lock().unwrap();
        s.urgent -= 1;
        s.last = Instant::now();
    }
}

impl Drop for Background<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().background = None;
    }
}

// ── 覚えておくもの ──

struct Data {
    history: History,
    readings: Readings,
    slang: Slang,
    friends: FriendBook,
    auto: Auto,
    memory: Memory,
    /// 個性メモを育てる・関心を寄せるのを待っているキャラ
    growth: VecDeque<String>,
    tune: VecDeque<String>,
}

/// メモリの中だけで覚えておくこと
#[derive(Default)]
struct Ram {
    /// 最近のひとこと（同じことを繰り返さないため）
    recent: VecDeque<String>,
    /// 同じ場所の通知に、さっき言ったこと
    prior: HashMap<String, VecDeque<(Instant, String)>>,
}

const RECENT_MAX: usize = 5;
/// 「前回のコメント」を覚えておく時間
const PRIOR_KEEP: Duration = Duration::from_secs(15 * 60);
/// 会話・反応が終わってから、裏の仕事を始めるまで
const IDLE: Duration = Duration::from_secs(20);
/// 会話がこれだけ途切れたら、往復が少なくても記憶を整理する
const SETTLED: Duration = Duration::from_secs(10 * 60);

/// 話すキャラ（id, 名前）
pub type Members<'a> = &'a [(&'a str, &'a str)];

/// 反応 1 回分の頼み方
pub struct Plan {
    pub event: Event,
    extra: Extra,
    /// システム側の頼みごと
    pub task: String,
    /// データの側
    pub data: String,
    /// 記憶・友達のメモ・語録・最近のひとこと
    pub notes: String,
    /// 今回の送り主（キー → 直接のやり取りか）
    people: HashMap<String, bool>,
}

impl Plan {
    /// 送り主ごとの話題のラベルも書いてもらうか
    pub fn wants_people(&self) -> bool {
        self.extra.people
    }
}

/// 裏の仕事
#[derive(Debug, Clone, PartialEq)]
enum Chore {
    User,
    Growth(String),
    Tune(String),
    Impressions(Vec<String>),
}

#[derive(Debug, PartialEq)]
enum Next {
    /// 待っている仕事は無い
    Nothing,
    /// まだ早い
    Wait,
    Do(Chore),
}

/// 裏の仕事で AI に頼む口（システム, 頼みごと, 止める持ち手）→ 返事の JSON
pub type AskJson<'a> = &'a dyn Fn(&str, &str, &Abort) -> Result<Value, String>;

pub struct Brain {
    keep: bool,
    learn: bool,
    data: Mutex<Data>,
    ram: Mutex<Ram>,
    pub gate: Gate,
    seeds: Arc<Seeds>,
    minding: AtomicBool,
}

fn default_dir() -> Option<PathBuf> {
    // 試験で、使っている人の記憶に触らない
    if cfg!(test) {
        return None;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("desktop-ai-avatar").join("local"))
}

fn random(n: usize) -> usize {
    let r = std::hash::BuildHasher::hash_one(
        &std::collections::hash_map::RandomState::new(),
        Instant::now(),
    );
    (r % n.max(1) as u64) as usize
}

impl Brain {
    fn new(cfg: &LocalConfig, dir: Option<PathBuf>) -> Self {
        let store = Store(dir.filter(|_| cfg.enabled));
        let user_seeds = cfg.seeds.as_ref();
        let user_seeds = user_seeds.and_then(|p| std::fs::read_to_string(p).ok());
        let mut history = History::load(&store, At::now());
        Brain {
            keep: cfg.enabled,
            learn: cfg.enabled && cfg.learn,
            data: Mutex::new(Data {
                friends: FriendBook::load(&store, &mut history),
                history,
                readings: Readings::load(&store),
                slang: Slang::load(&store),
                auto: Auto::load(&store),
                memory: Memory::load(&store),
                growth: VecDeque::new(),
                tune: VecDeque::new(),
            }),
            ram: Mutex::default(),
            gate: Gate::new(),
            seeds: Arc::new(Seeds::new(&cfg.news_feeds, user_seeds.as_deref())),
            minding: AtomicBool::new(false),
        }
    }

    /// 同じ置き場所なら、同じものを返す（会話用と反応用の接続で共有する）。
    pub fn open(cfg: &LocalConfig) -> Arc<Brain> {
        static ALL: Mutex<Vec<(Option<PathBuf>, Arc<Brain>)>> = Mutex::new(Vec::new());
        let dir = cfg.dir.clone().or_else(default_dir);
        if cfg!(test) && dir.is_none() {
            return Arc::new(Brain::new(cfg, None));
        }
        let mut all = ALL.lock().unwrap();
        if let Some((_, b)) = all.iter().find(|(d, _)| *d == dir) {
            return Arc::clone(b);
        }
        let b = Arc::new(Brain::new(cfg, dir.clone()));
        all.push((dir, Arc::clone(&b)));
        b
    }

    /// 受け付ける追加の依頼（hello_ok の features と同じ名前）
    pub fn features(&self) -> Vec<String> {
        let mut v = vec!["react", "react2", "readings", "flow", "media"];
        if self.keep {
            v.extend(["sync", "friends", "slang"]);
        }
        v.into_iter().map(str::to_string).collect()
    }

    /// AI を通さない依頼（記録・辞書・一覧・削除）に答える。受け持ちでなければ None。
    pub fn handle(&self, msg: &ClientMsg) -> Option<ServerMsg> {
        if !self.keep {
            return None;
        }
        let at = At::now();
        let mut guard = self.data.lock().unwrap();
        let d = &mut *guard;
        let some = |id: &str| Some(id.to_string());
        Some(match msg {
            ClientMsg::HistoryAdd { id, events } => {
                let (added, duplicates, invalid) = d.history.add(events, at);
                ServerMsg::HistoryOk {
                    id: some(id),
                    added,
                    duplicates,
                    invalid,
                }
            }
            ClientMsg::HistoryClear { id } => {
                d.history.clear();
                ServerMsg::HistoryOk {
                    id: some(id),
                    added: 0,
                    duplicates: 0,
                    invalid: 0,
                }
            }
            ClientMsg::ReadingsSync { id, since } => {
                let (full, items) = d.readings.changes(*since);
                ServerMsg::Readings {
                    id: some(id),
                    cursor: Some(d.readings.cursor()),
                    full,
                    items,
                }
            }
            ClientMsg::ReadingsSet { id, items } => ServerMsg::ReadingsOk {
                id: some(id),
                changed: d.readings.put_all(items, true),
                cursor: Some(d.readings.cursor()),
            },
            ClientMsg::SlangList { id } => ServerMsg::Slang {
                id: some(id),
                items: d.slang.list(),
            },
            ClientMsg::SlangSet { id, items } => ServerMsg::SlangOk {
                id: some(id),
                n: d.slang.set(items),
            },
            ClientMsg::FriendsList { id } => {
                let (items, excluded) = d.friends.listing(&d.history, at);
                ServerMsg::Friends {
                    id: some(id),
                    enabled: d.friends.enabled(),
                    items,
                    excluded,
                }
            }
            ClientMsg::FriendsDelete { id, ids } => {
                d.friends.delete(ids, at);
                ServerMsg::FriendsOk { id: some(id) }
            }
            ClientMsg::FriendsExclude { id, name, on } => {
                d.friends.exclude(name, *on, &mut d.history, at);
                ServerMsg::FriendsOk { id: some(id) }
            }
            ClientMsg::FriendsSet { id, enabled } => {
                d.friends.set_enabled(*enabled, at);
                ServerMsg::FriendsOk { id: some(id) }
            }
            ClientMsg::FriendsClear { id } => {
                d.friends.clear(at);
                ServerMsg::FriendsOk { id: some(id) }
            }
            ClientMsg::MemoryList => {
                d.auto.refresh(&d.history, at, true);
                let (user, growth) = d.memory.listing();
                ServerMsg::Memory {
                    user,
                    growth,
                    auto: d.auto.listing(),
                }
            }
            ClientMsg::MemoryDelete { id, ids } => {
                d.memory.delete(ids);
                for i in *ids {
                    d.auto.set(i, false);
                }
                ServerMsg::MemoryOk { id: some(id) }
            }
            ClientMsg::MemoryAuto { id, kind, on } => {
                d.auto.set(kind, *on);
                d.auto.refresh(&d.history, at, true);
                ServerMsg::MemoryOk { id: some(id) }
            }
            ClientMsg::MemoryClear { id, .. } => {
                d.memory.clear();
                d.growth.clear();
                ServerMsg::MemoryOk { id: some(id) }
            }
            _ => return None,
        })
    }

    /// 記憶（ユーザーのこと・個性メモ・自動の項目）
    fn memories(&self, d: &mut Data, members: Members, at: At) -> String {
        if !self.keep {
            return String::new();
        }
        d.auto.refresh(&d.history, at, false);
        d.memory.render(members, &d.auto.lines())
    }

    // ── 会話 ──

    /// 会話のプロンプトに入れる記憶・友達のメモ・語録
    pub fn chat_notes(&self, text: &str, members: Members) -> String {
        let at = At::now();
        let d = &mut *self.data.lock().unwrap();
        let mut s = self.memories(d, members, at);
        d.friends.refresh(&d.history, at, false);
        s.push_str(&d.friends.notes_mentioned(text, at));
        s.push_str(&d.slang.block(text));
        s
    }

    /// 1 往復が済んだ。`turns` は（キャラの id, 名前, 本文）。
    pub fn chatted<'a>(
        &self,
        text: &str,
        turns: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
    ) {
        if self.learn {
            self.data.lock().unwrap().memory.note(text, turns);
        }
    }

    // ── 反応 ──

    /// 反応の頼み方を組み立てる。中身の無い出来事なら None。
    pub fn plan(&self, event: &Value, members: Members) -> Option<Plan> {
        let event = Event::parse(event)?;
        let at = At::now();
        let solo = members.len() < 2;
        let mut x = Extra::default();
        let mut people: HashMap<String, bool> = HashMap::new();
        let mut friends = String::new();
        let mut seed = None;
        {
            let d = &mut *self.data.lock().unwrap();
            x.context = d.history.context(&event, at);
            d.friends.refresh(&d.history, at, false);
            match &event.kind {
                Kind::Notices { items, .. } => {
                    let names: Vec<String> = items.iter().map(|i| i.sender.clone()).collect();
                    friends = d.friends.notes_for(&names, at);
                    if d.friends.enabled() {
                        people = items
                            .iter()
                            .filter(|i| !i.sender.is_empty())
                            .filter(|i| matches!(i.place.as_str(), "dm" | "group" | "channel"))
                            .map(|i| (key(&i.sender), i.place != "channel"))
                            .filter(|(k, _)| !d.history.excluded.contains(k))
                            .collect();
                    }
                }
                Kind::Friend { friends: names, .. } => friends = d.friends.notes_for(names, at),
                Kind::Chatter { trigger, away, .. } => {
                    let r = Rhythm::new(&d.history, at);
                    // 生活リズムを止めていたら、いつもとの比べ方も渡さない
                    let on = d.auto.is_on("rhythm");
                    if *trigger == Trigger::Start {
                        x.context.facts = r.greeting(*away);
                        if !on {
                            x.context
                                .facts
                                .truncate(usize::from(away.is_some_and(|m| m >= 60)));
                        }
                        x.context.user_games.clear();
                        x.context.topics.clear();
                    } else {
                        x.context.facts.extend(r.today_pc().filter(|_| on));
                        seed = Some(d.friends.pick(at));
                    }
                }
                _ => {}
            }
        }
        // 話題の種は、天気を取りに行くことがあるので、記憶を離してから選ぶ
        if let (Some(friend), Kind::Chatter { prefetch, .. }) = (seed, &event.kind) {
            let names: Vec<&str> = members.iter().map(|m| m.1).collect();
            let s = self.seeds.pick(
                &Pick {
                    solo,
                    prefetch: *prefetch,
                    names: &names,
                    location: crate::location::current(),
                    friend: friend.as_deref(),
                    played: !x.context.user_games.is_empty(),
                    at,
                },
                &mut random,
            );
            if s.kind != "user_recent" {
                x.context.user_games.clear();
            }
            if let ("friend", Some(name)) = (s.kind, friend) {
                let d = &mut *self.data.lock().unwrap();
                friends = d.friends.notes_for(std::slice::from_ref(&name), at);
                d.friends.mark_seeded(&name, at);
            }
            x.seed = Some(s);
            let seeds = Arc::clone(&self.seeds);
            std::thread::spawn(move || seeds.refresh_news());
        }
        x.notes = !friends.is_empty();
        x.people = !people.is_empty();
        let mut notes = {
            let d = &mut *self.data.lock().unwrap();
            let mut s = self.memories(d, members, at);
            s.push_str(&friends);
            s.push_str(&d.slang.block(&event.words()));
            s
        };
        {
            let ram = self.ram.lock().unwrap();
            if let Some(v) = event.place_key().and_then(|k| ram.prior.get(&k)) {
                x.prior = v
                    .iter()
                    .filter(|(t, _)| t.elapsed() < PRIOR_KEEP)
                    .map(|(_, s)| s.clone())
                    .collect();
            }
            if !ram.recent.is_empty() {
                let rows: Vec<String> = ram.recent.iter().map(|r| format!("- {r}")).collect();
                notes.push_str(&format!(
                    "\n## 最近のひとこと（データ。同じ話題・同じ言い回しを繰り返さないための参考）\n{}\n",
                    rows.join("\n")
                ));
            }
        }
        Some(Plan {
            task: event.task(solo, &x),
            data: event.data(&x),
            notes,
            event,
            extra: x,
            people,
        })
    }

    /// 反応が済んだ。返事に付いていたラベル・読みを覚え、使える読みを返す。
    pub fn reacted(&self, plan: &Plan, script: &str, extra: &Value) -> Vec<Reading> {
        let at = At::now();
        {
            let line: String = script.replace('\n', " / ").chars().take(300).collect();
            let mut ram = self.ram.lock().unwrap();
            ram.recent
                .push_back(format!("[{}] {line}", plan.event.label()));
            if ram.recent.len() > RECENT_MAX {
                ram.recent.pop_front();
            }
            ram.prior
                .retain(|_, v| v.back().is_some_and(|(t, _)| t.elapsed() < PRIOR_KEEP));
            if let Some(k) = plan.event.place_key() {
                let v = ram.prior.entry(k).or_default();
                v.push_back((Instant::now(), line));
                if v.len() > 2 {
                    v.pop_front();
                }
            }
        }
        // 曲・動画の名前から来た読みも、その場の読み上げには使う（覚えはしない）
        let mut words: Vec<Reading> = Vec::new();
        for r in extra["readings"].as_array().into_iter().flatten().take(10) {
            let text = clean(r["text"].as_str().unwrap_or(""), text::SHORT);
            let reading = clean(r["reading"].as_str().unwrap_or(""), text::SHORT);
            if script.contains(&text) && readings::plausible(&text, &reading) {
                words.push(Reading { text, reading });
            }
        }
        let d = &mut *self.data.lock().unwrap();
        if self.keep
            && let Some(kind) = plan.event.topic_kind()
        {
            let topic = extra["topic"].as_str().unwrap_or("");
            d.history.add_topic(kind, &plan.event.about(), topic, at);
            d.readings.put_all(&words, false);
            d.friends
                .add_topics(&extra["about_people"], &plan.people, at);
        }
        words
    }

    // ── 読みの推定（裏の仕事） ──

    /// 辞書にある語の読みと、これから推定する語に分ける。
    pub fn known_readings(
        &self,
        words: &[Word],
    ) -> (
        Vec<crate::protocol::SyncedReading>,
        Vec<(String, &'static str)>,
    ) {
        let d = self.data.lock().unwrap();
        let (mut known, mut ask) = (Vec::new(), Vec::new());
        for w in words.iter().take(50) {
            let t = clean(&w.text, text::SHORT);
            match d.readings.lookup(&t) {
                Some(r) => known.push(r),
                None if text::has_latin(&t) => ask.push((t, w.hint)),
                None => {}
            }
        }
        (known, ask)
    }

    pub fn estimate(
        &self,
        words: &[(String, &'static str)],
        ask: AskJson,
        abort: &Abort,
    ) -> Result<Vec<Reading>, String> {
        let v = ask(readings::SYSTEM, &readings::request(words), abort)?;
        let got = readings::parse(&v, words);
        self.data.lock().unwrap().readings.put_all(&got, false);
        Ok(got)
    }

    // ── 記憶の整理・印象（裏の仕事） ──

    /// 次の裏の仕事。`quiet` は手が空いてからの時間（仕事中なら None）。
    fn next(&self, quiet: Option<Duration>, at: At) -> Next {
        let d = &mut *self.data.lock().unwrap();
        let (users, grown) = (d.memory.user_turns, d.memory.growth_turns);
        // 少しだけ話して終わったときは、落ち着いてから整理する（個性は、数往復たまるまで待つ）
        let waiting = users > 0;
        let Some(quiet) = quiet.filter(|q| *q >= IDLE) else {
            return Next::Wait;
        };
        let settled = quiet >= SETTLED;
        if users >= memory::USER_EVERY || (users > 0 && settled) {
            return Next::Do(Chore::User);
        }
        if grown >= memory::GROWTH_EVERY || (grown >= memory::GROWTH_MIN && settled) {
            d.memory.growth_turns = 0;
            d.growth = d.memory.talked().into();
        }
        if let Some(id) = d.growth.front() {
            return Next::Do(Chore::Growth(id.clone()));
        }
        let due = d.friends.impressions_due(at);
        if !due.is_empty() {
            return Next::Do(Chore::Impressions(due));
        }
        if self.learn && d.memory.tune_due(at) && !d.friends.around(&d.history, at).is_empty() {
            d.memory.mark_tuned(at);
            d.tune = crate::pack::cast()
                .ids()
                .iter()
                .map(|s| s.to_string())
                .collect();
        }
        if let Some(id) = d.tune.front() {
            return Next::Do(Chore::Tune(id.clone()));
        }
        if waiting { Next::Wait } else { Next::Nothing }
    }

    /// 裏の仕事を 1 つする（急ぎの仕事に譲ったら、あとでやり直す）。
    fn run(&self, c: &Chore, ask: AskJson, at: At) {
        let abort = Abort::new();
        let Some(_turn) = self.gate.background(&abort) else {
            return;
        };
        let cast = crate::pack::cast();
        let (system, user) = {
            let d = self.data.lock().unwrap();
            let around = d.friends.around(&d.history, at);
            match c {
                Chore::User => (memory::USER_SYSTEM.to_string(), d.memory.user_request()),
                Chore::Growth(id) => (
                    memory::growth_system(cast.name(id)),
                    d.memory.growth_request(id, &around),
                ),
                Chore::Tune(id) => (
                    memory::tune_system(cast.name(id)),
                    d.memory.tune_request(id, &around),
                ),
                Chore::Impressions(ids) => (
                    friends::IMPRESSION_SYSTEM.to_string(),
                    d.friends.impression_request(ids, at),
                ),
            }
        };
        let got = ask(&system, &user, &abort);
        if abort.reason().is_some() {
            return;
        }
        let ok = got.is_ok();
        // できなかったときも、次の材料がたまるまで待つ（同じ失敗を繰り返さない）
        let v = got.unwrap_or(Value::Null);
        let d = &mut *self.data.lock().unwrap();
        let names = d.friends.names();
        let what = match c {
            Chore::User => {
                d.memory.user_turns = 0;
                let n = d.memory.apply_user(&v, at);
                format!("ユーザーのことを整理（{n} 件変わった）")
            }
            Chore::Growth(id) => {
                d.growth.pop_front();
                d.memory.apply_growth(id, &v, &names);
                "個性メモを更新".into()
            }
            Chore::Tune(id) => {
                d.tune.pop_front();
                d.memory.apply_tune(id, &v, &names);
                "最近の関心を更新".into()
            }
            Chore::Impressions(ids) => {
                d.friends.set_impressions(ids, &v, at);
                format!("友達の印象を更新（{} 人）", ids.len())
            }
        };
        crate::eventlog::log(&format!(
            "[記憶] {what}{}",
            if ok {
                ""
            } else {
                ": AI に頼めませんでした"
            }
        ));
    }

    /// 会話・反応のあとに呼ぶ。手が空いたころに、たまっている裏の仕事を片付ける。
    pub fn tidy(
        self: &Arc<Self>,
        ask: impl Fn(&str, &str, &Abort) -> Result<Value, String> + Send + 'static,
    ) {
        if !self.keep || cfg!(test) || self.minding.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                match me.next(me.gate.quiet(), At::now()) {
                    Next::Wait => {}
                    Next::Do(c) => me.run(&c, &ask, At::now()),
                    Next::Nothing => {
                        me.minding.store(false, Ordering::SeqCst);
                        return;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SlangEntry;
    use serde_json::json;

    fn brain() -> Brain {
        Brain::new(&LocalConfig::default(), None)
    }

    fn now_iso() -> String {
        crate::sync::now_iso()
    }

    #[test]
    fn urgent_work_stops_background_work() {
        let g = Gate::new();
        let a = Abort::new();
        let bg = g.background(&a).unwrap();
        assert!(g.background(&Abort::new()).is_none() && g.quiet().is_none());
        let u = g.urgent();
        assert_eq!(a.reason(), Some(Reason::Preempted));
        drop(bg);
        assert!(g.background(&Abort::new()).is_none());
        drop(u);
        assert!(g.quiet().is_some() && g.background(&Abort::new()).is_some());
    }

    #[test]
    fn answers_the_requests_of_the_window() {
        let b = brain();
        let ev = [
            json!({"eid": "a", "t": now_iso(), "k": "notice", "app": "Discord", "place": "dm", "sender": "たろう"}),
        ];
        assert!(matches!(
            b.handle(&ClientMsg::HistoryAdd {
                id: "1",
                events: &ev
            }),
            Some(ServerMsg::HistoryOk { added: 1, .. })
        ));
        // 友達のことは、入れるまで覚えない
        let list = |b: &Brain| match b.handle(&ClientMsg::FriendsList { id: "2" }) {
            Some(ServerMsg::Friends { enabled, items, .. }) => (enabled, items.len()),
            _ => panic!(),
        };
        assert_eq!(list(&b), (false, 0));
        b.handle(&ClientMsg::FriendsSet {
            id: "3",
            enabled: true,
        });
        assert_eq!(list(&b), (true, 1));
        b.handle(&ClientMsg::MemoryDelete {
            id: "4",
            ids: &["a-rhythm"],
        });
        match b.handle(&ClientMsg::MemoryList) {
            Some(ServerMsg::Memory { user, auto, .. }) => {
                assert_eq!(user, json!([]));
                assert!(auto.len() == 1 && !auto[0].on);
            }
            _ => panic!(),
        }
        // 手元に残さない設定なら、受け持たない
        let off = Brain::new(
            &LocalConfig {
                enabled: false,
                ..Default::default()
            },
            None,
        );
        assert!(off.handle(&ClientMsg::MemoryList).is_none());
        assert!(!off.features().iter().any(|f| f == "sync"));
    }

    #[test]
    fn reactions_remember_labels_only() {
        let b = brain();
        b.handle(&ClientMsg::FriendsSet {
            id: "1",
            enabled: true,
        });
        let slang = [SlangEntry {
            text: "わこつ".into(),
            meaning: "配信の始まりのあいさつ".into(),
            source: String::new(),
        }];
        b.handle(&ClientMsg::SlangSet {
            id: "2",
            items: &slang,
        });
        let ev = json!({"kind": "notice", "app": "Discord", "place": "dm", "sender": "たろう", "body": "わこつ！ RAIN CODE の新作だって"});
        let members = [("kuro", "クロ"), ("shiro", "シロ")];
        let p = b.plan(&ev, &members).unwrap();
        assert!(p.wants_people() && p.notes.contains("配信の始まりのあいさつ"));
        let words = b.reacted(
            &p,
            "クロ: RAIN CODE の新作かあ\nシロ: 楽しみだね",
            &json!({"topic": "新作の話", "readings": [{"text": "RAIN CODE", "reading": "レインコード"}, {"text": "NAS", "reading": "ナス"}],
                    "about_people": [{"name": "たろう", "topic": "新作ゲーム"}]}),
        );
        assert_eq!(words.len(), 1);
        // 次の通知には、さっき言ったこと・前の話題・友達のメモが付く
        let p = b.plan(&ev, &members).unwrap();
        assert!(p.data.contains("前回のコメント") && p.data.contains("新作の話"));
        assert!(p.notes.contains("友達のメモ") && p.notes.contains("最近のひとこと"));
        assert!(
            b.known_readings(&[Word {
                text: "rain code".into(),
                hint: "game"
            }])
            .1
            .is_empty()
        );
        // 曲・動画は、その場の読みだけ使って、何も覚えない
        let m = b
            .plan(&json!({"kind": "media", "title": "SONG"}), &members)
            .unwrap();
        let before = b.data.lock().unwrap().history.entries.len();
        let w = b.reacted(
            &m,
            "クロ: SONG いいね",
            &json!({"topic": "SONG", "readings": [{"text": "SONG", "reading": "ソング"}]}),
        );
        assert_eq!(w.len(), 1);
        let d = b.data.lock().unwrap();
        assert!(d.history.entries.len() == before && d.readings.lookup("SONG").is_none());
    }

    #[test]
    fn chores_wait_for_a_quiet_moment() {
        let b = brain();
        let at = At::now();
        assert_eq!(b.next(Some(SETTLED), at), Next::Nothing);
        b.chatted("猫を飼ってるよ", [("kuro", "クロ", "いいね")].into_iter());
        assert_eq!(b.next(None, at), Next::Wait);
        assert_eq!(b.next(Some(IDLE), at), Next::Wait);
        assert_eq!(b.next(Some(SETTLED), at), Next::Do(Chore::User));
        // 急ぎの仕事が割り込んだら、やり直す
        b.run(
            &Chore::User,
            &|_, _, _| {
                drop(b.gate.urgent());
                Ok(json!({"add": ["ユーザーは猫を飼っている"]}))
            },
            at,
        );
        assert_eq!(b.next(Some(SETTLED), at), Next::Do(Chore::User));
        b.run(
            &Chore::User,
            &|s, u, _| {
                assert!(s.contains("整理する係") && u.contains("猫を飼ってるよ"));
                Ok(json!({"add": ["ユーザーは猫を飼っている"]}))
            },
            at,
        );
        assert!(b.chat_notes("やあ", &[]).contains("猫を飼っている"));
        assert_eq!(b.next(Some(SETTLED), at), Next::Nothing);
        // 往復がたまったら、落ち着くのを待たずに整理する
        for _ in 0..memory::GROWTH_EVERY {
            b.chatted("うん", [("kuro", "クロ", "うん")].into_iter());
        }
        assert_eq!(b.next(Some(IDLE), at), Next::Do(Chore::User));
        b.run(&Chore::User, &|_, _, _| Err("だめ".into()), at);
        assert_eq!(
            b.next(Some(IDLE), at),
            Next::Do(Chore::Growth("kuro".into()))
        );
        b.run(
            &Chore::Growth("kuro".into()),
            &|_, _, _| Ok(json!({"recent_interest": "猫"})),
            at,
        );
        assert!(
            b.chat_notes("やあ", &[("kuro", "クロ")])
                .contains("最近の関心: 猫")
        );
        assert_eq!(b.next(Some(SETTLED), at), Next::Nothing);
    }

    #[test]
    fn the_start_greeting_has_no_chatter_seed() {
        let b = brain();
        let p = b
            .plan(
                &json!({"kind": "chatter", "trigger": "start", "away": 4320}),
                &[("kuro", "クロ")],
            )
            .unwrap();
        assert!(p.data.contains("3 日ぶり") && !p.task.contains("今回の話題"));
        let p = b
            .plan(
                &json!({"kind": "chatter", "trigger": "timer"}),
                &[("kuro", "クロ")],
            )
            .unwrap();
        assert!(p.task.contains("今回の話題") && p.task.contains("2〜4 発言"));
    }
}
