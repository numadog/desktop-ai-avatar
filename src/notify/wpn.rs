//! Windows の通知データベース（wpndatabase.db）を読み取り専用で見張る。
//!
//! - 書き込むのは Windows（WpnUserService）だけ。こちらは SQLITE_OPEN_READ_ONLY で開き、読むだけ
//! - 起動したときにすでにあった通知は読まない（そこから先に届いたものだけ）
//! - 同じ ID の通知が書き換えられる（ON CONFLICT REPLACE）ことがあるので、読んだ ID を覚えておく

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

use super::{
    Kind, Notice, NotifyConfig, app_name, build, claude_needs_reply, is_claude, toast_texts,
};

/// 場所は Windows に聞く（環境変数 LOCALAPPDATA を変えて、このアプリの記録だけ別の所に置いていても読めるように）。
pub fn db_path() -> PathBuf {
    use windows_sys::Win32::UI::Shell::{CSIDL_LOCAL_APPDATA, SHGetFolderPathW};
    let mut buf = [0u16; 260];
    let null = std::ptr::null_mut();
    // SAFETY: MAX_PATH 文字の入れ物に、終わりの 0 付きで書いてもらうだけ。
    let ok =
        unsafe { SHGetFolderPathW(null, CSIDL_LOCAL_APPDATA as i32, null, 0, buf.as_mut_ptr()) };
    let dir = if ok >= 0 {
        let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        PathBuf::from(String::from_utf16_lossy(&buf[..n]))
    } else {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
    };
    dir.join(r"Microsoft\Windows\Notifications\wpndatabase.db")
}

/// 読んだ ID を覚えておく数
const SEEN_MAX: usize = 500;

pub struct Watcher {
    cfg: NotifyConfig,
    db: Option<Connection>,
    /// ここより前に届いたものは読まない（FILETIME）
    since: i64,
    seen: HashSet<i64>,
    seen_order: VecDeque<i64>,
}

/// 届いた通知 1 件（読み上げる形にする前）
pub struct Raw {
    pub id: i64,
    pub primary_id: String,
    /// 通知のタグ（アプリが付ける。Claude なら `ask-question-…`・`idle-…`）
    pub tag: String,
    pub texts: Vec<String>,
}

impl Watcher {
    /// 開いて、今ある通知を「読んだ」ことにする。
    pub fn open(cfg: NotifyConfig) -> Result<Self, String> {
        let mut w = Watcher {
            cfg,
            db: None,
            since: 0,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
        };
        w.connect()?;
        w.skip_existing()
            .map_err(|e| format!("通知データベースを読めません: {e}"))?;
        Ok(w)
    }

    /// 今ある通知を「読んだ」ことにする。同じ時刻に続けて届く分を落とさないよう `query` は `since` ちょうどの分も
    /// 見るので、いちばん新しいものは ID も覚えておく（覚えないと、起動のたびにその 1 件を読む）。
    fn skip_existing(&mut self) -> rusqlite::Result<()> {
        self.since = self.db.as_ref().expect("connected").query_row(
            "SELECT IFNULL(MAX(ArrivalTime), 0) FROM Notification",
            [],
            |r| r.get(0),
        )?;
        self.query().map(drop)
    }

