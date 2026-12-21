use crate::models::{FileEntry, Manifest};
use crate::ui;
use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;

const STANDARD_TOP_DIRS: &[&str] = &["bin", "sbin", "lib", "usr", "etc", "var", "opt"];

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    if expected.is_empty() || expected == "skip" {
        return Ok(());
    }
    let actual = sha256_file(path)?;
    if actual != expected {
        bail!(
            "sha256 mismatch for {}: expected {expected}, got {actual}",
            path.display()
        );
    }
    Ok(())
}

/// Downloads an HTTP(S) URL via built-in `ureq` (rustls) with progress bar, or copies a local/`file://` path.
pub fn fetch_to(url_or_path: &str, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Some(local) = url_or_path.strip_prefix("file://") {
        fs::copy(local, dest).with_context(|| format!("failed to copy {local}"))?;
        return Ok(());
    }
    if url_or_path.starts_with("http://") || url_or_path.starts_with("https://") {
        let resp = ureq::get(url_or_path)
            .call()
            .with_context(|| format!("HTTP GET failed for {url_or_path}"))?;
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok());
        let label = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| url_or_path.to_string());

        let mut reader = resp.into_reader();
        let mut out = File::create(dest)?;
        let mut buf = [0u8; 32768];
        let mut downloaded: u64 = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            downloaded += n as u64;
            ui::print_progress(&label, downloaded, total);
        }
        ui::finish_progress();
        return Ok(());
    }
    fs::copy(url_or_path, dest).with_context(|| format!("failed to copy {url_or_path}"))?;
    Ok(())
}

fn merge_dir_into(src: &Path, dst: &Path) -> Result<()> {
    if !src.is_dir() || fs::symlink_metadata(src)?.file_type().is_symlink() {
        return Ok(());
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = fs::symlink_metadata(&from)?.file_type();
        if ft.is_dir() {
            merge_dir_into(&from, &to)?;
            let _ = fs::remove_dir(&from);
        } else {
            if to.exists() || fs::symlink_metadata(&to).is_ok() {
                fs::remove_file(&to)?;
            }
            fs::rename(&from, &to)?;
        }
    }
    let _ = fs::remove_dir(src);
    Ok(())
}

/// Normalizes staged package contents to clean SlickOS FHS layout:
/// - merges `usr/lib64` -> `usr/lib` and `lib64` -> `lib`
/// - removes `.la` libtool archives
/// - prunes empty directories and warns on non-standard top-level directories
pub fn normalize_pkg_dir(pkg_dir: &Path) -> Result<()> {
    merge_dir_into(&pkg_dir.join("usr/lib64"), &pkg_dir.join("usr/lib"))?;
    merge_dir_into(&pkg_dir.join("lib64"), &pkg_dir.join("lib"))?;

    let mut dirs_to_prune = Vec::new();
    for entry in WalkDir::new(pkg_dir) {
        let entry = entry?;
        let rel = entry.path().strip_prefix(pkg_dir)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        if entry.file_type().is_file() {
            if entry.path().extension().is_some_and(|ext| ext == "la")
                || rel == Path::new("usr/share/info/dir")
            {
                fs::remove_file(entry.path())?;
            }
        } else if entry.file_type().is_dir() {
            dirs_to_prune.push(entry.path().to_path_buf());
        }
    }

    dirs_to_prune.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs_to_prune {
        if fs::read_dir(&dir).is_ok_and(|mut it| it.next().is_none()) {
            let _ = fs::remove_dir(&dir);
        }
    }

    if let Ok(entries) = fs::read_dir(pkg_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !STANDARD_TOP_DIRS.contains(&name.as_str()) {
                ui::warn(&format!("non-standard top-level path in package: '/{name}'"));
            }
        }
    }
    Ok(())
}

