//! Behavior without a running Manticore.

use hazelrod_core::ports::SearchIndex as _;
use hazelrod_manticore::ManticoreIndex;

#[tokio::test]
async fn connection_errors_say_what_happened() {
    // Port 9 is reserved for the discard service, which nothing runs.
    let index = ManticoreIndex::new("http://127.0.0.1:9").expect("the address is valid");
    let error = index.list().await.expect_err("nothing listens there");
    let message = error.to_string();
    assert!(message.contains("refused"), "{message}");
}
