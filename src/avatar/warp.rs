//! 立ち絵を傾ける・つぶして描く（歩き回るモード）。
//!
//! 合成済みの立ち絵（乗算済み BGRA）に、軸 `pivot` を中心とした回転と縦横の伸び縮みをかけて、別のバッファへ双一次補間で写す。
//! Win32 に触らないので試験できる。

use super::walk::Pose;

/// 回す前の立ち絵の中の点 p を、回したあとの位置へ写す変換（`pivot + M (p - pivot)`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tf {
    /// M = 回転 × 伸び縮み
    m: [f64; 4],
    /// M の逆
    inv: [f64; 4],
    pivot: (f64, f64),
}

impl Tf {
    pub fn of(p: &Pose) -> Tf {
        // 縦に sy つぶしたら、横は体積を保つように少し広げる
        let sy = p.squash;
        let sx = 1.0 + (1.0 - sy) * 0.6;
        let (s, c) = p.tilt.sin_cos();
        let m = [c * sx, -s * sy, s * sx, c * sy];
        let det = m[0] * m[3] - m[1] * m[2];
        let inv = [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det];
        Tf {
            m,
            inv,
            pivot: p.pivot,
        }
    }

    fn fwd(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x - self.pivot.0, y - self.pivot.1);
        (
            self.pivot.0 + self.m[0] * dx + self.m[1] * dy,
            self.pivot.1 + self.m[2] * dx + self.m[3] * dy,
        )
    }

    /// 回したあとの位置 → 回す前の立ち絵の中の点。
    pub fn back(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x - self.pivot.0, y - self.pivot.1);
        (
            self.pivot.0 + self.inv[0] * dx + self.inv[1] * dy,
            self.pivot.1 + self.inv[2] * dx + self.inv[3] * dy,
        )
    }

    /// 幅 `w`・高さ `h` の立ち絵を写したときに収まる範囲（回す前の立ち絵の左上からのずれと、幅・高さ）。
    pub fn bounds(&self, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let (w, h) = (w as f64, h as f64);
        let pts = [
            self.fwd(0.0, 0.0),
            self.fwd(w, 0.0),
            self.fwd(0.0, h),
            self.fwd(w, h),
        ];
        // 計算の誤差（cos π が -1 ちょうどにならないなど）で 1px 広がらないように、少しだけ内側へ丸める
        let lo = |v: f64| (v + 1e-6).floor() as i32;
        let hi = |v: f64| (v - 1e-6).ceil() as i32;
        let x0 = lo(pts.iter().map(|p| p.0).fold(f64::MAX, f64::min));
        let y0 = lo(pts.iter().map(|p| p.1).fold(f64::MAX, f64::min));
        let x1 = hi(pts.iter().map(|p| p.0).fold(f64::MIN, f64::max));
        let y1 = hi(pts.iter().map(|p| p.1).fold(f64::MIN, f64::max));
        (x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
    }
}

/// `src`（幅 sw・高さ sh）を `tf` で写して、`dst`（幅 dw）の (dx, dy) から幅 tw・高さ th の範囲に書く。
/// (dx, dy) が `tf.bounds` の左上にあたる（`off` はその bounds の左上のずれ）。
#[allow(clippy::too_many_arguments)]
pub fn warp(
    src: &[u32],
    sw: i32,
    sh: i32,
    tf: &Tf,
    off: (i32, i32),
    dst: &mut [u32],
    dw: i32,
    dh: i32,
    dx: i32,
    dy: i32,
    tw: i32,
    th: i32,
) {
    // 1 行ごとに始点を写し戻し、横へ 1px 進むごとに逆変換の 1 列目を足していく（掛け算を毎画素しない）。
    // 写し戻した点が立ち絵の外になる左右の部分（回したときの四隅の透明な所）は、最初から飛ばす
    let (du, dv) = (tf.inv[0], tf.inv[2]);
    for j in 0..th {
        let y = dy + j;
        if y < 0 || y >= dh {
            continue;
        }
        let (u0, v0) = tf.back((off.0 as f64) + 0.5, (off.1 + j) as f64 + 0.5);
        let (u0, v0) = (u0 - 0.5, v0 - 0.5);
        let (a, b) = span(u0, du, -1.0, sw as f64, tw);
        let (c, d) = span(v0, dv, -1.0, sh as f64, tw);
        let (from, to) = (a.max(c).max(-dx), b.min(d).min(dw - dx));
        let row = (y * dw) as usize;
        for i in from..to {
            let px = sample(src, sw, sh, u0 + du * i as f64, v0 + dv * i as f64);
            if px != 0 {
                dst[row + (dx + i) as usize] = px;
            }
        }
    }
}

