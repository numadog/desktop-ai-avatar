//! PC のおおよその位置（雑談の天気の話題用。protocol.rs の `location`）。
//!
//! - Windows の位置情報は、ユーザーがトレイで「天気のために位置情報を使う」を入れたときだけ使う（既定はオフ。Microsoft の位置情報サービスを使うため）。
//!   読み方は WinRT の `Windows.Devices.Geolocation.Geolocator`（`windows` crate）
//! - オフ（または取れない）ときは、設定の `[location] region`（都道府県名）を県庁の座標にして送る。`lat`・`lon` の直書きも使える
//! - 送るのは小数 1 桁（約 10 km）に丸めた座標だけ。ログにも座標は書かない
//! - サーバーは座標をその場で気象庁の予報区に置き換え、保存もログもしない（サーバー側の決まり）

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// 設定（`[location]`）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocationConfig {
    /// Windows の位置情報を使う（トレイで切り替えたら、そちらが優先して state.json に残る）
    pub windows: bool,
    /// 位置情報を使わないときの地域（都道府県名。例 "大阪府"・"大阪"・"北海道"）
    pub region: Option<String>,
    /// 地域の代わりに座標を直に書く（両方そろったときだけ）
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// 送る座標（小数 1 桁に丸めたもの）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
}

impl Location {
    /// 小数 1 桁（約 10 km）に丸める。範囲の外なら None。
    pub fn rounded(lat: f64, lon: f64) -> Option<Location> {
        if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90.0 || lon.abs() > 180.0 {
            return None;
        }
        let r = |x: f64| (x * 10.0).round() / 10.0;
        Some(Location {
            lat: r(lat),
            lon: r(lon),
        })
    }
}

static CURRENT: Mutex<Option<Location>> = Mutex::new(None);

/// いま送る位置（無ければ送らない）。
pub fn current() -> Option<Location> {
    *CURRENT.lock().unwrap()
}

/// 位置を差し替える。変わったら true。
pub fn set(loc: Option<Location>) -> bool {
    let mut c = CURRENT.lock().unwrap();
    let changed = *c != loc;
    *c = loc;
    changed
}

/// 都道府県の県庁のおおよその座標。
const PREFECTURES: &[(&str, f64, f64)] = &[
    ("北海道", 43.06, 141.35),
    ("青森", 40.82, 140.74),
    ("岩手", 39.70, 141.15),
    ("宮城", 38.27, 140.87),
    ("秋田", 39.72, 140.10),
    ("山形", 38.24, 140.36),
    ("福島", 37.75, 140.47),
    ("茨城", 36.34, 140.45),
    ("栃木", 36.57, 139.88),
    ("群馬", 36.39, 139.06),
    ("埼玉", 35.86, 139.65),
    ("千葉", 35.61, 140.12),
    ("東京", 35.69, 139.69),
    ("神奈川", 35.45, 139.64),
    ("新潟", 37.90, 139.02),
    ("富山", 36.70, 137.21),
    ("石川", 36.59, 136.63),
    ("福井", 36.07, 136.22),
    ("山梨", 35.66, 138.57),
    ("長野", 36.65, 138.18),
    ("岐阜", 35.39, 136.72),
    ("静岡", 34.98, 138.38),
    ("愛知", 35.18, 136.91),
    ("三重", 34.73, 136.51),
    ("滋賀", 35.00, 135.87),
    ("京都", 35.02, 135.76),
    ("大阪", 34.69, 135.52),
    ("兵庫", 34.69, 135.18),
    ("奈良", 34.69, 135.83),
    ("和歌山", 34.23, 135.17),
    ("鳥取", 35.50, 134.24),
    ("島根", 35.47, 133.05),
    ("岡山", 34.66, 133.93),
    ("広島", 34.40, 132.46),
    ("山口", 34.19, 131.47),
    ("徳島", 34.07, 134.56),
    ("香川", 34.34, 134.04),
    ("愛媛", 33.84, 132.77),
    ("高知", 33.56, 133.53),
    ("福岡", 33.61, 130.42),
    ("佐賀", 33.25, 130.30),
    ("長崎", 32.74, 129.87),
    ("熊本", 32.79, 130.74),
    ("大分", 33.24, 131.61),
    ("宮崎", 31.91, 131.42),
    ("鹿児島", 31.56, 130.56),
    ("沖縄", 26.21, 127.68),
];

