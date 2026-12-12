//! 白いふち（縁取り）を描いた絵のまわりに引き直す（`[walk.outline]`）。
//!
//! デフォルメの立ち絵などで、体のまわりに「白い帯 → 黒い線」の縁取りが別のレイヤーで描いてある立ち絵では、
//! 腕・脚を振ると縁取りがついてこない（振った脚の先にふちが無い・元の脚の所に白い形が残る）。そこで縁取りのレイヤーは
//! 描かず、描いた絵（脚・体・腕・前を重ねたもの）の不透明な所からの距離で、白い帯と黒い線を毎回引く。
//! 距離は正確なユークリッド距離（Felzenszwalb の 2 回の 1 次元の変換）なので、線の太さがどの向きでもそろう。

/// ふちの幅（この立ち絵の画素）と、外の線の色。
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub white: f64,
    pub black: f64,
    pub color: [u8; 3],
}

/// 不透明（アルファが半分以上）とみなす
const SOLID: u32 = 128;
const FAR: f64 = 1e12;

/// `px`（乗算済み 0xAARRGGBB、`w`×`h`）のまわりにふちを引いた絵（絵はふちの上）。
pub fn apply(px: &[u32], w: usize, h: usize, s: &Style) -> Vec<u32> {
    let reach = s.white + s.black;
    let mut out = px.to_vec();
    // ふちが届くのは不透明な所から reach + 1 まで。その外は変わらないので、不透明な所を囲む範囲にふちの幅を
    // 足した所だけ距離を測る（立ち絵の画布は腕を振る分・ふちの分の余白があるので、だいぶ狭くなる）
    let Some((x0, y0, x1, y1)) = solid_box(px, w, h) else {
        return out;
    };
    let m = reach.ceil() as usize + 2;
    let (ax, ay) = (x0.saturating_sub(m), y0.saturating_sub(m));
    let (bx, by) = ((x1 + m).min(w), (y1 + m).min(h));
    let sw = bx - ax;
    let sub: Vec<u32> = (ay..by)
        .flat_map(|y| px[y * w + ax..y * w + bx].iter().copied())
        .collect();
    let d2 = distance2(&sub, sw, by - ay);
    let far = (reach + 1.0) * (reach + 1.0);
    for (n, &dd) in d2.iter().enumerate() {
        if dd >= far {
            continue;
        }
        let i = (ay + n / sw) * w + ax + n % sw;
        let p = px[i];
        let d = dd.sqrt();
        let cover = (reach + 1.0 - d).clamp(0.0, 1.0);
        let pa = p >> 24;
        if cover <= 0.0 || pa == 255 {
            continue;
        }
        // 内側は白、外側へ黒（境目はなめらかに）
        let t = (d - s.white).clamp(0.0, 1.0);
        let edge = |k: usize| (255.0 + (s.color[k] as f64 - 255.0) * t) * cover;
        let ea = (cover * 255.0).round() as u32;
        let keep = 255 - pa;
        let ch = |shift: u32, k: usize| {
            let src = (p >> shift) & 0xFF;
            (src + (edge(k) * keep as f64 / 255.0).round() as u32).min(255)
        };
        let a = (pa + ea * keep / 255).min(255);
        out[i] = (a << 24) | (ch(16, 0) << 16) | (ch(8, 1) << 8) | ch(0, 2);
    }
    out
}

/// 不透明な（距離 0 の）所を囲む範囲 (左, 上, 右の次, 下の次)。無ければ None。
fn solid_box(px: &[u32], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
    for y in 0..h {
        let row = &px[y * w..(y + 1) * w];
        if let Some(x) = row.iter().position(|&p| p >> 24 >= SOLID) {
            let x2 = row.iter().rposition(|&p| p >> 24 >= SOLID).unwrap();
            l = l.min(x);
            r = r.max(x2 + 1);
            t = t.min(y);
            b = y + 1;
        }
    }
    (r > l).then_some((l, t, r, b))
}

/// 不透明な所までの距離の 2 乗（不透明な所は 0）。
fn distance2(px: &[u32], w: usize, h: usize) -> Vec<f64> {
    let mut g: Vec<f64> = px
        .iter()
        .map(|&p| if p >> 24 >= SOLID { 0.0 } else { FAR })
        .collect();
    let n = w.max(h);
    let mut f = vec![0.0; n];
    let mut d = vec![0.0; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0; n + 1];
    // 縦
    for x in 0..w {
        for y in 0..h {
            f[y] = g[y * w + x];
        }
        line(&f[..h], &mut d[..h], &mut v, &mut z);
        for y in 0..h {
            g[y * w + x] = d[y];
        }
    }
    // 横
    for y in 0..h {
        f[..w].copy_from_slice(&g[y * w..(y + 1) * w]);
        line(&f[..w], &mut d[..w], &mut v, &mut z);
        g[y * w..(y + 1) * w].copy_from_slice(&d[..w]);
    }
    g
}

