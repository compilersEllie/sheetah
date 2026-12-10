//! Tests for attachment content storage.

use crate::content::{ContentStore, FileContentStore};
use crate::tree::ContentRef;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> std::path::PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "sheetah-content-{label}-{}-{id}",
        std::process::id()
    ))
}

#[tokio::test]
async fn writes_reads_dedupes_and_removes_content() {
    let directory = temp_dir("roundtrip");
    let mut store = FileContentStore::new(&directory);

    let first = store.write(b"hello").await.expect("write");
    let second = store.write(b"hello").await.expect("write again");
    assert_eq!(first, second, "content addressing dedupes identical bytes");
    assert_eq!(store.read(&first).await.expect("read"), b"hello");

    let other = store.write(b"world").await.expect("write other");
    assert_ne!(first, other);

    store.remove(&first).await.expect("remove");
    store.remove(&first).await.expect("remove is idempotent");
    assert!(store.read(&first).await.is_err());

    std::fs::remove_dir_all(&directory).ok();
}

#[tokio::test]
async fn refuses_paths_outside_the_root_and_remote_content() {
    let directory = temp_dir("escape");
    let store = FileContentStore::new(&directory);

    for reference in [
        ContentRef::File("../secret".into()),
        ContentRef::File("/etc/passwd".into()),
        ContentRef::Url("https://example.com/map.png".into()),
    ] {
        assert!(
            store.read(&reference).await.is_err(),
            "{reference:?} must not be readable"
        );
    }

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn classifies_files_by_extension() {
    use crate::tree::FileKind;
    use std::path::Path;

    assert_eq!(FileKind::from_path(Path::new("leads.csv")), FileKind::Csv);
    assert_eq!(FileKind::from_path(Path::new("map.PNG")), FileKind::Image);
    assert_eq!(FileKind::from_path(Path::new("paper.pdf")), FileKind::Pdf);
    assert_eq!(FileKind::from_path(Path::new("notes.md")), FileKind::Other);
    assert_eq!(
        FileKind::from_path(Path::new("no-extension")),
        FileKind::Other
    );
}
