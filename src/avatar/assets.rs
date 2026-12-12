//! 立ち絵の PSD を起動時に読み、パーツ（体・目・口・眉・ほっぺ…）ごとに縮小して持つ。
//!
//! PNG への書き出しはしない（素材は再配布禁止なので、書き出したファイルを増やさない意味もある）。
//! 起動時に 1 回だけ読む。各レイヤーは PSD 全体の大きさで展開されるので一時的に数 MB ずつ使うが、
//! 縮小後のパーツは合計でも数百 KB。
//!
//! PSDTool の流儀のレイヤー名（`!` は常に表示のグループ、`*` はグループ内で 1 つだけ選ぶ）を前提に、
//! 先頭の `!` `*` を外した「グループ名/レイヤー名」をキーにする（例: `目/にっこり`、グループ外は `体`）。

use std::collections::{HashMap, HashSet};
use std::path::Path;

/// 縮小済みのパーツ。画素は乗算済みアルファの BGRA（u32 = 0xAARRGGBB、Windows の DIB と同じ並び）。
pub struct Part {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
    /// PSD の重なり順（小さいほど上）。描くときは大きい順。
    pub order: usize,
}

pub struct Sprite {
    pub w: u32,
    pub h: u32,
    /// PSD のキャンバスの座標 → この立ち絵の座標: (x * scale - origin.0, y * scale - origin.1)
    pub scale: f64,
    pub origin: (i32, i32),
    /// 元の PSD のキャンバスの大きさ（コマ素材の PNG を合わせる）
    pub canvas: (u32, u32),
    parts: HashMap<String, Part>,
}

impl Sprite {
    pub fn get(&self, key: &str) -> Option<&Part> {
        self.parts.get(key)
    }

    /// パーツを差し替える（脚を切り分けた体など）。
    pub fn replace(&mut self, key: &str, part: Part) {
        self.parts.insert(key.to_string(), part);
    }

    /// 左右に `m` ずつ余白を足す（歩くときに振った腕が窓の外で切れないように）。パーツは右へずれる。
    pub fn widen(&mut self, m: u32) {
        self.w += 2 * m;
        self.origin.0 -= m as i32;
        for p in self.parts.values_mut() {
            p.x += m as i32;
        }
    }

    /// キャンバスと同じ大きさの PNG（色は乗算していない RGBA）を、PSD のレイヤーと同じように縮めたパーツ
    /// （重ね順は `key` のパーツと同じ）。
    pub fn part_from_png(&self, key: &str, path: &Path) -> Result<Part, String> {
        self.png_part(path, Some(key))
    }

    /// コマ素材の PNG を、立ち絵と同じ所に重なるパーツにする。PSD のキャンバスと同じ大きさならそのまま縮め、
    /// 違えば高さをキャンバスに合わせて（横は真ん中に）置く。
    pub fn frame_from_png(&self, path: &Path) -> Result<Part, String> {
        self.png_part(path, None)
    }

    fn png_part(&self, path: &Path, key: Option<&str>) -> Result<Part, String> {
        let err = |e: &dyn std::fmt::Display| format!("{} を読めません: {e}", path.display());
        let file = std::fs::File::open(path).map_err(|e| err(&e))?;
        let mut d = png::Decoder::new(std::io::BufReader::new(file));
        d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut r = d.read_info().map_err(|e| err(&e))?;
        let mut buf = vec![0u8; r.output_buffer_size().ok_or_else(|| err(&"大きすぎます"))?];
        let info = r.next_frame(&mut buf).map_err(|e| err(&e))?;
        if info.color_type != png::ColorType::Rgba {
            return Err(err(&"RGBA ではありません"));
        }
        let (cw, ch) = (info.width as usize, info.height as usize);
        let (mut l, mut t, mut rr, mut b) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..ch {
            for x in 0..cw {
                if buf[(y * cw + x) * 4 + 3] != 0 {
                    (l, t, rr, b) = (l.min(x), t.min(y), rr.max(x), b.max(y));
                }
            }
        }
        if l == usize::MAX {
            return Err(err(&"空です"));
        }
        let order = key.and_then(|k| self.parts.get(k)).map_or(0, |p| p.order);
        // キャンバスと大きさが違う PNG（コマ素材）は、高さをキャンバスに合わせて横は真ん中に
        let (f, dx) = match key {
            None if (cw as u32, ch as u32) != self.canvas && self.canvas.1 > 0 => {
                let f = self.canvas.1 as f64 / ch as f64;
                let dx = (self.canvas.0 as f64 - cw as f64 * f) / 2.0 * self.scale;
                (f, dx.round() as i32)
            }
            _ => (1.0, 0),
        };
        let (x, y, w, h, px) = downscale(
            &buf[..cw * ch * 4],
            cw,
            ch,
            self.scale * f,
            (l as i32, t as i32, rr as i32, b as i32),
        );
        Ok(Part {
            x: x + dx - self.origin.0,
            y: y - self.origin.1,
            w,
            h,
            px,
            order,
        })
    }

