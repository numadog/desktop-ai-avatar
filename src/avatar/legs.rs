//! 部品のある立ち絵（パックの `[rig] parts`）で、体の 1 枚絵から脚を切り分けて、歩くときに左右交互に動かす（Live2D のデフォーマーの、ごく簡単な版）。
//!
//! 素材の体は 1 枚（脚のレイヤーは無い）だが、立ち絵はふつうスカート・裾の下で 2 本の脚が離れて描かれている。
//! そこで読み込むときに、体のパーツの足元から上へ向かって「つながっている塊」を数え、
//! 左右の足の塊が裾でつながる高さ（＝裾）を見つける。裾より下の 2 つの塊を脚として切り出し、体からは消しておく。
//!
//! 描くときは、脚を体より先に（奥に）描く。脚は裾の高さを軸に、下へ行くほど横へずらす（せん断）ので、
//! 裾のところは動かず、つけ根にすき間が出ない。前へ振り出す脚を持ち上げる仕組みもあるが、不自然に見えたので今は 0（`LIFT`）。
//! 絵が左向きなので、ここでは「前」を -x とする（右へ歩くときは合成した絵ごと左右反転する）。

use std::f64::consts::PI;

use super::assets::Part;

/// 切り出した 1 片（脚・腕。立ち絵の座標で、乗算済み BGRA）。
#[derive(Clone)]
pub struct Piece {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// 切り分けた 2 本の脚（[0] が左、[1] が右）と裾の高さ（体のパーツの中の y。脚はこれより下）。
/// 脚は裾の下だけでなく、スカートの中の股のつけ根（`hip`）まで上へのばしてある（体に隠れる所。回したときに裾のすき間から
/// 脚の上の端が見えないように）
#[derive(Clone)]
pub struct Legs {
    pub hem: i32,
    pub legs: [Piece; 2],
    /// 脚を回す軸（立ち絵の座標）。スカートの中、裾から脚の長さの `HIP` だけ上
    pub hip: [(f64, f64); 2],
    /// 裾より上で、脚を描いてよい所（体が不透明な所。上へのばした脚が、スカートの横やレースのすき間から見えないように）
    pub cover: Cover,
}

/// 立ち絵の中の四角い範囲の、画素ごとの真偽（立ち絵の座標で `x`・`y` から `w` × `h`）。
#[derive(Clone)]
pub struct Cover {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub m: Vec<bool>,
}

impl Cover {
    pub fn at(&self, x: i32, y: i32) -> bool {
        let (cx, cy) = (x - self.x, y - self.y);
        cx >= 0
            && cy >= 0
            && (cx as usize) < self.w
            && (cy as usize) < self.h
            && self.m[cy as usize * self.w + cx as usize]
    }
}

/// 股のつけ根の深さ（裾から上へ、裾より下の脚の長さに対する割合）
pub const HIP: f64 = 0.3;

/// 不透明とみなすアルファ（ふちのにじみで左右の脚がつながらないように、少し高め）
const SOLID: u32 = 40;
/// 振り出しの大きさ（脚の長さに対する、足先の横のずれ。tan 7.5° ほど）。
/// 0.18 では足がスカートの外へ出て見えたので小さくした。
/// 外へは大きく・内へは控えめ（INWARD 0.6）だと、平均すると脚が開いた形になっていた
pub const SWING: f64 = 0.13;
/// 内側（もう一方の脚の方）へ振るときは、この割合に抑える（ほぼ正面向きの絵なので、脚が大きく交差すると不自然）。
/// 外へ振る分とあまり変えない（変えるほど、歩いている間ずっと脚が開いて見える）
pub const INWARD: f64 = 0.85;
/// 前へ振り出す脚を持ち上げる高さ（脚の長さに対する割合）。持ち上げる動きは不自然に見えたので 0（振るだけ）
pub const LIFT: f64 = 0.0;

struct Uf {
    parent: Vec<u32>,
    size: Vec<u32>,
}

impl Uf {
    fn find(&mut self, mut a: u32) -> u32 {
        while self.parent[a as usize] != a {
            let p = self.parent[a as usize];
            self.parent[a as usize] = self.parent[p as usize];
            a = p;
        }
        a
    }

