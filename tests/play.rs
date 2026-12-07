use std::time::Duration;

use eigen::player::Engine;
use eigen::youtube;

#[tokio::test]
#[ignore = "habla con YouTube y escribe en la caché"]
async fn search_and_decode_audio() {
    let tracks = youtube::search("daft punk instant crush".into())
        .await
        .expect("búsqueda");
    assert!(!tracks.is_empty(), "la búsqueda no trajo canciones");

    let path = youtube::prepare(&tracks[0].id).await.expect("audio");
    let engine = Engine::fakesink().expect("gstreamer");
    engine.play_file(&path).expect("play");

    let mut position = Duration::ZERO;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Some(current) = engine.position() {
            position = current;
        }
        if position > Duration::from_millis(400) {
            break;
        }
    }
    engine.stop();
    assert!(
        position > Duration::from_millis(400),
        "no avanzó la reproducción: {position:?}"
    );
}
