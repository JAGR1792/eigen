use serde_json::json;

use eigen::error::PlayerError;
use eigen::player::stream::{select_playable_stream, InnerTubePlayerClient};

#[test]
fn reproduces_old_failure_when_formats_empty_and_resolves_adaptive_audio() {
    // Escenario real que fallaba en el cliente anterior:
    // `formats` está vacío, pero `adaptiveFormats` sí entrega itag 140 (audio/mp4) con URL directa.
    let payload = json!({
        "playabilityStatus": { "status": "OK" },
        "streamingData": {
            "formats": [],
            "adaptiveFormats": [
                {
                    "itag": 140,
                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "bitrate": 129500,
                    "url": "https://rr1---sn.googlevideo.com/videoplayback?itag=140"
                }
            ]
        }
    });

    let resolved = select_playable_stream(&payload, InnerTubePlayerClient::Ios)
        .expect("debe resolver adaptiveFormats solo audio");
    assert_eq!(resolved.itag, 140);
    assert_eq!(resolved.client, InnerTubePlayerClient::Ios);
    assert!(resolved.url.contains("itag=140"));
}

#[test]
fn diagnoses_signature_cipher_explicitly_instead_of_generic_error() {
    let payload = json!({
        "playabilityStatus": { "status": "OK" },
        "streamingData": {
            "formats": [],
            "adaptiveFormats": [{
                "itag": 140,
                "mimeType": "audio/mp4",
                "signatureCipher": "s=ENCRYPTED&sp=sig&url=https%3A%2F%2Fexample.com"
            }]
        }
    });

    let err = select_playable_stream(&payload, InnerTubePlayerClient::Android).unwrap_err();
    assert_eq!(err, PlayerError::SignatureCipherRequired);
}