    fn union(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        if a == b {
            return;
        }
        let (big, small) = if self.size[a as usize] >= self.size[b as usize] {
            (a, b)
        } else {
            (b, a)
        };
        self.parent[small as usize] = big;
        self.size[big as usize] += self.size[small as usize];
    }
}

/// 体のパーツから脚を切り分ける。脚が離れて描かれていない（ロングスカート・座りなど）ときは None。
/// 返す体のパーツからは脚の画素を消してある。
pub fn split(body: &Part) -> Option<(Part, Legs)> {
    let (w, h) = (body.w as usize, body.h as usize);
    if w < 8 || h < 16 {
        return None;
    }
    let solid = |x: usize, y: usize| body.px[y * w + x] >> 24 >= SOLID;
    let bottom = (0..h).rev().find(|&y| (0..w).any(|x| solid(x, y)))?;
    // 背丈（キャンバスの大きさではなく、描いてある所の高さ）
    let top = (0..h).find(|&y| (0..w).any(|x| solid(x, y)))?;
    let tall = bottom - top + 1;

    // 足元から上へ 1 行ずつ、つながっている塊をまとめていく
    const NONE: u32 = u32::MAX;
    let mut id = vec![NONE; w * h];
    // 塊の番号 → 画素の位置
    let mut at: Vec<usize> = Vec::new();
    let mut uf = Uf {
        parent: Vec::new(),
        size: Vec::new(),
    };
    // 足の塊を選ぶのは、足元から背丈の 3% ほど上まで見てから
    let seed_rows = (tall / 33).max(3);
    let mut seeds: Option<(u32, u32)> = None;
    let mut hem = None;
    for y in (0..=bottom).rev() {
        for x in 0..w {
            if !solid(x, y) {
                continue;
            }
            let n = uf.parent.len() as u32;
            uf.parent.push(n);
            uf.size.push(1);
            at.push(y * w + x);
            id[y * w + x] = n;
            if x > 0 && id[y * w + x - 1] != NONE {
                uf.union(n, id[y * w + x - 1]);
            }
            if y < bottom {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let b = id[(y + 1) * w + nx];
                    if b != NONE {
                        uf.union(n, b);
                    }
                }
            }
        }
        if seeds.is_none() && bottom - y + 1 >= seed_rows {
            // いちばん大きい 2 つの塊が両足
            let mut roots: Vec<(u32, u32)> = Vec::new();
            for i in 0..uf.parent.len() as u32 {
                let r = uf.find(i);
                if r == i {
                    roots.push((uf.size[i as usize], i));
                }
            }
            roots.sort_unstable_by(|a, b| b.cmp(a));
            if roots.len() < 2 || roots[1].0 * 4 < roots[0].0 {
                // 足が 1 つにまとまっている・片方が小さすぎる。片足だけ低く描かれている（そういう立ち絵）こともあるので、
                // 背丈の 12% までは上へ見ていく
                if (bottom - y + 1) * 100 < tall * 12 {
                    continue;
                }
                return None;
            }
            seeds = Some((roots[0].1, roots[1].1));
        }
        if let Some((a, b)) = seeds
            && uf.find(a) == uf.find(b)
        {
            hem = Some(y);
            break;
        }
    }
    let hem = hem?;
    // 脚の長さが背丈の 3%〜6 割でなければ、脚ではない（裾まで届かない飾りの塊など）。
    // 長いスカートのデフォルメでは靴しか見えないので、下の限りは小さい
    let len = bottom - hem;
    if len * 100 < tall * 3 || len * 10 > tall * 6 {
        return None;
    }
    let (sa, sb) = seeds.unwrap();

