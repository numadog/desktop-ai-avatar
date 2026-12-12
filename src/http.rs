//! HTTP / HTTPS の要求を Windows 標準の WinHTTP でする（TLS のクレートを足さない。証明書の確認も Windows に任せる）。
//!
//! 使い道: Steam の API（https）、VOICEVOX エンジン（http://127.0.0.1）、OpenAI 互換の API（http / https）。
//! 秘密（API キー）は見出し（Authorization）で渡す。失敗の理由には URL や見出しを入れない。

/// 要求の行き先（`http://host:port/path?query` を分けたもの）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// `/` から始まる（クエリを含む）
    pub path: String,
}

impl Url {
    pub fn parse(url: &str) -> Result<Url, String> {
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err("URL は http:// か https:// で始めます".into());
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        if authority.contains('@') {
            return Err("URL にユーザー名・パスワードは書けません（API キーは別の設定に）".into());
        }
        let (host, port) = match authority.strip_prefix('[') {
            // [::1]:8080
            Some(v6) => {
                let end = v6.find(']').ok_or("URL の [ ] が閉じていません")?;
                let port = v6[end + 1..].strip_prefix(':');
                (&v6[..end], port)
            }
            None => match authority.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            },
        };
        if host.is_empty() {
            return Err("URL にホスト名がありません".into());
        }
        let port = match port {
            Some(p) => p
                .parse::<u16>()
                .map_err(|_| "URL のポート番号が正しくありません")?,
            None if secure => 443,
            None => 80,
        };
        Ok(Url {
            secure,
            host: host.to_string(),
            port,
            path: path.to_string(),
        })
    }

    /// この PC の中（127.0.0.1 / ::1 / localhost）か
    pub fn is_loopback(&self) -> bool {
        let h = self.host.to_ascii_lowercase();
        // `127.0.0.1.example.com` のような名前を通さないよう、番地として読めるものだけを見る
        h == "localhost"
            || h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    /// 同じサーバーの別の道（`/v1` + `/chat/completions` など）
    pub fn join(&self, path: &str) -> Url {
        let base = self
            .path
            .split('?')
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        Url {
            path: format!("{base}/{}", path.trim_start_matches('/')),
            ..self.clone()
        }
    }
}

/// 途中で止めた理由
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// 頼んだ側が取り消した
    Cancelled,
    /// もっと急ぎの仕事に譲った
    Preempted,
}

#[derive(Debug, Default)]
struct AbortState {
    /// 進んでいる要求のハンドル（0 なら無い）
    handle: usize,
    reason: Option<Reason>,
}

/// 要求を別のスレッドから止めるための持ち手。止めると、待っている送受信もすぐ失敗で返る
/// （相手の AI も、つながりが切れたことで書くのをやめられる）。
#[derive(Debug, Clone, Default)]
pub struct Abort(std::sync::Arc<std::sync::Mutex<AbortState>>);

impl Abort {
    pub fn new() -> Self {
        Self::default()
    }

    /// 止める（まだ始まっていなければ、始めるときに止まる）。理由は先に付いたほうを残す。
    pub fn abort(&self, why: Reason) {
        let mut s = self.0.lock().unwrap();
        s.reason.get_or_insert(why);
        let h = std::mem::take(&mut s.handle);
        if h != 0 {
            imp::close(h);
        }
    }

    pub fn reason(&self) -> Option<Reason> {
        self.0.lock().unwrap().reason
    }

    /// 進んでいる要求を預ける。もう止められていたら false（預からない）。
    #[cfg(windows)]
    fn attach(&self, h: usize) -> bool {
        let mut s = self.0.lock().unwrap();
        if s.reason.is_some() {
            return false;
        }
        s.handle = h;
        true
    }

    /// 預けた要求を返してもらう。もう閉じられていたら false。
    #[cfg(windows)]
    fn detach(&self) -> bool {
        std::mem::take(&mut self.0.lock().unwrap().handle) != 0
    }
}

