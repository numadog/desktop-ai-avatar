//! 鳴っている曲・動画（Windows の「メディアの操作」。WinRT の GlobalSystemMediaTransportControlsSessionManager）。
//!
//! - 手元では、新しい曲・動画が始まったら歩き回っているキャラが反応する（くるっと回る）。名前はどこにも送らない
//! - 名前（曲名・アーティスト・動画名・アプリ）を AI サーバーに送ってコメントしてもらうのは、ユーザーがトレイで
//!   「曲・動画の名前を送ってコメントしてもらう」を入れたときだけ（既定はオフ）。
//!   サーバーの `features` に `media` が無ければ送らない（protocol.rs の `media`）
//! - 記録（イベントログ）にも名前は書かない

use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// 鳴っているもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playing {
    pub title: String,
    pub artist: String,
    /// 再生しているアプリ（`Spotify`・`Chrome` など、AUMID を短くしたもの）
    pub app: String,
    /// 動画（ブラウザーの動画・映画など）か。分からなければ false
    pub video: bool,
}

impl Playing {
    fn key(&self) -> (&str, &str) {
        (&self.title, &self.artist)
    }
}

/// AUMID（`Spotify.exe`・`Chrome`・`Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic` など）を短い名前にする。
pub fn app_name(aumid: &str) -> String {
    let s = aumid.rsplit('!').next().unwrap_or(aumid);
    let s = s.rsplit(['\\', '/']).next().unwrap_or(s);
    let s = s
        .strip_suffix(".exe")
        .or_else(|| s.strip_suffix(".EXE"))
        .unwrap_or(s);
    // `Microsoft.ZuneMusic` → `ZuneMusic`
    let s = s.rsplit('.').next().unwrap_or(s);
    s.chars().take(40).collect()
}

/// react に送る event（protocol.rs の `media`）。名前は長さで切る。
pub fn event(p: &Playing) -> Value {
    let cut = |s: &str| s.chars().take(200).collect::<String>();
    json!({
        "kind": "media",
        "title": cut(&p.title),
        "artist": cut(&p.artist),
        "app": p.app,
        "type": if p.video { "video" } else { "music" },
    })
}

/// 曲・動画の移り変わり。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// 新しい曲・動画が鳴り始めた（手元の反応）
    Started,
    /// 同じ曲・動画が `SETTLE` のあいだ鳴り続けた（飛ばしているだけではない。コメントを頼んでよい）
    Settled(Playing),
}

/// 新しい曲が鳴り続けたとみなすまで（曲を次々に飛ばしている間は頼まない）
pub const SETTLE: Duration = Duration::from_secs(20);

/// 観察の結果から、新しく始まった・鳴り続けたを見分ける。
#[derive(Default)]
pub struct Tracker {
    /// 最後に見た曲（止めている間も覚えておく。再開しても新しい曲ではない）
    last: Option<(String, String)>,
    /// 今の曲が鳴り始めた時刻（止めたら None）
    since: Option<Instant>,
    /// 今の曲の Settled を出した
    settled: bool,
    /// まだ 1 回も見ていない（起動したときに鳴っていたものには反応しない）
    seen: bool,
}

impl Tracker {
    pub fn update(&mut self, now: Option<&Playing>, t: Instant) -> Option<Change> {
        let first = !self.seen;
        self.seen = true;
        let Some(p) = now else {
            self.since = None;
            return None;
        };
        if p.title.trim().is_empty() {
            return None;
        }
        let key = (p.key().0.to_string(), p.key().1.to_string());
        if self.last.as_ref() != Some(&key) {
            self.last = Some(key);
            self.since = Some(t);
            self.settled = first;
            return (!first).then_some(Change::Started);
        }
        let since = *self.since.get_or_insert(t);
        if !self.settled && t.duration_since(since) >= SETTLE {
            self.settled = true;
            return Some(Change::Settled(p.clone()));
        }
        None
    }
}

/// Windows に、いま鳴っているものを聞く。
pub struct Watcher {
    #[cfg(windows)]
    mgr: Option<windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager>,
    failed_at: Option<Instant>,
}

/// 取れなかったとき、もう一度試すまで
const RETRY: Duration = Duration::from_secs(300);

