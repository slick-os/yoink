use crate::models::{Manifest, Recipe, RepoIndex, RepoPackage};
use crate::pkg;
use crate::ui;
use crate::version;
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

fn extract_source_archive(archive_path: &Path, src_dir: &Path) -> Result<()> {
    let name = archive_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let status = if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Command::new("tar")
            .arg("-xzf")
            .arg(archive_path)
            .arg("-C")
            .arg(src_dir)
            .status()?
    } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
        Command::new("tar")
            .arg("-xJf")
            .arg(archive_path)
            .arg("-C")
            .arg(src_dir)
            .status()?
    } else if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
        Command::new("tar")
            .arg("-xjf")
            .arg(archive_path)
            .arg("-C")
            .arg(src_dir)
            .status()?
    } else if name.ends_with(".tar.zst") {
        Command::new("tar")
            .arg("--zstd")
            .arg("-xf")
            .arg(archive_path)
            .arg("-C")
            .arg(src_dir)
            .status()?
    } else {
        fs::copy(archive_path, src_dir.join(&name))?;
        return Ok(());
    };

    if !status.success() {
        bail!("failed to extract {}", archive_path.display());
    }
    Ok(())
}

pub fn build_from_recipe(recipe_path: &Path, out_dir: &Path, work_dir: &Path) -> Result<PathBuf> {
    let raw = fs::read_to_string(recipe_path)
        .with_context(|| format!("failed to read recipe {}", recipe_path.display()))?;
    let recipe: Recipe =
        toml::from_str(&raw).with_context(|| format!("invalid recipe {}", recipe_path.display()))?;

    let abs_out_dir = if out_dir.is_absolute() {
        out_dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(out_dir)
    };
    let abs_work_dir = if work_dir.is_absolute() {
        work_dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(work_dir)
    };

    let build_root = abs_work_dir.join(format!("{}-{}", recipe.name, recipe.version));
    let src_dir = build_root.join("src");
    let pkg_dir = build_root.join("pkg");
    if build_root.exists() {
        fs::remove_dir_all(&build_root)?;
    }
    fs::create_dir_all(&src_dir)?;
    fs::create_dir_all(&pkg_dir)?;

    if !recipe.source_url.is_empty() && recipe.source_url != "none" {
        let fname = recipe
            .source_url
            .split('/')
            .next_back()
            .filter(|s| !s.is_empty())
            .unwrap_or("source.tar.gz");
        let archive_path = build_root.join(fname);
        ui::step(&format!("fetching {}...", recipe.source_url));
        pkg::fetch_to(&recipe.source_url, &archive_path)?;
        pkg::verify_sha256(&archive_path, &recipe.sha256)?;
        extract_source_archive(&archive_path, &src_dir)?;
    }

    ui::action(&format!("Building {}-{} ({})...", recipe.name, recipe.version, recipe.arch));
    let status = Command::new("/bin/sh")
        .arg("-eu")
        .arg("-c")
        .arg(&recipe.build)
        .current_dir(&src_dir)
        .env("PKG_DIR", &pkg_dir)
        .env("SRC_DIR", &src_dir)
        .env("PKG_NAME", &recipe.name)
        .env("PKG_VERSION", &recipe.version)
        .env("PKG_ARCH", &recipe.arch)
        .status()
        .context("failed to execute recipe build script")?;

    if !status.success() {
        bail!("build failed for {}", recipe.name);
    }

    let manifest = Manifest {
        name: recipe.name.clone(),
        version: recipe.version.clone(),
        arch: recipe.arch.clone(),
        description: recipe.description.clone(),
        deps: recipe.deps.clone(),
        installed_size: 0,
        reason: Default::default(),
        files: Vec::new(),
    };
    let (ynk_path, packed_manifest) = pkg::pack_ynk(&pkg_dir, manifest, &abs_out_dir)?;
    ui::ok(&format!(
        "built {} ({})",
        ynk_path.display(),
        ui::format_size(packed_manifest.installed_size)
    ));
    Ok(ynk_path)
}

pub fn generate_repo(
    packages_dir: &Path,
    pkgs_out_dir: &Path,
    repo_out_path: &Path,
    binary_base_url: Option<&str>,
    recipe_base_url: Option<&str>,
) -> Result<()> {
    let mut index = RepoIndex::default();

    // Supports both `packages/<name>/pkg.toml` and `packages/<name>/<version>/pkg.toml`.
    if packages_dir.is_dir() {
        for entry in WalkDir::new(packages_dir).min_depth(2).max_depth(4) {
            let entry = entry?;
            if entry.file_name() != "pkg.toml" || !entry.file_type().is_file() {
                continue;
            }
            let recipe_path = entry.path();
            let raw = fs::read_to_string(recipe_path)?;
            let recipe: Recipe = toml::from_str(&raw)?;
            let ynk_name = format!("{}-{}-{}.ynk", recipe.name, recipe.version, recipe.arch);
            let ynk_file = pkgs_out_dir.join(&ynk_name);

            let (binary_url, binary_sha256, installed_size) = if ynk_file.is_file() {
                let hash = pkg::sha256_file(&ynk_file)?;
                let size = pkg::read_ynk_manifest(&ynk_file)
                    .map(|m| m.installed_size)
                    .unwrap_or(0);
                let url = match binary_base_url {
                    Some(base) => format!("{}/{}", base.trim_end_matches('/'), ynk_name),
                    None => ynk_file.to_string_lossy().into_owned(),
                };
                (Some(url), Some(hash), size)
            } else {
                (None, None, 0)
            };

            let rel_recipe = recipe_path
                .strip_prefix(packages_dir)
                .unwrap_or(recipe_path)
                .to_string_lossy()
                .replace('\\', "/");
            let recipe_ref = match recipe_base_url {
                Some(base) => format!("{}/{}", base.trim_end_matches('/'), rel_recipe),
                None => recipe_path.to_string_lossy().into_owned(),
            };

            index
                .packages
                .entry(recipe.name.clone())
                .or_default()
                .push(RepoPackage {
                    name: recipe.name,
                    version: recipe.version,
                    arch: recipe.arch,
                    description: recipe.description,
                    deps: recipe.deps,
                    makedeps: recipe.makedeps,
                    installed_size,
                    binary_url,
                    binary_sha256,
                    recipe: Some(recipe_ref),
                });
        }
    }

    for versions in index.packages.values_mut() {
        versions.sort_by(|a, b| version::compare_versions(&b.version, &a.version));
    }

    if let Some(parent) = repo_out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(repo_out_path, serde_json::to_string_pretty(&index)? + "\n")?;
    ui::ok(&format!(
        "wrote {} ({} packages)",
        repo_out_path.display(),
        index.packages.len()
    ));
    Ok(())
}
