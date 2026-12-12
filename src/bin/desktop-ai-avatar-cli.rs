//! desktop-ai-avatar-cli — コンソール版（対話・`--once`）。常駐版（desktop-ai-avatar）と同じ部品を使う。
//! 試験や不具合調べ用。アバター・読み上げ・相づちも動く。

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use desktop_ai_avatar::notify::{self, wpn};
use desktop_ai_avatar::proactive::{Event, lines, probe};
use desktop_ai_avatar::session::{self, Note, phase_text};
use desktop_ai_avatar::stt;
use desktop_ai_avatar::{config, mic};

const HELP: &str = "\
desktop-ai-avatar-cli — デスクトップのキャラクターと AI で話す（コンソール版）

使い方:
  desktop-ai-avatar-cli [オプション]              対話モード
  desktop-ai-avatar-cli --once \"質問\" [オプション]  1 回だけ聞いて、読み上げが終わったら終了

セットアップの確かめ:
  --doctor           設定・キャラクター・AI・声・聞き取りを順に調べ、直すところを表示する（NG があれば終了コード 1）
  --no-ai            --doctor で AI に話しかけない
  --show-prompt      会話のときに AI に渡すプロンプト（人格と決まり。記憶は除く）を表示する

オプション:
  --host <名前>      gateway のとき: ~/.ssh/config の Host
  --mode <モード>    duo（全員で）か、キャラの id（その人だけ。パックのフォルダ名）
  --no-voice         読み上げない（相づちも鳴らさない）
  --no-avatar        アバターを出さない
  --deep             思考の上限なし（--once のとき）
  --listen           マイクで 1 回聞き取って、文字を表示して終わる（聞き取りの試験用。サーバーにはつながない）
  --mic <名前>       使うマイク（名前の一部でよい。例 \"NVIDIA Broadcast\"）。--list-mics で一覧
  --list-mics        つながっているマイクの一覧を出して終わる
  --watch <秒>       自分から話す機能が見ているもの（時刻・操作していない秒・前面のゲーム）を 5 秒ごとに出す
  --say <出来事>     自分から話す台本を 1 つ読み上げて終わる（サーバーにはつながない）。
                     出来事: time / welcome / game / long / chatter
  --notice-apps      Windows の通知センターに通知が残っているアプリの ID と件数（設定の [notify.apps] に書く ID を探す用）
  --notices <秒>     届いた通知を、読み上げる形にして表示する（声は出さない。中身も表示するので人前では使わない）
  --steam <秒>       Steam のフレンドを 1 分ごとに見て、遊び始めた人を読み上げる形で表示する（声は出さない）
  --steam-list       Steam のフレンド全員の、いまの状態とゲームを一覧にする（名前も出るので人前では使わない）
  --react <出来事>  AI に反応（台本）を頼んで表示する（声は出さない。react の確かめ用）。
                     出来事: click / timer / \"notice:本文\"（URL を含めるとリンク先へのコメント）/ \"game:ゲーム名\"
                     / \"notices:本文|本文|…\"（届いた通知のまとめ）
  --yomi \"言葉 よみ\"  読み方の辞書を直す。読みを省くと消す。\"?\" ならいまの辞書を一覧にする
  --guess \"game:RAIN CODE|name:taro_123|GG\"  読みを AI に推定してもらう（辞書にも入る。種類は game / name / word、省くと word）
  --location         天気の話題に送る場所を確かめる（Windows の位置情報と設定の地域。座標は出さず、いちばん近い都道府県だけ）
  --media            鳴っている曲・動画を Windows から読めるか確かめる（画面に出すだけ）
  --walk <秒>        アバターを歩き回らせて、その間の CPU 時間とメモリ（ワーキングセット）を測る（サーバーにはつながない）
  --config <パス>    設定ファイル（既定 %APPDATA%\\desktop-ai-avatar\\config.toml、ポータブル版は data\\config.toml）
  -h, --help         この説明

対話モードのコマンド:
  /new               新しい会話を始める（前の話を引き継がない）
  /mode <モード>     duo かキャラの id に切り替える（アバターの右クリックでも切り替えられる）
  /deep <質問>       この質問だけ思考の上限なしで聞く
  /mic               マイクで話しかける（話し終わって黙ると送る）
  /memory            キャラが覚えていること（記憶）を表示
  /ping              接続の確認
  /quit              終了
