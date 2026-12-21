use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Build recipe stored in `packages/<name>/pkg.toml` or `packages/<name>/<version>/pkg.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub name: String,
    pub version: String,
    #[serde(default = "default_arch")]
    pub arch: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub makedeps: Vec<String>,
    pub source_url: String,
    pub sha256: String,
    pub build: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InstallReason {
    #[default]
    Explicit,
    Dependency,
}

/// Embedded inside `.ynk` (`MANIFEST.toml`) and stored in `/var/lib/yoink/db/<name>/manifest.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub arch: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub installed_size: u64,
    #[serde(default)]
    pub reason: InstallReason,
    #[serde(default)]
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub mode: u32,
}

/// Repository index (`repo.json`) supporting multiple versions and architectures per package.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepoIndex {
    pub packages: BTreeMap<String, Vec<RepoPackage>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoPackage {
    pub name: String,
    pub version: String,
    pub arch: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub makedeps: Vec<String>,
    #[serde(default)]
    pub installed_size: u64,
    /// Present when a prebuilt `.ynk` binary exists.
    pub binary_url: Option<String>,
    pub binary_sha256: Option<String>,
    /// Path or URL to the `pkg.toml` recipe for source fallback.
    pub recipe: Option<String>,
}

pub fn default_arch() -> String {
    std::env::consts::ARCH.to_string()
}

pub fn arch_matches(pkg_arch: &str, target_arch: &str) -> bool {
    pkg_arch == target_arch || pkg_arch == "any" || pkg_arch == "noarch"
}