/// 返事の大きさの上限
const MAX_BODY: usize = 16 * 1024 * 1024;

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
        WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    };

    use super::{Abort, MAX_BODY, Url};

    /// 進んでいる要求を閉じる（WinHTTP は、同期の要求も別のスレッドからハンドルを閉じて止められる）。
    pub fn close(h: usize) {
        // SAFETY: Abort が預かったハンドルを、預かりを外してから 1 回だけ閉じる。
        unsafe { WinHttpCloseHandle(h as *mut c_void) };
    }

    /// 止められる要求のハンドル。止められて閉じられていたら、もう一度は閉じない。
    struct Request<'a> {
        h: Handle,
        abort: &'a Abort,
    }

    impl Drop for Request<'_> {
        fn drop(&mut self) {
            if !self.abort.detach() {
                self.h.0 = std::ptr::null_mut();
            }
        }
    }

    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: WinHttpOpen / Connect / OpenRequest で得たハンドルを 1 回だけ閉じる。
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn fail(what: &str) -> String {
        // SAFETY: 直前の WinHTTP の呼び出しの失敗理由を読むだけ。
        let code = unsafe { GetLastError() };
        let hint = match code {
            12002 => "（時間切れ）",
            12007 => "（名前を引けません。ネットにつながっていますか）",
            12029 | 12030 => "（つながりません。相手が起動していますか）",
            12175 => "（証明書を確かめられません）",
            _ => "",
        };
        format!("{what}に失敗しました（WinHTTP {code}）{hint}")
    }

    pub fn request(
        method: &str,
        url: &Url,
        headers: &[(&str, &str)],
        body: &[u8],
        timeout_ms: i32,
        abort: &Abort,
    ) -> Result<(u32, Vec<u8>), String> {
        let agent = wide(concat!("desktop-ai-avatar/", env!("CARGO_PKG_VERSION")));
        let host_w = wide(&url.host);
        let path_w = wide(&url.path);
        let verb = wide(method);
        let mut head = String::new();
        for (k, v) in headers {
            if k.contains(['\r', '\n', ':']) || v.contains(['\r', '\n']) {
                return Err("見出しに改行は入れられません".into());
            }
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        let head_w: Vec<u16> = head.encode_utf16().collect();
        // この PC の中へはプロキシを通さない（社内プロキシなどに会話を流さない）
        let access = if url.is_loopback() {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        };
        // SAFETY: WinHTTP を同期モードで使う。ハンドルは Handle が閉じる。渡す文字列・本文はこの関数の中で生きている。
        unsafe {
            let session = Handle(WinHttpOpen(
                agent.as_ptr(),
                access,
                std::ptr::null(),
                std::ptr::null(),
                0,
            ));
            if session.0.is_null() {
                return Err(fail("通信の準備"));
            }
            WinHttpSetTimeouts(session.0, 10_000, 10_000, timeout_ms, timeout_ms);
            let conn = Handle(WinHttpConnect(session.0, host_w.as_ptr(), url.port, 0));
            if conn.0.is_null() {
                return Err(fail("接続"));
            }
            let req = Handle(WinHttpOpenRequest(
                conn.0,
                verb.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                if url.secure { WINHTTP_FLAG_SECURE } else { 0 },
            ));
            if req.0.is_null() {
                return Err(fail("要求の準備"));
            }
            if !abort.attach(req.0 as usize) {
                return Err("取り消しました".into());
            }
            let req = Request { h: req, abort };
            let set = |option: u32, value: u32| {
                WinHttpSetOption(
                    req.h.0,
                    option,
                    &value as *const u32 as *const c_void,
                    std::mem::size_of::<u32>() as u32,
                ) != 0
            };
            // 転送（3xx）を追うと、見出しのキーや本文が別の相手へ届く。追うのは、何も持たせない GET を外へ送るときだけ
            let plain = method == "GET" && headers.is_empty() && !url.is_loopback();
            // Windows のサインイン情報を、求められても自動で渡さない
            if (!plain
                && !set(
                    WINHTTP_OPTION_REDIRECT_POLICY,
                    WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
                ))
                || !set(
                    WINHTTP_OPTION_AUTOLOGON_POLICY,
                    WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
                )
            {
                return Err(fail("要求の準備"));
            }
            if !head_w.is_empty()
                && WinHttpAddRequestHeaders(
                    req.h.0,
                    head_w.as_ptr(),
                    head_w.len() as u32,
                    WINHTTP_ADDREQ_FLAG_ADD,
                ) == 0
            {
                return Err(fail("見出しの準備"));
            }
            let (ptr, len) = if body.is_empty() {
                (std::ptr::null(), 0)
            } else {
                (body.as_ptr() as *const c_void, body.len() as u32)
            };
            if WinHttpSendRequest(req.h.0, std::ptr::null(), 0, ptr, len, len, 0) == 0 {
                return Err(fail("送信"));
            }
            if WinHttpReceiveResponse(req.h.0, std::ptr::null_mut()) == 0 {
                return Err(fail("受信"));
            }
            let mut status: u32 = 0;
            let mut slen = std::mem::size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                req.h.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status as *mut u32 as *mut c_void,
                &mut slen,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(fail("返事の確認"));
            }
            let mut out = Vec::new();
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                let mut got: u32 = 0;
                if WinHttpReadData(
                    req.h.0,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    &mut got,
                ) == 0
                {
                    return Err(fail("受信"));
                }
                if got == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..got as usize]);
                if out.len() > MAX_BODY {
                    return Err("返事が大きすぎます".into());
                }
            }
            Ok((status, out))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Abort, Url};

    pub fn close(_h: usize) {}

    pub fn request(
        _method: &str,
        _url: &Url,
        _headers: &[(&str, &str)],
        _body: &[u8],
        _timeout_ms: i32,
        _abort: &Abort,
    ) -> Result<(u32, Vec<u8>), String> {
        Err("Windows でだけ使えます".into())
    }
}