";

struct Args {
    config: Option<PathBuf>,
    host: Option<String>,
    mode: Option<String>,
    no_voice: bool,
    no_avatar: bool,
    deep: bool,
    once: Option<String>,
    listen: bool,
    mic: Option<String>,
    list_mics: bool,
    watch: Option<u64>,
    say: Option<String>,
    notice_apps: bool,
    notices: Option<u64>,
    steam: Option<u64>,
    steam_list: bool,
    react: Option<String>,
    yomi: Option<String>,
    guess: Option<String>,
    location: bool,
    media: bool,
    walk: Option<u64>,
    doctor: bool,
    no_ai: bool,
    show_prompt: bool,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut a = Args {
        config: None,
        host: None,
        mode: None,
        no_voice: false,
        no_avatar: false,
        deep: false,
        once: None,
        listen: false,
        mic: None,
        list_mics: false,
        watch: None,
        say: None,
        notice_apps: false,
        notices: None,
        steam: None,
        steam_list: false,
        react: None,
        yomi: None,
        guess: None,
        location: false,
        media: false,
        walk: None,
        doctor: false,
        no_ai: false,
        show_prompt: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} の値がありません"));
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--config" => a.config = Some(PathBuf::from(value("--config")?)),
            "--host" => a.host = Some(value("--host")?),
            "--mode" => a.mode = Some(value("--mode")?),
            "--once" => a.once = Some(value("--once")?),
            "--no-voice" => a.no_voice = true,
            "--no-avatar" => a.no_avatar = true,
            "--deep" => a.deep = true,
            "--listen" => a.listen = true,
            "--mic" => a.mic = Some(value("--mic")?),
            "--list-mics" => a.list_mics = true,
            "--watch" => {
                a.watch = Some(
                    value("--watch")?
                        .parse()
                        .map_err(|_| "--watch には秒数を書きます".to_string())?,
                )
            }
            "--say" => a.say = Some(value("--say")?),
            "--notice-apps" => a.notice_apps = true,
            "--notices" => {
                a.notices = Some(
                    value("--notices")?
                        .parse()
                        .map_err(|_| "--notices には秒数を書きます".to_string())?,
                )
            }
            "--steam-list" => a.steam_list = true,
            "--react" => a.react = Some(value("--react")?),
            "--yomi" => a.yomi = Some(value("--yomi")?),
            "--guess" => a.guess = Some(value("--guess")?),
            "--location" => a.location = true,
            "--media" => a.media = true,
            "--doctor" => a.doctor = true,
            "--no-ai" => a.no_ai = true,
            "--show-prompt" => a.show_prompt = true,
            "--walk" => {
                a.walk = Some(
                    value("--walk")?
                        .parse()
                        .map_err(|_| "--walk には秒数を書きます".to_string())?,
                )
            }
            "--steam" => {
                a.steam = Some(
                    value("--steam")?
                        .parse()
                        .map_err(|_| "--steam には秒数を書きます".to_string())?,
                )
            }
            other => return Err(format!("知らないオプションです: {other}（--help で説明）")),
        }
    }
    Ok(Some(a))
}

fn valid_mode(m: &str) -> bool {
    desktop_ai_avatar::pack::cast().is_mode(m)
}

fn modes_text() -> String {
    let c = desktop_ai_avatar::pack::cast();
    let mut v = vec![desktop_ai_avatar::pack::ENSEMBLE.to_string()];
    v.extend(c.ids().iter().map(|s| s.to_string()));
    v.join(" / ")
}

/// 知らせを文字で表示する。
fn print_note(n: Note) {
    match n {
        Note::Connecting(h) => eprintln!("（{h} に接続しています…）"),
        Note::Connected(_) => {}
        Note::Status {
            phase,
            detail,
            elapsed,
        } => println!(
            "  … {}（{elapsed:.0} 秒）",
            phase_text(&phase, detail.as_deref())
        ),
        Note::Turn {
            name,
            text,
            emotion,
            ..
        } => match emotion.as_deref() {
            Some(e) if e != "neutral" => println!("{name}（{e}）: {text}"),
            _ => println!("{name}: {text}"),
        },
        Note::Done {
            sources,
            seconds,
            context_reset,
        } => {
            for s in &sources {
                println!("  出典: {s}");
            }
            if context_reset {
                println!(
                    "  （サーバーが再起動などで前の話を覚えていなかったので、ここから新しい話として答えています）"
                );
            }
            if let Some(sec) = seconds {
                println!("  （{sec:.1} 秒）");
            }
        }
        Note::Memory { user, growth, auto } => {
            let pretty = |v: &serde_json::Value| {
                serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
            };
            println!("ユーザーについての記憶:\n{}", pretty(&user));
            println!("キャラそれぞれの個性の育ち:\n{}", pretty(&growth));
            for a in &auto {
                let state = if a.on { "" } else { "（止めています）" };
                println!("自動の項目 {}{state}: {}", a.id, a.text);
            }
        }
        Note::Info(s) => eprintln!("  {s}"),
        Note::Error(s) => eprintln!("！ {s}"),
        Note::ModeChanged(m) => println!("（モード: {m}）"),
    }
}

