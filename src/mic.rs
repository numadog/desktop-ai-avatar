//! マイクの録音（Windows の waveIn。追加のクレートなし）。
//!
//! 16kHz・モノラル・16bit（whisper.cpp がそのまま使える形）で録り、
//! 話し始めたあと一定時間黙ったら自動で止める。`stop` が立っても止める（もう一度ボタンを押したとき）。
//! 録音はボタンを押したときだけ（常時の聞き耳はしない）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const RATE: u32 = 16_000;

#[derive(Clone, Debug)]
pub struct RecOptions {
    /// 話し終わったとみなす無音の長さ
    pub silence: Duration,
    /// 録音の上限
    pub max: Duration,
    /// 話し始めを待つ上限（何も話さなければやめる）
    pub wait_start: Duration,
    /// 使うマイクの名前（一部でよい。例「NVIDIA Broadcast」）。None なら Windows の既定のマイク
    pub device: Option<String>,
}

/// 録音の結果。
pub enum Recorded {
    /// 話した部分を含む音声（前後の無音も少し含む）
    Speech(Vec<i16>),
    /// 話し始めなかった
    Nothing,
}

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    #[repr(C, packed)]
    pub struct WaveFormatEx {
        pub format_tag: u16,
        pub channels: u16,
        pub samples_per_sec: u32,
        pub avg_bytes_per_sec: u32,
        pub block_align: u16,
        pub bits_per_sample: u16,
        pub cb_size: u16,
    }

    #[repr(C)]
    pub struct WaveHdr {
        pub data: *mut u8,
        pub buffer_length: u32,
        pub bytes_recorded: u32,
        pub user: usize,
        pub flags: u32,
        pub loops: u32,
        pub next: *mut WaveHdr,
        pub reserved: usize,
    }

    pub const WAVE_MAPPER: u32 = u32::MAX;
    pub const WAVE_FORMAT_PCM: u16 = 1;
    pub const CALLBACK_NULL: u32 = 0;
    pub const WHDR_DONE: u32 = 1;

    #[repr(C)]
    pub struct WaveInCapsW {
        pub mid: u16,
        pub pid: u16,
        pub driver_version: u32,
        pub pname: [u16; 32],
        pub formats: u32,
        pub channels: u16,
        pub reserved: u16,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        pub fn waveInGetNumDevs() -> u32;
        pub fn waveInGetDevCapsW(id: usize, caps: *mut WaveInCapsW, size: u32) -> u32;
        pub fn waveInOpen(
            phwi: *mut *mut c_void,
            device: u32,
            fmt: *const WaveFormatEx,
            callback: usize,
            instance: usize,
            flags: u32,
        ) -> u32;
        pub fn waveInPrepareHeader(h: *mut c_void, hdr: *mut WaveHdr, size: u32) -> u32;
        pub fn waveInUnprepareHeader(h: *mut c_void, hdr: *mut WaveHdr, size: u32) -> u32;
        pub fn waveInAddBuffer(h: *mut c_void, hdr: *mut WaveHdr, size: u32) -> u32;
        pub fn waveInStart(h: *mut c_void) -> u32;
        pub fn waveInReset(h: *mut c_void) -> u32;
        pub fn waveInClose(h: *mut c_void) -> u32;
    }
}

/// つながっているマイクの名前（waveIn の番号順）。名前は Windows の都合で 31 文字までに切られる。
#[cfg(windows)]
pub fn list_devices() -> Vec<String> {
    use ffi::*;
    // SAFETY: 数を聞いて、それぞれの情報を固定長の構造体に受け取るだけ。
    unsafe {
        let n = waveInGetNumDevs();
        (0..n as usize)
            .map(|i| {
                let mut caps: WaveInCapsW = std::mem::zeroed();
                let r = waveInGetDevCapsW(i, &mut caps, std::mem::size_of::<WaveInCapsW>() as u32);
                if r != 0 {
                    return format!("（マイク {i}）");
                }
                let end = caps.pname.iter().position(|&c| c == 0).unwrap_or(32);
                String::from_utf16_lossy(&caps.pname[..end])
            })
            .collect()
    }
}

