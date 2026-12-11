#![cfg(unix)]
use spyderpay_domain::cards_payments::CardLab;
use spyderpay_storage::checkpoint::Checkpoints;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    time::{SystemTime, UNIX_EPOCH},
};
#[test]
fn immutable_private_checkpoint_and_explicit_restore() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("spyderpay-r05-{}-{unique}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let store = Checkpoints::open(&root).unwrap();
    let key = [61; 32];
    let mut l = CardLab::new(1_800_000_000).unwrap();
    let a = store.save(&l, &key, None).unwrap();
    assert!(store.save(&l, &key, None).is_err());
    l.operator_pause(true, "maintenance").unwrap();
    let b = store.save(&l, &key, Some(a)).unwrap();
    assert_eq!(
        store.restore(&key, b).unwrap().security_status(),
        l.security_status()
    );
    assert_eq!(
        store.restore(&key, b).unwrap().balances().unwrap(),
        l.balances().unwrap()
    );
    let path = root.join(format!("sandbox-{:020}.snapshot", b.generation));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&path, b"interrupted or tampered").unwrap();
    assert!(store.restore(&key, b).is_err());
    fs::remove_dir_all(&root).unwrap();
}
