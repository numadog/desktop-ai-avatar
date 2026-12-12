//! 立ち絵の「部品」を作る（開発用。`desktop-ai-avatar-rig` から使う。常駐版は作られた PNG を読むだけ）。
//!
//! 立ち絵の体のレイヤーは 1 枚絵（髪・胴・腕・脚がいっしょ）なので、AI に描かせた絵と組み合わせて部品に分ける。
//! AI の絵は、体のレイヤーのうち `crop`（正方形）の範囲を渡して描かせたもの（大きさ・位置は少しずれていてよい）:
//!
//! - 胴の元絵: 腕を消して、腕に隠れていた胴を描き足した絵
//! - 腕の元絵（`rig.arm` の順）: その腕だけを残し、髪などに隠れていた肩のつけ根まで描き足した絵（背景は白）
//!
//! 作る部品（どれもキャンバスと同じ大きさ。色は乗算していない RGBA）:
//!
//! - 胴: 元の体。ただし「元の絵で腕が見えていた所」だけ、胴の元絵で置き換える
//! - 腕: 腕の元絵から白い背景を抜いたもの（元の絵の透明な所ははみ出さない）
//! - 前: 腕より手前にある物。腕の元絵では腕なのに、元の絵では別の物（おさげ・横髪・上着の前身ごろ）が描かれている所の、元の絵の画素
//!
//! 胴 → 腕 → 前 の順に重ねると、止まっているときは元の絵とほぼ同じになり、腕を回しても継ぎ目が出ない。
//! AI の絵の色はそのまま使う（元の絵の色に寄せると、線のふちの中間色が別の色に飛んで線が点線になった）。

use std::collections::VecDeque;
use std::path::Path;

/// キャンバスの大きさの絵（乗算済み 0xAARRGGBB）。
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// AI の絵（RGB）。
pub struct Rgb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

/// 切り抜き（キャンバスの x, y と一辺）。
#[derive(Clone, Copy)]
pub struct Crop {
    pub x: usize,
    pub y: usize,
    pub size: usize,
}

pub struct Built {
    pub body: Canvas,
    pub arms: Vec<Canvas>,
    pub front: Canvas,
    /// 経過（位置合わせの結果など）
    pub notes: Vec<String>,
}

/// PSD の `key` のレイヤーを、キャンバスの大きさのまま読む。
pub fn body_canvas(psd: &Path, key: &str) -> Result<Canvas, String> {
    let bytes = std::fs::read(psd).map_err(|e| format!("{} を読めません: {e}", psd.display()))?;
    let p = psd::Psd::from_bytes(&bytes)
        .map_err(|e| format!("{} を解釈できません: {e}", psd.display()))?;
    let (w, h) = (p.width() as usize, p.height() as usize);
    let only = [key.to_string()].into_iter().collect();
    let sp = super::assets::load(psd, h as u32, Some(&only))?;
    let part = sp
        .get(key)
        .ok_or_else(|| format!("{} にレイヤー {key} がありません", psd.display()))?;
    let mut px = vec![0u32; w * h];
    for y in 0..part.h as usize {
        for x in 0..part.w as usize {
            let (cx, cy) = (
                part.x + sp.origin.0 + x as i32,
                part.y + sp.origin.1 + y as i32,
            );
            if cx >= 0 && cy >= 0 && (cx as usize) < w && (cy as usize) < h {
                px[cy as usize * w + cx as usize] = part.px[y * part.w as usize + x];
            }
        }
    }
    Ok(Canvas { w, h, px })
}

/// 乗算済み → (r, g, b, a)
fn straight(p: u32) -> [u8; 4] {
    let a = p >> 24;
    if a == 0 {
        return [0; 4];
    }
    let c = |sh: u32| (((p >> sh) & 0xFF) * 255 / a).min(255) as u8;
    [c(16), c(8), c(0), a as u8]
}

/// 白い紙の上に置いたときの色
fn on_white(p: u32) -> [u8; 3] {
    let a = p >> 24;
    let c = |sh: u32| (((p >> sh) & 0xFF) + (255 - a)).min(255) as u8;
    [c(16), c(8), c(0)]
}

fn rgb(p: u32) -> [u8; 3] {
    [(p >> 16) as u8, (p >> 8) as u8, p as u8]
}
fn opaque(c: [u8; 3]) -> u32 {
    0xFF00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

fn diff(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3).map(|k| (a[k] as i32 - b[k] as i32).abs()).sum()
}
/// `src` を `pivot` を軸に回して動かし、`dst` にいちばん重なる (回転, 横, 縦, 重なり)。重なりは共通部分 ÷ 和
fn fit_rigid(
    src: &[bool],
    dst: &[bool],
    w: usize,
    h: usize,
    pivot: (f64, f64),
) -> (f64, f64, f64, f64) {
    let sample = |i: usize| i.is_multiple_of(2) && (i / w).is_multiple_of(2);
    let pts: Vec<(f64, f64)> = (0..w * h)
        .filter(|&i| src[i] && sample(i))
        .map(|i| ((i % w) as f64 - pivot.0, (i / w) as f64 - pivot.1))
        .collect();
    let dn = (0..w * h).filter(|&i| dst[i] && sample(i)).count() as f64;
    let sn = pts.len() as f64;
    let score = |t: f64, dx: f64, dy: f64| -> f64 {
        let (s, c) = t.sin_cos();
        let mut hit = 0usize;
        for &(x, y) in &pts {
            let xi = (pivot.0 + x * c - y * s + dx).round() as i64;
            let yi = (pivot.1 + x * s + y * c + dy).round() as i64;
            if xi >= 0 && yi >= 0 && (xi as usize) < w && (yi as usize) < h {
                hit += dst[yi as usize * w + xi as usize] as usize;
            }
        }
        let i = hit as f64;
        i / (sn + dn - i).max(1.0)
    };
    let mut best = (0.0, 0.0, 0.0, score(0.0, 0.0, 0.0));
    // 粗く探してから細かく
    for (tr, ts, dr, ds) in [(0.36, 0.03, 48.0, 6.0), (0.03, 0.005, 6.0, 1.0)] {
        let (t0, x0, y0) = (best.0, best.1, best.2);
        let (nt, nd) = ((tr / ts) as i32, (dr / ds) as i32);
        for a in -nt..=nt {
            for b in -nd..=nd {
                for c in -nd..=nd {
                    let t = t0 + a as f64 * ts;
                    let (dx, dy) = (x0 + b as f64 * ds, y0 + c as f64 * ds);
                    let sc = score(t, dx, dy);
                    if sc > best.3 {
                        best = (t, dx, dy, sc);
                    }
                }
            }
        }
    }
    best
}

