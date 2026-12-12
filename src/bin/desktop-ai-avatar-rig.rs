//! 立ち絵の部品を作る開発用の道具（avatar/rig.rs）。
//!
//! ```text
//! desktop-ai-avatar-rig <パックのフォルダ>
//! desktop-ai-avatar-rig --walk-rig <パックのフォルダ>                     # 歩き用の立ち絵（[walk] と [walk.rig]）の部品を作る
//! desktop-ai-avatar-rig --walk <パックのフォルダ> <書き出す PNG> [高さ] [表情@視線 …]   # 歩くときの 8 コマ（表情を書けばその顔）を並べて確かめる
//! desktop-ai-avatar-rig --layers <PSD>                                   # レイヤーのキー（表情表に書く「グループ/レイヤー」）を一覧にする
//! desktop-ai-avatar-rig --input <PSD> <レイヤー> <書き出す PNG> [x y 一辺]  # AI に渡す絵（そのレイヤーだけを白い地に、正方形の切り抜き）
//! ```
//!
//! パックの `[rig] parts`（名前の頭）のそばに、AI に描かせた元絵を置いておく:
//! - `<parts>.胴.元.png`（jpg も可）: 腕を消して、隠れていた胴を描き足した絵
//! - `<parts>.左腕.png`・`<parts>.右腕.png`（jpg も可）: 画像の左・右の腕だけを残し、隠れていた肩まで描き足した絵
//! - `<parts>.脚.png`（jpg も可、無くてもよい）: `<parts>.脚入力.png` を渡して、両脚だけを太ももの付け根まで描かせた絵
//! - `<parts>.脚なし.png`（jpg も可、無くてもよい）: 同じく脚を消して、レースのすき間などにスカートの裏地を描き足させた絵
//!
//! どれも `[rig] crop` の範囲（体のレイヤーの正方形の切り抜き）を渡して描かせたもの。
//! 作るもの: `<parts>.胴.png`・`<parts>.腕1.png`…（`[[rig.arm]]` の順）・`<parts>.前.png`・確かめ用の `<parts>.確認.png`
//! （脚の絵があれば `<parts>.脚1.png`・`.脚2.png`・確かめ用の `.脚確認.png` も）

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use desktop_ai_avatar::avatar::rig::{self, Crop};
use desktop_ai_avatar::pack;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.as_slice() {
        [flag, dir, out, rest @ ..] if flag == "--walk" => {
            let height = rest.first().and_then(|h| h.parse().ok()).unwrap_or(300);
            walk(
                Path::new(dir),
                Path::new(out),
                height,
                rest.get(1..).unwrap_or(&[]),
            )
        }
        [flag, psd] if flag == "--layers" => desktop_ai_avatar::avatar::layer_keys(Path::new(psd))
            .map(|keys| {
                for k in keys {
                    println!("{k}");
                }
            }),
        [flag, psd, layer, out, rest @ ..] if flag == "--input" => {
            let n: Vec<usize> = rest.iter().filter_map(|s| s.parse().ok()).collect();
            input(Path::new(psd), layer, Path::new(out), &n)
        }
        [flag, psd, layer, out] if flag == "--png" => {
            rig::body_canvas(Path::new(psd), layer).and_then(|c| rig::write_png(Path::new(out), &c))
        }
        [flag, dir] if flag == "--walk-rig" => run(Path::new(dir), true),
        [dir] => run(Path::new(dir), false),
        _ => {
            eprintln!("使い方: desktop-ai-avatar-rig <パックのフォルダ>");
            eprintln!("        desktop-ai-avatar-rig --layers <PSD>（レイヤーのキーを一覧にする）");
            eprintln!(
                "        desktop-ai-avatar-rig --input <PSD> <レイヤー> <書き出す PNG> [x y 一辺]（AI に渡す絵）"
            );
            eprintln!(
                "        desktop-ai-avatar-rig --walk <パックのフォルダ> <書き出す PNG> [高さ] [表情@視線 …]（歩くときの 8 コマ、表情を書けばその顔を並べる）"
            );
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// AI に渡す絵: `layer` のレイヤーだけを白い地に、正方形に切り抜いて書く。切り抜きを省くと、絵が入る正方形（足元に合わせる）。
fn input(psd: &Path, layer: &str, out: &Path, crop: &[usize]) -> Result<(), String> {
    let c = rig::body_canvas(psd, layer)?;
    let (mut l, mut t, mut r, mut b) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..c.h {
        for x in 0..c.w {
            if c.px[y * c.w + x] >> 24 != 0 {
                (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
            }
        }
    }
    if l == usize::MAX {
        return Err(format!("{layer} が空です"));
    }
    println!(
        "{}: {}x{}・{layer} の範囲 x {l}..={r}, y {t}..={b}",
        psd.display(),
        c.w,
        c.h
    );
    let crop = match crop {
        [x, y, size] => Crop {
            x: *x,
            y: *y,
            size: *size,
        },
        _ => {
            let size = (r - l).max(b - t) + 40;
            let x = ((l + r) / 2).saturating_sub(size / 2);
            let y = (b + 20).saturating_sub(size);
            Crop { x, y, size }
        }
    };
    rig::write_input(out, &c, crop)?;
    println!(
        "書きました: {}（切り抜き ({}, {}) {}）",
        out.display(),
        crop.x,
        crop.y,
        crop.size
    );
    Ok(())
}

/// 歩くときの立ち絵を 8 コマ並べて書く（歩き回るモードの窓と同じ描き方）
fn walk(dir: &Path, out: &Path, height: u32, moods: &[String]) -> Result<(), String> {
    let vars = pack::path_vars(None);
    let p = pack::load_pack(dir, &vars)?;
    let (w, h, px) = desktop_ai_avatar::avatar::walk_sheet(&p, height, 8, moods)?;
    rig::write_on_grey(out, &rig::Canvas { w, h, px })?;
    println!("書きました: {}", out.display());
    Ok(())
}

fn run(dir: &Path, walk: bool) -> Result<(), String> {
    let vars = pack::path_vars(None);
    let p = pack::load_pack(dir, &vars)?;
    let (psd, rig_spec, body) = if walk {
        let w = p.walk.as_ref().ok_or("パックに [walk] がありません")?;
        (w.psd.clone(), &w.rig, &w.face.base.body)
    } else {
        (
            p.psd.clone().ok_or("パックに psd がありません")?,
            &p.rig,
            &p.face.base.body,
        )
    };
    let key = match &rig_spec.layer {
        Some(k) => k,
        None => body.first().ok_or("パックの body が空です")?,
    };
    let prefix = rig_spec
        .parts
        .clone()
        .ok_or("パックに [rig] parts がありません")?;
    let [x, y, size] = rig_spec.crop.ok_or("パックに [rig] crop がありません")?;
    let crop = Crop { x, y, size };
    let legs_crop = |orig: &rig::Canvas| match rig_spec.legs_crop {
        Some([x, y, size]) => Crop { x, y, size },
        None => rig::legs_crop(orig, crop),
    };
    if rig_spec.arm.is_empty() {
        return Err("パックに [[rig.arm]] がありません".into());
    }
    let orig = rig::body_canvas(&psd, key)?;
    println!(
        "{}: {}x{}・切り抜き ({x}, {y}) {size}",
        psd.display(),
        orig.w,
        orig.h
    );
    // AI に渡す絵（無ければ書く。AI の元絵がまだ無いときは、ここで止まる）
    let input = PathBuf::from(format!("{prefix}.入力.png"));
    if !input.exists() {
        rig::write_input(&input, &orig, crop)?;
        println!("AI に渡す絵を書きました: {}", input.display());
    }
    // 脚用（腰から足先まで。腕と同じ大きさ・同じ横位置で、足元に合わせる）
    let legs_input = PathBuf::from(format!("{prefix}.脚入力.png"));
    if !legs_input.exists() && rig_spec.legs_crop.is_none() {
        let lc = legs_crop(&orig);
        rig::write_input(&legs_input, &orig, lc)?;
        println!(
            "脚用に AI に渡す絵を書きました: {}（切り抜き ({}, {}) {}）",
            legs_input.display(),
            lc.x,
            lc.y,
            lc.size
        );
    }
    let body_ai = rig::read_rgb(&source(&prefix, "胴.元")?)?;
    // 腕の元絵は「画像の左・右」。rig.arm の順（肩の x の小さい順とは限らない）に並べ直す
    let mut order: Vec<usize> = (0..rig_spec.arm.len()).collect();
    order.sort_by(|&a, &b| rig_spec.arm[a].pivot[0].total_cmp(&rig_spec.arm[b].pivot[0]));
    let names = ["左腕", "右腕"];
    let mut arms_ai = Vec::new();
    for k in 0..rig_spec.arm.len() {
        let rank = order.iter().position(|&o| o == k).unwrap();
        let name = names.get(rank).ok_or("腕は 2 本まで")?;
        arms_ai.push(rig::read_rgb(&source(&prefix, name)?)?);
    }
    let polys: Vec<Vec<(f64, f64)>> = rig_spec
        .arm
        .iter()
        .map(|a| a.shape.iter().map(|q| (q[0], q[1])).collect())
        .collect();
    let above: Vec<Option<f64>> = rig_spec.arm.iter().map(|a| a.hidden_above).collect();
    let pivots: Vec<(f64, f64)> = rig_spec
        .arm
        .iter()
        .map(|a| (a.pivot[0], a.pivot[1]))
        .collect();
    let whole: Vec<bool> = rig_spec.arm.iter().map(|a| a.whole_ai).collect();
    let mut built = rig::build(
        &orig, crop, &polys, &above, &pivots, &whole, &body_ai, &arms_ai,
    );
    for n in &built.notes {
        println!("{n}");
    }
    let out = |s: &str| PathBuf::from(format!("{prefix}.{s}.png"));
    // 脚（AI の脚の絵があれば）。脚なしの絵もあれば、裾より上に残る元の脚を胴から消す（胴を書く前に）
    let legs = match source(&prefix, "脚") {
        Ok(src) => {
            let ai = rig::read_rgb(&src)?;
            let lc = legs_crop(&orig);
            let mut lb = rig::build_legs(&orig, lc, &ai)?;
            for n in &lb.notes {
                println!("{n}");
            }
            match source(&prefix, "脚なし") {
                Ok(src) => {
                    let nashi = rig::read_rgb(&src)?;
                    let mut rest = std::mem::replace(
                        &mut lb.rest,
                        rig::Canvas {
                            w: 0,
                            h: 0,
                            px: Vec::new(),
                        },
                    );
                    let note =
                        rig::patch_hem(&orig, lc, &nashi, &lb, &mut [&mut built.body, &mut rest]);
                    lb.rest = rest;
                    println!("{note}");
                }
                Err(e) => println!("裾より上の元の脚はそのまま（{e}）"),
            }
            Some((lb, lc))
        }
        Err(e) => {
            println!("脚の部品は作りません（{e}）");
            None
        }
    };
    rig::write_png(&out("胴"), &built.body)?;
    for (k, a) in built.arms.iter().enumerate() {
        rig::write_png(&out(&format!("腕{}", k + 1)), a)?;
    }
    rig::write_png(&out("前"), &built.front)?;
    // 確認: 元の絵 | 重ねた絵 | 胴だけ | 腕だけ | 前だけ
    let mut all = vec![&built.body];
    all.extend(built.arms.iter());
    all.push(&built.front);
    let panels = vec![
        vec![&orig],
        all,
        vec![&built.body],
        built.arms.iter().collect(),
        vec![&built.front],
    ];
    rig::write_preview(&out("確認"), &panels, crop)?;
    println!("書きました: {prefix}.{{胴,腕1..,前,確認}}.png");
    if let Some((lb, lc)) = legs {
        rig::write_png(&out("脚1"), &lb.legs[0])?;
        rig::write_png(&out("脚2"), &lb.legs[1])?;
        // 確認: 元の絵 | 重ねた絵 | 脚だけ | 脚を消した体
        let panels = vec![
            vec![&orig],
            vec![&lb.legs[0], &lb.legs[1], &lb.rest],
            vec![&lb.legs[0], &lb.legs[1]],
            vec![&lb.rest],
        ];
        rig::write_preview(&out("脚確認"), &panels, lc)?;
        println!("書きました: {prefix}.{{脚1,脚2,脚確認}}.png");
    }
    Ok(())
}

/// `<prefix>.<name>.png`（無ければ .jpg / .jpeg を PNG に直して一時フォルダへ）
fn source(prefix: &str, name: &str) -> Result<PathBuf, String> {
    let png = PathBuf::from(format!("{prefix}.{name}.png"));
    if png.exists() {
        return Ok(png);
    }
    for ext in ["jpg", "jpeg"] {
        let jpg = PathBuf::from(format!("{prefix}.{name}.{ext}"));
        if jpg.exists() {
            let tmp = std::env::temp_dir().join(format!("desktop-ai-avatar-rig-{}.png", name));
            to_png(&jpg, &tmp)?;
            return Ok(tmp);
        }
    }
    Err(format!("{prefix}.{name}.png（または .jpg）がありません"))
}

/// JPEG → PNG（Windows の System.Drawing。JPEG を読む crate を増やさないため）
fn to_png(from: &Path, to: &Path) -> Result<(), String> {
    let q = |p: &Path| p.display().to_string().replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName System.Drawing; $b=[System.Drawing.Image]::FromFile('{}'); $b.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png); $b.Dispose()",
        q(from),
        q(to)
    );
    let st = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .map_err(|e| format!("powershell を起動できません: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{} を PNG に直せません", from.display()))
    }
}