/// このプロセスが使った CPU のサイクル数（GetProcessTimes は 15.6ms 刻みの見積もりなので、短い仕事が多いと当てにならない）。
fn process_cycles() -> u64 {
    let mut c = 0u64;
    // SAFETY: 自分のプロセスの数を読むだけ。
    unsafe {
        windows_sys::Win32::System::WindowsProgramming::QueryProcessCycleTime(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            &mut c,
        )
    };
    c
}

/// 1 コアが 1 秒に数えるサイクル数（0.3 秒空回りして測る）。
fn cycles_per_sec() -> f64 {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let c = process_cycles();
    while t.elapsed() < Duration::from_millis(300) {
        std::hint::spin_loop();
    }
    (process_cycles() - c) as f64 / t.elapsed().as_secs_f64()
}

/// このプロセスの CPU 時間（ユーザー＋カーネル、秒）と、ワーキングセット（今・最大、MB）。
fn usage() -> (f64, f64, f64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
    // SAFETY: 自分のプロセスの数字を、渡した構造体に書いてもらうだけ。
    unsafe {
        let p = GetCurrentProcess();
        let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
            std::mem::zeroed();
        GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u);
        let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(p, &mut m, m.cb);
        let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
        (
            ft(k) + ft(u),
            mb(m.WorkingSetSize),
            mb(m.PeakWorkingSetSize),
        )
    }
}

/// アバターを歩き回らせて、負荷を測る（`--walk <秒>`）。
fn walk_bench(cfg: &config::Config, secs: u64) -> ExitCode {
    use desktop_ai_avatar::avatar::AvatarHandle;
    use std::time::{Duration, Instant};
    let mut a = cfg.avatar.clone();
    a.enabled = true;
    a.walk.enabled = false;
    // 席を外していても眠らせない（測る間は歩かせる）
    a.walk.bench = true;
    // 測るときは元気に歩かせる（控えめだとほとんど立ち止まっている。DAA_WALK_CALM=1 なら設定のまま）
    if a.walk.activity == "calm" && std::env::var_os("DAA_WALK_CALM").is_none() {
        a.walk.activity = "lively".into();
    }
    // 音に合わせて揺れる・作業のお供の負荷を分けて測る（DAA_WALK_PLAIN=1 で両方切る）
    if std::env::var_os("DAA_WALK_PLAIN").is_some() {
        a.walk.music = false;
        a.walk.company = false;
    }
    let avatar = match AvatarHandle::start(&a, desktop_ai_avatar::pack::cast(), &cfg.mode) {
        Ok((v, _)) => v,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    std::thread::sleep(Duration::from_secs(2));
    let (_, before, _) = usage();
    println!("歩く前: ワーキングセット {before:.1} MB");
    avatar.set_walk(true);
    // 歩き用の立ち絵を読む時間
    std::thread::sleep(Duration::from_secs(3));
    let hz = cycles_per_sec();
    let (cpu0, after_load, peak_load) = usage();
    let cy0 = process_cycles();
    desktop_ai_avatar::avatar::stats::reset();
    println!(
        "歩き用の立ち絵を読んだあと: {after_load:.1} MB（読み込み中の最大 {peak_load:.1} MB）"
    );
    let t0 = Instant::now();
    let mut last = None;
    while t0.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_secs(5));
        let p = avatar.placement().map(|p| (p.figure.x, p.figure.y));
        if p != last {
            println!("  {:>3} 秒: 立ち絵の左上 {:?}", t0.elapsed().as_secs(), p);
            last = p;
        }
    }
    let (cpu1, now_ws, peak) = usage();
    let cy1 = process_cycles();
    let wall = t0.elapsed().as_secs_f64();
    println!(
        "{wall:.0} 秒歩いた: CPU 時間 {:.2} 秒（1 コアの {:.2}%、全 {} 論理コアでは {:.3}%）、ワーキングセット {now_ws:.1} MB（最大 {peak:.1} MB）",
        cpu1 - cpu0,
        (cpu1 - cpu0) / wall * 100.0,
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        (cpu1 - cpu0) / wall * 100.0
            / std::thread::available_parallelism().map_or(1, |n| n.get()) as f64,
    );
    println!(
        "  サイクルで数えると 1 コアの {:.2}%（{:.0}M サイクル、1 コア 1 秒 {:.0}M）",
        (cy1 - cy0) as f64 / hz / wall * 100.0,
        (cy1 - cy0) as f64 / 1e6,
        hz / 1e6
    );
    println!("  内訳: {}", desktop_ai_avatar::avatar::stats::report());
    // 切ったら歩いておうちへ帰る（着くと入力欄を出してよくなる）
    let from = avatar.placement().map(|p| (p.figure.x, p.figure.y));
    avatar.set_walk(false);
    let t1 = Instant::now();
    while !avatar.bar_wanted() && t1.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    println!(
        "切ったら {:.1} 秒でおうちに着いた: 立ち絵の左上 {from:?} → {:?}",
        t1.elapsed().as_secs_f64() - 0.3,
        avatar.placement().map(|p| (p.figure.x, p.figure.y))
    );
    ExitCode::SUCCESS
}