    // 裾より下を、どちらの足の塊かで塗り分ける（裾の行は足していないので、ここで分かれている）
    let mut uf2 = Uf {
        parent: Vec::new(),
        size: Vec::new(),
    };
    let mut id2 = vec![NONE; w * h];
    for y in (hem + 1..=bottom).rev() {
        for x in 0..w {
            if !solid(x, y) {
                continue;
            }
            let n = uf2.parent.len() as u32;
            uf2.parent.push(n);
            uf2.size.push(1);
            id2[y * w + x] = n;
            if x > 0 && id2[y * w + x - 1] != NONE {
                uf2.union(n, id2[y * w + x - 1]);
            }
            if y < bottom {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let b = id2[(y + 1) * w + nx];
                    if b != NONE {
                        uf2.union(n, b);
                    }
                }
            }
        }
    }
    // 足の塊を選んだときの画素（足元の近く）から、2 回目の塊を引く
    let pick = |uf2: &mut Uf, seed: u32| -> Option<u32> {
        let i = at[seed as usize];
        (id2[i] != NONE).then(|| uf2.find(id2[i]))
    };
    let ra = pick(&mut uf2, sa)?;
    let rb = pick(&mut uf2, sb)?;
    if ra == rb {
        return None;
    }
    // どちらの脚か（0: a, 1: b）。ふちの薄い画素は、となりが脚なら脚に入れる
    let mut owner = vec![u8::MAX; w * h];
    for y in hem + 1..=bottom {
        for x in 0..w {
            let i = y * w + x;
            if id2[i] == NONE {
                continue;
            }
            let r = uf2.find(id2[i]);
            if r == ra {
                owner[i] = 0;
            } else if r == rb {
                owner[i] = 1;
            }
        }
    }
    let mut grown = owner.clone();
    for y in hem + 1..h {
        for x in 0..w {
            let i = y * w + x;
            if owner[i] != u8::MAX || body.px[i] >> 24 == 0 {
                continue;
            }
            'near: for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let o = owner[ny * w + nx];
                    if o != u8::MAX && ny > hem {
                        grown[i] = o;
                        break 'near;
                    }
                }
            }
        }
    }

    let mut rest = body.px.clone();
    let mut cut = |which: u8| -> Piece {
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for y in hem + 1..h {
            for x in 0..w {
                if grown[y * w + x] == which {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        let (lw, lh) = (x1 + 1 - x0, y1 + 1 - y0);
        let mut px = vec![0u32; lw * lh];
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = y * w + x;
                if grown[i] == which {
                    px[(y - y0) * lw + (x - x0)] = body.px[i];
                    rest[i] = 0;
                }
            }
        }
        Piece {
            x: body.x + x0 as i32,
            y: body.y + y0 as i32,
            w: lw as u32,
            h: lh as u32,
            px,
        }
    };
    let la = cut(0);
    let lb = cut(1);
    let legs = if la.x + la.w as i32 / 2 <= lb.x + lb.w as i32 / 2 {
        [la, lb]
    } else {
        [lb, la]
    };
    let hem_y = body.y + hem as i32;
    let up = |p: Piece| {
        let len = (p.y + p.h as i32 - hem_y).max(1) as f64;
        // 軸より少し上までのばす（回したとき、軸の上の端が裾のすき間に出ないように）
        let rows = ((len * HIP * 1.2).round() as i32 + (p.y - hem_y)).max(0) as u32;
        extend_up(&p, rows)
    };
    let legs = legs.map(up);
    let rest = Part {
        x: body.x,
        y: body.y,
        w: body.w,
        h: body.h,
        px: rest,
        order: body.order,
    };
    let cover = cover_of(&rest, &legs, hem_y);
    let hip = hips(&legs, hem_y);
    Some((
        rest,
        Legs {
            hem: hem_y,
            legs,
            hip,
            cover,
        },
    ))
}

/// 脚を部品（AI に描かせた脚。`desktop-ai-avatar-rig` で作る）に差し替える。`rest` は `split` が返した体。
/// 部品は元の脚に重ねてあり、スカートの中の太ももまで描いてある。軸と、裾より上で描いてよい所を作り直す
pub fn use_pieces(rest: &Part, legs: &mut Legs, pieces: [Piece; 2]) {
    let mut pieces = pieces;
    let mid = |p: &Piece| p.x as f64 + p.w as f64 / 2.0;
    if mid(&pieces[0]) > mid(&pieces[1]) {
        pieces.swap(0, 1);
    }
    legs.cover = cover_of(rest, &pieces, legs.hem);
    legs.hip = hips(&pieces, legs.hem);
    legs.legs = pieces;
}