#[cfg(not(windows))]
pub fn list_devices() -> Vec<String> {
    Vec::new()
}

/// 名前から waveIn の番号を探す（完全一致を優先、なければ一部一致）。見つからなければ None。
pub fn find_device(devices: &[String], name: &str) -> Option<usize> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    devices
        .iter()
        .position(|d| d == name)
        .or_else(|| devices.iter().position(|d| d.contains(name)))
}

/// 100ms ごとの音量（RMS、0〜1）から「話している」を判定する。
///
/// まわりの雑音の大きさ（floor）を追いかけ、その 1.8 倍＋少し（最低 0.012）を話し声とみなす。
/// - 開いた直後のマイクは数百 ms 0 を返すことがある（実機）ので、ぴったり 0 の間は数えない
/// - 最初の 500ms の平均を floor の初めの値にし、以後は静かなら素早く下げ、うるさければゆっくり上げる
///   （ノート PC のマイクには何もしなくても 0.10〜0.12 の雑音が続く。実測 2026-12-06）
pub struct Vad {
    floor: f32,
    seen: usize,
    pub threshold: f32,
    pub speaking_ms: u64,
    pub quiet_ms: u64,
}

const LEARN_CHUNKS: usize = 5;

impl Vad {
    pub fn new() -> Self {
        Vad {
            floor: 0.0,
            seen: 0,
            threshold: f32::INFINITY, // 雑音を覚えるまでは「話している」にしない
            speaking_ms: 0,
            quiet_ms: 0,
        }
    }

    fn update_threshold(&mut self) {
        self.threshold = (self.floor * 1.8 + 0.008).max(0.012);
    }

    /// `ms` ミリ秒分のかたまりの音量を入れる。
    pub fn push(&mut self, rms: f32, ms: u64) {
        if self.seen == 0 && rms < 0.002 {
            return; // マイクの立ち上がり（ほぼ 0 が続く）
        }
        if self.seen < LEARN_CHUNKS {
            self.floor = (self.floor * self.seen as f32 + rms) / (self.seen + 1) as f32;
            self.seen += 1;
            if self.seen == LEARN_CHUNKS {
                self.update_threshold();
            }
            return;
        }
        if rms >= self.threshold {
            self.speaking_ms += ms;
            self.quiet_ms = 0;
            // ずっと続く大きな雑音に閉じ込められないよう、話し声の間もごくゆっくり追いかける
            self.floor = self.floor * 0.98 + rms * 0.02;
            self.update_threshold();
        } else {
            self.quiet_ms += ms;
            // 話していない間だけ floor を追いかける
            self.floor = if rms < self.floor {
                self.floor * 0.7 + rms * 0.3
            } else {
                self.floor * 0.95 + rms * 0.05
            };
            self.update_threshold();
        }
    }

    /// 話し始めた（200ms 以上の声があった）
    pub fn started(&self) -> bool {
        self.speaking_ms >= 200
    }
}

impl Default for Vad {
    fn default() -> Self {
        Self::new()
    }
}

pub fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let s: f64 = samples
        .iter()
        .map(|&v| {
            let f = v as f64 / 32768.0;
            f * f
        })
        .sum();
    (s / samples.len() as f64).sqrt() as f32
}

