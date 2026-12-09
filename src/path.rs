//! Paths that compare equal when they name the same folder.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// A path with symlinks, `.` and `..` resolved, so two names for one folder
/// compare equal. A path that can't be resolved, for example because it no
/// longer exists, stays as given. Compare paths only in this form.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct CanonicalPath(PathBuf);

impl CanonicalPath {
    pub fn new(path: &Path) -> CanonicalPath {
        CanonicalPath(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn into_path_buf(self) -> PathBuf {
        self.0
    }

    /// Whether this path is `base` or lies inside it.
    pub fn starts_with(&self, base: &CanonicalPath) -> bool {
        self.0.starts_with(&base.0)
    }
}
