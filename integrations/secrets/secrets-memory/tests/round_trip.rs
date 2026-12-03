use domain::SecretRef;
use futures::executor::block_on;
use ports::SecretStore;
use secrecy::{ExposeSecret, SecretString};
use secrets_memory::MemorySecretStore;

#[test]
fn memory_secret_store_round_trip() {
    let store = MemorySecretStore::new();
    let key = SecretRef::new("k");
    block_on(store.set(&key, SecretString::from("pw"))).expect("set");
    let got = block_on(store.get(&key)).expect("get").expect("present");
    assert_eq!(got.expose_secret(), "pw");
    block_on(store.delete(&key)).expect("delete");
    block_on(store.delete(&key)).expect("idempotent");
    assert!(block_on(store.get(&key)).expect("get").is_none());
}