/// 裾より上（脚のいちばん上から裾まで）で、脚を描いてよい所: 体が不透明な所（上に体を描くので隠れる）と、
/// その列でいちばん下の不透明な所より下（スカートの下の端より下。レースのすき間や、裾の端が上がっている所。
/// ここを描かないと、振った脚の上の端が裾の高さで横一直線に切れて見えた）。体の無い列（スカートの横）には描かない
fn cover_of(rest: &Part, legs: &[Piece; 2], hem_y: i32) -> Cover {
    let top = legs[0].y.min(legs[1].y).min(hem_y);
    let (cw, ch) = (rest.w as usize, (hem_y - top).max(0) as usize);
    let mut m = vec![false; cw * ch];
    for cy in 0..ch {
        let by = top + cy as i32 - rest.y;
        if by < 0 || by >= rest.h as i32 {
            continue;
        }
        for cx in 0..cw {
            m[cy * cw + cx] = rest.px[by as usize * cw + cx] >> 24 >= 128;
        }
    }
    for cx in 0..cw {
        if let Some(low) = (0..ch).rev().find(|&cy| m[cy * cw + cx]) {
            for cy in low + 1..ch {
                m[cy * cw + cx] = true;
            }
        }
    }
    Cover {
        x: rest.x,
        y: top,
        w: cw,
        h: ch,
        m,
    }
}

/// 脚を回す軸: 裾から脚の長さの `HIP` だけ上の、その高さ（脚がそこまで無ければ脚のいちばん上）での脚の横の真ん中
fn hips(legs: &[Piece; 2], hem_y: i32) -> [(f64, f64); 2] {
    [&legs[0], &legs[1]].map(|p| {
        let len = (p.y + p.h as i32 - hem_y).max(1) as f64;
        let y = hem_y as f64 - len * HIP;
        let row = (y.floor() as i32 - p.y).clamp(0, p.h as i32 - 1) as usize;
        (center_at(p, row), y)
    })
}

/// 脚を上へ `rows` 行のばす。列ごとに、いちばん上の不透明な画素から 2 行下の色をそのまま上へ（輪郭の線もつながる）。
fn extend_up(p: &Piece, rows: u32) -> Piece {
    if rows == 0 || p.w == 0 {
        return p.clone();
    }
    let (w, h, r) = (p.w as usize, p.h as usize, rows as usize);
    let mut px = vec![0u32; w * (h + r)];
    px[w * r..].copy_from_slice(&p.px);
    for x in 0..w {
        let Some(top) = (0..h).find(|&y| p.px[y * w + x] >> 24 >= 200) else {
            continue;
        };
        // 上の端の近くから始まる列だけ（裾のすき間で少し下がる所まで）。足元の輪郭など下の方から始まる列はのばさない
        if top > (h / 12).max(4) {
            continue;
        }
        let c = p.px[(top + 2).min(h - 1) * w + x];
        let c = if c >> 24 >= 200 { c } else { p.px[top * w + x] };
        for y in 0..r + top {
            px[y * w + x] = c;
        }
    }
    Piece {
        x: p.x,
        y: p.y - rows as i32,
        w: p.w,
        h: p.h + rows,
        px,
    }
}

/// 片の中の `row` 行目の不透明な画素の、横の真ん中（立ち絵の座標）。
fn center_at(p: &Piece, row: usize) -> f64 {
    let w = p.w as usize;
    let xs: Vec<usize> = (0..w).filter(|&x| p.px[row * w + x] >> 24 >= 200).collect();
    if xs.is_empty() {
        return p.x as f64 + p.w as f64 / 2.0;
    }
    p.x as f64 + (xs[0] + xs[xs.len() - 1]) as f64 / 2.0 + 0.5
}

