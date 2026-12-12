//! gateway との取り決め（proto 1）。OpenAI 互換のつなぎ先も、手元で同じ形に直して使う（backend/openai.rs）。
//!
//! 1 行 1 JSON。知らない `type` と知らない項目は無視する（両方向とも、版を上げずに項目を足せるように）。

use serde::{Deserialize, Serialize};

pub const PROTO: u32 = 1;

/// クライアント → サーバー。
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg<'a> {
    Hello {
        proto: u32,
        client: &'a str,
        mode: &'a str,
        /// この PC の名前（複数の PC のどれが話すかの判断にだけ使われる。認証には使わない）
        #[serde(skip_serializing_if = "Option::is_none")]
        device: Option<&'a str>,
        /// PC のおおよその位置（小数 1 桁に丸めたもの。雑談の天気の話題用）
        #[serde(skip_serializing_if = "Option::is_none")]
        location: Option<crate::location::Location>,
    },
    Chat {
        id: &'a str,
        conversation_id: &'a str,
        text: &'a str,
        mode: &'a str,
        /// この conversation_id の最初の発言。再起動で文脈が消えたのか、新しい会話なのかをサーバーが見分けるため。
        #[serde(skip_serializing_if = "is_false")]
        first: bool,
        /// 思考の上限なし（Discord の `!deep` と同じ）。
        #[serde(skip_serializing_if = "is_false")]
        deep: bool,
    },
    /// 通知・フレンドの様子・雑談への反応を頼む（サーバーの features に "react" があるときだけ）。
    /// event の中身は第三者のデータとして扱われ、記憶や会話の履歴には入らない。
    React {
        id: &'a str,
        mode: &'a str,
        event: &'a serde_json::Value,
    },
    Cancel {
        id: &'a str,
    },
    Reset {
        conversation_id: &'a str,
    },
    Ping {
        id: &'a str,
    },
    MemoryList,
    /// 出来事の記録を足す（features に "sync"。AI は通さず、すぐ history_ok が返る）。
    HistoryAdd {
        id: &'a str,
        events: &'a [serde_json::Value],
    },
    /// 出来事の記録を全部消す（すべての PC の分。読み方の辞書は残る）。
    HistoryClear {
        id: &'a str,
    },
    /// ユーザーがこの PC の前にいる（返事なし。5 分に 1 回まで）。位置も更新できる。
    Presence {
        #[serde(skip_serializing_if = "Option::is_none")]
        location: Option<crate::location::Location>,
    },
    /// 読み方の辞書の差分をもらう（`since` が無ければ全部）。
    ReadingsSync {
        id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        since: Option<&'a str>,
    },
    /// 読み方を直す（読みが空なら消す）。
    ReadingsSet {
        id: &'a str,
        items: &'a [Reading],
    },
    /// 英語の名前の読みを推定してもらう（features に "readings"。サーバーの裏の仕事。辞書にある語はすぐ返る）。
    #[serde(rename = "readings")]
    ReadingsAsk {
        id: &'a str,
        words: &'a [Word],
    },
    /// 記憶の項目を消す。自動の項目（a-rhythm・a-games）は止まる（friends）。
    MemoryDelete {
        id: &'a str,
        ids: &'a [&'a str],
    },
    /// 会話から覚えたことを全部消す（`scope` は all）。
    MemoryClear {
        id: &'a str,
        scope: &'a str,
    },
    /// 止めた自動の項目を戻す（`kind` は rhythm / games。friends）。
    MemoryAuto {
        id: &'a str,
        kind: &'a str,
        on: bool,
    },
    /// 友達のメモの一覧（friends。AI は通さず、すぐ返る）。
    FriendsList {
        id: &'a str,
    },
    /// 友達のメモを消す（消したあとの出来事からはまた覚える）。
    FriendsDelete {
        id: &'a str,
        ids: &'a [String],
    },
    /// その名前の人を覚えない（記録からも消える）・覚えない人から外す。
    FriendsExclude {
        id: &'a str,
        name: &'a str,
        on: bool,
    },
    /// 友達のメモを作る・使うのをやめる／また始める。
    FriendsSet {
        id: &'a str,
        enabled: bool,
    },
    /// 友達のメモを全部消す（覚えない人の一覧は残る）。
    FriendsClear {
        id: &'a str,
    },
    /// 語録の辞書の一覧（slang。AI は通さず、すぐ返る）。
    SlangList {
        id: &'a str,
    },
    /// 語録に教える（`meaning` が空なら消す。slang）。
    SlangSet {
        id: &'a str,
        items: &'a [SlangEntry],
    },
}