/// 都道府県名（「大阪府」「大阪」「東京都」「北海道」など）を県庁の座標にする。
pub fn prefecture(name: &str) -> Option<Location> {
    let n = name.trim();
    let find = |k: &str| PREFECTURES.iter().find(|(p, _, _)| *p == k);
    let hit = find(n).or_else(|| {
        let stripped = n
            .strip_suffix('都')
            .or_else(|| n.strip_suffix('府'))
            .or_else(|| n.strip_suffix('県'))?;
        find(stripped)
    })?;
    Location::rounded(hit.1, hit.2)
}

/// 選べる都道府県名の一覧
pub fn prefecture_names() -> impl Iterator<Item = &'static str> {
    PREFECTURES.iter().map(|p| p.0)
}

/// いちばん近い県庁の都道府県名（確かめ用。座標そのものは見せない）。
pub fn nearest_prefecture(loc: Location) -> &'static str {
    PREFECTURES
        .iter()
        .min_by(|a, b| {
            let d = |p: &(&str, f64, f64)| (p.1 - loc.lat).powi(2) + (p.2 - loc.lon).powi(2);
            d(a).total_cmp(&d(b))
        })
        .map(|p| p.0)
        .unwrap_or("?")
}

/// 設定に書いた場所（座標の直書き → 地域名の順）。
pub fn configured(cfg: &LocationConfig) -> Option<Location> {
    if let (Some(lat), Some(lon)) = (cfg.lat, cfg.lon) {
        return Location::rounded(lat, lon);
    }
    cfg.region.as_deref().and_then(prefecture)
}

/// Windows の位置情報を読む（WinRT の Geolocator。数秒〜十数秒かかることがある）。
/// 10 分以内に取れた位置があればそれを使い、20 秒で諦める。
#[cfg(windows)]
pub fn from_windows() -> Result<Location, String> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};
    use windows::Foundation::TimeSpan;
    let access = Geolocator::RequestAccessAsync()
        .and_then(|op| op.join())
        .map_err(|e| format!("位置情報の許可を確かめられません: {}", e.message()))?;
    if access != GeolocationAccessStatus::Allowed {
        return Err("Windows の位置情報が許可されていません。設定 → プライバシーとセキュリティ → 位置情報で、位置情報サービスと「デスクトップ アプリに位置情報へのアクセスを許可する」をオンにしてください".into());
    }
    // TimeSpan は 100 ナノ秒単位
    let secs = |s: i64| TimeSpan {
        duration: s * 10_000_000,
    };
    let pos = (|| {
        let g = Geolocator::new()?;
        g.SetDesiredAccuracy(PositionAccuracy::Default)?;
        let p = g
            .GetGeopositionAsyncWithAgeAndTimeout(secs(600), secs(20))?
            .join()?;
        p.Coordinate()?.Point()?.Position()
    })()
    .map_err(|e| format!("位置情報が取れませんでした: {}", e.message()))?;
    Location::rounded(pos.Latitude, pos.Longitude)
        .ok_or_else(|| "位置情報の値が範囲の外です".into())
}

#[cfg(not(windows))]
pub fn from_windows() -> Result<Location, String> {
    Err("Windows の位置情報は Windows でだけ使えます".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_prefectures() {
        assert_eq!(
            Location::rounded(35.6895, 139.6917),
            Some(Location {
                lat: 35.7,
                lon: 139.7
            })
        );
        assert_eq!(Location::rounded(f64::NAN, 1.0), None);
        assert_eq!(Location::rounded(91.0, 1.0), None);
        let osaka = prefecture("大阪府").unwrap();
        assert_eq!(osaka, prefecture("大阪").unwrap());
        assert_eq!(osaka.lat, 34.7);
        assert!(prefecture("東京都").is_some());
        assert!(prefecture("京都府").is_some());
        assert_eq!(prefecture("京都府"), prefecture("京都"));
        assert!(prefecture("北海道").is_some());
        assert!(prefecture(" 神奈川県 ").is_some());
        assert!(prefecture("ニューヨーク").is_none());
        assert_eq!(PREFECTURES.len(), 47);
        let cfg = LocationConfig {
            region: Some("沖縄県".into()),
            ..Default::default()
        };
        assert_eq!(configured(&cfg).unwrap().lat, 26.2);
        let cfg = LocationConfig {
            region: Some("沖縄県".into()),
            lat: Some(34.66),
            lon: Some(133.93),
            ..Default::default()
        };
        assert_eq!(configured(&cfg).unwrap().lat, 34.7);
        assert_eq!(
            serde_json::to_string(&Location::rounded(35.66, 139.7).unwrap()).unwrap(),
            r#"{"lat":35.7,"lon":139.7}"#
        );
    }
}
