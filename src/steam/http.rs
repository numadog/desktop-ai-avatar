//! Steam の API への HTTPS の GET（中身は crate::http の WinHTTP）。

/// `https://<host><path>` を GET して、状態コードと中身を返す。
/// `path` に鍵などの秘密が入ることがあるので、失敗の理由には入れない。
pub fn get(host: &str, path: &str) -> Result<(u32, Vec<u8>), String> {
    let url = crate::http::Url {
        secure: true,
        host: host.to_string(),
        port: 443,
        path: path.to_string(),
    };
    // 名前引き・接続・送信・受信それぞれ 10 秒まで
    crate::http::request("GET", &url, &[], &[], 10_000)
}
#[cfg(test)]
mod tests {
    /// 実際に Steam の鍵の要らない API へつなぐ（`cargo test -- --ignored real_https`）
    #[test]
    #[ignore]
    fn real_https() {
        let (status, body) = super::get(
            "api.steampowered.com",
            "/ISteamWebAPIUtil/GetServerInfo/v1/",
        )
        .unwrap();
        assert_eq!(status, 200);
        assert!(String::from_utf8_lossy(&body).contains("servertime"));
        // 鍵なし・でたらめな鍵は断られる
        let (status, _) = super::get(
            "api.steampowered.com",
            "/ISteamUser/GetPlayerSummaries/v2/?key=00000000000000000000000000000000&steamids=76561197960435530",
        )
        .unwrap();
        assert!(status == 401 || status == 403, "{status}");
    }

    /// 自分の SteamID を Steam のログイン情報から引けるか（`cargo test -- --ignored real_steam_id`）
    #[test]
    #[ignore]
    fn real_steam_id() {
        let (id, from) = crate::steam::my_steam_id(&Default::default()).unwrap();
        assert_eq!(id.len(), 17);
        println!("{from} ({}…)", &id[..4]);
    }
}

#[cfg(test)]
mod store_tests {
    /// ストアで日本語名を引けるか（`DAA_TEST_APPID=<ID> cargo test -- --ignored real_store_name --nocapture`）
    #[test]
    #[ignore]
    fn real_store_name() {
        let id = std::env::var("DAA_TEST_APPID").unwrap_or_else(|_| "570".into());
        let (status, body) = super::get(
            "store.steampowered.com",
            &format!("/api/appdetails?appids={id}&l=japanese&filters=basic"),
        )
        .unwrap();
        assert_eq!(status, 200);
        let name = crate::steam::parse_store_name(&String::from_utf8_lossy(&body), &id).unwrap();
        println!("{id} → {name:?}");
        assert!(name.is_some());
    }
}
