//! 鳴っている音に合わせて体を揺らす（歩き回るモード）。
//!
//! 既定の出力の音量のピーク（`IAudioMeterInformation`。音そのものは読まない）を tick ごとに見て、
//! 音の立ち上がりの間隔から拍の長さを推定する（自己相関。60〜180 BPM）。音は外へ送らない・残さない。
//! 拍の推定（`Beat`）は Win32 に触らないので試験できる。

use std::collections::VecDeque;
use std::time::Instant;

/// 推定に使う刻み（1 秒に何回）と、見る長さ（刻みの数。6 秒）
const HZ: f64 = 30.0;
const SPAN: usize = 180;
/// 推定するのは 3 秒分たまってから、0.5 秒ごと
const MIN_SPAN: usize = 90;
const EVERY: u64 = 15;
/// 拍の長さの範囲（刻みの数）: 0.33 秒（180 BPM）〜 1 秒（60 BPM）。よくある 0.5 秒（120 BPM）を少しひいきして、倍・半分の取り違えを減らす
const LAG_MIN: usize = 10;
const LAG_MAX: usize = 30;
const LAG_LIKELY: f64 = 15.0;
/// これより静かなら鳴っていない（ピークは 0〜1）
pub const QUIET: f32 = 0.015;
/// 拍がはっきりしている度合い（自己相関）がこれ以上なら、拍に乗る
const CONFIDENT: f64 = 0.3;

/// 今の揺れ。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Groove {
    /// 拍の数（続けて増える。整数のところが拍）
    pub beats: f64,
    /// 乗り具合（0〜1。鳴り始め・鳴り終わりはゆっくり変わる）
    pub strength: f64,
    /// 拍の長さ（秒）
    pub period: f64,
}

/// 音量のピークから拍を推定する。
pub struct Beat {
    start: Option<Instant>,
    /// 埋めた刻みの数
    bins: u64,
    env: f32,
    onsets: VecDeque<f32>,
    levels: VecDeque<f32>,
    period: Option<f64>,
    /// 続けて拍がはっきりした回数
    streak: u32,
    beats: f64,
    strength: f64,
}

impl Default for Beat {
    fn default() -> Self {
        Self::new()
    }
}

impl Beat {
    pub const fn new() -> Self {
        Beat {
            start: None,
            bins: 0,
            env: 0.0,
            onsets: VecDeque::new(),
            levels: VecDeque::new(),
            period: None,
            streak: 0,
            beats: 0.0,
            strength: 0.0,
        }
    }

    /// 聞くのをやめた（自分が話している・設定で切った）。少しずつではなく、すぐ止める。
    pub fn reset(&mut self) {
        *self = Beat::new();
    }

    /// `now` のピーク（0〜1）を入れる。拍に乗っていれば揺れを返す。
    pub fn feed(&mut self, peak: f32, now: Instant) -> Option<Groove> {
        let start = *self.start.get_or_insert(now);
        let target = ((now - start).as_secs_f64() * HZ).floor() as u64;
        let new_bins = target.saturating_sub(self.bins);
        let peak = peak.clamp(0.0, 1.0);
        for _ in 0..new_bins.min(SPAN as u64) {
            // ピークを少しずつ下げながら保つ（音の立ち上がりだけを取り出す）
            let env = peak.max(self.env * 0.8);
            let onset = (env - self.env).max(0.0);
            self.env = env;
            self.onsets.push_back(onset);
            self.levels.push_back(peak);
            if self.onsets.len() > SPAN {
                self.onsets.pop_front();
                self.levels.pop_front();
            }
        }
        let before = self.bins;
        self.bins = target;
        let dt = new_bins as f64 / HZ;
        if new_bins > 0 && self.onsets.len() >= MIN_SPAN && before / EVERY != target / EVERY {
            match self.estimate() {
                Some(p) => {
                    self.streak += 1;
                    if self.streak >= 2 || self.period.is_some() {
                        self.period = Some(p);
                    }
                }
                None => {
                    self.streak = 0;
                    self.period = None;
                }
            }
        }
        // 拍を進め、はっきりした立ち上がりがあれば拍の位置へ寄せる
        if let Some(p) = self.period {
            self.beats += dt / p;
            if new_bins > 0 {
                let mean = self.onsets.iter().sum::<f32>() / self.onsets.len() as f32;
                let last = *self.onsets.back().unwrap_or(&0.0);
                if last > 0.02 && last > mean * 2.5 {
                    let err = self.beats.round() - self.beats;
                    self.beats += err * 0.3;
                }
            }
        }
        let target = if self.period.is_some() { 1.0 } else { 0.0 };
        self.strength += (target - self.strength) * (dt * 1.5).min(1.0);
        let period = self.period.or((self.strength > 0.0).then_some(0.5))?;
        (self.strength > 0.05).then_some(Groove {
            beats: self.beats,
            strength: self.strength,
            period,
        })
    }