/// 語録の 1 語（ネットミーム・内輪の言葉の意味。protocol.rs）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlangEntry {
    pub text: String,
    pub meaning: String,
    /// user（教えた）・search（AI が検索して覚えた）。送るときは付けない
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

/// 友達のメモの 1 人。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Friend {
    pub id: String,
    pub name: String,
    pub apps: Vec<String>,
    pub contact: String,
    pub contacts_30d: u32,
    pub last_contact: String,
    pub games: Vec<FriendGame>,
    pub topics: Vec<FriendTopic>,
    pub impression: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FriendGame {
    pub game: String,
    pub times: u32,
    pub last: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FriendTopic {
    pub topic: String,
    pub date: String,
}

/// 記録から自動で作る記憶の項目（a-rhythm・a-games）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AutoItem {
    pub id: String,
    pub text: String,
    pub on: bool,
}

/// 読みを推定してほしい語。`hint` は name（ユーザー名）・game（ゲーム名）・word（そのほか）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Word {
    pub text: String,
    pub hint: &'static str,
}

/// 読み方の辞書の 1 語。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub text: String,
    #[serde(default)]
    pub reading: String,
}

/// 辞書の写しに届く 1 語（`source` は user / official / guess）。
#[derive(Debug, Clone, Deserialize)]
pub struct SyncedReading {
    pub text: String,
    #[serde(default)]
    pub reading: String,
    #[serde(default)]
    pub source: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// サーバー → クライアント。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    HelloOk {
        proto: u32,
        #[serde(default)]
        characters: Vec<Character>,
        /// サーバーが受け付ける追加の依頼（例 "react"）
        #[serde(default)]
        features: Vec<String>,
    },
    Status {
        #[serde(default)]
        id: Option<String>,
        phase: String,
        #[serde(default)]
        detail: Option<String>,
    },
    /// 発言。届いた順に表示・読み上げる（index は見ない）。
    Turn {
        id: String,
        speaker: String,
        text: String,
        #[serde(default)]
        emotion: Option<String>,
        #[serde(default)]
        intensity: Option<u32>,
    },
    Done {
        id: String,
        #[serde(default)]
        sources: Vec<String>,
        #[serde(default)]
        seconds: Option<f64>,
        #[serde(default)]
        context_reset: bool,
        /// react の答えの中の英語の名前の読み（すぐ使い、辞書の写しにも足す）
        #[serde(default)]
        readings: Vec<Reading>,
    },
    HistoryOk {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        added: u32,
        #[serde(default)]
        duplicates: u32,
        #[serde(default)]
        invalid: u32,
    },
    /// readings_sync の返事（cursor あり）と、読み方の推定の返事（cursor なし）の両方。
    Readings {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        cursor: Option<String>,
        /// true なら写しを置き換える
        #[serde(default)]
        full: bool,
        #[serde(default)]
        items: Vec<SyncedReading>,
    },
    ReadingsOk {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        changed: u32,
        #[serde(default)]
        cursor: Option<String>,
    },
    Error {
        #[serde(default)]
        id: Option<String>,
        code: String,
        #[serde(default)]
        message: Option<String>,
    },
    Pong {},
    ResetOk {},
    Memory {
        #[serde(default)]
        user: serde_json::Value,
        #[serde(default)]
        growth: serde_json::Value,
        /// 記録から自動で作る項目（friends のあるサーバーだけ）
        #[serde(default)]
        auto: Vec<AutoItem>,
    },
    MemoryOk {
        #[serde(default)]
        id: Option<String>,
    },
    /// friends_list の返事。
    Friends {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        enabled: bool,
        #[serde(default)]
        items: Vec<Friend>,
        #[serde(default)]
        excluded: Vec<String>,
    },
    FriendsOk {
        #[serde(default)]
        id: Option<String>,
    },
    /// slang_list の返事。
    Slang {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        items: Vec<SlangEntry>,
    },
    SlangOk {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        n: u32,
    },
    /// 知らない type は無視する。
    #[serde(other)]
    Unknown,
}

