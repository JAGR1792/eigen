use eigen::player::stream::{candidate_streams, InnerTubePlayerClient};
use eigen::ytmusic::{SearchFilter, YtMusicClient};

#[tokio::test]
#[ignore = "requiere red: valida InnerTube en vivo y resolución de stream"]
async fn live_innertube_and_stream_resolution() {
    let client = YtMusicClient::new("es").expect("client");

    let home = client.home(None).await.expect("home debe responder");
    assert!(!home.is_empty(), "home debe devolver al menos una estantería");

    let search = client
        .search("daft punk", SearchFilter::Songs, None)
        .await
        .expect("search debe responder");
    assert!(!search.is_empty(), "search debe devolver resultados");

    let first_song = search
        .iter()
        .flat_map(|s| s.items.iter())
        .next()
        .expect("al menos un resultado");

    let http = reqwest::Client::new();
    let resp = http
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .json(&serde_json::json!({
            "context": {
                "client": {
                    "clientName": "IOS",
                    "clientVersion": "20.10.4",
                    "deviceMake": "Apple",
                    "deviceModel": "iPhone16,2",
                    "osName": "iPhone",
                    "osVersion": "18.3.2.22D82",
                    "hl": "es",
                    "gl": "US"
                }
            },
            "videoId": first_song.id,
            "contentCheckOk": true,
            "racyCheckOk": true
        }))
        .send()
        .await
        .expect("player");
    let payload: serde_json::Value = resp.json().await.expect("json");
    let streams =
        candidate_streams(&payload, InnerTubePlayerClient::Ios).expect("streams candidatos");
    assert!(!streams.is_empty());

    let probe = http
        .get(&streams[0].url)
        .header("user-agent", &streams[0].user_agent)
        .header("range", "bytes=0-1023")
        .send()
        .await
        .expect("probe");
    assert!(probe.status().is_success(), "CDN debe aceptar range inicial");
}

#[tokio::test]
#[ignore = "requiere red y sesión de navegador: valida WEB_REMIX + descifrado QuickJS"]
async fn live_browser_session_resolves_ciphered_stream() {
    let sess = eigen::auth::load_browser_session()
        .ok()
        .flatten()
        .or_else(eigen::auth::scan_ytm_browser_session)
        .expect("browser session");
    let creds = eigen::ytmusic::AuthCreds::Browser {
        cookie: sess.cookie_header.clone(),
        sapisid: sess.sapisid.clone(),
    };
    let vid = "oB3WLHy-Pvk";
    let cache_file = eigen::player::stream::cache_dir().join(format!("{vid}.audio"));
    let _ = tokio::fs::remove_file(&cache_file).await;

    let path = eigen::player::stream::resolve_and_cache(vid, Some(&creds))
        .await
        .expect("resolve_and_cache debe resolver y descargar con WEB_REMIX");
    let meta = tokio::fs::metadata(&path).await.expect("archivo en caché");
    assert!(meta.len() > 10_000, "audio descargado debe ser > 10KB");
}
