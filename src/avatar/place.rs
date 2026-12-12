//! 立ち絵・吹き出し・入力欄の置き場所の計算（Win32 を呼ばない部分。テストできるように分けてある）。
//!
//! - 基準は**立ち絵そのもの**（吹き出しを除いた体の範囲）。吹き出しが出ても消えても、モードで幅が変わっても、立ち絵は動かない
//! - 立ち絵が画面（その立ち絵があるモニターの作業領域）の上半分にあれば、吹き出しは立ち絵の下・入力欄は立ち絵の上に出す。
//!   下半分なら今までどおり、吹き出しは上・入力欄は下。左右も同じで、左半分なら吹き出しと入力欄を右へ伸ばす
//! - 起動したときと、タスクトレイで隅を選び直したときは、選んだ隅に置く（ドラッグした位置は覚えない）

/// 立ち絵を置く画面の隅。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];

    /// 設定ファイル・state.json の書き方（`top-left` など）。日本語（`左上` など）も受け付ける。
    pub fn parse(s: &str) -> Option<Corner> {
        match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "top-left" | "左上" => Some(Corner::TopLeft),
            "top-right" | "右上" => Some(Corner::TopRight),
            "bottom-left" | "左下" => Some(Corner::BottomLeft),
            "bottom-right" | "右下" => Some(Corner::BottomRight),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomLeft => "bottom-left",
            Corner::BottomRight => "bottom-right",
        }
    }

    /// メニューに出す名前。
    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => "左上",
            Corner::TopRight => "右上",
            Corner::BottomLeft => "左下",
            Corner::BottomRight => "右下",
        }
    }

    pub fn is_top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }

    pub fn is_left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }
}

/// 画面上の四角（x, y, 幅, 高さ。画面の実ピクセル）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
}

/// 立ち絵の今の置き場所（入力欄はこれを見て自分の場所を決める）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    /// 立ち絵（吹き出しを除く）の範囲
    pub figure: Rect,
    /// 立ち絵があるモニターの作業領域（タスクバーを除いた範囲）
    pub work: Rect,
    /// 画面の上半分にいる（吹き出しは下、入力欄は上）
    pub top: bool,
    /// 画面の左半分にいる（吹き出しと入力欄は右へ伸ばす）
    pub left: bool,
}

/// 立ち絵が作業領域の上半分・左半分にいるか。
pub fn sides(figure: Rect, work: Rect) -> (bool, bool) {
    let (fx, fy) = figure.center();
    let (wx, wy) = work.center();
    (fy < wy, fx < wx)
}

/// 隅に置くときの立ち絵の左上。`margin` は画面の端から、`reserve` は入力欄の分として上下の端から空ける。
pub fn corner_origin(
    corner: Corner,
    work: Rect,
    w: i32,
    h: i32,
    margin: i32,
    reserve: i32,
) -> (i32, i32) {
    let x = if corner.is_left() {
        work.x + margin
    } else {
        work.right() - margin - w
    };
    let y = if corner.is_top() {
        work.y + reserve
    } else {
        work.bottom() - reserve - h
    };
    (x, y)
}

/// 立ち絵の大きさが変わる（モードの切替）とき、画面の端に近い側をそろえた新しい左上。
pub fn resize_origin(old: Rect, w: i32, h: i32, top: bool, left: bool) -> (i32, i32) {
    let x = if left { old.x } else { old.right() - w };
    let y = if top { old.y } else { old.bottom() - h };
    (x, y)
}

/// 吹き出しを付けた窓の中で、立ち絵をどこに描くか（窓の左上からのずれ）。
/// `win_w` は窓の幅（吹き出しのために立ち絵より広いことがある）、`zone` は吹き出しの高さ。
pub fn figure_offset(fig_w: i32, win_w: i32, zone: i32, top: bool, left: bool) -> (i32, i32) {
    let dx = if left { 0 } else { win_w - fig_w };
    let dy = if top { 0 } else { zone };
    (dx, dy)
}