/// hello_ok のキャラ一覧。感情の一覧も届くが、VOICEPEAK に渡せる感情は設定（voice.emotions）で決めるので読まない。
#[derive(Debug, Clone, Deserialize)]
pub struct Character {
    pub id: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_serializes_flags_only_when_set() {
        let m = ClientMsg::Chat {
            id: "c-1",
            conversation_id: "abc",
            text: "こんにちは",
            mode: "duo",
            first: true,
            deep: false,
        };
        let s = serde_json::to_string(&m).unwrap();
        assert_eq!(
            s,
            r#"{"type":"chat","id":"c-1","conversation_id":"abc","text":"こんにちは","mode":"duo","first":true}"#
        );
        let s = serde_json::to_string(&ClientMsg::MemoryList).unwrap();
        assert_eq!(s, r#"{"type":"memory_list"}"#);
    }

    #[test]
    fn parses_server_lines_seen_in_the_wild() {
        // 2026-12-06 の接続テストで実際に届いた行。
        let turn: ServerMsg = serde_json::from_str(
            r#"{"type": "turn", "id": "c-1", "index": 0, "speaker": "shiro", "text": "はじめまして。", "emotion": "happy"}"#,
        )
        .unwrap();
        assert!(matches!(turn, ServerMsg::Turn { ref speaker, .. } if speaker == "shiro"));
        let done: ServerMsg = serde_json::from_str(
            r#"{"type": "done", "id": "c-1", "sources": [], "seconds": 48.2, "context_reset": false}"#,
        )
        .unwrap();
        assert!(matches!(
            done,
            ServerMsg::Done {
                context_reset: false,
                ..
            }
        ));
        let unknown: ServerMsg =
            serde_json::from_str(r#"{"type": "something_new", "x": 1}"#).unwrap();
        assert!(matches!(unknown, ServerMsg::Unknown));
        let extra: ServerMsg =
            serde_json::from_str(r#"{"type": "pong", "id": "p", "new_field": true}"#).unwrap();
        assert!(matches!(extra, ServerMsg::Pong { .. }));
    }

    #[test]
    fn sync_messages() {
        let s = serde_json::to_string(&ClientMsg::Presence { location: None }).unwrap();
        assert_eq!(s, r#"{"type":"presence"}"#);
        let s = serde_json::to_string(&ClientMsg::ReadingsSync {
            id: "r-1",
            since: None,
        })
        .unwrap();
        assert_eq!(s, r#"{"type":"readings_sync","id":"r-1"}"#);
        let s = serde_json::to_string(&ClientMsg::Hello {
            proto: 1,
            client: "x",
            mode: "duo",
            device: Some("PC1"),
            location: crate::location::Location::rounded(35.66, 139.7),
        })
        .unwrap();
        assert!(
            s.ends_with(r#""device":"PC1","location":{"lat":35.7,"lon":139.7}}"#),
            "{s}"
        );
        let done: ServerMsg = serde_json::from_str(
            r#"{"type":"done","id":"r-1","readings":[{"text":"RAIN CODE","reading":"レインコード"}]}"#,
        )
        .unwrap();
        assert!(
            matches!(done, ServerMsg::Done { ref readings, .. } if readings[0].reading == "レインコード")
        );
        let r: ServerMsg = serde_json::from_str(
            r#"{"type":"readings","id":"s","cursor":"12","full":true,"items":[{"text":"a b","reading":"","source":"user"}]}"#,
        )
        .unwrap();
        assert!(
            matches!(r, ServerMsg::Readings { full: true, ref items, .. } if items[0].reading.is_empty())
        );
        let h: ServerMsg =
            serde_json::from_str(r#"{"type":"history_ok","id":"h","added":2,"duplicates":1}"#)
                .unwrap();
        assert!(matches!(h, ServerMsg::HistoryOk { added: 2, .. }));
        // 読み方の推定: 依頼の type は readings、返事は cursor の無い readings
        let words = [Word {
            text: "RAIN CODE".into(),
            hint: "game",
        }];
        let s = serde_json::to_string(&ClientMsg::ReadingsAsk {
            id: "y-1",
            words: &words,
        })
        .unwrap();
        assert_eq!(
            s,
            r#"{"type":"readings","id":"y-1","words":[{"text":"RAIN CODE","hint":"game"}]}"#
        );
        let r: ServerMsg = serde_json::from_str(
            r#"{"type":"readings","id":"y-1","items":[{"text":"RAIN CODE","reading":"レインコード","source":"official"}]}"#,
        )
        .unwrap();
        assert!(
            matches!(r, ServerMsg::Readings { cursor: None, ref items, .. } if items.len() == 1)
        );
    }

    #[test]
    fn slang_messages() {
        let items = [SlangEntry {
            text: "わこつ".into(),
            meaning: "配信の始まりのあいさつ".into(),
            source: String::new(),
        }];
        let s = serde_json::to_string(&ClientMsg::SlangSet {
            id: "s-2",
            items: &items,
        })
        .unwrap();
        assert_eq!(
            s,
            r#"{"type":"slang_set","id":"s-2","items":[{"text":"わこつ","meaning":"配信の始まりのあいさつ"}]}"#
        );
        let m: ServerMsg = serde_json::from_str(
            r#"{"type":"slang","id":"s-1","items":[{"text":"草","meaning":"笑い","source":"search"}]}"#,
        )
        .unwrap();
        assert!(matches!(m, ServerMsg::Slang { ref items, .. } if items[0].source == "search"));
        let ok: ServerMsg =
            serde_json::from_str(r#"{"type":"slang_ok","id":"s-2","n":1}"#).unwrap();
        assert!(matches!(ok, ServerMsg::SlangOk { n: 1, .. }));
    }

    #[test]
    fn friends_messages() {
        let ids = ["p12".to_string()];
        let s = serde_json::to_string(&ClientMsg::FriendsDelete {
            id: "f-2",
            ids: &ids,
        })
        .unwrap();
        assert_eq!(s, r#"{"type":"friends_delete","id":"f-2","ids":["p12"]}"#);
        let s = serde_json::to_string(&ClientMsg::FriendsExclude {
            id: "f-3",
            name: "はなこ",
            on: true,
        })
        .unwrap();
        assert_eq!(
            s,
            r#"{"type":"friends_exclude","id":"f-3","name":"はなこ","on":true}"#
        );
        let s = serde_json::to_string(&ClientMsg::MemoryDelete {
            id: "m-1",
            ids: &["a-rhythm"],
        })
        .unwrap();
        assert_eq!(
            s,
            r#"{"type":"memory_delete","id":"m-1","ids":["a-rhythm"]}"#
        );
        let s = serde_json::to_string(&ClientMsg::MemoryAuto {
            id: "m-2",
            kind: "games",
            on: true,
        })
        .unwrap();
        assert_eq!(
            s,
            r#"{"type":"memory_auto","id":"m-2","kind":"games","on":true}"#
        );
        // 友達のメモの例
        let f: ServerMsg = serde_json::from_str(
            r#"{"type":"friends","id":"f-1","enabled":true,
 "items":[{"id":"p12","name":"たろう","apps":["Discord","Steam"],"contact":"週に数回","contacts_30d":11,
           "first_seen":"2026-12-06","last_contact":"2026-12-08",
           "games":[{"game":"ほしぞらクエスト","times":6,"last":"2026-12-08"}],
           "topics":[{"topic":"新作ゲームの発売日","date":"2026-12-08"}],
           "impression":"ゲームの新作にいつも一番乗りの人"}],
 "excluded":["はなこ"]}"#,
        )
        .unwrap();
        match f {
            ServerMsg::Friends {
                enabled,
                items,
                excluded,
                ..
            } => {
                assert!(enabled);
                assert_eq!(items[0].games[0].times, 6);
                assert_eq!(items[0].topics[0].topic, "新作ゲームの発売日");
                assert_eq!(excluded, vec!["はなこ".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        let m: ServerMsg = serde_json::from_str(
            r#"{"type":"memory","id":null,"user":[],"growth":{},
 "auto":[{"id":"a-rhythm","text":"平日は 20〜25 時","on":true,"updated":"2026-12-09"},{"id":"a-games","text":"","on":false}]}"#,
        )
        .unwrap();
        assert!(matches!(m, ServerMsg::Memory { ref auto, .. } if auto.len() == 2 && !auto[1].on));
        // 古いサーバー（auto なし）
        let m: ServerMsg =
            serde_json::from_str(r#"{"type":"memory","user":[],"growth":{}}"#).unwrap();
        assert!(matches!(m, ServerMsg::Memory { ref auto, .. } if auto.is_empty()));
    }
}