/// 4 近傍
fn around(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = ((i % w) as i32, (i / w) as i32);
    [(0i32, 1i32), (0, -1), (1, 0), (-1, 0)]
        .into_iter()
        .filter_map(move |(dx, dy)| {
            let (nx, ny) = (x + dx, y + dy);
            (nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h)
                .then(|| ny as usize * w + nx as usize)
        })
}

/// `m` を半径 `r`（正方形）ふくらませる
fn dilate(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let mut row = vec![false; w * h];
    for y in 0..h {
        // 行ごとに「直前の true の位置」を使って O(w)
        let mut last: Option<usize> = None;
        let mut next = vec![usize::MAX; w];
        for x in (0..w).rev() {
            if m[y * w + x] {
                next[x] = x;
            } else if x + 1 < w {
                next[x] = next[x + 1];
            }
        }
        for x in 0..w {
            if m[y * w + x] {
                last = Some(x);
            }
            let near_left = last.is_some_and(|l| x - l <= r);
            let near_right = next[x] != usize::MAX && next[x] - x <= r;
            row[y * w + x] = near_left || near_right;
        }
    }
    let mut out = vec![false; w * h];
    for x in 0..w {
        let mut last: Option<usize> = None;
        let mut next = vec![usize::MAX; h];
        for y in (0..h).rev() {
            if row[y * w + x] {
                next[y] = y;
            } else if y + 1 < h {
                next[y] = next[y + 1];
            }
        }
        for y in 0..h {
            if row[y * w + x] {
                last = Some(y);
            }
            out[y * w + x] =
                last.is_some_and(|l| y - l <= r) || (next[y] != usize::MAX && next[y] - y <= r);
        }
    }
    out
}

fn erode(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let inv: Vec<bool> = m.iter().map(|&b| !b).collect();
    dilate(&inv, w, h, r).iter().map(|&b| !b).collect()
}

/// AI の絵を切り抜きの格子に合わせる: 切り抜きの (x, y) → AI の絵の (x·s + ox, y·s + oy)。
/// `samples`（切り抜きの座標と、そこにあるべき色）との差（大きな差は打ち切る＝隠れている所に強い）が最小になる s, ox, oy を探す。
/// `near` を渡すと、その倍率のまま、その近く（±10px ほど）だけを探す（同じ AI の絵は同じ大きさで描かれるので、
/// 手がかりの少ない腕で遠くへずれないように）。
fn align(
    ai: &Rgb,
    size: usize,
    samples: &[(usize, usize, [u8; 3])],
    near: Option<(f64, f64, f64)>,
) -> (f64, f64, f64, f64) {
    let bil = |u: f64, v: f64| sample(ai, u, v);
    let cost = |s: f64, ox: f64, oy: f64| -> f64 {
        samples
            .iter()
            .map(|&(x, y, o)| {
                let p = bil(x as f64 * s + ox, y as f64 * s + oy);
                (0..3)
                    .map(|k| (p[k] - o[k] as f64).abs())
                    .sum::<f64>()
                    .min(150.0)
            })
            .sum::<f64>()
            / samples.len().max(1) as f64
    };
    let (s0, x0, y0) = near.unwrap_or((ai.w as f64 / size as f64, 0.0, 0.0));
    let mut best = (cost(s0, x0, y0), s0, x0, y0);
    let (steps, span): (&[f64], i32) = match near {
        Some(_) => (&[2.0, 0.5], 0),
        None => (&[8.0, 2.0, 0.5], 3),
    };
    for &step in steps {
        let (_, bs, bx, by) = best;
        for ds in -span..=span {
            let s = bs * (1.0 + ds as f64 * step * 0.002);
            for dx in -4..=4 {
                for dy in -4..=4 {
                    let (ox, oy) = (bx + dx as f64 * step, by + dy as f64 * step);
                    let v = cost(s, ox, oy);
                    if v < best.0 {
                        best = (v, s, ox, oy);
                    }
                }
            }
        }
    }
    best
}

fn sample(ai: &Rgb, u: f64, v: f64) -> [f64; 3] {
    if u < 0.0 || v < 0.0 || u > ai.w as f64 - 1.0 || v > ai.h as f64 - 1.0 {
        return [255.0; 3];
    }
    let (x0, y0) = (
        (u.floor() as usize).min(ai.w - 2),
        (v.floor() as usize).min(ai.h - 2),
    );
    let (fx, fy) = (u - x0 as f64, v - y0 as f64);
    let p = |x: usize, y: usize| ai.px[y * ai.w + x];
    let mut o = [0f64; 3];
    for (k, ok) in o.iter_mut().enumerate() {
        *ok = p(x0, y0)[k] as f64 * (1.0 - fx) * (1.0 - fy)
            + p(x0 + 1, y0)[k] as f64 * fx * (1.0 - fy)
            + p(x0, y0 + 1)[k] as f64 * (1.0 - fx) * fy
            + p(x0 + 1, y0 + 1)[k] as f64 * fx * fy;
    }
    o
}

/// 合わせた AI の絵を、キャンバスの大きさに（切り抜きの外は白）
fn resample(
    ai: &Rgb,
    w: usize,
    h: usize,
    crop: Crop,
    (s, ox, oy): (f64, f64, f64),
) -> Vec<[u8; 3]> {
    let mut out = vec![[255u8; 3]; w * h];
    for y in crop.y..(crop.y + crop.size).min(h) {
        for x in crop.x..(crop.x + crop.size).min(w) {
            let p = sample(
                ai,
                (x - crop.x) as f64 * s + ox,
                (y - crop.y) as f64 * s + oy,
            );
            out[y * w + x] = [p[0].round() as u8, p[1].round() as u8, p[2].round() as u8];
        }
    }
    out
}

/// 背景の白（AI の絵の背景はほぼ 255。クリーム色の服 (255,248,240) は青が低いので入れない）
fn whiteish(c: [u8; 3]) -> bool {
    c.iter().all(|&v| v >= 249)
}

/// 輪郭の線と背景が混ざった色（明るい灰色〜茶色。赤みの強いクリーム色は入れない）
fn fringe(c: [u8; 3]) -> bool {
    c.iter().all(|&v| v >= 185) && c[0] as i32 - c[2] as i32 <= 8
}