    fn connect(&mut self) -> Result<(), String> {
        let path = db_path();
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("通知データベース {} を開けません: {e}", path.display()))?;
        // Windows が書いている途中なら少し待つ
        let _ = db.busy_timeout(std::time::Duration::from_millis(500));
        self.db = Some(db);
        Ok(())
    }

    /// 前回から新しく届いたトースト通知（古い順）。
    ///
    /// 毎回開き直す: 読み取り専用で開いたままだと、Windows があとから書き足した分が見えない
    /// （-shm に書けないので、開いた時の索引のまま読み続ける。2026-12-06 実機で確認）。開くのは 1ms ほど。
    pub fn poll_raw(&mut self) -> Vec<Raw> {
        if self.connect().is_err() {
            return Vec::new();
        }
        let r = self.query().unwrap_or_default();
        self.db = None;
        r
    }

    fn query(&mut self) -> rusqlite::Result<Vec<Raw>> {
        let db = self.db.as_ref().expect("connected");
        let mut st = db.prepare(
            "SELECT n.Id, h.PrimaryId, n.Payload, n.ArrivalTime, n.Tag FROM Notification n \
             JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
             WHERE n.Type = 'toast' AND n.ArrivalTime >= ?1 ORDER BY n.ArrivalTime, n.Id",
        )?;
        type Row = (i64, String, Vec<u8>, i64, Option<String>);
        let rows: Vec<Row> = st
            .query_map([self.since], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4).ok()))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for (id, primary_id, payload, arrival, tag) in rows {
            self.since = self.since.max(arrival);
            if !self.seen.insert(id) {
                continue;
            }
            self.seen_order.push_back(id);
            if self.seen_order.len() > SEEN_MAX
                && let Some(old) = self.seen_order.pop_front()
            {
                self.seen.remove(&old);
            }
            out.push(Raw {
                id,
                primary_id,
                tag: tag.unwrap_or_default(),
                texts: toast_texts(&String::from_utf8_lossy(&payload)),
            });
        }
        Ok(out)
    }

    /// 新しく届いた通知のうち、読み上げるアプリのもの。
    pub fn poll(&mut self) -> Vec<Notice> {
        let raws = self.poll_raw();
        raws.into_iter()
            .filter_map(|r| {
                let app = app_name(&self.cfg, &r.primary_id)?;
                let mut n = build(&self.cfg, &app, &r.texts)?;
                if is_claude(&r.primary_id)
                    && let Kind::Other { needs_reply, .. } = &mut n.kind
                {
                    *needs_reply = claude_needs_reply(&r.tag, &n.full_body);
                }
                Some(n)
            })
            .collect()
    }
}

/// 通知センターに通知が残っているアプリの ID と件数（設定の `[notify.apps]` に書く ID を探す用。中身は読まない）。
pub fn list_apps() -> Result<Vec<(String, i64)>, String> {
    let db = Connection::open_with_flags(db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("通知データベースを開けません: {e}"))?;
    let mut st = db
        .prepare(
            "SELECT h.PrimaryId, COUNT(n.Id) FROM NotificationHandler h \
             LEFT JOIN Notification n ON n.HandlerId = h.RecordId AND n.Type = 'toast' \
             GROUP BY h.PrimaryId HAVING COUNT(n.Id) > 0 ORDER BY 2 DESC, 1",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_from_before_the_start_are_not_read() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE NotificationHandler (RecordId INTEGER, PrimaryId TEXT);
             CREATE TABLE Notification (Id INTEGER, HandlerId INTEGER, Type TEXT, Payload BLOB, ArrivalTime INTEGER, Tag TEXT);
             INSERT INTO NotificationHandler VALUES (1, 'Discord');
             INSERT INTO Notification VALUES (1, 1, 'toast', x'', 100, ''), (2, 1, 'toast', x'', 200, '');",
        )
        .unwrap();
        let mut w = Watcher {
            cfg: NotifyConfig::default(),
            db: Some(db),
            since: 0,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
        };
        w.skip_existing().unwrap();
        assert!(w.query().unwrap().is_empty());
        // あとから届いたものは、起動前のいちばん新しいものと同じ時刻でも 1 回だけ読む
        w.db.as_ref()
            .unwrap()
            .execute_batch(
                "INSERT INTO Notification VALUES (3, 1, 'toast', x'', 200, ''), (4, 1, 'toast', x'', 300, '');",
            )
            .unwrap();
        let ids: Vec<i64> = w.query().unwrap().iter().map(|r| r.id).collect();
        assert_eq!(ids, [3, 4]);
        assert!(w.query().unwrap().is_empty());
    }
}
