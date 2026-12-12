//! 立ち絵の大きさ（キャラごとの %）。素材によってキャンバスの余白や頭身が違うので、人ごとに合わせられるようにする。
//! 選ぶ所はタスクトレイと立ち絵の右クリックの「立ち絵の大きさ」（同じメニューを使う）と、設定の `[avatar.sizes]`。

use std::collections::BTreeMap;

/// キャラの id → 大きさ（%）。書いていない人は 100。
pub type Sizes = BTreeMap<String, u32>;

/// メニューに並べる大きさ（%）
pub const STEPS: [u32; 8] = [50, 60, 70, 80, 90, 100, 120, 150];

/// 選べる範囲（設定ファイルにはこの間の数を書ける）
const RANGE: std::ops::RangeInclusive<u32> = 25..=200;

pub fn percent(sizes: &Sizes, id: &str) -> u32 {
    sizes
        .get(id)
        .copied()
        .unwrap_or(100)
        .clamp(*RANGE.start(), *RANGE.end())
}

/// 立ち絵の高さに掛ける倍率。
pub fn factor(sizes: &Sizes, id: &str) -> f32 {
    percent(sizes, id) as f32 / 100.0
}

/// メニューの番号が何個要るか（全員・1 人ずつ）。
pub fn id_count(people: usize) -> usize {
    (people + 1) * STEPS.len()
}

/// 選ばれた番号（先頭からのずれ）の、人と大きさ。`ids` はメニューを作ったときと同じ並び。
pub fn choose(ids: &[String], n: usize) -> Sizes {
    let (who, step) = (n / STEPS.len(), STEPS[n % STEPS.len()]);
    let who = if who == 0 {
        ids
    } else {
        ids.get(who - 1).map_or(&[][..], std::slice::from_ref)
    };
    who.iter().map(|id| (id.clone(), step)).collect()
}

/// 全員が同じ大きさなら、その %。
pub fn common(sizes: &Sizes, ids: &[String]) -> Option<u32> {
    let mut it = ids.iter().map(|id| percent(sizes, id));
    let first = it.next()?;
    it.all(|p| p == first).then_some(first)
}

/// 「立ち絵の大きさ」のサブメニューを作る。番号は `first` から `id_count` 個。
/// 親のメニューに付ければ、親と一緒に壊れる。
#[cfg(windows)]
pub fn menu(
    sizes: &Sizes,
    ids: &[String],
    first: usize,
) -> windows_sys::Win32::UI::WindowsAndMessaging::HMENU {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, HMENU, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let steps = |menu: HMENU, at: usize, now: Option<u32>| {
        for (i, p) in STEPS.iter().enumerate() {
            let check = if now == Some(*p) { MF_CHECKED } else { 0 };
            // SAFETY: 文字列は呼び出しの間生きている（メニューが写しを持つ）。
            unsafe {
                AppendMenuW(
                    menu,
                    MF_STRING | check,
                    at + i,
                    wide(&format!("{p}%")).as_ptr(),
                )
            };
        }
    };
    // SAFETY: 作ったメニューに項目を足すだけ。文字列は呼び出しの間生きている。
    unsafe {
        let menu = CreatePopupMenu();
        steps(menu, first, common(sizes, ids));
        if ids.len() > 1 {
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            let cast = crate::pack::cast();
            for (i, id) in ids.iter().enumerate() {
                let now = percent(sizes, id);
                let sub = CreatePopupMenu();
                steps(sub, first + (i + 1) * STEPS.len(), Some(now));
                let label = wide(&format!("{}だけ（{now}%）", cast.name(id)));
                AppendMenuW(menu, MF_POPUP, sub as usize, label.as_ptr());
            }
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_everyone_or_one() {
        let ids = ["kuro".to_string(), "shiro".to_string()];
        let mut s = Sizes::new();
        assert_eq!(common(&s, &ids), Some(100));
        s.extend(choose(&ids, 2));
        assert_eq!((percent(&s, "kuro"), percent(&s, "shiro")), (70, 70));
        assert_eq!(common(&s, &ids), Some(70));
        // 2 人目だけ 120%
        s.extend(choose(&ids, 2 * STEPS.len() + 6));
        assert_eq!((percent(&s, "kuro"), percent(&s, "shiro")), (70, 120));
        assert_eq!(common(&s, &ids), None);
        assert_eq!(id_count(ids.len()), 3 * STEPS.len());
        // いない人の番号は何もしない
        assert!(choose(&ids, 3 * STEPS.len()).is_empty());
    }

    #[test]
    fn odd_numbers_are_kept_in_range() {
        let s = Sizes::from([("kuro".to_string(), 5), ("shiro".to_string(), 900)]);
        assert_eq!((percent(&s, "kuro"), percent(&s, "shiro")), (25, 200));
        assert!((factor(&s, "kuro") - 0.25).abs() < 1e-6);
    }
}