/// `region` の中で、`seed` から白っぽい画素をたどれる所（輪郭線で止まる）。そのあと、背景に接する明るい画素
/// （輪郭の外側のにじみ）も背景に入れる。
fn background(img: &[[u8; 3]], w: usize, h: usize, region: &[bool], seed: &[bool]) -> Vec<bool> {
    let mut bg = vec![false; w * h];
    let mut q = VecDeque::new();
    for i in 0..w * h {
        if region[i] && seed[i] && whiteish(img[i]) {
            bg[i] = true;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        for j in around(i, w, h) {
            if region[j] && !bg[j] && whiteish(img[j]) {
                bg[j] = true;
                q.push_back(j);
            }
        }
    }
    for _ in 0..4 {
        let prev = bg.clone();
        for i in 0..w * h {
            if region[i] && !prev[i] && fringe(img[i]) && around(i, w, h).any(|j| prev[j]) {
                bg[i] = true;
            }
        }
    }
    bg
}

/// 部品を作る。`polys`・`pivots` は rig.arm の多角形と肩（キャンバスの座標）、`above` は隠れた所を限る高さ
/// （rig.arm の hidden_above）、`arms_ai` も同じ順。
///
/// 1. 胴の元絵を、腕から離れた所で元の絵に合わせる。元の絵と胴の元絵が違う所 ＝ 腕が見えている所
///    （多角形の近くだけ。すき間・穴は埋める）
/// 2. 腕の元絵を、腕が見えている所で合わせる。腕の部品は、見えている所は元の絵のまま、隠れていた所だけ AI の絵
///    （AI の腕は形が少し違うことがあるので、見えている所に使うと元の絵と変わってしまう）
/// 3. 前は、腕の隠れていた所が振れる範囲（肩を軸に ±振り幅）にある胴の画素。止まっているときに隠れている所だけを
///    前にすると、腕を振ったときに隠れていた肩や上腕が上着・おさげの上に出る（「胴を貫通する」）。
///    腕が見えていた所は前にしない（止まっているときの見た目は元の絵のまま）
/// 4. 胴は、腕が見えていた所だけ胴の元絵で置き換える
///
/// `whole`（rig.arm の whole_ai）の腕は、AI の腕をまるごと使う。肩を軸に回して、元の絵の腕にいちばん重なる傾きと位置にする。
/// 元の絵の腕は胴の元絵で消し、前は作らない
#[allow(clippy::too_many_arguments)]
pub fn build(
    orig: &Canvas,
    crop: Crop,
    polys: &[Vec<(f64, f64)>],
    above: &[Option<f64>],
    pivots: &[(f64, f64)],
    whole: &[bool],
    body_ai: &Rgb,
    arms_ai: &[Rgb],
) -> Built {
    let (w, h) = (orig.w, orig.h);
    let n = w * h;
    let mut notes = Vec::new();
    let in_crop = |i: usize| {
        let (x, y) = (i % w, i / w);
        x >= crop.x && y >= crop.y && x < crop.x + crop.size && y < crop.y + crop.size
    };
    let solid: Vec<bool> = orig.px.iter().map(|&p| p >> 24 >= 128).collect();
    let edge_of = |i: usize| {
        let (x, y) = (i % w, i / w);
        x == crop.x || y == crop.y || x + 1 == crop.x + crop.size || y + 1 == crop.y + crop.size
    };
    let white: Vec<[u8; 3]> = orig.px.iter().map(|&p| on_white(p)).collect();
    let poly_masks: Vec<Vec<bool>> = polys
        .iter()
        .map(|poly| {
            (0..n)
                .map(|i| inside(poly, (i % w) as f64 + 0.5, (i / w) as f64 + 0.5))
                .collect()
        })
        .collect();
    let every = |step: usize, keep: &dyn Fn(usize) -> bool| -> Vec<(usize, usize, [u8; 3])> {
        let mut v = Vec::new();
        for y in (crop.y..(crop.y + crop.size).min(h)).step_by(step) {
            for x in (crop.x..(crop.x + crop.size).min(w)).step_by(step) {
                let i = y * w + x;
                if keep(i) {
                    v.push((x - crop.x, y - crop.y, white[i]));
                }
            }
        }
        v
    };

    // 1. 胴の元絵を合わせて、腕が見えている所を見つける
    let any_poly: Vec<bool> = (0..n).map(|i| poly_masks.iter().any(|m| m[i])).collect();
    let far = dilate(&any_poly, w, h, 24);
    let (err, s, ox, oy) = align(body_ai, crop.size, &every(3, &|i| !far[i]), None);
    notes.push(format!(
        "胴: 倍率 {s:.4}・ずれ ({ox:.1}, {oy:.1})・差 {err:.1}"
    ));
    let body_at = (s, ox, oy);
    let body_img = resample(body_ai, w, h, crop, body_at);
    let region: Vec<bool> = (0..n).map(in_crop).collect();
    // 胴の元絵の背景（切り抜きのふちと、元の絵の透明な所からたどる）。クリーム色の服は白い背景と色が近いので、
    // 色の差ではなく「背景かどうか」でも比べる
    let body_bg = {
        let seed: Vec<bool> = (0..n)
            .map(|i| region[i] && (edge_of(i) || orig.px[i] >> 24 == 0))
            .collect();
        background(&body_img, w, h, &region, &seed)
    };
    // 腕が見えている所の見当: 元の絵と胴の元絵が違う所（背景になった所も含む。クリーム色の服は白い背景と色が近いので、
    // 色の差だけでは見つからない）。`near` の中だけ。線のすき間・同じような色の所は埋める。
    // （輪郭の線で区切った領域で探す案は、線の途切れで袖とコート・上着がつながってしまい不採用）
    let changed: Vec<bool> = (0..n)
        .map(|i| solid[i] && (body_bg[i] || diff(white[i], body_img[i]) > 48))
        .collect();
    let shown = |near: &[bool]| -> Vec<bool> {
        let v: Vec<bool> = (0..n).map(|i| near[i] && changed[i]).collect();
        let v = erode(&dilate(&v, w, h, 3), w, h, 3);
        let v = fill_holes(&largest(&v, w, h), w, h);
        (0..n).map(|i| v[i] && orig.px[i] >> 24 != 0).collect()
    };
    let mut visible = Vec::new();

    // 2. 腕
    let mut arms = Vec::new();
    let mut imgs = Vec::new();
    let mut sweeps: Vec<Vec<bool>> = Vec::new();
    for (k, ai) in arms_ai.iter().enumerate() {
        // 見えている所の見当（多角形の近く）で AI の腕を合わせ、AI の腕の範囲も足して見直す
        // （多角形の上の端より上に見えている肩なども、ちゃんと腕に入るように）
        let near_poly = dilate(&poly_masks[k], w, h, 8);
        let vis0 = shown(&near_poly);
        let (err, s, ox, oy) = align(ai, crop.size, &every(2, &|i| vis0[i]), Some(body_at));
        let img = resample(ai, w, h, crop, (s, ox, oy));
        let edge: Vec<bool> = (0..n).map(|i| region[i] && edge_of(i)).collect();
        let bg = background(&img, w, h, &region, &edge);
        // AI の腕。輪郭の線が途切れていると中まで背景になるので、すき間を閉じてから中を埋める。
        // 元の絵の透明な所へははみ出さない
        let not_bg: Vec<bool> = (0..n).map(|i| region[i] && !bg[i]).collect();
        let closed = erode(
            &fill_holes(&dilate(&largest(&not_bg, w, h), w, h, 6), w, h),
            w,
            h,
            6,
        );
        let ai_arm = largest(
            &(0..n)
                .map(|i| closed[i] && orig.px[i] >> 24 != 0)
                .collect::<Vec<_>>(),
            w,
            h,
        );
        let lim = above
            .get(k)
            .copied()
            .flatten()
            .map_or(h, |y| y.max(0.0) as usize);
        let near_ai = dilate(&ai_arm, w, h, 3);
        let mut v = shown(
            &(0..n)
                .map(|i| near_poly[i] || near_ai[i])
                .collect::<Vec<_>>(),
        );
        // 多角形の中で、元の絵が AI の腕と同じ所も見えている腕（クリーム色の袖とコートの肩のように、胴の元絵と
        // 色が同じで「違う所」に入らない所）。多角形の外では、上着の前身ごろ（紺）と袖（紺）のような取り違えを避けて使わない
        let agree: Vec<bool> = (0..n)
            .map(|i| poly_masks[k][i] && ai_arm[i] && solid[i] && diff(white[i], img[i]) <= 60)
            .collect();
        let agree = erode(&dilate(&agree, w, h, 1), w, h, 1);
        for i in 0..n {
            v[i] |= agree[i];
        }
        let mut v = fill_holes(&largest(&v, w, h), w, h);
        for i in 0..n {
            v[i] &= orig.px[i] >> 24 != 0;
        }
        // 輪郭の外側の半透明なにじみも腕に（胴に残ると、腕を振ったときに薄い線が残る）
        let fringe_px = dilate(&v, w, h, 2);
        for i in 0..n {
            let a = orig.px[i] >> 24;
            v[i] |= fringe_px[i] && a > 0 && a < 160;
        }
        let pivot = pivots.get(k).copied().unwrap_or((0.0, 0.0));
        if whole.get(k).copied().unwrap_or(false) {
            // AI の腕をまるごと: 元の腕（見えていた所）に重なるように、肩を軸に回して動かす
            // 元の絵の透明な所で切らない（AI の手が元の手より外へ出ていると欠ける）
            let ai_all = largest(
                &(0..n).map(|i| closed[i] && region[i]).collect::<Vec<_>>(),
                w,
                h,
            );
            let (t, dx, dy, iou) = fit_rigid(&ai_all, &v, w, h, pivot);
            let (sn, cs) = (-t).sin_cos();
            let src = |i: usize| -> Option<usize> {
                let (x, y) = ((i % w) as f64 - pivot.0 - dx, (i / w) as f64 - pivot.1 - dy);
                let (sx, sy) = (
                    (pivot.0 + x * cs - y * sn).round(),
                    (pivot.1 + x * sn + y * cs).round(),
                );
                (sx >= 0.0 && sy >= 0.0 && (sx as usize) < w && (sy as usize) < h)
                    .then_some(sy as usize * w + sx as usize)
            };
            let moved: Vec<bool> = (0..n).map(|i| src(i).is_some_and(|j| ai_all[j])).collect();
            let moved = fill_holes(&largest(&moved, w, h), w, h);
            let mut px = vec![0u32; n];
            for i in 0..n {
                if let (true, Some(j)) = (moved[i], src(i)) {
                    px[i] = opaque(img[j]);
                }
            }
            // 肌の色を元の絵に合わせる（AI の手は元の絵より白っぽいことがある）。肌らしい画素の平均の比で、3 色ともかけ算
            // （金のボタン・星は青が少ないので、緑と青が近いものだけを肌とみなす）
            let skin = |c: [u8; 3]| {
                c[0] >= 170
                    && c[0] as i32 > c[1] as i32 + 25
                    && c[0] as i32 > c[2] as i32 + 25
                    && (c[1] as i32 - c[2] as i32).abs() <= 30
            };
            let mean = |cs: &mut dyn Iterator<Item = [u8; 3]>| {
                let (mut s, mut k) = ([0f64; 3], 0f64);
                for c in cs {
                    for q in 0..3 {
                        s[q] += c[q] as f64;
                    }
                    k += 1.0;
                }
                (k > 100.0).then(|| s.map(|v| v / k))
            };
            let want = mean(
                &mut (0..n)
                    .filter(|&i| solid[i])
                    .map(|i| white[i])
                    .filter(|&c| skin(c)),
            );
            let have = mean(
                &mut (0..n)
                    .filter(|&i| px[i] != 0)
                    .map(|i| rgb(px[i]))
                    .filter(|&c| skin(c)),
            );
            if let (Some(want), Some(have)) = (want, have) {
                let gain = [0, 1, 2].map(|q| want[q] / have[q].max(1.0));
                for p in px.iter_mut() {
                    let c = rgb(*p);
                    if *p != 0 && skin(c) {
                        *p = opaque(
                            [0, 1, 2]
                                .map(|q| (c[q] as f64 * gain[q]).round().clamp(0.0, 255.0) as u8),
                        );
                    }
                }
                notes.push(format!(
                    "腕{}: 肌の色を {:?} → {:?} に",
                    k + 1,
                    have.map(|v| v as u8),
                    want.map(|v| v as u8)
                ));
            }
            notes.push(format!(
                "腕{}: 倍率 {s:.4}・ずれ ({ox:.1}, {oy:.1})・差 {err:.1}・AI の腕をまるごと（回転 {:.1}°・移動 ({dx:.0}, {dy:.0})・元の腕との重なり {:.0}%）・肩の目安 {:?}",
                k + 1,
                t.to_degrees(),
                iou * 100.0,
                shoulder(&moved, w, h)
            ));
            // 元の絵で腕の前にあった物（スカート・上着）は前に。AI の腕は元より細く傾きも違うので、腕が振れる範囲で見る
            let hidden: Vec<bool> = (0..n).map(|i| moved[i] && !v[i]).collect();
            sweeps.push(swept(&hidden, w, h, pivot, SWEEP));
            visible.push(v);
            arms.push(Canvas { w, h, px });
            imgs.push(None);
            continue;
        }
        visible.push(v);
        let vis = &visible[k];
        let hid = |i: usize| ai_arm[i] && i / w < lim;
        let m = largest(&(0..n).map(|i| vis[i] || hid(i)).collect::<Vec<_>>(), w, h);
        let mut px = vec![0u32; n];
        for i in 0..n {
            if vis[i] {
                px[i] = orig.px[i];
            } else if m[i] {
                px[i] = opaque(img[i]);
            }
        }
        // 隠れていた所が振れる範囲
        let hidden: Vec<bool> = (0..n).map(|i| m[i] && !vis[i]).collect();
        let sw = swept(&hidden, w, h, pivot, SWEEP);
        let nf = sw.iter().filter(|&&b| b).count();
        sweeps.push(sw);
        notes.push(format!(
            "腕{}: 倍率 {s:.4}・ずれ ({ox:.1}, {oy:.1})・差 {err:.1}・見えていた所 {}・描き足した所 {}・隠れていた所が振れる範囲 {nf}・肩の目安 {:?}",
            k + 1,
            vis.iter().filter(|&&b| b).count(),
            (0..n).filter(|&i| m[i] && !vis[i]).count(),
            shoulder(&m, w, h)
        ));
        arms.push(Canvas { w, h, px });
        imgs.push(Some(img));
    }

    // 3. 前: 隠れていた所が振れる範囲にある胴の画素（腕が見えていた所を除く。細い所は線のずれなので除く）
    let all_vis: Vec<bool> = (0..n).map(|i| visible.iter().any(|v| v[i])).collect();
    let near_vis = dilate(&all_vis, w, h, 1);
    let fr: Vec<bool> = (0..n)
        .map(|i| sweeps.iter().any(|s| s[i]) && solid[i] && !near_vis[i])
        .collect();
    let fr = dilate(&erode(&fr, w, h, 1), w, h, 1);
    let front: Vec<bool> = (0..n)
        .map(|i| fr[i] && !near_vis[i] && orig.px[i] >> 24 != 0)
        .collect();
    // 小さなかけら（おさげ・コートのふちの切れ端など）は前にしない。前に残すと、腕を振ったときに腕の上に浮いて見える
    // （胴の側に、腕より前にあるレイヤーが残るため）
    let mut front = drop_small(&front, w, h, 0.125);
    // 前の物のふちの線（おさげの輪郭など）は、元の絵では腕の見えている所と接していて腕の側に入りやすい。
    // 腕といっしょに動くと点線のように見えるので前に移し、腕の部品のその画素は AI の絵（線の下の腕）にする
    let near_front = dilate(&front, w, h, 3);
    let dark = |i: usize| {
        let c = white[i];
        solid[i] && (c[0] as u32 * 3 + c[1] as u32 * 6 + c[2] as u32) / 10 <= 110
    };
    let lines: Vec<bool> = (0..n)
        .map(|i| near_front[i] && !front[i] && all_vis[i] && dark(i))
        .collect();
    for i in 0..n {
        if lines[i] {
            front[i] = true;
            for (k, a) in arms.iter_mut().enumerate() {
                if let (true, Some(img)) = (visible[k][i], &imgs[k]) {
                    a.px[i] = opaque(img[i]);
                }
            }
        }
    }
    notes.push(format!("前: {} 画素", front.iter().filter(|&&b| b).count()));

    // 4. 胴: 腕が見えていた所（と輪郭のにじみ）だけ胴の元絵で
    let grown = dilate(&all_vis, w, h, 2);
    let region: Vec<bool> = (0..n)
        .map(|i| grown[i] && !front[i] && in_crop(i))
        .collect();
    let bg = &body_bg;
    let mut body = orig.px.clone();
    let mut replaced = 0usize;
    for i in 0..n {
        if region[i] {
            body[i] = if bg[i] { 0 } else { opaque(body_img[i]) };
            replaced += 1;
        }
    }
    notes.push(format!("胴: {replaced} 画素を描き足した絵で置き換え"));
    let front_px: Vec<u32> = (0..n)
        .map(|i| if front[i] { orig.px[i] } else { 0 })
        .collect();
    Built {
        body: Canvas { w, h, px: body },
        arms,
        front: Canvas { w, h, px: front_px },
        notes,
    }
}

/// AI に描かせた脚の部品。
pub struct LegsBuilt {
    /// 立ち絵の左の脚・右の脚（キャンバスの大きさ）
    pub legs: [Canvas; 2],
    /// 元の体から、裾より下の脚を消した絵（確かめ用）
    pub rest: Canvas,
    /// 裾の高さ（キャンバスの y）と、裾より下の脚の長さ（2 本の平均）
    pub hem: usize,
    pub len: f64,
    pub notes: Vec<String>,
}

/// 脚用に AI に渡す切り抜き: 腕と同じ大きさ・同じ横位置で、足元（いちばん下の不透明な行）の少し下までを入れる
pub fn legs_crop(orig: &Canvas, crop: Crop) -> Crop {
    let bottom = (0..orig.h)
        .rev()
        .find(|&y| (0..orig.w).any(|x| orig.px[y * orig.w + x] >> 24 != 0))
        .unwrap_or(orig.h - 1);
    Crop {
        x: crop.x,
        y: (bottom + 16).min(orig.h).saturating_sub(crop.size),
        size: crop.size,
    }
}

/// 脚の部品を作る。`ai` は `crop`（`legs_crop`）の範囲を渡して、両脚だけを（スカートの中の太ももまでのばして）描かせた絵。
///
/// 1. 元の絵の脚（裾より下。`legs::split` で見つける）と背景で、AI の絵を切り抜きの格子に合わせる
/// 2. AI の絵の白い背景を抜き、大きい 2 つのかたまりを左右の脚にする
/// 3. 脚ごとに、股のつけ根のあたりを軸に回して動かし、元の脚（裾より下）にいちばん重なる傾きと位置にする
///
/// 脚は AI の絵をまるごと使う（腕の whole_ai と同じ）。裾より上はスカートに隠れる（描くときに体の不透明な所だけに限る）
pub fn build_legs(orig: &Canvas, crop: Crop, ai: &Rgb) -> Result<LegsBuilt, String> {
    use super::legs;
    let (w, h) = (orig.w, orig.h);
    let n = w * h;
    let mut notes = Vec::new();
    let body = super::assets::Part {
        x: 0,
        y: 0,
        w: w as u32,
        h: h as u32,
        px: orig.px.clone(),
        order: 0,
    };
    let (rest, lg) =
        legs::split(&body).ok_or("元の絵に、離れて描かれた 2 本の脚が見つかりません")?;
    let hem = lg.hem.max(0) as usize;
    // 元の脚（裾より下の不透明な所）
    let mut was: [Vec<bool>; 2] = [vec![false; n], vec![false; n]];
    for (k, p) in lg.legs.iter().enumerate() {
        for r in 0..p.h as usize {
            for c in 0..p.w as usize {
                let (x, y) = (p.x as usize + c, p.y as usize + r);
                if y > hem && x < w && y < h && p.px[r * p.w as usize + c] >> 24 >= 128 {
                    was[k][y * w + x] = true;
                }
            }
        }
    }
    let leg_len = |k: usize| {
        let bottom = (0..n)
            .filter(|&i| was[k][i])
            .map(|i| i / w)
            .max()
            .unwrap_or(hem);
        (bottom - hem).max(1) as f64
    };

    // 1. 合わせる: 元の脚と、元の絵の透明な所（AI の絵では白）。スカート・手は AI の絵に無いので使わない
    let white: Vec<[u8; 3]> = orig.px.iter().map(|&p| on_white(p)).collect();
    let mut samples = Vec::new();
    for y in (crop.y..(crop.y + crop.size).min(h)).step_by(3) {
        for x in (crop.x..(crop.x + crop.size).min(w)).step_by(3) {
            let i = y * w + x;
            if was[0][i] || was[1][i] || orig.px[i] >> 24 == 0 {
                samples.push((x - crop.x, y - crop.y, white[i]));
            }
        }
    }
    let (err, s, ox, oy) = align(ai, crop.size, &samples, None);
    notes.push(format!(
        "脚: 倍率 {s:.4}・ずれ ({ox:.1}, {oy:.1})・差 {err:.1}"
    ));
    let img = resample(ai, w, h, crop, (s, ox, oy));

    // 2. 背景を抜いて、左右の脚
    let in_crop = |i: usize| {
        let (x, y) = (i % w, i / w);
        x >= crop.x && y >= crop.y && x < crop.x + crop.size && y < crop.y + crop.size
    };
    let region: Vec<bool> = (0..n).map(in_crop).collect();
    let edge: Vec<bool> = (0..n)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            region[i]
                && (x == crop.x
                    || y == crop.y
                    || x + 1 == crop.x + crop.size
                    || y + 1 == crop.y + crop.size)
        })
        .collect();
    let bg = background(&img, w, h, &region, &edge);
    let mut rem: Vec<bool> = (0..n).map(|i| region[i] && !bg[i]).collect();
    let mut found = Vec::new();
    for _ in 0..2 {
        let m = largest(&rem, w, h);
        let size = m.iter().filter(|&&b| b).count();
        if size == 0 {
            break;
        }
        for i in 0..n {
            rem[i] &= !m[i];
        }
        // 輪郭の線のすき間を閉じて、中を埋める
        let closed = erode(&fill_holes(&dilate(&m, w, h, 6), w, h), w, h, 6);
        let mx = (0..n)
            .filter(|&i| m[i])
            .map(|i| (i % w) as f64)
            .sum::<f64>()
            / size as f64;
        found.push((mx, size, closed));
    }
    if found.len() < 2 || found[1].1 * 4 < found[0].1 {
        return Err("AI の絵に 2 本の脚が見つかりません".into());
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 3. 脚ごとに、元の脚に重ねる
    let mut out = Vec::new();
    for (k, (_, _, ai_leg)) in found.iter().enumerate() {
        let len = leg_len(k);
        let hip_y = hem as f64 - len * legs::HIP;
        let row: Vec<usize> = (0..w).filter(|&x| was[k][(hem + 1) * w + x]).collect();
        let hip_x = match (row.first(), row.last()) {
            (Some(&a), Some(&b)) => (a + b) as f64 / 2.0 + 0.5,
            _ => {
                (0..n)
                    .filter(|&i| was[k][i])
                    .map(|i| (i % w) as f64)
                    .sum::<f64>()
                    / (0..n).filter(|&i| was[k][i]).count().max(1) as f64
            }
        };
        let pivot = (hip_x, hip_y);
        // 重なりは裾より下だけで見る（AI の脚はスカートの中までのびている）
        let below: Vec<bool> = (0..n).map(|i| ai_leg[i] && i / w > hem).collect();
        let (t, dx, dy, iou) = fit_rigid(&below, &was[k], w, h, pivot);
        let (sn, cs) = (-t).sin_cos();
        let src = |i: usize| -> Option<usize> {
            let (x, y) = ((i % w) as f64 - pivot.0 - dx, (i / w) as f64 - pivot.1 - dy);
            let (sx, sy) = (
                (pivot.0 + x * cs - y * sn).round(),
                (pivot.1 + x * sn + y * cs).round(),
            );
            (sx >= 0.0 && sy >= 0.0 && (sx as usize) < w && (sy as usize) < h)
                .then_some(sy as usize * w + sx as usize)
        };
        let mut px = vec![0u32; n];
        for (i, p) in px.iter_mut().enumerate() {
            if let Some(j) = src(i)
                && ai_leg[j]
            {
                *p = opaque(img[j]);
            }
        }
        let top = (0..n).find(|&i| px[i] != 0).map_or(0, |i| i / w);
        let lost = (0..n).filter(|&i| was[k][i] && px[i] == 0).count();
        notes.push(format!(
            "脚{}: 回転 {:.1}°・移動 ({dx:.0}, {dy:.0})・元の脚との重なり {:.0}%・元の脚で覆えなかった画素 {lost}・上の端 {top}（裾 {hem}・軸 {:.0}）",
            k + 1,
            t.to_degrees(),
            iou * 100.0,
            hip_y
        ));
        out.push(Canvas { w, h, px });
    }
    let r = out.pop().unwrap();
    let l = out.pop().unwrap();
    Ok(LegsBuilt {
        legs: [l, r],
        rest: Canvas { w, h, px: rest.px },
        hem,
        len: (leg_len(0) + leg_len(1)) / 2.0,
        notes,
    })
}

