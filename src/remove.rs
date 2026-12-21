use crate::db;
use crate::models::arch_matches;
use crate::pkg;
use crate::repo;
use crate::ui;
use crate::version;
use anyhow::{Result, bail};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub fn remove_pkgs(names: &[String], root: &Path, force: bool) -> Result<()> {
    let _lock = db::DbLock::acquire(root)?;
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for name in names {
        if !db::is_installed(root, name) {
            bail!("package '{name}' is not installed");
        }
        if seen.insert(name.clone()) {
            targets.push(name.clone());
        }
    }

    if !force {
        for name in &targets {
            let rdeps: Vec<String> = db::reverse_deps(root, name)?
                .into_iter()
                .filter(|d| !seen.contains(d))
                .collect();
            if !rdeps.is_empty() {
                bail!("cannot remove '{name}': required by {}", rdeps.join(", "));
            }
        }
    }

    if targets.len() == 1 {
        let name = &targets[0];
        let files = db::read_package_files(root, name)?;
        ui::action(&format!("Removing {name} ({} files)...", files.len()));
    } else {
        ui::action(&format!("Packages to remove ({}):", targets.len()));
        for name in &targets {
            println!("  {}", ui::bold(name));
        }
    }

    if !ui::confirm("Proceed with removal?")? {
        bail!("removal aborted");
    }

    delete_packages(&targets, root)
}

pub fn autoremove(root: &Path) -> Result<()> {
    let _lock = db::DbLock::acquire(root)?;
    let orphans = db::find_orphans(root)?;
    if orphans.is_empty() {
        ui::ok("No orphaned dependencies to remove.");
        return Ok(());
    }

    ui::action(&format!("Orphaned dependencies ({}):", orphans.len()));
    for name in &orphans {
        let m = db::read_manifest(root, name)?;
        println!(
            "  {}-{} ({})",
            ui::bold(&m.name),
            ui::cyan(&m.version),
            ui::format_size(m.installed_size)
        );
    }

    if !ui::confirm("Proceed with removal?")? {
        bail!("autoremove aborted");
    }

    delete_packages(&orphans, root)
}

fn delete_packages(names: &[String], root: &Path) -> Result<()> {
    for name in names {
        let files = db::read_package_files(root, name)?;
        ui::step(&format!("Removing {name} ({} files)...", files.len()));
        for rel in files.iter().rev() {
            let path = root.join(rel);
            if fs::symlink_metadata(&path).is_ok() {
                let _ = fs::remove_file(&path);
                pkg::cleanup_empty_parent_dirs(root, rel);
            }
        }
        db::remove_package_record(root, name)?;
        ui::ok(&format!("removed '{name}'"));
    }
    Ok(())
}

pub fn check_pkgs(name: Option<&str>, root: &Path) -> Result<()> {
    let manifests = match name {
        Some(n) => vec![db::read_manifest(root, n)?],
        None => db::list_installed(root)?,
    };

    if manifests.is_empty() {
        println!("No packages installed.");
        return Ok(());
    }

    let mut total_files = 0usize;
    let mut issues = 0usize;
    for m in &manifests {
        for entry in &m.files {
            total_files += 1;
            let path = root.join(&entry.path);
            let Ok(meta) = fs::symlink_metadata(&path) else {
                ui::warn(&format!("{}: missing /{}", m.name, entry.path));
                issues += 1;
                continue;
            };
            if meta.file_type().is_file()
                && !entry.sha256.is_empty()
                && let Err(e) = pkg::verify_sha256(&path, &entry.sha256)
            {
                ui::warn(&format!("{}: /{} ({e})", m.name, entry.path));
                issues += 1;
            }
        }
    }

    if issues > 0 {
        bail!("{issues} integrity issue(s) found across {total_files} file(s)");
    }
    ui::ok(&format!(
        "verified {} package(s), {total_files} file(s) OK",
        manifests.len()
    ));
    Ok(())
}

pub fn list_pkgs(root: &Path) -> Result<()> {
    let pkgs = db::list_installed(root)?;
    if pkgs.is_empty() {
        println!("No packages installed.");
        return Ok(());
    }
    for p in pkgs {
        println!(
            "{} {} ({})",
            ui::bold(&p.name),
            ui::cyan(&p.version),
            p.arch
        );
    }
    Ok(())
}

pub fn files_pkg(name: &str, root: &Path) -> Result<()> {
    if !db::is_installed(root, name) {
        bail!("package '{name}' is not installed");
    }
    let files = db::read_package_files(root, name)?;
    for f in files {
        println!("/{f}");
    }
    Ok(())
}

pub fn info_pkg(name: &str, root: &Path, repo_path: &Path, target_arch: &str) -> Result<()> {
    let mut found = false;
    if db::is_installed(root, name) {
        let m = db::read_manifest(root, name)?;
        println!("{} {} {}", ui::bold("Name:"), ui::cyan(&m.name), ui::green("[installed]"));
        println!("{} {}", ui::bold("Version:"), m.version);
        println!("{} {}", ui::bold("Arch:"), m.arch);
        if m.installed_size > 0 {
            println!("{} {}", ui::bold("Installed Size:"), ui::format_size(m.installed_size));
        }
        println!("{} {:?}", ui::bold("Reason:"), m.reason);
        println!("{} {}", ui::bold("Description:"), m.description);
        println!("{} {}", ui::bold("Deps:"), m.deps.join(", "));
        println!("{} {}", ui::bold("Files:"), m.files.len());
        found = true;
    }

    if repo_path.is_file() {
        if let Ok(repo_idx) = repo::load_repo(repo_path) {
            if let Some(versions) = repo_idx.packages.get(name) {
                let mut avail: Vec<String> = versions
                    .iter()
                    .filter(|p| arch_matches(&p.arch, target_arch))
                    .map(|p| format!("{} ({})", p.version, p.arch))
                    .collect();
                avail.sort_by(|a, b| version::compare_versions(b, a));
                if !avail.is_empty() {
                    if found {
                        println!();
                    }
                    println!("{} {}", ui::bold("Available:"), avail.join(", "));
                    found = true;
                }
            }
        }
    }

    if !found {
        bail!("package '{name}' is not installed and not found in repository");
    }
    Ok(())
}