/// 録音する。`level` には 100ms ごとの音量（0〜1）を渡す（入力欄の表示用）。
#[cfg(windows)]
pub fn record(
    opts: &RecOptions,
    stop: &Arc<AtomicBool>,
    level: &mut dyn FnMut(f32),
) -> Result<Recorded, String> {
    use ffi::*;
    const CHUNK_MS: u64 = 100;
    const NBUF: usize = 4;
    let chunk = (RATE as u64 * CHUNK_MS / 1000) as usize;
    let fmt = WaveFormatEx {
        format_tag: WAVE_FORMAT_PCM,
        channels: 1,
        samples_per_sec: RATE,
        avg_bytes_per_sec: RATE * 2,
        block_align: 2,
        bits_per_sample: 16,
        cb_size: 0,
    };
    let hdr_size = std::mem::size_of::<WaveHdr>() as u32;
    let mut h: *mut std::ffi::c_void = std::ptr::null_mut();
    // バッファとヘッダーは録音が終わるまで動かさない（Box で固定）
    let mut bufs: Vec<Box<[i16]>> = (0..NBUF)
        .map(|_| vec![0i16; chunk].into_boxed_slice())
        .collect();
    let mut hdrs: Vec<Box<WaveHdr>> = bufs
        .iter_mut()
        .map(|b| {
            Box::new(WaveHdr {
                data: b.as_mut_ptr() as *mut u8,
                buffer_length: (chunk * 2) as u32,
                bytes_recorded: 0,
                user: 0,
                flags: 0,
                loops: 0,
                next: std::ptr::null_mut(),
                reserved: 0,
            })
        })
        .collect();

    // 使うマイク: 名前の指定があれば探す。見つからなければ（抜かれた等）エラーにして気づけるようにする。
    let device_id = match opts.device.as_deref().filter(|d| !d.trim().is_empty()) {
        None => WAVE_MAPPER,
        Some(name) => {
            let devices = list_devices();
            match find_device(&devices, name) {
                Some(i) => i as u32,
                None => {
                    return Err(format!(
                        "マイク「{name}」が見つかりません（つながっているマイク: {}）。タスクトレイのメニューの「マイク」で選び直してください",
                        devices.join("、")
                    ));
                }
            }
        }
    };
    // SAFETY: waveIn の約束どおり、準備したヘッダーとバッファは waveInReset → Unprepare → Close まで生きている。
    unsafe {
        let r = waveInOpen(&mut h, device_id, &fmt, 0, 0, CALLBACK_NULL);
        if r != 0 {
            return Err(format!(
                "マイクを開けませんでした（エラー {r}）。マイクがつながっているか、Windows の設定でマイクの使用が許可されているか確かめてください"
            ));
        }
        for hd in hdrs.iter_mut() {
            waveInPrepareHeader(h, hd.as_mut(), hdr_size);
            waveInAddBuffer(h, hd.as_mut(), hdr_size);
        }
        waveInStart(h);
    }

    let mut out: Vec<i16> = Vec::new();
    let mut vad = Vad::new();
    let started = Instant::now();
    let mut next = 0usize; // 順番に返ってくるので、次に待つバッファ
    let mut result = Ok(Recorded::Nothing);
    loop {
        let hd = &mut hdrs[next];
        // SAFETY: flags はドライバーが書き換えるので volatile で読む。
        let flags = unsafe { std::ptr::read_volatile(&hd.flags) };
        if flags & WHDR_DONE != 0 {
            let n = (hd.bytes_recorded / 2) as usize;
            let samples = &bufs[next][..n];
            out.extend_from_slice(samples);
            let v = rms(samples);
            level(v);
            vad.push(v, CHUNK_MS);
            // SAFETY: 返ってきたバッファを録音の列に戻す。
            unsafe {
                hd.flags &= !WHDR_DONE;
                hd.bytes_recorded = 0;
                waveInAddBuffer(h, hd.as_mut(), hdr_size);
            }
            next = (next + 1) % NBUF;

            let elapsed = started.elapsed();
            if vad.started() && Duration::from_millis(vad.quiet_ms) >= opts.silence {
                result = Ok(Recorded::Speech(trim_tail(out, vad.quiet_ms)));
                break;
            }
            if !vad.started() && elapsed >= opts.wait_start {
                break; // 話し始めなかった
            }
            if elapsed >= opts.max {
                result = Ok(if vad.started() {
                    Recorded::Speech(out)
                } else {
                    Recorded::Nothing
                });
                break;
            }
            continue;
        }
        if stop.load(Ordering::SeqCst) {
            result = Ok(if vad.started() {
                Recorded::Speech(out)
            } else {
                Recorded::Nothing
            });
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // SAFETY: 止めて、すべてのヘッダーを返してもらってから片付ける。
    unsafe {
        waveInReset(h);
        for hd in hdrs.iter_mut() {
            waveInUnprepareHeader(h, hd.as_mut(), hdr_size);
        }
        waveInClose(h);
    }
    drop(bufs);
    result
}

#[cfg(not(windows))]
pub fn record(
    _opts: &RecOptions,
    _stop: &Arc<AtomicBool>,
    _level: &mut dyn FnMut(f32),
) -> Result<Recorded, String> {
    Err("録音は Windows だけです".into())
}

/// 末尾の無音を、300ms だけ残して切る（文字起こしを速くし、無音での空耳を減らす）。
fn trim_tail(mut v: Vec<i16>, quiet_ms: u64) -> Vec<i16> {
    let cut_ms = quiet_ms.saturating_sub(300);
    let cut = (RATE as u64 * cut_ms / 1000) as usize;
    let keep = v.len().saturating_sub(cut);
    v.truncate(keep);
    v
}

/// 16kHz・モノラル・16bit の WAV にする。
pub fn to_wav(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vad_starts_on_voice_and_counts_silence() {
        let mut v = Vad::new();
        for _ in 0..LEARN_CHUNKS {
            v.push(0.002, 100); // 雑音
        }
        assert!((v.threshold - 0.012).abs() < 1e-6);
        v.push(0.1, 100);
        assert!(!v.started());
        v.push(0.1, 100);
        assert!(v.started());
        v.push(0.001, 100);
        v.push(0.001, 100);
        assert_eq!(v.quiet_ms, 200);
        v.push(0.2, 100);
        assert_eq!(v.quiet_ms, 0);
    }

    /// 実機のマイクのように、立ち上がりの 0 のあと 0.11 前後の雑音がずっと続く → 話していない扱い
    #[test]
    fn steady_hiss_is_not_speech() {
        let mut v = Vad::new();
        for x in [0.0, 0.0004, 0.0003, 0.0001] {
            v.push(x, 100); // 立ち上がり（表示すると 0.000 だが、ぴったり 0 ではない）
        }
        for i in 0..300 {
            v.push(0.10 + (i % 3) as f32 * 0.01, 100);
        }
        assert!(!v.started(), "threshold {}", v.threshold);
        // 雑音の上で話す（2 倍以上）と話し声
        v.push(0.35, 100);
        v.push(0.40, 100);
        assert!(v.started());
    }

    #[test]
    fn tail_is_trimmed_but_keeps_300ms() {
        let v = vec![1i16; 16_000 * 2]; // 2 秒
        let t = trim_tail(v, 1200); // 末尾 1.2 秒が無音 → 0.9 秒切る
        assert_eq!(t.len(), 16_000 * 2 - 14_400);
    }

    #[test]
    fn device_is_found_by_exact_or_partial_name() {
        let d = vec![
            "マイク配列 (Realtek(R) Audio)".to_string(),
            "マイク (NVIDIA Broadcast)".to_string(),
        ];
        assert_eq!(find_device(&d, "マイク (NVIDIA Broadcast)"), Some(1));
        assert_eq!(find_device(&d, "NVIDIA Broadcast"), Some(1));
        assert_eq!(find_device(&d, "Realtek"), Some(0));
        assert_eq!(find_device(&d, "USB"), None);
        assert_eq!(find_device(&d, "  "), None);
    }

    #[test]
    fn wav_header_is_16k_mono() {
        let w = to_wav(&[0, 1, -1]);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([w[24], w[25], w[26], w[27]]), 16_000);
        assert_eq!(w.len(), 44 + 6);
    }
}
