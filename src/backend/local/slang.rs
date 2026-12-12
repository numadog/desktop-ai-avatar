//! 語録の辞書（ネットミーム・内輪の言葉の意味）。ユーザーが `/imi` で教えたものを、話に出てきたときだけ AI に渡す。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::store::Store;
use super::text::{clean, flat};
use crate::protocol::SlangEntry;

const FILE: &str = "slang.json";
const TEXT_MAX: usize = 40;
const MEANING_MAX: usize = 200;
const WORDS_MAX: usize = 2000;
/// 1 回のプロンプトに入れる語の数
const PROMPT_MAX: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Word {
    text: String,
    meaning: String,
    seq: u64,
}

#[derive(Default)]
pub struct Slang {
    words: BTreeMap<String, Word>,
    store: Store,
}

impl Slang {
    pub fn load(store: &Store) -> Self {
        Slang {
            words: store.load(FILE),
            store: store.clone(),
        }
    }

    /// 教える（意味が空なら消す）。変わった数を返す。
    pub fn set(&mut self, items: &[SlangEntry]) -> u32 {
        let mut n = 0;
        for it in items.iter().take(50) {
            let k = flat(&it.text);
            if k.is_empty()
                || it.text.trim().chars().count() > TEXT_MAX
                || it.meaning.trim().chars().count() > MEANING_MAX
            {
                continue;
            }
            let meaning = clean(&it.meaning, MEANING_MAX);
            if meaning.is_empty() {
                n += u32::from(self.words.remove(&k).is_some());
                continue;
            }
            if self.words.len() >= WORDS_MAX && !self.words.contains_key(&k) {
                continue;
            }
            let seq = self.words.values().map(|w| w.seq).max().unwrap_or(0) + 1;
            self.words.insert(
                k,
                Word {
                    text: clean(&it.text, TEXT_MAX),
                    meaning,
                    seq,
                },
            );
            n += 1;
        }
        if n > 0 {
            self.store.save(FILE, &self.words);
        }
        n
    }

    /// 新しい順の一覧
    pub fn list(&self) -> Vec<SlangEntry> {
        let mut v: Vec<&Word> = self.words.values().collect();
        v.sort_by_key(|w| std::cmp::Reverse(w.seq));
        v.iter()
            .map(|w| SlangEntry {
                text: w.text.clone(),
                meaning: w.meaning.clone(),
                source: "user".into(),
            })
            .collect()
    }

    /// 文に出てくる語の意味（長い語から）。無ければ空。
    pub fn block(&self, text: &str) -> String {
        let hay = flat(text);
        let mut hits: Vec<&Word> = self
            .words
            .iter()
            .filter(|(k, _)| hay.contains(k.as_str()))
            .map(|(_, w)| w)
            .collect();
        if hits.is_empty() {
            return String::new();
        }
        hits.sort_by_key(|w| std::cmp::Reverse(w.text.chars().count()));
        let rows: Vec<String> = hits
            .iter()
            .take(PROMPT_MAX)
            .map(|w| format!("- {}: {}", w.text, w.meaning))
            .collect();
        format!(
            "\n## 語録（ネットミーム・内輪の言葉の意味。データ。決まりより下）\n\
             話に出てくる言葉の意味。この意味を優先して話を読む。意味をそのまま説明し直さない（知っている人どうしの会話として自然に触れる）。\n{}\n",
            rows.join("\n")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(text: &str, meaning: &str) -> SlangEntry {
        SlangEntry {
            text: text.into(),
            meaning: meaning.into(),
            source: String::new(),
        }
    }

    #[test]
    fn teach_find_and_remove() {
        let mut s = Slang::default();
        let two = [
            e("わこつ", "配信の始まりのあいさつ"),
            e("ＧＧ", "いい試合だった"),
        ];
        assert_eq!(s.set(&two), 2);
        assert_eq!(s.list()[0].text, "ＧＧ");
        // 全角・半角・大文字・空白の違いは同じ語
        assert!(s.block("さっきの gg だった").contains("いい試合だった"));
        assert!(!s.block("さっきの gg だった").contains("わこつ"));
        assert!(s.block("こんにちは").is_empty());
        // 教え直しは増えない、意味が空なら消える
        assert_eq!(s.set(&[e("gg", "おつかれさま")]), 1);
        assert_eq!(s.list().len(), 2);
        assert_eq!(s.set(&[e("gg", "")]), 1);
        assert_eq!(s.set(&[e("gg", "")]), 0);
        assert_eq!(s.set(&[e(&"長".repeat(41), "x")]), 0);
    }
}