    /// 候補のうち最初に存在するキー。
    pub fn first_of<'a, S: AsRef<str>>(&self, keys: &'a [S]) -> Option<&'a str> {
        keys.iter()
            .map(AsRef::as_ref)
            .find(|k| self.parts.contains_key(*k))
    }
}

/// PSD のファイルと絵の大きさの上限（壊れたファイルでメモリを使い切らないように）
const PSD_MAX_BYTES: u64 = 1024 * 1024 * 1024;
const PSD_MAX_PIXELS: u64 = 100_000_000;

/// PSD を読む。`psd` クレートは壊れた・対応していないファイルでパニックすることがあるので、エラーに変える。
fn with_psd<T>(path: &Path, f: impl FnOnce(psd::Psd) -> Result<T, String>) -> Result<T, String> {
    let shown = path.display();
    let read = |e| format!("立ち絵 {shown} を読めません: {e}");
    if std::fs::metadata(path).map_err(read)?.len() > PSD_MAX_BYTES {
        return Err(format!("立ち絵 {shown} が大きすぎます"));
    }
    let bytes = std::fs::read(path).map_err(read)?;
    // 見出しの 14 バイト目から、高さ・幅（どちらも 4 バイト、大きい桁が先）
    let dim = |at: usize| {
        bytes
            .get(at..at + 4)
            .map_or(0, |b| u32::from_be_bytes(b.try_into().unwrap()) as u64)
    };
    if dim(14) * dim(18) > PSD_MAX_PIXELS {
        return Err(format!("立ち絵 {shown} の絵が大きすぎます"));
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let psd = psd::Psd::from_bytes(&bytes)
            .map_err(|e| format!("立ち絵 {shown} を解釈できません: {e}"))?;
        f(psd)
    }))
    .unwrap_or_else(|_| {
        Err(format!(
            "立ち絵 {shown} を解釈できません（壊れているか、対応していない形式です）"
        ))
    })
}

/// PSD のレイヤーのキー（表情表に書く「グループ/レイヤー」。親グループは 1 段だけ）を、重なり順（奥から）に。
/// 中身のある（大きさが 0 でない）レイヤーだけ。
pub fn layer_keys(path: &Path) -> Result<Vec<String>, String> {
    with_psd(path, |psd| Ok(keys_of(&psd)))
}

fn keys_of(psd: &psd::Psd) -> Vec<String> {
    let groups = psd.groups();
    psd.layers()
        .iter()
        .filter(|l| l.layer_right() > l.layer_left() && l.layer_bottom() > l.layer_top())
        .map(|layer| {
            let name = clean(layer.name());
            match layer.parent_id().and_then(|g| groups.get(&g)) {
                Some(g) => format!("{}/{name}", clean(g.name())),
                None => name,
            }
        })
        .collect()
}

fn clean(name: &str) -> String {
    name.trim_start_matches(['!', '*', '~']).trim().to_string()
}

/// `canvas_height` を PSD のキャンバスの高さに対応させて縮小する（同じ素材集のキャラは同じ倍率になり、背丈の差が残る）。
/// `only` を渡すと、そのキーのレイヤーだけを読む（背景の「用紙」など使わないレイヤーで窓が広がらないように）。
pub fn load(
    path: &Path,
    canvas_height: u32,
    only: Option<&HashSet<String>>,
) -> Result<Sprite, String> {
    with_psd(path, |psd| sprite_of(&psd, path, canvas_height, only))
}