/// 脚なしの絵（`<parts>.脚なし`。脚入力を渡して、脚を消しスカートの裏地を描き足させた絵）で、裾より上に描かれている元の脚
/// （レースのすき間・裾の端が上がっている所・裾の行）を消して、スカートの裏地か背景にする。`bodies` のそれぞれ（胴の部品など）を直す。
///
/// 元の脚は裾より下しか切り出せない（裾より上は体とつながっている）ので、脚を横へ振るとその画素が体に残って見えた
/// （裾の高さの数 px の横線）。直すのは、裾の少し上から裾の 2 行下まで（裾の行に残った元の脚の 1 行も、振ると括弧のような線に見えた。
/// 読み込むときに体から裾を見つけ直すので、裾が変わっていないかを確かめる）で、AI の脚に重なり、元の絵が脚と同じ色で、脚なしの絵とは違う所だけ
pub fn patch_hem(
    orig: &Canvas,
    crop: Crop,
    nashi: &Rgb,
    lb: &LegsBuilt,
    bodies: &mut [&mut Canvas],
) -> String {
    let (w, h) = (orig.w, orig.h);
    let n = w * h;
    let leg_px = |i: usize| -> Option<u32> {
        [&lb.legs[0], &lb.legs[1]]
            .iter()
            .map(|c| c.px[i])
            .find(|&p| p != 0)
    };
    let legs_any: Vec<bool> = (0..n).map(|i| leg_px(i).is_some()).collect();
    let white: Vec<[u8; 3]> = orig.px.iter().map(|&p| on_white(p)).collect();
    // 合わせる: 脚から離れた所（スカート・手・背景）
    let far = dilate(&legs_any, w, h, 8);
    let mut samples = Vec::new();
    for y in (crop.y..(crop.y + crop.size).min(h)).step_by(3) {
        for x in (crop.x..(crop.x + crop.size).min(w)).step_by(3) {
            let i = y * w + x;
            if !far[i] {
                samples.push((x - crop.x, y - crop.y, white[i]));
            }
        }
    }
    let (err, s, ox, oy) = align(nashi, crop.size, &samples, None);
    let img = resample(nashi, w, h, crop, (s, ox, oy));
    let region: Vec<bool> = (0..n)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            x >= crop.x && y >= crop.y && x < crop.x + crop.size && y < crop.y + crop.size
        })
        .collect();
    let edge: Vec<bool> = (0..n)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            region[i]
                && (x == crop.x
                    || y == crop.y
                    || x + 1 == crop.x + crop.size
                    || y + 1 == crop.y + crop.size)
        })
        .collect();
    let bg = background(&img, w, h, &region, &edge);
    let near = dilate(&legs_any, w, h, 2);
    let top = lb.hem.saturating_sub((lb.len * 0.12).round() as usize);
    let dark = |c: [u8; 3]| (c[0] as u32 * 3 + c[1] as u32 * 6 + c[2] as u32) / 10 <= 110;
    let mut fixed = 0usize;
    for y in top..(lb.hem + 3).min(h) {
        for x in 0..w {
            let i = y * w + x;
            if !near[i] || !region[i] || orig.px[i] >> 24 == 0 {
                continue;
            }
            let o = white[i];
            // 脚と同じ色（AI の脚の画素に近い）か、脚のふちの線
            let leglike = match leg_px(i) {
                Some(p) => diff(o, rgb(p)) <= 60,
                None => dark(o),
            };
            if !(leglike && (bg[i] || diff(o, img[i]) > 48)) {
                continue;
            }
            for b in bodies.iter_mut() {
                b.px[i] = if bg[i] { 0 } else { opaque(img[i]) };
            }
            fixed += 1;
        }
    }
    // 裾の高さが変わっていないか（読み込むときに体から裾を見つけ直す）
    let hem_after = bodies.first().and_then(|b| {
        super::legs::split(&super::assets::Part {
            x: 0,
            y: 0,
            w: w as u32,
            h: h as u32,
            px: b.px.clone(),
            order: 0,
        })
        .map(|(_, l)| l.hem)
    });
    format!(
        "脚なし: 倍率 {s:.4}・ずれ ({ox:.1}, {oy:.1})・差 {err:.1}・裾のあたりの元の脚 {fixed} 画素を裏地・背景に（{top}〜{} 行）・直したあとの裾 {hem_after:?}（直す前 {}）",
        lb.hem + 2,
        lb.hem
    )
}
/// 腕を振る幅（arms::SWING）に少し余裕を足したもの
const SWEEP: f64 = super::arms::SWING * 1.15;