/// 要求を 1 つ送って、状態コードと中身を返す。`timeout_ms` は送受信それぞれの待ち時間。
pub fn request(
    method: &str,
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout_ms: i32,
) -> Result<(u32, Vec<u8>), String> {
    imp::request(method, url, headers, body, timeout_ms, &Abort::new())
}

/// `request` と同じ。`abort` を使って別のスレッドから止められる。
pub fn request_abortable(
    method: &str,
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout_ms: i32,
    abort: &Abort,
) -> Result<(u32, Vec<u8>), String> {
    imp::request(method, url, headers, body, timeout_ms, abort)
}

/// 試験用の小さな HTTP サーバー（127.0.0.1 の空いているポート）。決めた返事を順に返し、届いた要求を覚える。
#[cfg(test)]
pub mod fake {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// 届いた要求（1 行目, 見出し, 本文）
    pub type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<u8>)>>>;

    /// `replies` の (状態, Content-Type, 本文) を 1 要求に 1 つずつ返す。返すのは (ポート, 届いた要求)。
    pub fn serve(replies: Vec<(u32, &'static str, Vec<u8>)>) -> (u16, Seen) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen: Seen = Arc::default();
        let s = Arc::clone(&seen);
        std::thread::spawn(move || {
            for (status, ctype, body) in replies {
                let Ok((mut sock, _)) = l.accept() else {
                    return;
                };
                let mut r = BufReader::new(sock.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                let mut headers = Vec::new();
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end().to_string();
                    if h.is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    headers.push(h);
                }
                let mut req_body = vec![0u8; len];
                r.read_exact(&mut req_body).unwrap();
                s.lock()
                    .unwrap()
                    .push((first.trim_end().to_string(), headers, req_body));
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                sock.write_all(head.as_bytes()).unwrap();
                sock.write_all(&body).unwrap();
            }
        });
        (port, seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_is_an_address_not_a_prefix() {
        let l = |u: &str| Url::parse(u).unwrap().is_loopback();
        assert!(l("http://127.0.0.1:8080/") && l("http://localhost/") && l("http://[::1]:1/"));
        assert!(!l("http://127.0.0.1.evil.example/v1"));
        assert!(!l("http://192.168.0.2/"));
    }

    /// 転送されても、キーと本文を別の相手へ届けない
    #[cfg(windows)]
    #[test]
    fn redirects_are_not_followed_with_a_key() {
        let (other, got) = fake::serve(vec![(200, "text/plain", b"x".to_vec())]);
        for status in [302, 307] {
            let to: &'static str = Box::leak(
                format!("text/plain\r\nLocation: http://127.0.0.1:{other}/").into_boxed_str(),
            );
            let (port, _) = fake::serve(vec![(status, to, Vec::new())]);
            let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
            let head = [("Authorization", "Bearer test")];
            let (s, _) = request("POST", &url, &head, b"hello", 5_000).unwrap();
            assert_eq!(s, status);
        }
        assert!(got.lock().unwrap().is_empty());
    }

    /// 返事をしない相手を待っていても、別のスレッドから止めればすぐ返る
    #[cfg(windows)]
    #[test]
    fn abort_stops_a_waiting_request() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", l.local_addr().unwrap())).unwrap();
        let abort = Abort::new();
        let a = abort.clone();
        std::thread::spawn(move || {
            let (_sock, _) = l.accept().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            a.abort(Reason::Preempted);
            std::thread::sleep(std::time::Duration::from_secs(5));
        });
        let t = std::time::Instant::now();
        assert!(request_abortable("POST", &url, &[], b"x", 20_000, &abort).is_err());
        assert!(t.elapsed().as_secs() < 3, "{:?}", t.elapsed());
        assert_eq!(abort.reason(), Some(Reason::Preempted));
        // 止めたあとは始めない
        assert!(request_abortable("GET", &url, &[], b"", 20_000, &abort).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn request_round_trip_through_winhttp() {
        let (port, seen) = fake::serve(vec![(201, "text/plain", b"ok".to_vec())]);
        let url = Url::parse(&format!("http://127.0.0.1:{port}/a?b=1")).unwrap();
        let (status, body) = request("POST", &url, &[("X-Test", "1")], b"hello", 5_000).unwrap();
        assert_eq!((status, body.as_slice()), (201, b"ok".as_slice()));
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "POST /a?b=1 HTTP/1.1");
        assert!(seen[0].1.iter().any(|h| h == "X-Test: 1"));
        assert_eq!(seen[0].2, b"hello");
        // 見出しに改行は入れさせない
        assert!(request("GET", &url, &[("X", "a\r\nY: b")], &[], 1_000).is_err());
    }

    #[test]
    fn urls_parse() {
        let u = Url::parse("http://127.0.0.1:50021").unwrap();
        assert_eq!(
            (u.secure, u.host.as_str(), u.port, u.path.as_str()),
            (false, "127.0.0.1", 50021, "/")
        );
        assert!(u.is_loopback());
        let u = Url::parse("https://api.example.com/v1/").unwrap();
        assert_eq!((u.port, u.path.as_str()), (443, "/v1/"));
        assert!(!u.is_loopback());
        assert_eq!(u.join("chat/completions").path, "/v1/chat/completions");
        assert_eq!(u.join("/models").path, "/v1/models");
        let u = Url::parse("http://[::1]:8080/v1").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("::1", 8080));
        assert!(u.is_loopback());
        assert!(Url::parse("ftp://x").is_err());
        assert!(Url::parse("http://user:pw@x/").is_err());
        assert!(Url::parse("http://x:99999/").is_err());
        assert!(Url::parse("http:///a").is_err());
    }
}
