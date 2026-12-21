use crate::db;
use crate::models::{RepoIndex, RepoPackage, arch_matches, default_arch};
use crate::pkg;
use crate::ui;
use crate::version::{self, VersionSpec};
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;

pub fn resolve_arch(cli_arch: Option<&str>, root: &Path) -> String {
    if let Some(a) = cli_arch {
        return a.to_string();
    }
    let arch_file = root.join("etc/yoink/arch");
    if let Ok(raw) = fs::read_to_string(arch_file) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    default_arch()
}

pub fn load_repo(repo_path: &Path) -> Result<RepoIndex> {
    if !repo_path.is_file() {
        bail!(
            "repository index not found at {} (run `yoink sync` first)",
            repo_path.display()
        );
    }
    let raw = fs::read_to_string(repo_path)?;
    serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {}", repo_path.display()))
}

pub fn select_package<'a>(
    repo: &'a RepoIndex,
    spec: &VersionSpec,
    target_arch: &str,
) -> Result<&'a RepoPackage> {
    let versions = repo
        .packages
        .get(&spec.name)
        .with_context(|| format!("package '{}' not found in repository", spec.name))?;

    versions
        .iter()
        .filter(|p| arch_matches(&p.arch, target_arch) && spec.matches(&p.version))
        .max_by(|a, b| version::compare_versions(&a.version, &b.version))
        .with_context(|| {
            format!(
                "no version of '{}' matches requirement '{}' for arch '{target_arch}'",
                spec.name,
                spec.version.as_deref().unwrap_or("*")
            )
        })
}

pub fn sync_repo(root: &Path, override_url: Option<&str>) -> Result<()> {
    let url = match override_url {
        Some(u) => u.to_string(),
        None => {
            let conf = root.join("etc/yoink/repo.conf");
            let raw = fs::read_to_string(&conf).with_context(|| {
                format!(
                    "missing {} (create it with a repo.json URL or pass --url)",
                    conf.display()
                )
            })?;
            raw.lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
                .context("no repository URL configured in repo.conf")?
                .to_string()
        }
    };

    let _lock = db::DbLock::acquire(root)?;
    let dest = root.join("var/lib/yoink/repo.json");
    let fetch_url = if url.starts_with("http://") || url.starts_with("https://") {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let sep = if url.contains('?') { '&' } else { '?' };
        format!("{url}{sep}t={ts}")
    } else {
        url.clone()
    };
    ui::action(&format!("Syncing repository from {url}..."));
    pkg::fetch_to(&fetch_url, &dest)?;
    let repo: RepoIndex = serde_json::from_str(&fs::read_to_string(&dest)?)
        .context("synced repo.json is not valid JSON")?;
    ui::ok(&format!(
        "synced {} ({} packages)",
        dest.display(),
        repo.packages.len()
    ));
    Ok(())
}

pub fn search_repo(query: &str, root: &Path, repo_path: &Path, target_arch: &str) -> Result<()> {
    let repo = load_repo(repo_path)?;
    let q = query.to_lowercase();
    let mut matches = 0usize;

    for (name, versions) in &repo.packages {
        let best = versions
            .iter()
            .filter(|p| arch_matches(&p.arch, target_arch))
            .max_by(|a, b| version::compare_versions(&a.version, &b.version));
        let Some(entry) = best else {
            continue;
        };

        if !q.is_empty()
            && !name.to_lowercase().contains(&q)
            && !entry.description.to_lowercase().contains(&q)
        {
            continue;
        }

        matches += 1;
        let status = if let Ok(inst) = db::read_manifest(root, name) {
            if inst.version == entry.version {
                format!(" {}", ui::green("[installed]"))
            } else {
                format!(
                    " {}",
                    ui::yellow(&format!("[installed: {}]", inst.version))
                )
            }
        } else {
            String::new()
        };

        println!(
            "{} {} ({}){}",
            ui::bold(name),
            ui::cyan(&entry.version),
            entry.arch,
            status
        );
        if !entry.description.is_empty() {
            println!("    {}", ui::dim(&entry.description));
        }
    }

    if matches == 0 {
        println!("No packages matching '{query}' for arch '{target_arch}'.");
    }
    Ok(())
}