/// 1 次元の距離変換（放物線の下の包絡線）: d[q] = min_p (q-p)^2 + f[p]
fn line(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        if f[q] >= FAR {
            continue;
        }
        loop {
            let p = v[k];
            if f[p] >= FAR {
                // 最初の点が遠い（まだ不透明な点が無い）なら置き換える
                v[k] = q;
                z[k] = f64::NEG_INFINITY;
                z[k + 1] = f64::INFINITY;
                break;
            }
            let s =
                ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * (q as f64 - p as f64));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f64::NEG_INFINITY;
                    z[1] = f64::INFINITY;
                    break;
                }
                k -= 1;
                continue;
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
            break;
        }
    }
    if f[v[0]] >= FAR {
        d.fill(FAR);
        return;
    }
    let mut k = 0;
    for (q, dq) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        let dx = q as f64 - p as f64;
        *dq = dx * dx + f[p];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_is_euclidean() {
        // 9x9 の真ん中だけ不透明
        let (w, h) = (9, 9);
        let mut px = vec![0u32; w * h];
        px[4 * w + 4] = 0xFF00_0000;
        let d = distance2(&px, w, h);
        assert_eq!(d[4 * w + 4], 0.0);
        assert_eq!(d[4 * w + 7], 9.0);
        assert_eq!(d[0], 32.0);
        assert_eq!(d[w * h - 1], 32.0);
        // 何も無ければ遠いまま
        let d = distance2(&[0u32; 16], 4, 4);
        assert!(d.iter().all(|&v| v >= FAR));
    }

    #[test]
    fn only_measuring_near_the_figure_gives_the_same_picture() {
        // 端に寄せた形・半透明のふち・何も無い絵で、全体を測ったときと同じになる
        let (w, h) = (40, 30);
        let mut px = vec![0u32; w * h];
        for y in 3..9 {
            for x in 2..7 {
                px[y * w + x] = 0xFF20_4060;
            }
        }
        px[10 * w + 5] = 0x6010_1010;
        px[20 * w + 30] = 0xFF00_0000;
        let s = Style {
            white: 2.5,
            black: 1.5,
            color: [10, 20, 30],
        };
        assert_eq!(apply(&px, w, h, &s), whole(&px, w, h, &s));
        let empty = vec![0x4000_0000u32; w * h];
        assert_eq!(apply(&empty, w, h, &s), empty);
    }

    /// 前のやり方（画布全体の距離を測る）。
    fn whole(px: &[u32], w: usize, h: usize, s: &Style) -> Vec<u32> {
        let reach = s.white + s.black;
        let d2 = distance2(px, w, h);
        let mut out = Vec::with_capacity(px.len());
        for (i, &p) in px.iter().enumerate() {
            let d = d2[i].sqrt();
            let cover = (reach + 1.0 - d).clamp(0.0, 1.0);
            let pa = p >> 24;
            if cover <= 0.0 || pa == 255 {
                out.push(p);
                continue;
            }
            let t = (d - s.white).clamp(0.0, 1.0);
            let edge = |k: usize| (255.0 + (s.color[k] as f64 - 255.0) * t) * cover;
            let ea = (cover * 255.0).round() as u32;
            let keep = 255 - pa;
            let ch = |shift: u32, k: usize| {
                let src = (p >> shift) & 0xFF;
                (src + (edge(k) * keep as f64 / 255.0).round() as u32).min(255)
            };
            let a = (pa + ea * keep / 255).min(255);
            out.push((a << 24) | (ch(16, 0) << 16) | (ch(8, 1) << 8) | ch(0, 2));
        }
        out
    }

    #[test]
    fn draws_a_white_band_then_a_dark_line() {
        // 縦 1 列の黒い棒のまわりに、白 2・黒 2
        let (w, h) = (15, 5);
        let mut px = vec![0u32; w * h];
        for y in 0..h {
            px[y * w + 7] = 0xFF00_0000;
        }
        let s = Style {
            white: 2.0,
            black: 2.0,
            color: [10, 10, 10],
        };
        let out = apply(&px, w, h, &s);
        let row: Vec<u32> = out[2 * w..3 * w].to_vec();
        assert_eq!(row[7], 0xFF00_0000, "絵はそのまま");
        assert_eq!(row[6], 0xFFFF_FFFF, "すぐ外は白");
        assert_eq!(row[8], 0xFFFF_FFFF);
        assert_eq!(row[4], 0xFF0A_0A0A, "その外は黒い線");
        assert_eq!(row[10], 0xFF0A_0A0A);
        assert_eq!(row[1] >> 24, 0, "遠くは透明");
        assert_eq!(row[13] >> 24, 0);
    }
}
