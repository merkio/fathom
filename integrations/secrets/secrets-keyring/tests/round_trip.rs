use domain::SecretRef;
use futures::executor::block_on;
use ports::SecretStore;
use secrecy::{ExposeSecret, SecretString};

/// Real OS keychain; needs a desktop session, so it is opt-in: `cargo test -- --ignored`.
#[test]
#[ignore = "requires an OS keychain"]
fn keyring_store_round_trip() {
    let store = secrets_keyring::KeyringSecretStore::new("fathom-test");
    let key = SecretRef::new("round-trip");
    block_on(store.set(&key, SecretString::from("pw"))).expect("set");
    let got = block_on(store.get(&key)).expect("get").expect("present");
    assert_eq!(got.expose_secret(), "pw");
    block_on(store.delete(&key)).expect("delete");
    assert!(block_on(store.get(&key)).expect("get").is_none());
}
