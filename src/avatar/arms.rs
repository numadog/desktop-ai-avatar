//! 腕の部品（`[rig] parts` の `.腕1.png` など）を、歩くときに脚と逆の向きへ振る。
//!
//! 部品は肩のつけ根まで描いてあるので、肩を軸にそのまま回す。部品が無い立ち絵では腕は動かさず、
//! 体全体をゆらして歩きを表す（walk.rs の `WADDLE`）。

use std::f64::consts::PI;

use super::legs::{Piece, rotate};

/// 振る角度（ラジアン。6 度ほど）
pub const SWING: f64 = 0.10;

/// 腕 1 本（座標は立ち絵の中）。
#[derive(Clone)]
pub struct Arm {
    pub piece: Piece,
    /// 肩（回す軸）
    pub pivot: (f64, f64),
}

/// 歩く周期 `cycle` のときの、腕の振り（ラジアン。正で手が前 = -x へ）。`left` は立ち絵の左側の腕。
/// 腕は同じ側の脚と逆に振る（左の腕は右の脚が前に出ているときに前へ）。
pub fn angle(cycle: Option<f64>, left: bool) -> f64 {
    match cycle {
        None => 0.0,
        Some(u) => {
            let s = (u * 2.0 * PI).sin();
            if left { -SWING * s } else { SWING * s }
        }
    }
}

/// 腕を描く（体の上に）。原点と `mirror` は体のパーツと同じ。
#[allow(clippy::too_many_arguments)]
pub fn draw(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    arm: &Arm,
    angle: f64,
    mirror: Option<i32>,
) {
    rotate(dst, dw, dh, ox, oy, &arm.piece, arm.pivot, angle, mirror);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 幅 4・高さ 20 の腕（x 13..17、y 5..25）。肩は上の端の真ん中
    fn arm() -> Arm {
        Arm {
            piece: Piece {
                x: 13,
                y: 5,
                w: 4,
                h: 20,
                px: vec![0xFFC0_8080; 80],
            },
            pivot: (15.0, 5.0),
        }
    }

    fn middle(b: &[u32], y: usize) -> f64 {
        let xs: Vec<usize> = (0..30).filter(|&x| b[y * 30 + x] >> 24 >= 128).collect();
        (xs[0] + xs[xs.len() - 1]) as f64 / 2.0
    }

    #[test]
    fn swings_the_hand_but_not_the_shoulder() {
        let mut still = vec![0u32; 30 * 30];
        draw(&mut still, 30, 30, 0, 0, &arm(), 0.0, None);
        let mut b = vec![0u32; 30 * 30];
        draw(&mut b, 30, 30, 0, 0, &arm(), 0.3, None);
        assert!(
            (middle(&b, 6) - middle(&still, 6)).abs() <= 1.0,
            "肩は動かない"
        );
        assert!(middle(&b, 22) < middle(&still, 22) - 3.0, "手は前（左）へ");
    }

    #[test]
    fn arms_and_legs_swing_opposite() {
        // 左の腕は右の脚と同じ向きに振る（脚は 1/4 周で左が前）
        assert!(angle(Some(0.25), true) < 0.0 && angle(Some(0.25), false) > 0.0);
        assert_eq!(angle(None, true), 0.0);
    }
}
