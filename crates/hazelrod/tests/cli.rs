use std::process::Command;

#[test]
fn a_short_api_key_is_refused() {
    let output = Command::new(env!("CARGO_BIN_EXE_hazelrod"))
        // An address that cannot be used, so that the server never stays up.
        .args(["serve", "--listen", "192.0.2.1:1"])
        .env("HAZELROD_API_KEY", "short-key-15-ch")
        .output()
        .unwrap();
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    assert!(message.contains("at least 16 characters"), "{message}");
    assert!(!message.contains("short-key"), "{message}");
}