/// Packs `pkg_dir` into `<out_dir>/<name>-<version>-<arch>.ynk` and returns its path and Manifest.
pub fn pack_ynk(
    pkg_dir: &Path,
    mut manifest: Manifest,
    out_dir: &Path,
) -> Result<(PathBuf, Manifest)> {
    fs::create_dir_all(out_dir)?;
    normalize_pkg_dir(pkg_dir)?;

    let mut entries = Vec::new();
    let mut installed_size: u64 = 0;
    for entry in WalkDir::new(pkg_dir).sort_by_file_name() {
        let entry = entry?;
        let rel = entry.path().strip_prefix(pkg_dir)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        if entry.file_type().is_file() {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let meta = entry.metadata()?;
            let mode = meta.permissions().mode() & 0o7777;
            installed_size += meta.len();
            let hash = sha256_file(entry.path())?;
            entries.push(FileEntry {
                path: rel_str,
                sha256: hash,
                mode,
            });
        } else if entry.file_type().is_symlink() {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            entries.push(FileEntry {
                path: rel_str,
                sha256: String::new(),
                mode: 0o777,
            });
        }
    }
    manifest.files = entries;
    manifest.installed_size = installed_size;

    let filename = format!("{}-{}-{}.ynk", manifest.name, manifest.version, manifest.arch);
    let ynk_path = out_dir.join(filename);
    let out_file = File::create(&ynk_path)?;
    let encoder = GzEncoder::new(out_file, Compression::default());
    let mut tar = tar::Builder::new(encoder);
    tar.follow_symlinks(false);

    let manifest_bytes = toml::to_string_pretty(&manifest)?.into_bytes();
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest_bytes.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "MANIFEST.toml", &manifest_bytes[..])?;

    tar.append_dir_all("data", pkg_dir)?;
    let encoder = tar.into_inner()?;
    encoder.finish()?;

    Ok((ynk_path, manifest))
}

pub fn read_ynk_manifest(ynk_path: &Path) -> Result<Manifest> {
    let file = File::open(ynk_path).with_context(|| format!("cannot open {}", ynk_path.display()))?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if path == Path::new("MANIFEST.toml") {
            let mut raw = String::new();
            entry.read_to_string(&mut raw)?;
            return toml::from_str(&raw).context("invalid MANIFEST.toml inside .ynk");
        }
    }
    bail!("MANIFEST.toml not found in {}", ynk_path.display())
}

/// Extracts `data/` from `.ynk` into `root`, returning `(installed_files, extracted_bytes)`.
pub fn extract_ynk_data(ynk_path: &Path, root: &Path) -> Result<(Vec<String>, u64)> {
    let file = File::open(ynk_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let mut installed_files = Vec::new();
    let mut extracted_bytes = 0u64;

    for entry in archive.entries()? {
        let mut entry = entry?;
        let raw_path = entry.path()?.into_owned();
        let Ok(rel) = raw_path.strip_prefix("data") else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        if rel
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
        {
            bail!("unsafe path in package: {}", rel.display());
        }

        let target = root.join(rel);
        let entry_type = entry.header().entry_type();

        if entry_type.is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry_type.is_symlink() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.exists() || fs::symlink_metadata(&target).is_ok() {
                fs::remove_file(&target)?;
            }
            let link_target = entry
                .link_name()?
                .context("symlink entry missing link_name")?;
            std::os::unix::fs::symlink(link_target, &target)?;
            installed_files.push(rel.to_string_lossy().replace('\\', "/"));
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.exists() || fs::symlink_metadata(&target).is_ok() {
                fs::remove_file(&target)?;
            }
            let mode = entry.header().mode()?;
            let mut out = File::create(&target)?;
            extracted_bytes += io::copy(&mut entry, &mut out)?;
            fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
            installed_files.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }

    Ok((installed_files, extracted_bytes))
}

/// Removes empty parent directories of `rel_file` under `root`, preserving core FHS directories.
pub fn cleanup_empty_parent_dirs(root: &Path, rel_file: &str) {
    const PROTECTED: &[&str] = &[
        "", "bin", "etc", "lib", "opt", "sbin", "tmp", "usr", "var", "usr/bin", "usr/include",
        "usr/lib", "usr/sbin", "usr/share",
    ];
    let mut cur = Path::new(rel_file).parent();
    while let Some(dir) = cur {
        let rel_str = dir.to_string_lossy().replace('\\', "/");
        if PROTECTED.contains(&rel_str.as_str()) {
            break;
        }
        let abs = root.join(dir);
        if fs::remove_dir(&abs).is_err() {
            break;
        }
        cur = dir.parent();
    }
}

/// Removes files owned by an older version that are no longer present in the new version.
pub fn remove_stale_files(root: &Path, old_files: &[String], new_files: &[String]) {
    let new_set: HashSet<&str> = new_files.iter().map(String::as_str).collect();
    for rel in old_files {
        if !new_set.contains(rel.as_str()) {
            let p = root.join(rel);
            if fs::symlink_metadata(&p).is_ok() {
                let _ = fs::remove_file(&p);
                cleanup_empty_parent_dirs(root, rel);
            }
        }
    }
}