    /// 拍の長さ（秒）。鳴っていない・拍がはっきりしないなら None。
    fn estimate(&self) -> Option<f64> {
        let n = self.levels.len();
        let recent = &self.levels.iter().copied().collect::<Vec<_>>()[n.saturating_sub(MIN_SPAN)..];
        let level = recent.iter().sum::<f32>() / recent.len() as f32;
        if level < QUIET {
            return None;
        }
        let o: Vec<f64> = self.onsets.iter().map(|&v| v as f64).collect();
        let mean = o.iter().sum::<f64>() / o.len() as f64;
        let c: Vec<f64> = o.iter().map(|v| v - mean).collect();
        let ac0: f64 = c.iter().map(|v| v * v).sum();
        if ac0 < 1e-6 {
            return None;
        }
        let mut best: Option<(f64, f64, usize)> = None;
        for lag in LAG_MIN..=LAG_MAX {
            let ac = c[lag..].iter().zip(&c).map(|(a, b)| a * b).sum::<f64>() / ac0;
            let w = (-0.5 * ((lag as f64 / LAG_LIKELY).log2() / 1.2).powi(2)).exp();
            let score = ac * w;
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, ac, lag));
            }
        }
        let (_, ac, lag) = best?;
        // 隣の刻みとの間をなめらかにして、拍の長さを刻みより細かく
        let at = |l: usize| c[l..].iter().zip(&c).map(|(a, b)| a * b).sum::<f64>() / ac0;
        let (a, b) = (at(lag - 1), at((lag + 1).min(c.len() - 1)));
        let denom = a - 2.0 * ac + b;
        let shift = if denom.abs() > 1e-9 {
            (0.5 * (a - b) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        (ac >= CONFIDENT).then_some((lag as f64 + shift) / HZ)
    }
}

/// 既定の出力（スピーカー・ヘッドホン）の音量のピークを読む。出力が替わっても追いかけるように、ときどき取り直す。
pub struct Meter {
    meter: Option<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation>,
    next_try: Option<Instant>,
    com: bool,
}

/// 出力を取り直す間隔（ヘッドホンをつないだなどで既定が替わる）
const REOPEN: std::time::Duration = std::time::Duration::from_secs(15);

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

impl Meter {
    pub const fn new() -> Self {
        Meter {
            meter: None,
            next_try: None,
            com: false,
        }
    }

    /// 今のピーク（0〜1）。読めなければ None（しばらくしてまた試す）。
    pub fn peak(&mut self, now: Instant) -> Option<f32> {
        if self.next_try.is_none_or(|t| now >= t) {
            self.next_try = Some(now + REOPEN);
            self.meter = self.open();
        }
        // SAFETY: COM のオブジェクトの値を読むだけ。
        match self.meter.as_ref().map(|m| unsafe { m.GetPeakValue() }) {
            Some(Ok(v)) => Some(v),
            Some(Err(_)) => {
                self.meter = None;
                None
            }
            None => None,
        }
    }