/// `a0 + d * i` が (lo, hi) に入る i の範囲（0..n の中。終わりは含まない）。
fn span(a0: f64, d: f64, lo: f64, hi: f64, n: i32) -> (i32, i32) {
    if d.abs() < 1e-12 {
        return if a0 > lo && a0 < hi { (0, n) } else { (0, 0) };
    }
    let (t1, t2) = ((lo - a0) / d, (hi - a0) / d);
    let (t1, t2) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
    let from = (t1.floor() as i32).clamp(0, n);
    let to = ((t2.ceil() as i32) + 1).clamp(0, n);
    (from, to.max(from))
}

/// 双一次補間（乗算済みアルファなので、そのまま各成分を混ぜてよい）。外は透明。重みは 1/256 刻みの整数で計算する。
fn sample(src: &[u32], w: i32, h: i32, x: f64, y: f64) -> u32 {
    if x <= -1.0 || y <= -1.0 || x >= w as f64 || y >= h as f64 {
        return 0;
    }
    // 重みは 1/256 刻み。計算の誤差で整数のすぐ手前（端数 255.99…）になったら次の整数にそろえる（隣の透明な画素がにじまないように）
    let split = |v: f64| {
        let i = v.floor();
        let f = ((v - i) * 256.0 + 1e-4) as u32;
        if f >= 256 {
            (i as i32 + 1, 0)
        } else {
            (i as i32, f)
        }
    };
    let (x0, fx) = split(x);
    let (y0, fy) = split(y);
    let at = |xx: i32, yy: i32| -> u32 {
        if xx < 0 || yy < 0 || xx >= w || yy >= h {
            0
        } else {
            src[(yy * w + xx) as usize]
        }
    };
    let p = [
        at(x0, y0),
        at(x0 + 1, y0),
        at(x0, y0 + 1),
        at(x0 + 1, y0 + 1),
    ];
    if p == [0; 4] {
        return 0;
    }
    if fx == 0 && fy == 0 {
        return p[0];
    }
    // 重みの合計は 256×256 = 65536
    let wts = [
        (256 - fx) * (256 - fy),
        fx * (256 - fy),
        (256 - fx) * fy,
        fx * fy,
    ];
    // 2 成分ずつ（青と赤、緑とアルファ）を 64 ビットの上下 32 ビットに離して置き、まとめて混ぜる。
    // 1 成分×重みは最大 255×65536（24 ビット）なので、16 ビットおきに詰めると隣の成分へ桁があふれる
    // （あふれると、傾けた立ち絵のふちが青や緑ににじむ）
    let lanes = |v: u32| (v & 0xFF) as u64 | (((v >> 16) & 0xFF) as u64) << 32;
    let mut rb: u64 = 0;
    let mut ga: u64 = 0;
    for (px, wt) in p.iter().zip(wts) {
        let wt = wt as u64;
        rb += lanes(*px) * wt;
        ga += lanes(*px >> 8) * wt;
    }
    // 四捨五入して 65536 で割り、32 ビットおきの 2 成分を 16 ビットおきへ戻す
    let back = |v: u64| {
        let v = v + 0x0000_8000_0000_8000;
        (((v >> 16) & 0xFF) | (((v >> 48) & 0xFF) << 16)) as u32
    };
    back(rb) | (back(ga) << 8)
}

#[cfg(test)]
mod tests {
    use super::super::walk::Act;
    use super::*;

    fn pose(tilt: f64, pivot: (f64, f64), squash: f64) -> Pose {
        Pose {
            x: 0,
            y: 0,
            facing_right: false,
            moving: false,
            tilt,
            pivot,
            squash,
            act: Act::Stand,
            stride: None,
        }
    }

    #[test]
    fn plain_transform_keeps_the_box() {
        let tf = Tf::of(&pose(0.0, (5.0, 10.0), 1.0));
        assert_eq!(tf.bounds(10, 20), (0, 0, 10, 20));
        let (x, y) = tf.back(3.0, 7.0);
        assert!((x - 3.0).abs() < 1e-9 && (y - 7.0).abs() < 1e-9);
    }