/// マイクで 1 回聞き取る（`--listen`）。
fn hear(cfg: &config::Config) -> Result<Option<String>, String> {
    stt::check(&cfg.stt)?;
    eprintln!("（聞いています…話し終わって黙ると止まります）");
    let stop = Arc::new(AtomicBool::new(false));
    let started = std::time::Instant::now();
    // 100ms ごとの音量を 1 行に並べて出す（話し声と周りの音の差を確かめる用）
    let mut levels = String::new();
    let rec = mic::record(&stt::rec_options(&cfg.stt), &stop, &mut |v| {
        levels.push_str(&format!("{:.3} ", v));
    })?;
    eprintln!("（音量 100ms ごと）{levels}");
    let samples = match rec {
        mic::Recorded::Speech(s) => s,
        mic::Recorded::Nothing => return Ok(None),
    };
    eprintln!(
        "（録り終えました: {:.1} 秒・音声 {:.1} 秒。文字にしています…）",
        started.elapsed().as_secs_f64(),
        samples.len() as f64 / mic::RATE as f64
    );
    let t = stt::transcribe(&cfg.stt, &samples, &cfg.voice.tmp_dir())?;
    eprintln!("（ここまで {:.1} 秒）", started.elapsed().as_secs_f64());
    Ok((!t.is_empty()).then_some(t))
}