/// `m` を `pivot` を軸に ±`amp` ラジアン回したときに通る所
fn swept(m: &[bool], w: usize, h: usize, pivot: (f64, f64), amp: f64) -> Vec<bool> {
    let mut out = m.to_vec();
    let pts: Vec<(f64, f64)> = (0..w * h)
        .filter(|&i| m[i])
        .map(|i| ((i % w) as f64 + 0.5, (i / w) as f64 + 0.5))
        .collect();
    const STEPS: i32 = 12;
    for s in -STEPS..=STEPS {
        let (sn, cs) = (amp * s as f64 / STEPS as f64).sin_cos();
        for &(x, y) in &pts {
            let (dx, dy) = (x - pivot.0, y - pivot.1);
            let (rx, ry) = (pivot.0 + dx * cs - dy * sn, pivot.1 + dx * sn + dy * cs);
            let (ix, iy) = (rx.floor() as i64, ry.floor() as i64);
            if ix >= 0 && iy >= 0 && (ix as usize) < w && (iy as usize) < h {
                out[iy as usize * w + ix as usize] = true;
            }
        }
    }
    // 回した点のすき間を埋める
    erode(&dilate(&out, w, h, 1), w, h, 1)
}

/// 外とつながっていない穴を埋める
fn fill_holes(m: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut out_side = vec![false; w * h];
    let mut q = VecDeque::new();
    for i in 0..w * h {
        let (x, y) = (i % w, i / w);
        if !m[i] && (x == 0 || y == 0 || x + 1 == w || y + 1 == h) {
            out_side[i] = true;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        for j in around(i, w, h) {
            if !m[j] && !out_side[j] {
                out_side[j] = true;
                q.push_back(j);
            }
        }
    }
    out_side.iter().map(|&o| !o).collect()
}

/// 肩（回す軸）の目安: 腕のいちばん上の丸い端の中心（上端から腕の幅の半分だけ下の、腕の中央）
fn shoulder(m: &[bool], w: usize, h: usize) -> Option<[usize; 2]> {
    let row = |y: usize| {
        let xs: Vec<usize> = (0..w).filter(|&x| m[y * w + x]).collect();
        Some((*xs.first()?, *xs.last()?))
    };
    let top = (0..h).find(|&y| row(y).is_some())?;
    let (l, r) = row((top + 40).min(h - 1)).or_else(|| row(top))?;
    let y = (top + (r - l) / 2).min(h - 1);
    let (l, r) = row(y)?;
    Some([(l + r) / 2, y])
}

/// 4 連結のかたまりのうち、いちばん大きいものの `frac` 倍より小さいものを消す。
fn drop_small(m: &[bool], w: usize, h: usize, frac: f64) -> Vec<bool> {
    let mut label = vec![0u32; w * h];
    let mut sizes = vec![0usize];
    for s in 0..w * h {
        if !m[s] || label[s] != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        let mut n = 0usize;
        let mut q = VecDeque::from([s]);
        label[s] = id;
        while let Some(i) = q.pop_front() {
            n += 1;
            for j in around(i, w, h) {
                if m[j] && label[j] == 0 {
                    label[j] = id;
                    q.push_back(j);
                }
            }
        }
        sizes.push(n);
    }
    let big = sizes.iter().copied().max().unwrap_or(0) as f64;
    label
        .iter()
        .map(|&l| l != 0 && sizes[l as usize] as f64 >= big * frac)
        .collect()
}

/// いちばん大きな 4 連結のかたまり
fn largest(m: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut label = vec![0u32; w * h];
    let mut best = (0u32, 0usize);
    let mut next = 1u32;
    for s in 0..w * h {
        if !m[s] || label[s] != 0 {
            continue;
        }
        let mut n = 0usize;
        let mut q = VecDeque::from([s]);
        label[s] = next;
        while let Some(i) = q.pop_front() {
            n += 1;
            for j in around(i, w, h) {
                if m[j] && label[j] == 0 {
                    label[j] = next;
                    q.push_back(j);
                }
            }
        }
        if n > best.1 {
            best = (next, n);
        }
        next += 1;
    }
    label.iter().map(|&l| l != 0 && l == best.0).collect()
}

/// 点が多角形の中か（偶奇規則）
fn inside(poly: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[(i + n - 1) % n];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
    }
    c
}

