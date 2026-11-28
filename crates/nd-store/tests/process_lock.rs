use nd_store::Store;

// Command::spawn briefly inherits other test threads' flock descriptors until exec.
// Serialize these cases so the release assertion measures only its own Store lifetime.
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn independent_handles_are_excluded_and_released() {
    let _guard = TEST_LOCK.lock().expect("test gate");
    let path = std::env::temp_dir().join(format!("nicedb-lock-{}.sqlite", uuid::Uuid::new_v4()));
    let first = Store::open(&path).expect("first store");
    assert!(matches!(Store::open(&path), Err(nd_store::Error::Busy)));
    drop(first);
    drop(Store::open(&path).expect("lock released"));
    // Lock file intentionally remains. Removing it while other processes can open it is unsafe.
}

#[test]
fn old_sqlite_writer_is_excluded_without_sidecar_lock() {
    let _guard = TEST_LOCK.lock().expect("test gate");
    let path = std::env::temp_dir().join(format!("nicedb-legacy-{}.sqlite", uuid::Uuid::new_v4()));
    drop(Store::open(&path).expect("initialize"));
    let legacy = rusqlite::Connection::open(&path).expect("legacy");
    legacy
        .execute_batch("BEGIN IMMEDIATE")
        .expect("legacy writer");
    assert!(matches!(Store::open(&path), Err(nd_store::Error::Busy)));
    legacy.execute_batch("ROLLBACK").expect("release");
    drop(legacy);
    let modern = Store::open(&path).expect("modern");
    let old = rusqlite::Connection::open(&path).expect("second legacy");
    old.busy_timeout(std::time::Duration::ZERO)
        .expect("timeout");
    assert!(old.execute_batch("BEGIN IMMEDIATE").is_err());
    drop(modern);
    old.execute_batch("BEGIN IMMEDIATE; ROLLBACK")
        .expect("legacy allowed after release");
}

#[test]
fn child_process_holds_lock() {
    let _guard = TEST_LOCK.lock().expect("test gate");
    if let Ok(path) = std::env::var("NICEDB_LOCK_CHILD") {
        assert!(matches!(
            Store::open(std::path::Path::new(&path)),
            Err(nd_store::Error::Busy)
        ));
        return;
    }
    let path = std::env::temp_dir().join(format!("nicedb-child-{}.sqlite", uuid::Uuid::new_v4()));
    let _store = Store::open(&path).expect("store");
    let status = std::process::Command::new(std::env::current_exe().expect("executable"))
        .args(["--exact", "child_process_holds_lock"])
        .env("NICEDB_LOCK_CHILD", &path)
        .status()
        .expect("child");
    assert!(status.success());
}

#[test]
fn legacy_idle_reader_blocks_modern_store() {
    let _guard = TEST_LOCK.lock().expect("test gate");
    let path = std::env::temp_dir().join(format!("nicedb-idle-{}.sqlite", uuid::Uuid::new_v4()));
    drop(Store::open(&path).expect("initialize"));
    let legacy = rusqlite::Connection::open(&path).expect("legacy reader");
    let _: i64 = legacy
        .query_row("SELECT count(*) FROM connections", [], |r| r.get(0))
        .expect("idle read");
    assert!(matches!(Store::open(&path), Err(nd_store::Error::Busy)));
    drop(legacy);
    drop(Store::open(&path).expect("reader closed"));
}
