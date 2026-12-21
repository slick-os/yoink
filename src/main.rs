mod builder;
mod db;
mod install;
mod models;
mod ops;
mod pkg;
mod remove;
mod repo;
mod ui;
mod version;

use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::process;

#[derive(Copy, Clone, ValueEnum)]
enum CliColor {
    Auto,
    Always,
    Never,
}

#[derive(Parser)]
#[command(
    name = "yoink",
    version,
    about = "Hybrid binary/source package manager for SlickOS"
)]
struct Cli {
    /// Target system root directory
    #[arg(long, default_value = "/")]
    root: PathBuf,

    /// Path to repository index JSON (defaults to <root>/var/lib/yoink/repo.json)
    #[arg(long)]
    repo: Option<PathBuf>,

    /// Target architecture (defaults to <root>/etc/yoink/arch or host arch)
    #[arg(long)]
    arch: Option<String>,

    /// Output directory for built .ynk packages
    #[arg(long, default_value = "out/pkgs")]
    out_dir: PathBuf,

    /// Cache / working directory for downloaded .ynk files and builds
    #[arg(long, default_value = "/var/cache/yoink")]
    work_dir: PathBuf,

    /// Colorize terminal output
    #[arg(long, value_enum, default_value_t = CliColor::Auto)]
    color: CliColor,

    /// Assume 'yes' for all confirmation prompts
    #[arg(short = 'y', long = "yes", global = true)]
    yes: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Build a .ynk binary package from a pkg.toml recipe
    Build {
        /// Path to pkg.toml recipe
        recipe: PathBuf,
    },
    /// Install one or more packages (name, name=ver, path/to/pkg.ynk, or path/to/pkg.toml)
    Install {
        /// Package target(s)
        #[arg(required = true)]
        targets: Vec<String>,
        /// Force building from source even if a binary package exists
        #[arg(long)]
        from_source: bool,
        /// Ignore file conflicts or reinstall if already installed
        #[arg(long)]
        force: bool,
    },
    /// Upgrade all installed packages that have newer versions in repo.json
    Upgrade {
        /// Force building from source
        #[arg(long)]
        from_source: bool,
    },
    /// Search packages in the synced repository index
    Search {
        /// Search query (matches name or description)
        #[arg(default_value = "")]
        query: String,
    },
    /// Remove one or more installed packages
    Remove {
        /// Package name(s)
        #[arg(required = true)]
        names: Vec<String>,
        /// Ignore reverse dependency checks
        #[arg(long)]
        force: bool,
    },
    /// Remove orphaned dependencies that are no longer required
    Autoremove,
    /// Verify SHA-256 integrity of installed package files
    Check {
        /// Optional package name (checks all installed packages if omitted)
        name: Option<String>,
    },
    /// List installed packages
    List,
    /// List files owned by an installed package
    Files {
        /// Package name
        name: String,
    },
    /// Show information about an installed or repository package
    Info {
        /// Package name
        name: String,
    },
    /// Remove cached .ynk archives from the cache/work directory
    Clean,
    /// Sync repository index (repo.json) from <root>/etc/yoink/repo.conf
    Sync {
        /// Override repository URL
        #[arg(long)]
        url: Option<String>,
    },
    /// Generate repo.json from recipes and built .ynk packages
    RepoGen {
        /// Directory containing <pkg>/pkg.toml or <pkg>/<ver>/pkg.toml recipes
        #[arg(long, default_value = "packages")]
        packages_dir: PathBuf,
        /// Optional base URL prefix for binary_url
        #[arg(long)]
        binary_base_url: Option<String>,
        /// Optional base URL prefix for recipe URLs
        #[arg(long)]
        recipe_base_url: Option<String>,
    },
}

fn resolve_repo_path(cli_repo: Option<&PathBuf>, root: &std::path::Path) -> PathBuf {
    if let Some(p) = cli_repo {
        return p.clone();
    }
    root.join("var/lib/yoink/repo.json")
}

fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    ui::set_color_mode(match cli.color {
        CliColor::Auto => ui::ColorMode::Auto,
        CliColor::Always => ui::ColorMode::Always,
        CliColor::Never => ui::ColorMode::Never,
    });
    ui::set_assume_yes(cli.yes);
    let target_arch = ops::resolve_arch(cli.arch.as_deref(), &cli.root);

    match cli.command {
        Commands::Build { recipe } => {
            let recipe_path = if recipe.is_dir() {
                recipe.join("pkg.toml")
            } else {
                recipe
            };
            ops::build_from_recipe(&recipe_path, &cli.out_dir, &cli.work_dir)?;
        }
        Commands::Install {
            targets,
            from_source,
            force,
        } => {
            let repo_path = resolve_repo_path(cli.repo.as_ref(), &cli.root);
            ops::install_targets(
                &targets,
                &cli.root,
                &repo_path,
                &cli.out_dir,
                &cli.work_dir,
                &target_arch,
                from_source,
                force,
            )?;
        }
        Commands::Upgrade { from_source } => {
            let repo_path = resolve_repo_path(cli.repo.as_ref(), &cli.root);
            ops::upgrade_all(
                &cli.root,
                &repo_path,
                &cli.out_dir,
                &cli.work_dir,
                &target_arch,
                from_source,
            )?;
        }
        Commands::Search { query } => {
            let repo_path = resolve_repo_path(cli.repo.as_ref(), &cli.root);
            ops::search_repo(&query, &cli.root, &repo_path, &target_arch)?;
        }
        Commands::Remove { names, force } => {
            ops::remove_pkgs(&names, &cli.root, force)?;
        }
        Commands::Autoremove => {
            ops::autoremove(&cli.root)?;
        }
        Commands::Check { name } => {
            ops::check_pkgs(name.as_deref(), &cli.root)?;
        }
        Commands::List => {
            ops::list_pkgs(&cli.root)?;
        }
        Commands::Files { name } => {
            ops::files_pkg(&name, &cli.root)?;
        }
        Commands::Info { name } => {
            let repo_path = resolve_repo_path(cli.repo.as_ref(), &cli.root);
            ops::info_pkg(&name, &cli.root, &repo_path, &target_arch)?;
        }
        Commands::Clean => {
            ops::clean_cache(&cli.work_dir)?;
        }
        Commands::Sync { url } => {
            ops::sync_repo(&cli.root, url.as_deref())?;
        }
        Commands::RepoGen {
            packages_dir,
            binary_base_url,
            recipe_base_url,
        } => {
            let repo_out = cli
                .repo
                .clone()
                .unwrap_or_else(|| PathBuf::from("repo.json"));
            ops::generate_repo(
                &packages_dir,
                &cli.out_dir,
                &repo_out,
                binary_base_url.as_deref(),
                recipe_base_url.as_deref(),
            )?;
        }
    }
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("{} {err:#}", ui::red("error:"));
        process::exit(1);
    }
}
