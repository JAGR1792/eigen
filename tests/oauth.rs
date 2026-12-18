use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use eigen::auth::{LoopbackListener, PkceAndState};
use eigen::error::AuthError;

#[test]
fn loopback_end_to_end_success() {
    let pkce = PkceAndState::generate();
    let listener = LoopbackListener::bind().unwrap();
    let addr = listener
        .redirect_uri
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let state = pkce.state.clone();

    let handle = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(addr).unwrap();
        let req = format!(
            "GET /callback?state={state}&code=code_ok HTTP/1.1\r\nHost: localhost\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 200 OK"));
    });

    let code = listener
        .wait_for_callback(&pkce.state, Duration::from_secs(3), || false)
        .unwrap();
    assert_eq!(code, "code_ok");
    handle.join().unwrap();
}

#[test]
fn loopback_rejects_mismatched_state() {
    let pkce = PkceAndState::generate();
    let listener = LoopbackListener::bind().unwrap();
    let addr = listener
        .redirect_uri
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string();

    let handle = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(addr).unwrap();
        let req = "GET /callback?state=evil&code=code_ok HTTP/1.1\r\nHost: localhost\r\n\r\n";
        stream.write_all(req.as_bytes()).unwrap();
    });

    let err = listener
        .wait_for_callback(&pkce.state, Duration::from_secs(3), || false)
        .unwrap_err();
    assert_eq!(err, AuthError::StateMismatch);
    handle.join().unwrap();
}