    #[test]
    fn upside_down_around_the_top_hangs_below() {
        // 頭のてっぺん（5, 0）を軸に半回転 → 体は軸の上に来る
        let tf = Tf::of(&pose(std::f64::consts::PI, (5.0, 0.0), 1.0));
        let (ox, oy, w, h) = tf.bounds(10, 20);
        assert_eq!((ox, oy, w, h), (0, -20, 10, 20));
    }

    #[test]
    fn quarter_turn_is_sideways() {
        let tf = Tf::of(&pose(std::f64::consts::FRAC_PI_2, (0.0, 0.0), 1.0));
        let (_, _, w, h) = tf.bounds(10, 20);
        assert_eq!((w, h), (20, 10));
    }

    #[test]
    fn squash_is_shorter_and_wider() {
        let tf = Tf::of(&pose(0.0, (5.0, 20.0), 0.8));
        let (ox, oy, w, h) = tf.bounds(10, 20);
        assert_eq!(oy + h, 20, "足元はそのまま");
        assert!(h <= 17 && w >= 11, "{ox} {oy} {w} {h}");
    }

    #[test]
    fn blending_does_not_leak_between_channels() {
        // 半透明のふち（乗算済み）と透明を半々で混ぜる → 各成分がちょうど半分。青が赤へ、緑がアルファへ漏れない
        let edge = 0x80_10_20_F0u32; // A=0x80 R=0x10 G=0x20 B=0xF0
        let src = [edge, 0, edge, 0];
        let got = sample(&src, 2, 2, 0.5, 0.0);
        assert_eq!(got, 0x40_08_10_78, "{got:08X}");
        // 4 色を 1/4 ずつ
        let src = [
            0xFF_FF_00_00u32,
            0xFF_00_FF_00,
            0xFF_00_00_FF,
            0xFF_FF_FF_FF,
        ];
        let got = sample(&src, 2, 2, 0.5, 0.5);
        assert_eq!(got, 0xFF_80_80_80, "{got:08X}");
    }

    #[test]
    fn warp_copies_pixels_when_plain() {
        let src: Vec<u32> = (0..6).map(|i| 0xFF00_0000 | i).collect();
        let tf = Tf::of(&pose(0.0, (0.0, 0.0), 1.0));
        let mut dst = vec![0u32; 6];
        warp(&src, 3, 2, &tf, (0, 0), &mut dst, 3, 2, 0, 0, 3, 2);
        assert_eq!(dst, src);
    }

    #[test]
    fn warp_mirrors_on_half_turn() {
        // 3×1 を真ん中を軸に半回転 → 左右が入れ替わる
        let src = vec![0xFF00_0001, 0xFF00_0002, 0xFF00_0003];
        let tf = Tf::of(&pose(std::f64::consts::PI, (1.5, 0.5), 1.0));
        let (ox, oy, w, h) = tf.bounds(3, 1);
        let mut dst = vec![0u32; (w * h) as usize];
        warp(&src, 3, 1, &tf, (ox, oy), &mut dst, w, h, 0, 0, w, h);
        assert_eq!(dst, vec![0xFF00_0003, 0xFF00_0002, 0xFF00_0001]);
    }
}

#[cfg(test)]
mod bench {
    use super::super::walk::Act;
    use super::*;

    /// 傾けて描く費用の目安（`cargo test --release --lib warp_cost -- --ignored --nocapture`）。
    #[test]
    #[ignore]
    fn warp_cost() {
        // 歩き用の大きさ（高さ 300）で 2 人並べたくらい
        let (sw, sh) = (240, 300);
        let src: Vec<u32> = (0..sw * sh)
            .map(|i| if i % 3 == 0 { 0 } else { 0xFF80_8080 })
            .collect();
        let p = Pose {
            x: 0,
            y: 0,
            facing_right: false,
            moving: true,
            tilt: 0.3,
            pivot: (120.0, 0.0),
            squash: 1.0,
            act: Act::Held,
            stride: None,
        };
        let tf = Tf::of(&p);
        let (ox, oy, tw, th) = tf.bounds(sw, sh);
        let mut dst = vec![0u32; (tw * th) as usize];
        let t = std::time::Instant::now();
        let n = 300;
        for _ in 0..n {
            dst.fill(0);
            warp(&src, sw, sh, &tf, (ox, oy), &mut dst, tw, th, 0, 0, tw, th);
        }
        let per = t.elapsed().as_secs_f64() / n as f64 * 1000.0;
        println!(
            "{tw}x{th} を 1 回写すのに {per:.3} ms（33ms ごとに描くと 1 コアの {:.1}%）",
            per / 33.0 * 100.0
        );
    }
}