fn sprite_of(
    psd: &psd::Psd,
    path: &Path,
    canvas_height: u32,
    only: Option<&HashSet<String>>,
) -> Result<Sprite, String> {
    let (cw, ch) = (psd.width() as i32, psd.height() as i32);
    let s = canvas_height as f64 / ch as f64;

    let groups = psd.groups();
    let mut boxes = Vec::new();
    for (i, layer) in psd.layers().iter().enumerate() {
        let l = layer.layer_left().max(0);
        let t = layer.layer_top().max(0);
        let r = layer.layer_right().min(cw - 1);
        let b = layer.layer_bottom().min(ch - 1);
        if r < l || b < t {
            continue;
        }
        let name = clean(layer.name());
        let group = layer
            .parent_id()
            .and_then(|g| groups.get(&g))
            .map(|g| clean(g.name()));
        let key = match &group {
            Some(g) => format!("{g}/{name}"),
            None => name,
        };
        // グループ名だけを頼まれたら、その中のレイヤーをまとめて 1 枚にする（下で合成）
        let whole = group.filter(|g| only.is_some_and(|o| o.contains(g)));
        if only.is_some_and(|o| !o.contains(&key)) && whole.is_none() {
            continue;
        }
        boxes.push((i, key, whole, l, t, r, b));
    }
    if boxes.is_empty() {
        return Err(format!("立ち絵 {} にレイヤーがありません", path.display()));
    }

    // すべてのパーツを囲む範囲（縮小後の座標）を窓の大きさにする。
    let tx = |v: i32| (v as f64 * s).floor() as i32;
    let tx_end = |v: i32| ((v + 1) as f64 * s).ceil() as i32;
    let ux0 = boxes.iter().map(|b| tx(b.3)).min().unwrap();
    let uy0 = boxes.iter().map(|b| tx(b.4)).min().unwrap();
    let ux1 = boxes.iter().map(|b| tx_end(b.5)).max().unwrap();
    let uy1 = boxes.iter().map(|b| tx_end(b.6)).max().unwrap();

    let mut parts = HashMap::new();
    let mut wholes: HashMap<String, Vec<Part>> = HashMap::new();
    for (i, key, whole, l, t, r, b) in boxes {
        let rgba = psd.layers()[i].rgba(); // キャンバス全体の大きさの RGBA（乗算前）
        let part = downscale(&rgba, cw as usize, ch as usize, s, (l, t, r, b));
        let part = Part {
            x: part.0 - ux0,
            y: part.1 - uy0,
            w: part.2,
            h: part.3,
            px: part.4,
            order: i,
        };
        match whole {
            Some(g) => wholes.entry(g).or_default().push(part),
            None => {
                parts.insert(key, part);
            }
        }
    }
    for (g, members) in wholes {
        if let Some(p) = merge(members) {
            parts.insert(g, p);
        }
    }
    Ok(Sprite {
        w: (ux1 - ux0) as u32,
        h: (uy1 - uy0) as u32,
        scale: s,
        origin: (ux0, uy0),
        canvas: (cw as u32, ch as u32),
        parts,
    })
}

/// グループのレイヤーを PSD の重なり順に重ねて 1 枚にする（乗算済みアルファの「上に重ねる」）。
fn merge(mut members: Vec<Part>) -> Option<Part> {
    let x0 = members.iter().map(|p| p.x).min()?;
    let y0 = members.iter().map(|p| p.y).min()?;
    let x1 = members.iter().map(|p| p.x + p.w as i32).max()?;
    let y1 = members.iter().map(|p| p.y + p.h as i32).max()?;
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut px = vec![0u32; (w * h) as usize];
    // 下（order が大きい）から描く
    members.sort_by_key(|p| std::cmp::Reverse(p.order));
    for p in &members {
        for py in 0..p.h {
            for qx in 0..p.w {
                let s = p.px[(py * p.w + qx) as usize];
                let sa = s >> 24;
                if sa == 0 {
                    continue;
                }
                let di = ((p.y - y0) as u32 + py) * w + (p.x - x0) as u32 + qx;
                let d = px[di as usize];
                let inv = 255 - sa;
                let ch = |shift: u32| {
                    let sc = (s >> shift) & 0xFF;
                    let dc = (d >> shift) & 0xFF;
                    (sc + (dc * inv + 127) / 255).min(255) << shift
                };
                px[di as usize] = ch(24) | ch(16) | ch(8) | ch(0);
            }
        }
    }
    Some(Part {
        x: x0,
        y: y0,
        w,
        h,
        px,
        order: members.iter().map(|p| p.order).min()?,
    })
}

