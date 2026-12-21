use crate::builder::build_from_recipe;
use crate::db;
use crate::models::{InstallReason, Manifest, RepoIndex, RepoPackage};
use crate::pkg;
use crate::repo;
use crate::ui;
use crate::version::{self, VersionSpec};
use anyhow::{Context, Result, bail};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

struct PlannedPkg {
    entry: RepoPackage,
    reason: InstallReason,
    is_upgrade: bool,
    from_source_build: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn install_targets(
    targets: &[String],
    root: &Path,
    repo_path: &Path,
    out_dir: &Path,
    work_dir: &Path,
    target_arch: &str,
    from_source: bool,
    force: bool,
) -> Result<()> {
    let _lock = db::DbLock::acquire(root)?;
    let mut repo_targets = Vec::new();
    for target in targets {
        let path = Path::new(target);
        if target.ends_with(".ynk") && path.is_file() {
            install_ynk(path, root, force, InstallReason::Explicit)?;
        } else if target.ends_with(".toml") && path.is_file() {
            let ynk = build_from_recipe(path, out_dir, work_dir)?;
            install_ynk(&ynk, root, force, InstallReason::Explicit)?;
        } else {
            repo_targets.push(target.as_str());
        }
    }

    if repo_targets.is_empty() {
        return Ok(());
    }

    let repo_idx = repo::load_repo(repo_path)?;
    let mut visiting = HashSet::new();
    let mut planned_idx = HashMap::new();
    let mut plan = Vec::new();

    for target in repo_targets {
        let spec = VersionSpec::parse(target);
        plan_install(
            &spec,
            root,
            &repo_idx,
            target_arch,
            from_source,
            force,
            InstallReason::Explicit,
            &mut visiting,
            &mut planned_idx,
            &mut plan,
        )?;
    }

    if plan.is_empty() {
        return Ok(());
    }

    print_plan(&plan);
    if !ui::confirm("Proceed with installation?")? {
        bail!("installation aborted");
    }

    execute_plan(&plan, root, out_dir, work_dir, force)
}

#[allow(clippy::too_many_arguments)]
fn plan_install(
    spec: &VersionSpec,
    root: &Path,
    repo_idx: &RepoIndex,
    target_arch: &str,
    from_source: bool,
    force: bool,
    reason: InstallReason,
    visiting: &mut HashSet<String>,
    planned_idx: &mut HashMap<String, usize>,
    plan: &mut Vec<PlannedPkg>,
) -> Result<()> {
    let entry = repo::select_package(repo_idx, spec, target_arch)?.clone();

    if let Some(&idx) = planned_idx.get(&entry.name) {
        if reason == InstallReason::Explicit {
            plan[idx].reason = InstallReason::Explicit;
        }
        return Ok(());
    }

    let is_upgrade = if db::is_installed(root, &entry.name) {
        let installed = db::read_manifest(root, &entry.name)?;
        if !force
            && spec.matches(&installed.version)
            && version::compare_versions(&installed.version, &entry.version)
                != std::cmp::Ordering::Less
        {
            if reason == InstallReason::Explicit {
                ui::step(&format!(
                    "{} ({}) is already up to date",
                    installed.name, installed.version
                ));
            }
            return Ok(());
        }
        true
    } else {
        false
    };

    if !visiting.insert(entry.name.clone()) {
        bail!("dependency cycle detected involving '{}'", entry.name);
    }

    for dep_raw in &entry.deps {
        let dep_spec = VersionSpec::parse(dep_raw);
        let satisfied = db::is_installed(root, &dep_spec.name)
            && db::read_manifest(root, &dep_spec.name)
                .map(|m| dep_spec.matches(&m.version))
                .unwrap_or(false);
        if !satisfied {
            plan_install(
                &dep_spec,
                root,
                repo_idx,
                target_arch,
                from_source,
                false,
                InstallReason::Dependency,
                visiting,
                planned_idx,
                plan,
            )?;
        }
    }

    let from_source_build = (from_source || entry.binary_url.is_none()) && entry.recipe.is_some();
    if from_source_build {
        for mdep_raw in &entry.makedeps {
            let mdep_spec = VersionSpec::parse(mdep_raw);
            let satisfied = db::is_installed(root, &mdep_spec.name)
                && db::read_manifest(root, &mdep_spec.name)
                    .map(|m| mdep_spec.matches(&m.version))
                    .unwrap_or(false);
            if !satisfied {
                plan_install(
                    &mdep_spec,
                    root,
                    repo_idx,
                    target_arch,
                    from_source,
                    false,
                    InstallReason::Dependency,
                    visiting,
                    planned_idx,
                    plan,
                )?;
            }
        }
    }

    visiting.remove(&entry.name);

    let final_reason = if is_upgrade {
        db::read_manifest(root, &entry.name)
            .map(|m| m.reason)
            .unwrap_or(reason)
    } else {
        reason
    };

    let idx = plan.len();
    planned_idx.insert(entry.name.clone(), idx);
    plan.push(PlannedPkg {
        entry,
        reason: final_reason,
        is_upgrade,
        from_source_build,
    });
    Ok(())
}

fn print_plan(plan: &[PlannedPkg]) {
    ui::action(&format!("Packages ({}):", plan.len()));
    let mut total_size: u64 = 0;
    for item in plan {
        total_size += item.entry.installed_size;
        let mut tags = Vec::new();
        if item.is_upgrade {
            tags.push("upgrade");
        }
        if item.reason == InstallReason::Dependency {
            tags.push("dependency");
        }
        if item.from_source_build {
            tags.push("source");
        }
        let tag_str = if tags.is_empty() {
            String::new()
        } else {
            format!(" {}", ui::dim(&format!("[{}]", tags.join(", "))))
        };
        let size_str = if item.entry.installed_size > 0 {
            format!(" ({})", ui::format_size(item.entry.installed_size))
        } else {
            String::new()
        };
        println!(
            "  {}-{} ({}){size_str}{tag_str}",
            ui::bold(&item.entry.name),
            ui::cyan(&item.entry.version),
            item.entry.arch
        );
    }
    if total_size > 0 {
        println!(
            "\n{} {}",
            ui::bold("Total Installed Size:"),
            ui::format_size(total_size)
        );
    }
}

fn execute_plan(
    plan: &[PlannedPkg],
    root: &Path,
    out_dir: &Path,
    work_dir: &Path,
    force: bool,
) -> Result<()> {
    for item in plan {
        let entry = &item.entry;
        if !item.from_source_build && let Some(bin_url) = &entry.binary_url {
            ui::action(&format!(
                "Installing {}-{} ({})...",
                entry.name, entry.version, entry.arch
            ));
            fs::create_dir_all(work_dir)?;
            let ynk_dest =
                work_dir.join(format!("{}-{}-{}.ynk", entry.name, entry.version, entry.arch));
            let cached_ok = ynk_dest.is_file()
                && entry
                    .binary_sha256
                    .as_deref()
                    .is_some_and(|exp| pkg::verify_sha256(&ynk_dest, exp).is_ok());
            if !cached_ok {
                pkg::fetch_to(bin_url, &ynk_dest)?;
                if let Some(expected) = &entry.binary_sha256 {
                    pkg::verify_sha256(&ynk_dest, expected)?;
                }
            }
            install_ynk(&ynk_dest, root, force || item.is_upgrade, item.reason)?;
        } else if let Some(recipe_ref) = &entry.recipe {
            ui::action(&format!(
                "Building {}-{} from source recipe...",
                entry.name, entry.version
            ));
            let local_recipe: PathBuf = if recipe_ref.starts_with("http://")
                || recipe_ref.starts_with("https://")
                || recipe_ref.starts_with("file://")
            {
                let dest = work_dir.join(format!("{}-{}.toml", entry.name, entry.version));
                pkg::fetch_to(recipe_ref, &dest)?;
                dest
            } else {
                PathBuf::from(recipe_ref)
            };

            let ynk_path = build_from_recipe(&local_recipe, out_dir, work_dir)?;
            install_ynk(&ynk_path, root, force || item.is_upgrade, item.reason)?;
        } else {
            bail!(
                "package '{}' has neither binary_url nor recipe in repository",
                entry.name
            );
        }
    }
    Ok(())
}

pub fn install_ynk(
    ynk_path: &Path,
    root: &Path,
    force: bool,
    reason: InstallReason,
) -> Result<()> {
    let mut manifest: Manifest = pkg::read_ynk_manifest(ynk_path)?;
    let upgrading = db::is_installed(root, &manifest.name);
    if upgrading && !force {
        let existing = db::read_manifest(root, &manifest.name)?;
        bail!(
            "package '{}' ({}) is already installed (use --force to reinstall)",
            existing.name,
            existing.version
        );
    }

    for dep_raw in &manifest.deps {
        let dep_spec = VersionSpec::parse(dep_raw);
        let ok = db::is_installed(root, &dep_spec.name)
            && db::read_manifest(root, &dep_spec.name)
                .map(|m| dep_spec.matches(&m.version))
                .unwrap_or(false);
        if !ok && !force {
            bail!(
                "missing or incompatible dependency '{dep_raw}' required by '{}'",
                manifest.name
            );
        }
    }

    let old_files = if upgrading {
        db::read_package_files(root, &manifest.name)?
    } else {
        Vec::new()
    };

    if !force {
        let owners = db::file_owners(root)?;
        for entry in &manifest.files {
            if entry.path == "usr/share/info/dir" {
                continue;
            }
            if let Some(owner) = owners.get(&entry.path) {
                if owner != &manifest.name {
                    bail!(
                        "file conflict: '{}' is already owned by '{}'",
                        entry.path,
                        owner
                    );
                }
            } else if root.join(&entry.path).exists() && !upgrading {
                bail!(
                    "file conflict: '{}' already exists on filesystem",
                    root.join(&entry.path).display()
                );
            }
        }
    }

    fs::create_dir_all(root)?;
    let (installed_files, extracted_bytes) = pkg::extract_ynk_data(ynk_path, root)?;
    if manifest.installed_size == 0 {
        manifest.installed_size = extracted_bytes;
    }
    if upgrading {
        pkg::remove_stale_files(root, &old_files, &installed_files);
    }
    manifest.reason = reason;
    db::write_package_record(root, &manifest, &installed_files)?;
    let verb = if upgrading { "upgraded" } else { "installed" };
    ui::ok(&format!(
        "{verb} {}-{} ({} files, {})",
        manifest.name,
        manifest.version,
        installed_files.len(),
        ui::format_size(manifest.installed_size)
    ));
    Ok(())
}

pub fn upgrade_all(
    root: &Path,
    repo_path: &Path,
    out_dir: &Path,
    work_dir: &Path,
    target_arch: &str,
    from_source: bool,
) -> Result<()> {
    let _lock = db::DbLock::acquire(root)?;
    let installed = db::list_installed(root)?;
    if installed.is_empty() {
        println!("No packages installed.");
        return Ok(());
    }

    let repo_idx = repo::load_repo(repo_path)?;
    let mut to_upgrade = Vec::new();
    for pkg in &installed {
        let spec = VersionSpec::parse(&pkg.name);
        if let Ok(candidate) = repo::select_package(&repo_idx, &spec, target_arch) {
            if version::compare_versions(&pkg.version, &candidate.version)
                == std::cmp::Ordering::Less
            {
                to_upgrade.push((pkg.name.clone(), pkg.version.clone(), candidate.version.clone()));
            }
        }
    }

    if to_upgrade.is_empty() {
        ui::ok("All packages are up to date.");
        return Ok(());
    }

    ui::action(&format!("Packages to upgrade ({}):", to_upgrade.len()));
    for (name, old_v, new_v) in &to_upgrade {
        println!(
            "  {}  {} -> {}",
            ui::bold(name),
            ui::dim(old_v),
            ui::green(new_v)
        );
    }

    let mut visiting = HashSet::new();
    let mut planned_idx = HashMap::new();
    let mut plan = Vec::new();
    for (name, _, _) in &to_upgrade {
        let spec = VersionSpec::parse(name);
        plan_install(
            &spec,
            root,
            &repo_idx,
            target_arch,
            from_source,
            false,
            InstallReason::Explicit,
            &mut visiting,
            &mut planned_idx,
            &mut plan,
        )?;
    }

    if !ui::confirm("Proceed with upgrade?")? {
        bail!("upgrade aborted");
    }

    execute_plan(&plan, root, out_dir, work_dir, false)
}

pub fn clean_cache(work_dir: &Path) -> Result<()> {
    if !work_dir.exists() {
        ui::ok("Cache directory is already empty.");
        return Ok(());
    }
    let mut removed = 0usize;
    let mut freed: u64 = 0;
    for entry in fs::read_dir(work_dir).with_context(|| format!("failed to read {}", work_dir.display()))? {
        let entry = entry?;
        let p = entry.path();
        if p.is_file() && p.extension().is_some_and(|e| e == "ynk") {
            freed += entry.metadata().map(|m| m.len()).unwrap_or(0);
            fs::remove_file(&p)?;
            removed += 1;
        }
    }
    ui::ok(&format!(
        "removed {removed} cached package(s), freed {}",
        ui::format_size(freed)
    ));
    Ok(())
}
