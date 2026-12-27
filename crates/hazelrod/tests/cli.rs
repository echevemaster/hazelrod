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
fn a_key_that_no_request_could_send_is_refused() {
    let key = "contraseña-muy-larga";
    let main = ("HAZELROD_API_KEY", "main-key-16-char");
    for settings in [
        vec![("HAZELROD_API_KEY", key)],
        vec![main, ("HAZELROD_SEARCH_KEY", key)],
    ] {
        let message = serve(&settings);
        let (name, _) = settings[settings.len() - 1];
        let expected = format!("{name} can only have unaccented letters");
        assert!(message.contains(&expected), "{message}");
        assert!(!message.contains(key), "{message}");
    }
    let message = serve_with_key("a key with spaces");
    assert!(message.contains("listening on"), "{message}");
}

#[test]
fn a_failed_import_says_where_it_stopped() {
    let file = std::env::temp_dir().join(format!("hazelrod-import-{}.jsonl", std::process::id()));
    std::fs::write(&file, "\n{\"id\": 1}\n").expect("the file can be written");
    let output = Command::new(env!("CARGO_BIN_EXE_hazelrod"))
        .arg("import")
        .arg("shop")
        .arg(&file)
        .env("HAZELROD_INDEX_URL", "http://127.0.0.1:1")
        .output()
        .expect("the program runs");
    std::fs::remove_file(&file).expect("the file can be removed");
    let message = String::from_utf8(output.stderr).expect("messages are text");
    assert!(!output.status.success(), "{message}");
    assert!(message.contains("0 documents indexed"), "{message}");
    assert!(message.contains("batch starting at line 2"), "{message}");
    assert!(message.contains("may be partly stored"), "{message}");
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