    fn open(&mut self) -> Option<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation> {
        use windows::Win32::Media::Audio::{
            IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
        };
        use windows::Win32::System::Com::{
            CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        };
        // SAFETY: このスレッド（立ち絵の窓のスレッド）で COM を使えるようにし、既定の出力の音量計を取り出す。
        unsafe {
            if !self.com {
                // すでに初期化されていても（S_FALSE・別の方式）そのまま使える
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                self.com = true;
            }
            let e: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev = e.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            dev.Activate(CLSCTX_ALL, None).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// `bpm` の太鼓（拍で強く鳴って、すぐ小さくなる）＋小さな雑音を、33ms ごとに `secs` 秒入れる。
    fn drum(b: &mut Beat, start: Instant, bpm: f64, secs: f64) -> (Instant, Option<Groove>) {
        let period = 60.0 / bpm;
        let mut t = start;
        let mut g = None;
        let mut rng = 7u64;
        for i in 0..(secs / 0.033) as usize {
            t = start + Duration::from_millis(i as u64 * 33);
            let s = (t - start).as_secs_f64();
            let since = s % period;
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let noise = (rng % 100) as f32 / 100.0 * 0.05;
            let v = 0.6 * (-since / 0.08).exp() as f32 + 0.1 + noise;
            g = b.feed(v, t);
        }
        (t, g)
    }

    #[test]
    fn finds_the_beat_of_a_drum() {
        for bpm in [90.0, 120.0, 140.0] {
            let mut b = Beat::new();
            let (_, g) = drum(&mut b, Instant::now(), bpm, 10.0);
            let g = g.unwrap_or_else(|| panic!("{bpm} BPM で拍に乗る"));
            let want = 60.0 / bpm;
            assert!(
                (g.period - want).abs() < 0.04,
                "{bpm} BPM: 拍の長さ {} 秒（{want} 秒のはず）",
                g.period
            );
            assert!(g.strength > 0.8);
        }
    }

    #[test]
    fn stays_still_in_silence_steady_noise_and_random_noise() {
        let now = Instant::now();
        let mut b = Beat::new();
        let mut last = None;
        for i in 0..300 {
            last = b.feed(0.0, now + Duration::from_millis(i * 33));
        }
        assert!(last.is_none(), "無音");
        let mut b = Beat::new();
        for i in 0..300 {
            last = b.feed(0.4, now + Duration::from_millis(i * 33));
        }
        assert!(last.is_none(), "ずっと同じ大きさ（換気扇のような音）");
        let mut b = Beat::new();
        let mut rng = 3u64;
        let mut on = 0;
        for i in 0..600 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let v = (rng % 1000) as f32 / 1000.0 * 0.5;
            if b.feed(v, now + Duration::from_millis(i * 33)).is_some() {
                on += 1;
            }
        }
        assert!(on < 60, "でたらめな音ではほとんど乗らない: {on}/600");
    }

    #[test]
    fn eases_out_when_the_music_stops_and_reset_stops_at_once() {
        let now = Instant::now();
        let mut b = Beat::new();
        let (t, g) = drum(&mut b, now, 120.0, 8.0);
        assert!(g.is_some());
        let mut g = None;
        let mut first_none = None;
        for i in 1..300 {
            let tt = t + Duration::from_millis(i * 33);
            g = b.feed(0.0, tt);
            if g.is_none() && first_none.is_none() {
                first_none = Some(i as f64 * 0.033);
            }
        }
        assert!(g.is_none(), "止んだら揺れも止まる");
        let after = first_none.unwrap();
        assert!(after > 1.0 && after < 6.0, "少しずつ止まる: {after} 秒");
        let (_, g) = drum(&mut b, t + Duration::from_secs(20), 120.0, 8.0);
        assert!(g.is_some());
        b.reset();
        assert!(b.feed(0.5, t + Duration::from_secs(40)).is_none());
    }
}
