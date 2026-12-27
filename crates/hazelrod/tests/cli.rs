use std::process::Command;

fn serve_with_key(key: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_hazelrod"))
        // An address that cannot be used, so that the server never stays up.
        .args(["serve", "--listen", "192.0.2.1:1"])
        .env("HAZELROD_API_KEY", key)
        .output()
        .expect("the program runs");
    assert!(!output.status.success(), "it must not start");
    String::from_utf8(output.stderr).expect("messages are text")
}

#[test]
fn a_short_api_key_is_refused() {
    for key in ["short-key-15-ch", "ññññññññ"] {
        let message = serve_with_key(key);
        assert!(message.contains("at least 16 characters"), "{message}");
        assert!(!message.contains(key), "{message}");
    }
    let message = serve_with_key("long-key-16-char");
    assert!(message.contains("listening on"), "{message}");
}