/// 入力欄の置き場所。ふだんは立ち絵の真下、上半分にいるときは真上（反対側には吹き出しが出るので）。
/// 幅は立ち絵の幅（`min_w` より狭ければ `min_w`）で、画面の端に近い側をそろえる。最後に作業領域の中に収める
/// （端に付けすぎて入らないときは、立ち絵に少し重なる）。
pub fn bar_rect(p: &Placement, h: i32, gap: i32, min_w: i32) -> Rect {
    let f = p.figure;
    let wa = p.work;
    let w = f.w.max(min_w).min(wa.w.max(1));
    let x = if p.left { f.x } else { f.right() - w };
    let y = if p.top {
        f.y - gap - h
    } else {
        f.bottom() + gap
    };
    Rect {
        x: x.clamp(wa.x, (wa.right() - w).max(wa.x)),
        y: y.clamp(wa.y, (wa.bottom() - h).max(wa.y)),
        w,
        h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WA: Rect = Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1040,
    };

    fn placed(corner: Corner) -> Placement {
        let (x, y) = corner_origin(corner, WA, 400, 520, 16, 46);
        let figure = Rect {
            x,
            y,
            w: 400,
            h: 520,
        };
        let (top, left) = sides(figure, WA);
        Placement {
            figure,
            work: WA,
            top,
            left,
        }
    }

    #[test]
    fn parse_names() {
        for c in Corner::ALL {
            assert_eq!(Corner::parse(c.as_str()), Some(c));
            assert_eq!(Corner::parse(c.label()), Some(c));
        }
        assert_eq!(Corner::parse(" Top_Left "), Some(Corner::TopLeft));
        assert_eq!(Corner::parse("middle"), None);
        assert_eq!(Corner::default(), Corner::BottomRight);
    }

    #[test]
    fn corners_land_in_their_half() {
        for c in Corner::ALL {
            let p = placed(c);
            assert_eq!((p.top, p.left), (c.is_top(), c.is_left()), "{c:?}");
            assert!(p.figure.x >= WA.x && p.figure.right() <= WA.right());
            assert!(p.figure.y >= WA.y && p.figure.bottom() <= WA.bottom());
        }
    }

    #[test]
    fn bar_goes_to_the_open_side() {
        for c in Corner::ALL {
            let p = placed(c);
            let b = bar_rect(&p, 38, 4, 300);
            if c.is_top() {
                assert_eq!(b.bottom(), p.figure.y - 4, "{c:?}: 立ち絵の上");
            } else {
                assert_eq!(b.y, p.figure.bottom() + 4, "{c:?}: 立ち絵の下");
            }
            assert!(b.y >= WA.y && b.bottom() <= WA.bottom(), "{c:?}: 画面内");
            // 画面の端に近い側をそろえる
            if c.is_left() {
                assert_eq!(b.x, p.figure.x);
            } else {
                assert_eq!(b.right(), p.figure.right());
            }
        }
    }

    #[test]
    fn bar_stays_on_screen_when_no_room() {
        // 上の端にぴったり付けた → 入力欄は画面の上端（立ち絵に少し重なる）。吹き出しのある下には回さない
        let figure = Rect {
            x: 100,
            y: 0,
            w: 400,
            h: 300,
        };
        let p = Placement {
            figure,
            work: WA,
            top: true,
            left: true,
        };
        assert_eq!(bar_rect(&p, 38, 4, 300).y, 0);
        // 下の端に付けた → 画面の下端（今までと同じ）
        let figure = Rect {
            x: 100,
            y: WA.bottom() - 300,
            w: 400,
            h: 300,
        };
        let p = Placement {
            figure,
            work: WA,
            top: false,
            left: true,
        };
        assert_eq!(bar_rect(&p, 38, 4, 300).bottom(), WA.bottom());
    }

    #[test]
    fn narrow_figure_bar_grows_inward() {
        let figure = Rect {
            x: 16,
            y: 46,
            w: 200,
            h: 520,
        };
        let p = Placement {
            figure,
            work: WA,
            top: true,
            left: true,
        };
        let b = bar_rect(&p, 38, 4, 300);
        assert_eq!((b.x, b.w), (16, 300));
        let figure = Rect {
            x: WA.right() - 216,
            ..figure
        };
        let b = bar_rect(
            &Placement {
                figure,
                left: false,
                ..p
            },
            38,
            4,
            300,
        );
        assert_eq!(b.right(), figure.right());
    }

    #[test]
    fn second_monitor_is_respected() {
        // 左にある 2 枚目のモニター（座標が負）
        let wa = Rect {
            x: -1280,
            y: 0,
            w: 1280,
            h: 984,
        };
        let (x, y) = corner_origin(Corner::TopLeft, wa, 400, 520, 16, 46);
        let figure = Rect {
            x,
            y,
            w: 400,
            h: 520,
        };
        assert_eq!((x, y), (-1264, 46));
        assert_eq!(sides(figure, wa), (true, true));
        let b = bar_rect(
            &Placement {
                figure,
                work: wa,
                top: true,
                left: true,
            },
            38,
            4,
            300,
        );
        assert_eq!((b.x, b.y), (-1264, 4));
    }

    #[test]
    fn resize_keeps_the_outer_edges() {
        let old = Rect {
            x: 1000,
            y: 500,
            w: 400,
            h: 520,
        };
        assert_eq!(resize_origin(old, 200, 500, false, false), (1200, 520));
        assert_eq!(resize_origin(old, 200, 500, true, true), (1000, 500));
        // 窓の中の立ち絵の位置: 吹き出しは画面の内側へ
        assert_eq!(figure_offset(200, 300, 80, false, false), (100, 80));
        assert_eq!(figure_offset(200, 300, 80, true, true), (0, 0));
    }
}
