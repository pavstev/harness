//! Links from $HOME into the plugin: idempotent and non-destructive.

use super::os;
use crate::out::warn;
use std::fs;
use std::path::Path;

fn base(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Link `dst` -> `src`. A link that is right stays as it is. Anything else at `dst` is moved to
/// `<dst>.bak-<timestamp>` first. A missing `src` links nothing.
pub fn link_item(src: &Path, dst: &Path) {
    if !src.exists() {
        return;
    }
    if os::is_symlink(dst) && os::readlink(dst).as_deref() == Some(src) {
        return;
    }
    if os::exists_or_link(dst) {
        let bak = format!("{}.bak-{}", dst.display(), os::timestamp());
        if fs::rename(dst, &bak).is_ok() {
            warn(&format!("backed up existing {} → {}", base(dst), bak));
        } else {
            warn(&format!(
                "couldn't back up {} — leaving it in place, skipping link",
                dst.display()
            ));
            return;
        }
    }
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if os::symlink(src, dst).is_err() {
        warn(&format!(
            "couldn't link {} → {}",
            dst.display(),
            src.display()
        ));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn links_backs_up_and_skips() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src.txt");
        let dst = t.path().join("sub/dst.txt");
        fs::write(&src, "x").unwrap();
        link_item(&src, &dst);
        assert_eq!(os::readlink(&dst).unwrap(), src);
        link_item(&src, &dst);
        assert_eq!(os::readlink(&dst).unwrap(), src);
        fs::remove_file(&dst).unwrap();
        fs::write(&dst, "mine").unwrap();
        link_item(&src, &dst);
        assert!(os::is_symlink(&dst));
        let baks: Vec<_> = fs::read_dir(t.path().join("sub"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("dst.txt.bak-"))
            .collect();
        assert_eq!(baks.len(), 1);
        link_item(&t.path().join("missing"), &t.path().join("never"));
        assert!(!os::exists_or_link(&t.path().join("never")));
    }
}