/// `--watch`: 自分から話す機能が見ているものを出す。
fn watch(cfg: &config::ProactiveConfig, secs: u64) {
    let mut finder = probe::GameFinder::new(cfg.clone());
    let start = std::time::Instant::now();
    loop {
        let c = probe::clock();
        let exe = probe::foreground_exe();
        let game = exe.as_deref().and_then(|e| finder.classify(e));
        println!(
            "{:02}:{:02}  操作なし {:>4} 秒  前面: {}  ゲーム: {}",
            c.hour,
            c.minute,
            probe::idle_secs(),
            exe.as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "（不明）".into()),
            game.map(|g| g.name).unwrap_or_else(|| "なし".into()),
        );
        if start.elapsed().as_secs() >= secs {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(a)) => a,
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if args.doctor {
        return if desktop_ai_avatar::doctor::run(args.config.as_deref(), !args.no_ai) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let mut cfg = match config::load(args.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if let Some(h) = args.host {
        cfg.host = h;
        cfg.fallback_host = None;
    }
    let mode_arg = args.mode.clone();
    if let Some(m) = args.mode {
        cfg.mode = m;
    }
    for w in desktop_ai_avatar::pack::init(&mut cfg) {
        eprintln!("{w}");
    }
    if let Some(m) = mode_arg
        && !valid_mode(&m)
    {
        eprintln!("モードは {} のどれかです: {m}", modes_text());
        return ExitCode::from(2);
    }
    if args.show_prompt {
        let cast = desktop_ai_avatar::pack::cast();
        print!(
            "{}",
            desktop_ai_avatar::backend::openai::preview_prompt(&cfg, cast)
        );
        return ExitCode::SUCCESS;
    }
    if args.no_voice {
        cfg.voice.enabled = false;
    }
    if args.no_avatar {
        cfg.avatar.enabled = false;
    }

    if args.list_mics {
        let current = cfg.stt.device.clone();
        for (i, d) in mic::list_devices().iter().enumerate() {
            let mark = match current.as_deref() {
                Some(c) if d.contains(c) => " ← 設定で使うマイク",
                _ => "",
            };
            println!("{i}: {d}{mark}");
        }
        if current.is_none() {
            println!("（設定では Windows の既定のマイクを使います）");
        }
        return ExitCode::SUCCESS;
    }
    if let Some(secs) = args.walk {
        return walk_bench(&cfg, secs);
    }
    if let Some(m) = args.mic {
        cfg.stt.device = Some(m);
    }
    if args.listen {
        return match hear(&cfg) {
            Ok(Some(t)) => {
                println!("{t}");
                ExitCode::SUCCESS
            }
            Ok(None) => {
                eprintln!("（聞き取れませんでした）");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(secs) = args.watch {
        watch(&cfg.proactive, secs);
        return ExitCode::SUCCESS;
    }
    if args.notice_apps {
        return match wpn::list_apps() {
            Ok(apps) => {
                for (id, n) in apps {
                    let mark = match notify::app_name(&cfg.notify, &id) {
                        Some(name) => format!("  ← 読み上げる（{name}）"),
                        None => String::new(),
                    };
                    println!("{n:>4}  {id}{mark}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(secs) = args.notices {
        let mut w = match wpn::Watcher::open(cfg.notify.clone()) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        };
        eprintln!("（{secs} 秒、新しく届く通知を待ちます）");
        let start = std::time::Instant::now();
        while start.elapsed().as_secs() < secs {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let got = w.poll();
            if got.is_empty() {
                continue;
            }
            for n in &got {
                println!("{n:?}");
            }
            let script = lines::render_notices(
                desktop_ai_avatar::pack::cast(),
                &got,
                &cfg.mode,
                start.elapsed().as_nanos() as u64,
                cfg.notify.read_body,
                cfg.notify.summarize_at,
            );
            for l in script {
                println!("  {}: {}", l.speaker, l.text);
            }
        }
        return ExitCode::SUCCESS;
    }
    if args.location {
        return location(&cfg);
    }
    if args.media {
        return media();
    }
    if let Some(arg) = args.guess {
        return guess(&cfg, &arg);
    }
    if let Some(arg) = args.yomi {
        return yomi(&cfg, &arg);
    }
    if let Some(what) = args.react {
        return react(&cfg, &what);
    }
    if args.steam_list {
        return steam_list(&cfg);
    }
    if let Some(secs) = args.steam {
        return steam(&cfg, secs);
    }
    if let Some(what) = args.say {
        let ev = match what.as_str() {
            "time" => Event::TimeSignal {
                hour: probe::clock().hour,
            },
            "welcome" => Event::WelcomeBack { away_mins: 35 },
            "game" => Event::GameStarted {
                name: "テトリス".into(),
            },
            "long" => Event::GameLong {
                name: "テトリス".into(),
                mins: 125,
            },
            "chatter" => Event::Chatter,
            other => {
                eprintln!("知らない出来事です: {other}（time / welcome / game / long / chatter）");
                return ExitCode::from(2);
            }
        };
        let mode = cfg.mode.clone();
        let (mut s, warnings) = session::build(cfg);
        for w in warnings {
            eprintln!("{w}");
        }
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        let script = lines::render(desktop_ai_avatar::pack::cast(), &ev, &mode, seed);
        if script.is_empty() {
            eprintln!("（パックに決まり文句がありません。常駐版では AI に頼みます）");
        }
        for l in &script {
            println!("{}: {}", l.speaker, l.text);
        }
        s.speak_lines(&script);
        s.wait_voice();
        // 吹き出しが消えるまで少し待つ（アバターで確かめる用）
        std::thread::sleep(std::time::Duration::from_secs(3));
        return ExitCode::SUCCESS;
    }
    let stt_cfg = cfg.stt.clone();
    let stt_tmp = cfg.voice.tmp_dir();

    let (mut s, warnings) = session::build(cfg);
    for w in warnings {
        eprintln!("{w}");
    }
    let mut out = print_note;
    if let Err(e) = s.ensure_conn(&mut out) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }

    if let Some(text) = args.once {
        let r = s.ask(&text, args.deep, &mut out);
        s.wait_voice();
        return match r {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    println!("（/quit で終了、/help でコマンド一覧）");
    let stdin = std::io::stdin();
    loop {
        print!("\nあなた> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        s.apply_mode_request(&mut out);
        // パイプで渡されると先頭に BOM が付くことがある（PowerShell）。付いたままだと "/ping" がコマンドと認識されない。
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        let r = match line.split_once(' ').unwrap_or((line, "")) {
            ("/quit" | "/exit", _) => break,
            ("/help", _) => {
                print!("{HELP}");
                Ok(())
            }
            ("/new", _) => {
                s.new_conversation();
                println!("新しい会話を始めます。");
                Ok(())
            }
            ("/mode", m) => {
                let m = m.trim();
                if valid_mode(m) {
                    s.set_mode(m, &mut out);
                    Ok(())
                } else {
                    Err(format!("モードは {} のどれかです", modes_text()))
                }
            }
            ("/deep", q) if !q.trim().is_empty() => s.ask(q.trim(), true, &mut out),
            ("/mic", _) => {
                if let Some(v) = s.voice() {
                    v.interrupt();
                }
                eprintln!("（聞いています…話し終わって黙ると送ります）");
                let stop = Arc::new(AtomicBool::new(false));
                match stt::check(&stt_cfg)
                    .and_then(|_| stt::listen(&stt_cfg, &stt_tmp, &stop, &mut |_| {}))
                {
                    Ok(Some(t)) => {
                        println!("あなた（声）: {t}");
                        s.ask(&t, false, &mut out)
                    }
                    Ok(None) => Err("聞き取れませんでした".into()),
                    Err(e) => Err(e),
                }
            }
            ("/memory", _) => s.show_memory(&mut out),
            ("/ping", _) => s.ping(&mut out).map(|ms| println!("pong（{ms} ms）")),
            (cmd, _) if cmd.starts_with('/') => Err(format!("知らないコマンドです: {cmd}")),
            _ => s.ask(line, false, &mut out),
        };
        if let Err(e) = r {
            eprintln!("！ {e}");
        }
    }
    s.wait_voice();
    ExitCode::SUCCESS
}

/// `--steam`: フレンドの様子を見て、遊び始めた人を台本にして出す。
/// 最初はフレンドの人数と、ゲームが見えている人数だけ（名前は出さない）。
#[cfg(windows)]
fn steam(cfg: &config::Config, secs: u64) -> ExitCode {
    use desktop_ai_avatar::steam::watch::Watcher;
    let (mut w, from) = match Watcher::open(cfg.steam.clone()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "SteamID: {from}から。鍵: {}",
        cfg.steam.key_path().display()
    );
    let start = std::time::Instant::now();
    let tick = std::time::Duration::from_secs(cfg.steam.poll_secs.max(30));
    let mut first = true;
    loop {
        match w.poll(start.elapsed().as_secs()) {
            Ok(got) => {
                if first {
                    let playing = w.last.iter().filter(|p| !p.gameid.is_empty()).count();
                    eprintln!(
                        "フレンド {} 人（様子が取れたのは {} 人）。いまゲーム中に見えるのは {} 人",
                        w.friend_count(),
                        w.last.len(),
                        playing
                    );
                    eprintln!("（{secs} 秒、遊び始める人を待ちます）");
                    first = false;
                }
                if !got.is_empty() {
                    let script = lines::render_notices(
                        desktop_ai_avatar::pack::cast(),
                        &got,
                        &cfg.mode,
                        start.elapsed().as_nanos() as u64,
                        true,
                        cfg.notify.summarize_at,
                    );
                    for l in script {
                        println!("  {}: {}", l.speaker, l.text);
                    }
                }
            }
            Err(e) => eprintln!("{e}"),
        }
        if start.elapsed() + tick > std::time::Duration::from_secs(secs) {
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(tick);
    }
}

/// `--steam-list`: フレンド全員のいまの様子（見えない人の理由を調べる用）。
#[cfg(windows)]
fn steam_list(cfg: &config::Config) -> ExitCode {
    use desktop_ai_avatar::steam::watch::Watcher;
    let (mut w, _) = match Watcher::open(cfg.steam.clone()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = w.poll(0) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    const STATE: [&str; 7] = [
        "オフライン",
        "オンライン",
        "取り込み中",
        "退席中",
        "スヌーズ",
        "取引希望",
        "プレイ希望",
    ];
    let mut v = w.last.clone();
    v.sort_by_key(|p| (p.gameid.is_empty(), p.personastate == 0));
    for p in v {
        let state = STATE.get(p.personastate as usize).unwrap_or(&"?");
        let profile = if p.communityvisibilitystate == 3 {
            "公開"
        } else {
            "非公開"
        };
        let game = if p.gameid.is_empty() {
            "-".to_string()
        } else {
            format!("{}（{}）", p.gameextrainfo, p.gameid)
        };
        println!(
            "{state:<6} プロフィール{profile:<4} {}  ゲーム: {game}",
            p.personaname
        );
    }
    ExitCode::SUCCESS
}

/// 天気の話題に送る場所を確かめる（座標は出さない）。
/// 鳴っている曲・動画を Windows から読めるか確かめる（画面に出すだけ。どこにも送らない）。
fn media() -> ExitCode {
    let mut w = desktop_ai_avatar::media::Watcher::new();
    match w.now() {
        Some(p) => {
            println!(
                "再生中: {} / {}（{}、{}）",
                p.title,
                p.artist,
                p.app,
                if p.video { "動画" } else { "音楽" }
            );
            println!(
                "AI サーバーに送るときの形: {}",
                desktop_ai_avatar::media::event(&p)
            );
        }
        None => println!("再生中のものはありません（止めている・何も開いていない・読めない）"),
    }
    ExitCode::SUCCESS
}

fn location(cfg: &config::Config) -> ExitCode {
    use desktop_ai_avatar::location;
    let started = std::time::Instant::now();
    match location::from_windows() {
        Ok(l) => println!(
            "Windows の位置情報: 取れた（いちばん近いのは {}、{} 秒）",
            location::nearest_prefecture(l),
            started.elapsed().as_secs()
        ),
        Err(e) => println!("Windows の位置情報: {e}"),
    }
    match location::configured(&cfg.location) {
        Some(l) => println!("設定の地域: {}", location::nearest_prefecture(l)),
        None => println!("設定の地域: なし（[location] region）"),
    }
    let on = desktop_ai_avatar::state::load()
        .location_windows
        .unwrap_or(cfg.location.windows);
    println!(
        "常駐版で Windows の位置情報を使う: {}",
        if on {
            "オン"
        } else {
            "オフ（トレイで切り替え）"
        }
    );
    ExitCode::SUCCESS
}

/// 読みをサーバーに推定してもらう（readings の確かめ用）。
fn guess(cfg: &config::Config, arg: &str) -> ExitCode {
    use desktop_ai_avatar::protocol::Word;
    let words: Vec<Word> = arg
        .split('|')
        .filter_map(|w| {
            let (hint, text) = match w.split_once(':') {
                Some(("game", t)) => ("game", t),
                Some(("name", t)) => ("name", t),
                Some(("word", t)) => ("word", t),
                _ => ("word", w),
            };
            desktop_ai_avatar::sync::estimable(text).then(|| Word {
                text: text.trim().to_string(),
                hint,
            })
        })
        .collect();
    if words.is_empty() {
        eprintln!("英字を含む語がありません");
        return ExitCode::from(2);
    }
    let mut r = desktop_ai_avatar::react::Reactor::new(cfg.clone());
    match r.features(&cfg.mode) {
        Ok(f) if f.iter().any(|x| x == "readings") => {}
        Ok(_) => {
            eprintln!("サーバーが読み方の推定（readings）に対応していません");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }
    let started = std::time::Instant::now();
    match r.estimate(&cfg.mode, &words, &|| false) {
        Ok(items) => {
            for (t, reading) in &items {
                println!("{t} → {reading}");
            }
            println!(
                "（{} 語のうち {} 語、{} 秒）",
                words.len(),
                items.len(),
                started.elapsed().as_secs()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// 読み方の辞書を直す・一覧にする（sync の確かめ用）。
fn yomi(cfg: &config::Config, arg: &str) -> ExitCode {
    use desktop_ai_avatar::protocol::{ClientMsg, Reading, ServerMsg};
    let mut r = desktop_ai_avatar::react::Reactor::new(cfg.clone());
    match r.features(&cfg.mode) {
        Ok(f) if f.iter().any(|x| x == "sync") => {}
        Ok(_) => {
            eprintln!("サーバーが読み方の辞書の同期（sync）に対応していません");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }
    let id = r.new_id("s");
    let res = if arg.trim() == "?" {
        r.call(
            &cfg.mode,
            &id,
            &ClientMsg::ReadingsSync {
                id: &id,
                since: None,
            },
        )
    } else {
        let (text, reading) = match desktop_ai_avatar::sync::parse_yomi(arg) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        };
        let items = [Reading { text, reading }];
        r.call(
            &cfg.mode,
            &id,
            &ClientMsg::ReadingsSet {
                id: &id,
                items: &items,
            },
        )
    };
    match res {
        Ok(ServerMsg::Readings { items, .. }) => {
            for i in &items {
                println!(
                    "{} → {}（{}）",
                    i.text,
                    i.reading,
                    i.source.as_deref().unwrap_or("?")
                );
            }
            println!("（{} 語）", items.len());
            ExitCode::SUCCESS
        }
        Ok(ServerMsg::ReadingsOk { changed, .. }) => {
            println!("直しました（{changed} 語）");
            ExitCode::SUCCESS
        }
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// AI サーバーに反応を頼んで、返ってきた台本を表示する（react の確かめ用）。
fn react(cfg: &config::Config, what: &str) -> ExitCode {
    use desktop_ai_avatar::notify::{Kind, Notice, extract_urls};
    use desktop_ai_avatar::react::{Reactor, chatter_event, notice_event};
    let event = if let Some(body) = what.strip_prefix("notice:") {
        notice_event(&Notice {
            app: "Discord".into(),
            kind: Kind::Direct,
            sender: "テスト".into(),
            body: body.into(),
            full_body: body.into(),
            urls: extract_urls(body),
        })
    } else if let Some(bodies) = what.strip_prefix("notices:") {
        // 「|」で区切った本文を、別々の人から順に届いた通知としてまとめて送る（react2）
        let ns: Vec<Notice> = bodies
            .split('|')
            .enumerate()
            .map(|(i, body)| Notice {
                app: "Discord".into(),
                kind: Kind::Direct,
                sender: format!("テスト{}", i + 1),
                body: body.into(),
                full_body: body.into(),
                urls: extract_urls(body),
            })
            .collect();
        let n = ns.len() as u64;
        let items: Vec<(u64, &Notice)> = ns
            .iter()
            .enumerate()
            .map(|(i, x)| ((n - i as u64) * 10, x))
            .collect();
        desktop_ai_avatar::react::notices_event(&items)
    } else if let Some(game) = what.strip_prefix("game:") {
        notice_event(&Notice {
            app: "Steam".into(),
            kind: Kind::Playing {
                game: game.into(),
                appid: String::new(),
            },
            sender: "テスト".into(),
            body: String::new(),
            full_body: String::new(),
            urls: Vec::new(),
        })
    } else if matches!(what, "click" | "timer") {
        let c = probe::clock();
        Some(chatter_event(
            what,
            &format!("{}:{:02}", c.hour, c.minute),
            None,
        ))
    } else {
        eprintln!(
            "--react の出来事は click / timer / \"notice:本文\" / \"notices:本文|本文\" / \"game:ゲーム名\" です"
        );
        return ExitCode::from(2);
    };
    let Some(event) = event else {
        eprintln!("中身が空なので頼みません");
        return ExitCode::from(2);
    };
    let started = std::time::Instant::now();
    match Reactor::new(cfg.clone()).run(&event, &cfg.mode, &|| false) {
        Ok(answer) => {
            let script = answer.lines;
            for l in &script {
                let emo = l
                    .emotion
                    .as_deref()
                    .map(|e| format!(" ({e})"))
                    .unwrap_or_default();
                println!("{}{emo}: {}", l.speaker, l.text);
            }
            println!(
                "（{} 発言、{} 秒）",
                script.len(),
                started.elapsed().as_secs()
            );
            for (text, reading) in &answer.readings {
                println!("読み: {text} → {reading}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