impl Default for Watcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Watcher {
    pub fn new() -> Self {
        Watcher {
            #[cfg(windows)]
            mgr: None,
            failed_at: None,
        }
    }

    /// いま再生中のもの（止めている・何も無い・取れないときは None）。
    #[cfg(windows)]
    pub fn now(&mut self) -> Option<Playing> {
        use windows::Media::Control::{
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        };
        use windows::Media::MediaPlaybackType;
        if self.mgr.is_none() {
            if self.failed_at.is_some_and(|t| t.elapsed() < RETRY) {
                return None;
            }
            match Manager::RequestAsync().and_then(|op| op.join()) {
                Ok(m) => self.mgr = Some(m),
                Err(e) => {
                    if self.failed_at.is_none() {
                        crate::eventlog::log(&format!(
                            "[曲・動画] 再生中のものを聞けません: {}",
                            e.message()
                        ));
                    }
                    self.failed_at = Some(Instant::now());
                    return None;
                }
            }
        }
        let mgr = self.mgr.as_ref()?;
        // 何も再生していなければ GetCurrentSession はエラー（null）になる
        let s = mgr.GetCurrentSession().ok()?;
        if s.GetPlaybackInfo().ok()?.PlaybackStatus().ok()? != Status::Playing {
            return None;
        }
        let props = s
            .TryGetMediaPropertiesAsync()
            .and_then(|op| op.join())
            .ok()?;
        let title = props.Title().ok()?.to_string_lossy();
        let artist = props
            .Artist()
            .map(|a| a.to_string_lossy())
            .unwrap_or_default();
        let app = s
            .SourceAppUserModelId()
            .map(|a| app_name(&a.to_string_lossy()))
            .unwrap_or_default();
        let video = props
            .PlaybackType()
            .and_then(|t| t.Value())
            .is_ok_and(|t| t == MediaPlaybackType::Video);
        Some(Playing {
            title,
            artist,
            app,
            video,
        })
    }

    #[cfg(not(windows))]
    pub fn now(&mut self) -> Option<Playing> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(t: &str) -> Playing {
        Playing {
            title: t.into(),
            artist: "a".into(),
            app: "Spotify".into(),
            video: false,
        }
    }

    #[test]
    fn short_app_names() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("Chrome"), "Chrome");
        assert_eq!(
            app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            "ZuneMusic"
        );
        assert_eq!(
            app_name(r"C:\Program Files\foobar2000\foobar2000.exe"),
            "foobar2000"
        );
    }

    #[test]
    fn starts_settles_and_ignores_what_was_already_playing() {
        let t0 = Instant::now();
        let s = |x: u64| t0 + Duration::from_secs(x);
        let mut tr = Tracker::default();
        // 起動したときに鳴っていたものには反応しない
        assert_eq!(tr.update(Some(&song("A")), s(0)), None);
        assert_eq!(tr.update(Some(&song("A")), s(30)), None);
        // 次の曲
        assert_eq!(tr.update(Some(&song("B")), s(35)), Some(Change::Started));
        assert_eq!(tr.update(Some(&song("B")), s(50)), None);
        assert_eq!(
            tr.update(Some(&song("B")), s(55)),
            Some(Change::Settled(song("B")))
        );
        assert_eq!(tr.update(Some(&song("B")), s(80)), None);
        // 止めて再開しても同じ曲なら新しくない
        assert_eq!(tr.update(None, s(90)), None);
        assert_eq!(tr.update(Some(&song("B")), s(100)), None);
        // 飛ばしている間は Settled にならない
        assert_eq!(tr.update(Some(&song("C")), s(110)), Some(Change::Started));
        assert_eq!(tr.update(Some(&song("D")), s(115)), Some(Change::Started));
        assert_eq!(tr.update(Some(&song("D")), s(130)), None);
        assert_eq!(
            tr.update(Some(&song("D")), s(136)),
            Some(Change::Settled(song("D")))
        );
    }

    #[test]
    fn event_says_music_or_video() {
        let mut p = song("A");
        assert_eq!(event(&p)["type"], "music");
        p.video = true;
        let e = event(&p);
        assert_eq!(e["kind"], "media");
        assert_eq!(e["type"], "video");
        assert_eq!(e["app"], "Spotify");
    }
}
