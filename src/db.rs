use crate::models::{InstallReason, Manifest};
use crate::version::VersionSpec;
use anyhow::{Context, Result, bail};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct DbLock {
    path: PathBuf,
}

impl DbLock {
    /// Acquires `<root>/var/lib/yoink/lock`, cleaning up stale locks from dead PIDs.
    pub fn acquire(root: &Path) -> Result<Self> {
        let dir = root.join("var/lib/yoink");
        fs::create_dir_all(&dir)?;
        let lock_path = dir.join("lock");

        for attempt in 0..2 {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Self { path: lock_path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    if let Ok(raw) = fs::read_to_string(&lock_path)
                        && let Ok(pid) = raw.trim().parse::<u32>()
                        && Path::new(&format!("/proc/{pid}")).exists()
                    {
                        bail!(
                            "database is locked by running process PID {pid} ({})",
                            lock_path.display()
                        );
                    }
                    let _ = fs::remove_file(&lock_path);
                }
                Err(e) => {
                    bail!("failed to acquire database lock {}: {e}", lock_path.display());
                }
            }
        }
        bail!("failed to acquire database lock {}", lock_path.display())
    }
}

impl Drop for DbLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn db_dir(root: &Path) -> PathBuf {
    root.join("var/lib/yoink/db")
}

pub fn pkg_db_dir(root: &Path, name: &str) -> PathBuf {
    db_dir(root).join(name)
}

pub fn is_installed(root: &Path, name: &str) -> bool {
    pkg_db_dir(root, name).join("manifest.toml").is_file()
}

pub fn read_manifest(root: &Path, name: &str) -> Result<Manifest> {
    let path = pkg_db_dir(root, name).join("manifest.toml");
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("package '{name}' is not installed ({})", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("invalid manifest for '{name}'"))
}

pub fn list_installed(root: &Path) -> Result<Vec<Manifest>> {
    let dir = db_dir(root);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            list.push(read_manifest(root, &name)?);
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(list)
}

/// Maps every installed relative file path to the owning package name.
pub fn file_owners(root: &Path) -> Result<HashMap<String, String>> {
    let mut owners = HashMap::new();
    for pkg in list_installed(root)? {
        let files_path = pkg_db_dir(root, &pkg.name).join("files");
        if files_path.is_file() {
            let content = fs::read_to_string(files_path)?;
            for line in content.lines().map(str::trim).filter(|l| !l.is_empty()) {
                owners.insert(line.to_string(), pkg.name.clone());
            }
        }
    }
    Ok(owners)
}

pub fn write_package_record(root: &Path, manifest: &Manifest, files: &[String]) -> Result<()> {
    let dir = pkg_db_dir(root, &manifest.name);
    fs::create_dir_all(&dir)?;
    let toml_str = toml::to_string_pretty(manifest)?;
    fs::write(dir.join("manifest.toml"), toml_str)?;
    fs::write(dir.join("files"), files.join("\n") + "\n")?;
    Ok(())
}

pub fn read_package_files(root: &Path, name: &str) -> Result<Vec<String>> {
    let path = pkg_db_dir(root, name).join("files");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path)?;
    Ok(raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect())
}

pub fn remove_package_record(root: &Path, name: &str) -> Result<()> {
    let dir = pkg_db_dir(root, name);
    if !dir.exists() {
        bail!("package '{name}' is not installed");
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

pub fn reverse_deps(root: &Path, target: &str) -> Result<Vec<String>> {
    let mut dependents = Vec::new();
    for pkg in list_installed(root)? {
        if pkg.name != target
            && pkg
                .deps
                .iter()
                .any(|d| VersionSpec::parse(d).name == target)
        {
            dependents.push(pkg.name);
        }
    }
    Ok(dependents)
}

/// Returns dependency-installed packages that are no longer required by any remaining package,
/// ordered safely from leaf dependents down to deeper dependencies.
pub fn find_orphans(root: &Path) -> Result<Vec<String>> {
    let installed = list_installed(root)?;
    let mut removed: HashSet<String> = HashSet::new();
    let mut order = Vec::new();

    loop {
        let mut required: HashSet<String> = HashSet::new();
        for pkg in &installed {
            if removed.contains(&pkg.name) {
                continue;
            }
            for dep in &pkg.deps {
                required.insert(VersionSpec::parse(dep).name);
            }
        }

        let mut wave = Vec::new();
        for pkg in &installed {
            if !removed.contains(&pkg.name)
                && pkg.reason == InstallReason::Dependency
                && !required.contains(&pkg.name)
            {
                wave.push(pkg.name.clone());
            }
        }

        if wave.is_empty() {
            break;
        }
        for name in wave {
            removed.insert(name.clone());
            order.push(name);
        }
    }

    Ok(order)
}