/// PNG を RGB で読む（RGBA・グレーも可）
pub fn read_rgb(path: &Path) -> Result<Rgb, String> {
    let err = |e: &dyn std::fmt::Display| format!("{} を読めません: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| err(&e))?;
    let mut d = png::Decoder::new(std::io::BufReader::new(file));
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(|e| err(&e))?;
    let mut buf = vec![0u8; r.output_buffer_size().ok_or_else(|| err(&"大きすぎます"))?];
    let info = r.next_frame(&mut buf).map_err(|e| err(&e))?;
    let n = info.color_type.samples();
    let (w, h) = (info.width as usize, info.height as usize);
    let px = (0..w * h)
        .map(|i| {
            if n >= 3 {
                [buf[i * n], buf[i * n + 1], buf[i * n + 2]]
            } else {
                [buf[i * n]; 3]
            }
        })
        .collect();
    Ok(Rgb { w, h, px })
}

/// キャンバスを PNG（乗算していない RGBA）で書く
pub fn write_png(path: &Path, c: &Canvas) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("{} に書けません: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| err(&e))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), c.w as u32, c.h as u32);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = c.px.iter().flat_map(|&p| straight(p)).collect();
    e.write_header()
        .and_then(|mut w| w.write_image_data(&data))
        .map_err(|e| err(&e))
}

/// 確かめ用: 部品を重ねた絵（灰色の地）を、切り抜きの範囲で横に並べて RGB の PNG に（`panels` は 1 枚ずつ重ねる層）
pub fn write_preview(path: &Path, panels: &[Vec<&Canvas>], crop: Crop) -> Result<(), String> {
    sheet(path, panels, crop, 200.0)
}

/// 確かめ用: 絵全体を灰色の地に重ねて RGB の PNG に
pub fn write_on_grey(path: &Path, c: &Canvas) -> Result<(), String> {
    let data: Vec<u8> =
        c.px.iter()
            .flat_map(|&p| {
                let a = p >> 24;
                [16u32, 8, 0].map(|sh| (((p >> sh) & 0xFF) + 200 * (255 - a) / 255).min(255) as u8)
            })
            .collect();
    let err = |e: &dyn std::fmt::Display| format!("{} に書けません: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| err(&e))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), c.w as u32, c.h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header()
        .and_then(|mut w| w.write_image_data(&data))
        .map_err(|e| err(&e))
}

/// AI に渡す絵: 体のレイヤーの切り抜きを白い地に
pub fn write_input(path: &Path, orig: &Canvas, crop: Crop) -> Result<(), String> {
    sheet(path, &[vec![orig]], crop, 255.0)
}

fn sheet(path: &Path, panels: &[Vec<&Canvas>], crop: Crop, ground: f64) -> Result<(), String> {
    let (cw, ch) = (crop.size * panels.len(), crop.size);
    let mut data = vec![0u8; cw * ch * 3];
    for (n, layers) in panels.iter().enumerate() {
        let w = layers[0].w;
        for y in 0..ch {
            for x in 0..crop.size {
                let (sx, sy) = (crop.x + x, crop.y + y);
                let mut c = [ground; 3];
                for l in layers {
                    let p = l.px.get(sy * w + sx).copied().unwrap_or(0);
                    let a = (p >> 24) as f64 / 255.0;
                    for (k, ck) in c.iter_mut().enumerate() {
                        *ck = ((p >> (16 - 8 * k)) & 0xFF) as f64 + *ck * (1.0 - a);
                    }
                }
                let o = (y * cw + n * crop.size + x) * 3;
                data[o..o + 3].copy_from_slice(&c.map(|v| v.round().min(255.0) as u8));
            }
        }
    }
    let err = |e: &dyn std::fmt::Display| format!("{} に書けません: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| err(&e))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), cw as u32, ch as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header()
        .and_then(|mut w| w.write_image_data(&data))
        .map_err(|e| err(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dilate_and_erode() {
        let (w, h) = (9, 1);
        let mut m = vec![false; 9];
        m[4] = true;
        let d = dilate(&m, w, h, 2);
        assert_eq!(
            d,
            [false, false, true, true, true, true, true, false, false]
        );
        assert_eq!(erode(&d, w, h, 2), m);
    }

    #[test]
    fn largest_keeps_the_big_blob() {
        let m = [true, false, true, true, true];
        assert_eq!(largest(&m, 5, 1), [false, false, true, true, true]);
    }

    #[test]
    fn background_stops_at_the_outline() {
        // 白 白 線 白（線の内側の白は背景にしない）
        let img = [[255u8; 3], [255; 3], [40, 30, 30], [250, 248, 240]];
        let all = [true; 4];
        let seed = [true, false, false, false];
        assert_eq!(
            background(&img, 4, 1, &all, &seed),
            [true, true, false, false]
        );
    }

    #[test]
    fn align_finds_the_offset() {
        // 縦じま（周期 40）の AI の絵が、切り抜きより 3px 右にずれている（倍率は同じとして、近くを探す）
        let size = 64;
        let ai = Rgb {
            w: size,
            h: size,
            px: (0..size * size)
                .map(|i| {
                    if ((i % size) + 37) % 40 < 20 {
                        [0u8; 3]
                    } else {
                        [255; 3]
                    }
                })
                .collect(),
        };
        let samples: Vec<_> = (0..size)
            .flat_map(|y| (0..size - 4).map(move |x| (x, y)))
            .map(|(x, y)| {
                (
                    x,
                    y,
                    if (x + 40) % 40 < 20 {
                        [0u8; 3]
                    } else {
                        [255; 3]
                    },
                )
            })
            .collect();
        let (_, s, ox, _) = align(&ai, size, &samples, Some((1.0, 0.0, 0.0)));
        assert!((s - 1.0).abs() < 0.01, "倍率 {s}");
        assert!((ox - 3.0).abs() < 0.6, "ずれ {ox}");
    }
}