/// 面積平均で縮小する（乗算済みアルファで平均するので、縁が黒ずまない）。
/// 返り値: (左, 上, 幅, 高さ, 画素)。座標は縮小後のキャンバス座標で、PSD の格子に揃う。
fn downscale(
    rgba: &[u8],
    cw: usize,
    ch: usize,
    s: f64,
    (l, t, r, b): (i32, i32, i32, i32),
) -> (i32, i32, u32, u32, Vec<u32>) {
    let x0 = (l as f64 * s).floor() as i32;
    let y0 = (t as f64 * s).floor() as i32;
    let x1 = ((r + 1) as f64 * s).ceil() as i32;
    let y1 = ((b + 1) as f64 * s).ceil() as i32;
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut out = vec![0u32; (w * h) as usize];
    for ty in 0..h as i32 {
        let sy0 = (((y0 + ty) as f64 / s).floor() as usize).max(t as usize);
        let sy1 = (((y0 + ty + 1) as f64 / s).ceil() as usize)
            .min(b as usize + 1)
            .min(ch);
        for txi in 0..w as i32 {
            let sx0 = (((x0 + txi) as f64 / s).floor() as usize).max(l as usize);
            let sx1 = (((x0 + txi + 1) as f64 / s).ceil() as usize)
                .min(r as usize + 1)
                .min(cw);
            // レイヤーの外は透明として数える＝平均の分母は元の面積（キャンバスの外ははみ出さない）
            let span = |a: i32, lim: usize| {
                let lo = (a as f64 / s).floor() as usize;
                let hi = (((a + 1) as f64 / s).ceil() as usize).min(lim);
                hi.saturating_sub(lo) as u32
            };
            let full_w = span(x0 + txi, cw);
            let full_h = span(y0 + ty, ch);
            let n = (full_w * full_h).max(1);
            let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for sy in sy0..sy1 {
                let row = sy * cw;
                for sx in sx0..sx1 {
                    let p = (row + sx) * 4;
                    let a = rgba[p + 3] as u32;
                    if a == 0 {
                        continue;
                    }
                    sr += rgba[p] as u32 * a;
                    sg += rgba[p + 1] as u32 * a;
                    sb += rgba[p + 2] as u32 * a;
                    sa += a;
                }
            }
            if sa == 0 {
                continue;
            }
            let a = (sa / n).min(255);
            let r = (sr / 255 / n).min(a);
            let g = (sg / 255 / n).min(a);
            let bb = (sb / 255 / n).min(a);
            out[(ty as u32 * w + txi as u32) as usize] = (a << 24) | (r << 16) | (g << 8) | bb;
        }
    }
    (x0, y0, w, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 壊れた PSD で落ちずに、エラーで返る
    #[test]
    fn broken_psd_is_an_error() {
        let p = std::env::temp_dir().join(format!("daa-broken-{}.psd", std::process::id()));
        let mut b = b"8BPS\0\x01\0\0\0\0\0\0\0\x04".to_vec();
        b.extend(8u32.to_be_bytes());
        b.extend(8u32.to_be_bytes());
        b.extend([0, 8, 0, 3]);
        b.extend([0xFF; 40]);
        std::fs::write(&p, &b).unwrap();
        assert!(load(&p, 100, None).is_err());
        assert!(layer_keys(&p).is_err());
        // 大きすぎる絵は、読む前に断る
        b[14..22].copy_from_slice(&[0, 0, 0x75, 0x30, 0, 0, 0x75, 0x30]);
        std::fs::write(&p, &b).unwrap();
        assert!(load(&p, 100, None).err().unwrap().contains("大きすぎます"));
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn downscale_keeps_opaque_and_halves() {
        // 4x4 の真っ赤・不透明 → 半分で 2x2 の真っ赤
        let rgba: Vec<u8> = (0..16).flat_map(|_| [255u8, 0, 0, 255]).collect();
        let (x, y, w, h, px) = downscale(&rgba, 4, 4, 0.5, (0, 0, 3, 3));
        assert_eq!((x, y, w, h), (0, 0, 2, 2));
        assert!(px.iter().all(|&p| p == 0xFFFF_0000));
    }

    #[test]
    fn downscale_premultiplies_half_alpha() {
        // 2x1: 白・不透明 と 透明 → 1x1 で白の半透明（乗算済み 0x80）
        let rgba = vec![255u8, 255, 255, 255, 0, 0, 0, 0];
        let (_, _, w, h, px) = downscale(&rgba, 2, 1, 0.5, (0, 0, 1, 0));
        assert_eq!((w, h), (1, 1));
        let a = px[0] >> 24;
        assert!((126..=128).contains(&a), "alpha {a}");
        assert_eq!((px[0] >> 16) & 0xFF, a);
    }

    #[test]
    fn group_layers_merge_in_psd_order() {
        let part = |x, y, w, h, c: u32, order| Part {
            x,
            y,
            w,
            h,
            px: vec![c; (w * h) as usize],
            order,
        };
        // 上（order 0）の赤が、下（order 5）の青の重なった所を隠す
        let m = merge(vec![
            part(0, 0, 2, 1, 0xFF00_00FF, 5),
            part(1, 0, 2, 1, 0xFFFF_0000, 0),
        ])
        .unwrap();
        assert_eq!((m.x, m.y, m.w, m.h, m.order), (0, 0, 3, 1, 0));
        assert_eq!(m.px, vec![0xFF00_00FF, 0xFFFF_0000, 0xFFFF_0000]);
        assert!(merge(Vec::new()).is_none());
    }
}
