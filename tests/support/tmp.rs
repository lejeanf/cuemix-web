use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Owned(PathBuf);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
pub struct TestDir(Arc<Owned>);

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0 .0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        self
    }
}

pub fn test_dir(prefix: &str, tag: &str) -> TestDir {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    TestDir(Arc::new(Owned(std::env::temp_dir().join(format!(
        "cuemix-{prefix}-{tag}-{}-{nanos}",
        std::process::id()
    )))))
}