/// 歩く周期 `cycle`（0〜1 で 1 周＝2 歩）のときの、2 本の脚の（足先の横のずれ、持ち上げる高さ）を、脚の長さに対する割合で。
/// 立っているときは `cycle` に None。
pub fn stance(cycle: Option<f64>) -> [(f64, f64); 2] {
    match cycle {
        None => [(0.0, 0.0); 2],
        Some(u) => {
            let a = u * 2.0 * PI;
            // 前（-x）へ振り出している脚（足先が前へ動いている間）を持ち上げる
            let s = SWING * a.sin();
            // 左の脚は +x、右の脚は -x が内側
            let inward = |dx: f64, inner_is_plus: bool| {
                if (dx > 0.0) == inner_is_plus {
                    dx * INWARD
                } else {
                    dx
                }
            };
            [
                (inward(-s, true), LIFT * a.cos().max(0.0)),
                (inward(s, false), LIFT * (-a.cos()).max(0.0)),
            ]
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// 脚を描く（体より先に）。`ox, oy` は体のパーツを描くのと同じ原点、`mirror` も同じ（立ち絵の幅の中で左右反転）。
pub fn draw(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    legs: &Legs,
    cycle: Option<f64>,
    mirror: Option<i32>,
) {
    let st = stance(cycle);
    // 後ろへ振っている脚を先に（奥に）描く
    let order: [usize; 2] = if st[0].0 > st[1].0 { [0, 1] } else { [1, 0] };
    for i in order {
        let leg = &legs.legs[i];
        let len = (leg.y + leg.h as i32 - legs.hem).max(1) as f64;
        let (dx, lift) = (st[i].0 * len, (st[i].1 * len).round() as i32);
        // 股のつけ根を軸に、下へ行くほど横へずらす（足先が dx だけ動く）。回さずにずらすので、靴の底は水平のまま
        // （回すと靴も傾き、脚に角度のある立ち絵でぎこちなく見えた。正面の歩きの作画は「足は地面に平らに着く」）
        let hip = legs.hip[i].1;
        let reach = ((leg.y + leg.h as i32) as f64 - hip).max(1.0);
        let keep = |x: i32, y: i32| y >= legs.hem || legs.cover.at(x, y);
        draw_rows_clip(
            dst,
            dw,
            dh,
            ox,
            oy,
            leg,
            |y| dx * (y as f64 - hip) / reach,
            lift,
            mirror,
            &keep,
        );
    }
}

/// 1 片を、行ごとに横へずらして描く（`shift` は立ち絵の y → ずらす量 px。小数のずれは隣の列と混ぜる）。`lift` だけ上へ。
/// `keep(x, y)`（立ち絵の座標。上へ動かす前）が false の所には描かない。
#[allow(clippy::too_many_arguments)]
fn draw_rows_clip(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    p: &Piece,
    shift: impl Fn(i32) -> f64,
    lift: i32,
    mirror: Option<i32>,
    keep: &dyn Fn(i32, i32) -> bool,
) {
    for r in 0..p.h as i32 {
        let y = oy + p.y + r - lift;
        if y < 0 || y >= dh as i32 {
            continue;
        }
        let s = shift(p.y + r);
        let (whole, frac) = (s.floor() as i32, s - s.floor());
        let f = (frac * 256.0).round() as u32;
        let row = &p.px[(r as u32 * p.w) as usize..((r as u32 + 1) * p.w) as usize];
        // 1 列はみ出す分まで（小数のずれで右へにじむ）
        for c in 0..=p.w as i32 {
            let s0 = if c < p.w as i32 { row[c as usize] } else { 0 };
            let s1 = if c > 0 { row[c as usize - 1] } else { 0 };
            let s = mix(s0, s1, f);
            if s >> 24 == 0 {
                continue;
            }
            let lx = p.x + c + whole;
            if !keep(lx, p.y + r) {
                continue;
            }
            let x = match mirror {
                Some(sw) => ox + sw - 1 - lx,
                None => ox + lx,
            };
            if x < 0 || x >= dw as i32 {
                continue;
            }
            over(&mut dst[y as usize * dw + x as usize], s);
        }
    }
}

/// 1 片を `pivot`（立ち絵の座標）を軸に `angle`（ラジアン。正で下の方が左へ）回して描く（逆写像・双一次補間）。
#[allow(clippy::too_many_arguments)]
pub(super) fn rotate(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    p: &Piece,
    pivot: (f64, f64),
    angle: f64,
    mirror: Option<i32>,
) {
    rotate_clip(dst, dw, dh, ox, oy, p, pivot, angle, mirror, &|_, _| true);
}

/// `rotate` と同じ。ただし `keep(x, y)`（立ち絵の座標）が false の所には描かない。
#[allow(clippy::too_many_arguments)]
pub(super) fn rotate_clip(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    ox: i32,
    oy: i32,
    p: &Piece,
    pivot: (f64, f64),
    angle: f64,
    mirror: Option<i32>,
    keep: &dyn Fn(i32, i32) -> bool,
) {
    if p.w == 0 || p.h == 0 {
        return;
    }
    let (sn, cs) = angle.sin_cos();
    // 回したあとの範囲（四隅を回す）
    let corners = [
        (p.x as f64, p.y as f64),
        ((p.x + p.w as i32) as f64, p.y as f64),
        (p.x as f64, (p.y + p.h as i32) as f64),
        ((p.x + p.w as i32) as f64, (p.y + p.h as i32) as f64),
    ];
    let fwd = |(x, y): (f64, f64)| {
        let (dx, dy) = (x - pivot.0, y - pivot.1);
        (pivot.0 + dx * cs - dy * sn, pivot.1 + dx * sn + dy * cs)
    };
    let (mut l, mut t, mut r, mut b) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for c in corners.map(fwd) {
        l = l.min(c.0);
        t = t.min(c.1);
        r = r.max(c.0);
        b = b.max(c.1);
    }
    let get = |c: i32, r: i32| -> [f64; 4] {
        if c < 0 || r < 0 || c >= p.w as i32 || r >= p.h as i32 {
            return [0.0; 4];
        }
        let v = p.px[(r as u32 * p.w + c as u32) as usize];
        [24, 16, 8, 0].map(|sh| ((v >> sh) & 0xFF) as f64)
    };
    for y in t.floor() as i32..=b.ceil() as i32 {
        let yy = oy + y;
        if yy < 0 || yy >= dh as i32 {
            continue;
        }
        for x in l.floor() as i32..=r.ceil() as i32 {
            if !keep(x, y) {
                continue;
            }
            // 画素の中心を逆に回して、片の中の位置へ
            let (dx, dy) = (x as f64 + 0.5 - pivot.0, y as f64 + 0.5 - pivot.1);
            let (sx, sy) = (pivot.0 + dx * cs + dy * sn, pivot.1 - dx * sn + dy * cs);
            let (u, v) = (sx - p.x as f64 - 0.5, sy - p.y as f64 - 0.5);
            let (c0, r0) = (u.floor() as i32, v.floor() as i32);
            if c0 < -1 || r0 < -1 || c0 >= p.w as i32 || r0 >= p.h as i32 {
                continue;
            }
            let (fx, fy) = (u - c0 as f64, v - r0 as f64);
            let (a, bb, c, d) = (
                get(c0, r0),
                get(c0 + 1, r0),
                get(c0, r0 + 1),
                get(c0 + 1, r0 + 1),
            );
            let mut s = 0u32;
            for k in 0..4 {
                let val = a[k] * (1.0 - fx) * (1.0 - fy)
                    + bb[k] * fx * (1.0 - fy)
                    + c[k] * (1.0 - fx) * fy
                    + d[k] * fx * fy;
                s |= (val.round().clamp(0.0, 255.0) as u32) << (24 - 8 * k);
            }
            if s >> 24 == 0 {
                continue;
            }
            let xx = match mirror {
                Some(sw) => ox + sw - 1 - x,
                None => ox + x,
            };
            if xx < 0 || xx >= dw as i32 {
                continue;
            }
            over(&mut dst[yy as usize * dw + xx as usize], s);
        }
    }
}

/// a と b（左どなり）を b の重み f/256 で混ぜる（乗算済みなので成分ごとに線形でよい）。
fn mix(a: u32, b: u32, f: u32) -> u32 {
    if f == 0 {
        return a;
    }
    let g = 256 - f;
    let ch = |sh: u32| ((((a >> sh) & 0xFF) * g + ((b >> sh) & 0xFF) * f + 128) >> 8) << sh;
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// 乗算済みアルファの「上に重ねる」。
fn over(d: &mut u32, s: u32) {
    let sa = s >> 24;
    if sa == 255 {
        *d = s;
        return;
    }
    let inv = 255 - sa;
    let dv = *d;
    let ch =
        |sh: u32| (((s >> sh) & 0xFF) + (((dv >> sh) & 0xFF) * inv + 127) / 255).min(255) << sh;
    *d = ch(24) | ch(16) | ch(8) | ch(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_keeps_the_pivot_and_turns_the_rest() {
        // 縦 1 列（x = 5、y = 0..10）の片を、上の端 (5.5, 0) を軸に回す
        let p = Piece {
            x: 5,
            y: 0,
            w: 1,
            h: 10,
            px: vec![0xFFFF_FFFF; 10],
        };
        let (w, h) = (20usize, 12usize);
        let mut d = vec![0u32; w * h];
        rotate(&mut d, w, h, 0, 0, &p, (5.5, 0.0), 0.0, None);
        assert!(
            (0..10).all(|y| d[y * w + 5] >> 24 == 255),
            "回さなければそのまま"
        );
        // 正の角度は下の方が左へ（腕の振りと同じ向き）
        let mut d = vec![0u32; w * h];
        rotate(&mut d, w, h, 0, 0, &p, (5.5, 0.0), 0.3, None);
        assert!(d[5] >> 24 > 0, "軸の近くは動かない");
        let low: Vec<usize> = (0..w).filter(|&x| d[9 * w + x] >> 24 > 128).collect();
        assert!(low.iter().all(|&x| x < 5), "下の方は左へ: {low:?}");
    }

    /// 幅 20・高さ 40 の人形: 上 24 行は胴（x 4..16）、その下は 2 本の脚（x 5..8 と x 12..15）。
    fn doll() -> Part {
        let (w, h) = (20u32, 40u32);
        let mut px = vec![0u32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let on = if y < 24 {
                    (4..16).contains(&x)
                } else {
                    (5..8).contains(&x) || (12..15).contains(&x)
                };
                if on {
                    px[(y * w + x) as usize] = 0xFF00_0000 | (x << 8) | y;
                }
            }
        }
        Part {
            x: 3,
            y: 5,
            w,
            h,
            px,
            order: 0,
        }
    }

    /// 片足だけ低く描かれていて（4 行）、キャンバスが背丈よりずっと高い（PSD のキャンバスのまま）ときも脚を見つける
    #[test]
    fn finds_legs_with_uneven_feet_on_a_tall_canvas() {
        let (w, h) = (20u32, 400u32);
        let top = 100;
        let mut px = vec![0u32; (w * h) as usize];
        for y in 0..54 {
            for x in 0..w {
                let on = if y < 24 {
                    (4..16).contains(&x)
                } else {
                    (y < 50 && (5..8).contains(&x)) || (12..15).contains(&x)
                };
                if on {
                    px[((top + y) * w + x) as usize] = 0xFF00_0000;
                }
            }
        }
        let body = Part {
            x: 0,
            y: 0,
            w,
            h,
            px,
            order: 0,
        };
        let (_, legs) = split(&body).expect("脚がある");
        assert_eq!(legs.hem as u32, top + 23, "胴の最後の行が裾");
    }

    #[test]
    fn finds_the_hem_and_cuts_two_legs() {
        let (rest, legs) = split(&doll()).expect("脚がある");
        assert_eq!(legs.hem, 5 + 23, "胴の最後の行が裾");
        let [l, r] = &legs.legs;
        // 脚は裾の下（y 29 から 16 行）に、スカートの中へのばした分（股のつけ根より上まで）が足してある
        assert_eq!((l.x, l.w, l.y + l.h as i32), (3 + 5, 3, 5 + 40));
        assert_eq!((r.x, r.w, r.y + r.h as i32), (3 + 12, 3, 5 + 40));
        for (p, hip) in [(l, legs.hip[0]), (r, legs.hip[1])] {
            assert!(
                (p.y as f64) < hip.1 && hip.1 < legs.hem as f64,
                "軸は裾より上、のばした脚の中: {hip:?}"
            );
            assert!(
                (hip.0 - (p.x as f64 + 1.5)).abs() < 1e-9,
                "軸は脚の横の真ん中"
            );
        }
        // のばした所も脚と同じ色の列
        assert_eq!(l.px[0], l.px[(l.h as usize - 16 + 2) * 3]);
        // 体からは脚が消えている
        assert!(rest.px[(30 * 20 + 6) as usize] == 0);
        assert!(rest.px[(10 * 20 + 6) as usize] != 0);
    }

    #[test]
    fn legs_show_below_the_skirt_but_not_beside_it() {
        // 胴のいちばん下の行（裾）の 1 つ上の行に、レースのすき間（x 9..11）を開ける
        let mut body = doll();
        for x in 9..11 {
            body.px[(22 * 20 + x) as usize] = 0;
        }
        let (rest, mut legs) = split(&body).expect("脚がある");
        let [l, r] = legs.legs.clone();
        // 部品に差し替えても（左右が逆に渡されても）、左の脚が [0]
        use_pieces(&rest, &mut legs, [r, l]);
        assert!(legs.legs[0].x < legs.legs[1].x);
        let c = &legs.cover;
        assert!(
            c.at(3 + 10, 5 + 22),
            "すき間（スカートの下の端より下）には描く"
        );
        assert!(c.at(3 + 6, 5 + 20), "スカートの裏（体が不透明）にも描く");
        assert!(
            !c.at(3 + 2, 5 + 22),
            "スカートの横（体の無い列）には描かない"
        );
    }

    #[test]
    fn no_legs_when_they_are_joined() {
        let mut p = doll();
        for y in 24..40 {
            for x in 4..16 {
                p.px[(y * 20 + x) as usize] = 0xFF00_0000;
            }
        }
        assert!(split(&p).is_none(), "ロングスカートのように 1 つの塊");
    }

    #[test]
    fn standing_redraws_the_original() {
        let body = doll();
        let (rest, legs) = split(&body).unwrap();
        let (dw, dh) = (40usize, 60usize);
        let mut a = vec![0u32; dw * dh];
        let mut b = vec![0u32; dw * dh];
        let p = |dst: &mut Vec<u32>, part: &Part| {
            for y in 0..part.h as i32 {
                for x in 0..part.w as i32 {
                    let s = part.px[(y as u32 * part.w + x as u32) as usize];
                    if s >> 24 != 0 {
                        dst[(part.y + y) as usize * dw + (part.x + x) as usize] = s;
                    }
                }
            }
        };
        p(&mut a, &body);
        draw(&mut b, dw, dh, 0, 0, &legs, None, None);
        p(&mut b, &rest);
        assert!(a == b, "立っているときは元の絵と同じ");
    }

    #[test]
    fn legs_swing_in_turn_and_the_hem_stays() {
        // 4 分の 1 周: 左の脚は前（-x）、右の脚は後ろ（+x）
        let st = stance(Some(0.25));
        assert!(st[0].0 < -SWING * 0.99 && st[1].0 > SWING * 0.99, "{st:?}");
        // 4 分の 3 周: 逆に振るが、内側へは控えめ
        let st = stance(Some(0.75));
        assert!(st[0].0 > 0.0 && st[0].0 < SWING * INWARD + 1e-9, "{st:?}");
        // 0 周: 足先は揃っている（持ち上げはしない）
        let st = stance(Some(0.0));
        assert!(st[0].0.abs() < 1e-9 && st[0].1 == 0.0 && st[1].1 == 0.0);
        // 裾の行は動かない: 一番上の行のずれは 0
        let (_, legs) = split(&doll()).unwrap();
        let (dw, dh) = (40usize, 60usize);
        let mut b = vec![0u32; dw * dh];
        draw(&mut b, dw, dh, 0, 0, &legs, Some(0.25), None);
        let top = legs.legs[1].y as usize;
        let row: Vec<usize> = (0..dw).filter(|&x| b[top * dw + x] >> 24 != 0).collect();
        assert!(
            row.contains(&15) && row.contains(&17),
            "裾の下の行はほぼ元の位置: {row:?}"
        );
        let foot = (legs.legs[1].y + legs.legs[1].h as i32 - 1) as usize;
        let row: Vec<usize> = (0..dw).filter(|&x| b[foot * dw + x] >> 24 != 0).collect();
        assert!(
            row.contains(&20) && !row.contains(&15),
            "右の脚の足先は後ろ（右）へ: {row:?}"
        );
        assert!(
            row.contains(&5) && !row.contains(&9),
            "左の脚の足先は前（左）へ: {row:?}"
        );
    }
}
