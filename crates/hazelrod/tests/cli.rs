use std::process::Command;

use clap::Parser as _;
use hazelrod::cli::Cli;

fn serve_with_key(key: &str) -> String {
    serve(&[("HAZELROD_API_KEY", key)])
}

fn serve(settings: &[(&str, &str)]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_hazelrod"))
        // An address that cannot be used, so that the server never stays up.
        .args(["serve", "--listen", "192.0.2.1:1"])
        .env_remove("HAZELROD_API_KEY")
        .env_remove("HAZELROD_SEARCH_KEY")
        .envs(settings.iter().copied())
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

#[test]
fn a_search_key_must_be_long_different_and_come_with_the_main_key() {
    let main = ("HAZELROD_API_KEY", "main-key-16-char");
    let search = |key| ("HAZELROD_SEARCH_KEY", key);
    for (settings, expected) in [
        (
            vec![main, search("short")],
            "HAZELROD_SEARCH_KEY must have at least 16",
        ),
        (vec![main, search(main.1)], "must be different"),
        // HTTP ignores spaces around a key, so they do not make it different.
        (vec![main, search("main-key-16-char ")], "must be different"),
        (
            vec![search("search-key-16-ch")],
            "needs HAZELROD_API_KEY too",
        ),
        // Compose passes unset variables as empty text.
        (vec![main, search("")], "listening on"),
        (vec![main, search("search-key-16-ch")], "listening on"),
    ] {
        let message = serve(&settings);
        assert!(message.contains(expected), "{settings:?}: {message}");
    }
}

#[test]
fn settings_can_be_printed_without_revealing_the_keys() {
    let arguments = [
        "hazelrod",
        "serve",
        "--api-key",
        "main-key",
        "--search-key",
        "other-key",
    ];
    let printed = format!("{:?}", Cli::parse_from(arguments));
    assert!(!printed.contains("-key"), "{printed}");
}
