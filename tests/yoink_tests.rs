use std::fs;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn yoink_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yoink"));
    cmd.stdin(Stdio::null());
    cmd
}

#[test]
fn build_install_conflict_and_remove_flow() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("rootfs");
    let packages_dir = tmp.path().join("packages");
    let out_dir = tmp.path().join("out/pkgs");
    let repo_path = tmp.path().join("out/repo.json");
    let work_dir = tmp.path().join("work");

    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(packages_dir.join("hello")).unwrap();
    fs::create_dir_all(packages_dir.join("app")).unwrap();

    // Recipe 1: hello (no deps)
    fs::write(
        packages_dir.join("hello/pkg.toml"),
        r#"
name = "hello"
version = "1.0.0"
arch = "x86_64"
description = "Test hello binary"
deps = []
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/bin"
printf '#!/bin/sh\necho hi\n' > "$PKG_DIR/usr/bin/hello"
chmod 755 "$PKG_DIR/usr/bin/hello"
"""
"#,
    )
    .unwrap();

    // Recipe 2: app (depends on hello, NO prebuilt binary -> tests source fallback!)
    fs::write(
        packages_dir.join("app/pkg.toml"),
        r#"
name = "app"
version = "0.2.0"
arch = "x86_64"
deps = ["hello"]
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/bin"
printf '#!/bin/sh\nhello\n' > "$PKG_DIR/usr/bin/app"
chmod 755 "$PKG_DIR/usr/bin/app"
"""
"#,
    )
    .unwrap();

    // Build only `hello` beforehand so `hello` has a binary in repo.json, while `app` does not.
    let status = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--work-dir"])
        .arg(&work_dir)
        .args(["build"])
        .arg(packages_dir.join("hello/pkg.toml"))
        .status()
        .unwrap();
    assert!(status.success());

    // Generate repo.json
    let status = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--repo"])
        .arg(&repo_path)
        .args(["repo-gen", "--packages-dir"])
        .arg(&packages_dir)
        .status()
        .unwrap();
    assert!(status.success());

    let repo_json = fs::read_to_string(&repo_path).unwrap();
    assert!(repo_json.contains("hello-1.0.0-x86_64.ynk"));

    // Install `app`: should install `hello` from binary AND build+install `app` from source!
    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["--repo"])
        .arg(&repo_path)
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--work-dir"])
        .arg(&work_dir)
        .args(["install", "app"])
        .status()
        .unwrap();
    assert!(status.success());

    assert!(root.join("usr/bin/hello").is_file());
    assert!(root.join("usr/bin/app").is_file());

    // Removing `hello` while `app` depends on it must fail
    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["remove", "hello"])
        .status()
        .unwrap();
    assert!(!status.success());

    // Remove `app` then `hello`
    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["remove", "app"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!root.join("usr/bin/app").exists());

    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["remove", "hello"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!root.join("usr/bin/hello").exists());
}

#[test]
fn sync_reads_repo_conf_and_writes_synced_index() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("rootfs");
    let remote_repo = tmp.path().join("remote-repo.json");

    fs::create_dir_all(root.join("etc/yoink")).unwrap();
    fs::write(
        root.join("etc/yoink/repo.conf"),
        format!("# comment\nfile://{}\n", remote_repo.display()),
    )
    .unwrap();
    fs::write(&remote_repo, "{\n  \"packages\": {}\n}\n").unwrap();

    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .arg("sync")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(root.join("var/lib/yoink/repo.json").is_file());
}

#[test]
fn multi_version_repo_and_version_constraints() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("rootfs");
    let packages_dir = tmp.path().join("packages");
    let out_dir = tmp.path().join("out/pkgs");
    let repo_path = tmp.path().join("out/repo.json");
    let work_dir = tmp.path().join("work");

    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(packages_dir.join("libfoo/1.0.0")).unwrap();
    fs::create_dir_all(packages_dir.join("libfoo/2.0.0")).unwrap();
    fs::create_dir_all(packages_dir.join("tool")).unwrap();

    for ver in ["1.0.0", "2.0.0"] {
        fs::write(
            packages_dir.join(format!("libfoo/{ver}/pkg.toml")),
            format!(
                r#"
name = "libfoo"
version = "{ver}"
arch = "x86_64"
deps = []
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/lib"
echo "{ver}" > "$PKG_DIR/usr/lib/libfoo.ver"
"""
"#
            ),
        )
        .unwrap();
    }

    fs::write(
        packages_dir.join("tool/pkg.toml"),
        r#"
name = "tool"
version = "0.1.0"
arch = "x86_64"
deps = ["libfoo=1.0.0"]
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/bin"
echo "tool" > "$PKG_DIR/usr/bin/tool"
"""
"#,
    )
    .unwrap();

    let status = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--repo"])
        .arg(&repo_path)
        .args(["repo-gen", "--packages-dir"])
        .arg(&packages_dir)
        .status()
        .unwrap();
    assert!(status.success());

    // Installing `tool` (deps = ["libfoo=1.0.0"]) must select libfoo 1.0.0, not 2.0.0
    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["--repo"])
        .arg(&repo_path)
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--work-dir"])
        .arg(&work_dir)
        .args(["install", "tool"])
        .status()
        .unwrap();
    assert!(status.success());

    let installed_ver = fs::read_to_string(root.join("usr/lib/libfoo.ver")).unwrap();
    assert_eq!(installed_ver.trim(), "1.0.0");

    // Installing `libfoo>=2.0.0` explicitly must upgrade libfoo to 2.0.0
    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["--repo"])
        .arg(&repo_path)
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--work-dir"])
        .arg(&work_dir)
        .args(["install", "libfoo>=2.0.0"])
        .status()
        .unwrap();
    assert!(status.success());

    let upgraded_ver = fs::read_to_string(root.join("usr/lib/libfoo.ver")).unwrap();
    assert_eq!(upgraded_ver.trim(), "2.0.0");
}

#[test]
fn build_with_relative_work_dir_populates_pkg_dir() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("pkg")).unwrap();
    let recipe = tmp.path().join("pkg/pkg.toml");
    fs::write(
        &recipe,
        r#"
name = "reltest"
version = "1.0.0"
arch = "x86_64"
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/bin"
echo ok > "$PKG_DIR/usr/bin/reltest"
"""
"#,
    )
    .unwrap();

    let status = yoink_cmd()
        .current_dir(tmp.path())
        .args(["--out-dir", "out", "--work-dir", "relwork", "build"])
        .arg(&recipe)
        .status()
        .unwrap();
    assert!(status.success());

    let root = tmp.path().join("rootfs");
    fs::create_dir_all(&root).unwrap();
    let status = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .arg("install")
        .arg(tmp.path().join("out/reltest-1.0.0-x86_64.ynk"))
        .status()
        .unwrap();
    assert!(status.success());
    assert!(root.join("usr/bin/reltest").is_file());
}

#[test]
fn fhs_normalization_arch_filtering_search_upgrade_and_clean() {
    let tmp = TempDir::new().unwrap();
    let pkgs_dir = tmp.path().join("packages");
    let out_pkgs = tmp.path().join("out/pkgs");
    let work = tmp.path().join("work");
    let root = tmp.path().join("rootfs");
    let repo_json = tmp.path().join("out/repo.json");
    fs::create_dir_all(&root).unwrap();

    // Multi-version recipe under packages/mylib/{1.0.0,2.0.0}/pkg.toml + FHS normalization test
    fs::create_dir_all(pkgs_dir.join("mylib/1.0.0")).unwrap();
    fs::write(
        pkgs_dir.join("mylib/1.0.0/pkg.toml"),
        r#"
name = "mylib"
version = "1.0.0"
arch = "aarch64"
description = "Sample shared library"
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/lib64"
echo v1 > "$PKG_DIR/usr/lib64/libmy.so"
echo stale > "$PKG_DIR/usr/lib64/old_only.txt"
echo junk > "$PKG_DIR/usr/lib64/libmy.la"
"""
"#,
    )
    .unwrap();

    fs::create_dir_all(pkgs_dir.join("mylib/2.0.0")).unwrap();
    fs::write(
        pkgs_dir.join("mylib/2.0.0/pkg.toml"),
        r#"
name = "mylib"
version = "2.0.0"
arch = "aarch64"
description = "Sample shared library"
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/lib"
echo v2 > "$PKG_DIR/usr/lib/libmy.so"
"""
"#,
    )
    .unwrap();

    // Architecture-independent package (arch = "any")
    fs::create_dir_all(pkgs_dir.join("datafiles")).unwrap();
    fs::write(
        pkgs_dir.join("datafiles/pkg.toml"),
        r#"
name = "datafiles"
version = "1.0"
arch = "any"
description = "Arch independent data"
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/share/datafiles"
echo hi > "$PKG_DIR/usr/share/datafiles/info.txt"
"""
"#,
    )
    .unwrap();

    // Build 1.0.0 and datafiles first, generate repo.json
    for recipe in [
        pkgs_dir.join("mylib/1.0.0/pkg.toml"),
        pkgs_dir.join("datafiles/pkg.toml"),
    ] {
        let st = yoink_cmd()
            .args(["--out-dir"])
            .arg(&out_pkgs)
            .args(["--work-dir"])
            .arg(&work)
            .arg("build")
            .arg(&recipe)
            .status()
            .unwrap();
        assert!(st.success());
    }

    let st = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_pkgs)
        .args(["--repo"])
        .arg(&repo_json)
        .args(["repo-gen", "--packages-dir"])
        .arg(&pkgs_dir)
        .status()
        .unwrap();
    assert!(st.success());

    // Install for aarch64 (accepts both aarch64 and any)
    for pkg in ["mylib=1.0.0", "datafiles"] {
        let st = yoink_cmd()
            .args(["--root"])
            .arg(&root)
            .args(["--arch", "aarch64"])
            .args(["--repo"])
            .arg(&repo_json)
            .args(["--work-dir"])
            .arg(&work)
            .args(["install", pkg])
            .status()
            .unwrap();
        assert!(st.success());
    }

    // FHS normalization verified: usr/lib64 merged to usr/lib, .la removed
    assert!(root.join("usr/lib/libmy.so").is_file());
    assert!(root.join("usr/lib/old_only.txt").is_file());
    assert!(!root.join("usr/lib64").exists());
    assert!(!root.join("usr/lib/libmy.la").exists());
    assert!(root.join("usr/share/datafiles/info.txt").is_file());

    // Build 2.0.0, regenerate repo.json, run `search` and `upgrade`
    let st = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_pkgs)
        .args(["--work-dir"])
        .arg(&work)
        .arg("build")
        .arg(pkgs_dir.join("mylib/2.0.0/pkg.toml"))
        .status()
        .unwrap();
    assert!(st.success());

    let st = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_pkgs)
        .args(["--repo"])
        .arg(&repo_json)
        .args(["repo-gen", "--packages-dir"])
        .arg(&pkgs_dir)
        .status()
        .unwrap();
    assert!(st.success());

    let search_out = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["--arch", "aarch64"])
        .args(["--repo"])
        .arg(&repo_json)
        .args(["search", "datafiles"])
        .output()
        .unwrap();
    assert!(search_out.status.success());
    let stdout = String::from_utf8_lossy(&search_out.stdout);
    assert!(stdout.contains("datafiles") && stdout.contains("[installed]"));

    let st = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["--arch", "aarch64"])
        .args(["--repo"])
        .arg(&repo_json)
        .args(["--work-dir"])
        .arg(&work)
        .arg("upgrade")
        .status()
        .unwrap();
    assert!(st.success());

    // Upgraded content & stale file removed
    assert_eq!(
        fs::read_to_string(root.join("usr/lib/libmy.so")).unwrap().trim(),
        "v2"
    );
    assert!(!root.join("usr/lib/old_only.txt").exists());

    // `files` and `clean`
    let files_out = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["files", "mylib"])
        .output()
        .unwrap();
    assert!(files_out.status.success());
    assert!(String::from_utf8_lossy(&files_out.stdout).contains("/usr/lib/libmy.so"));

    let st = yoink_cmd()
        .args(["--work-dir"])
        .arg(&work)
        .arg("clean")
        .status()
        .unwrap();
    assert!(st.success());
}

#[test]
fn multi_target_autoremove_check_dir_cleanup_and_lock() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("rootfs");
    let pkgs_dir = tmp.path().join("packages");
    let out_dir = tmp.path().join("out/pkgs");
    let repo_json = tmp.path().join("out/repo.json");
    let work = tmp.path().join("work");

    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(pkgs_dir.join("dep")).unwrap();
    fs::create_dir_all(pkgs_dir.join("mainapp")).unwrap();
    fs::create_dir_all(pkgs_dir.join("extra")).unwrap();

    fs::write(
        pkgs_dir.join("dep/pkg.toml"),
        r#"
name = "dep"
version = "1.0.0"
arch = "x86_64"
deps = []
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/share/dep/sub"
echo dep > "$PKG_DIR/usr/share/dep/sub/data.txt"
"""
"#,
    )
    .unwrap();

    fs::write(
        pkgs_dir.join("mainapp/pkg.toml"),
        r#"
name = "mainapp"
version = "1.0.0"
arch = "x86_64"
deps = ["dep"]
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/bin"
echo app > "$PKG_DIR/usr/bin/mainapp"
"""
"#,
    )
    .unwrap();

    fs::write(
        pkgs_dir.join("extra/pkg.toml"),
        r#"
name = "extra"
version = "1.0.0"
arch = "x86_64"
deps = []
makedeps = []
source_url = "none"
sha256 = "skip"
build = """
mkdir -p "$PKG_DIR/usr/bin"
echo extra > "$PKG_DIR/usr/bin/extra"
"""
"#,
    )
    .unwrap();

    for name in ["dep", "mainapp", "extra"] {
        let st = yoink_cmd()
            .args(["--out-dir"])
            .arg(&out_dir)
            .args(["--work-dir"])
            .arg(&work)
            .arg("build")
            .arg(pkgs_dir.join(name).join("pkg.toml"))
            .status()
            .unwrap();
        assert!(st.success());
    }

    let bin_base = format!("file://{}", out_dir.display());
    let st = yoink_cmd()
        .args(["--out-dir"])
        .arg(&out_dir)
        .args(["--repo"])
        .arg(&repo_json)
        .args([
            "repo-gen",
            "--packages-dir",
            pkgs_dir.to_str().unwrap(),
            "--binary-base-url",
            &bin_base,
        ])
        .status()
        .unwrap();
    assert!(st.success());

    // Multi-target install: mainapp (pulls dep as dependency) + extra
    let st = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["--arch", "x86_64"])
        .args(["--repo"])
        .arg(&repo_json)
        .args(["--work-dir"])
        .arg(&work)
        .args(["install", "mainapp", "extra"])
        .status()
        .unwrap();
    assert!(st.success());
    assert!(root.join("usr/share/dep/sub/data.txt").is_file());
    assert!(root.join("usr/bin/mainapp").is_file());
    assert!(root.join("usr/bin/extra").is_file());

    // `check` passes initially
    let st = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .arg("check")
        .status()
        .unwrap();
    assert!(st.success());

    // Corrupt a file -> `check` fails
    fs::write(root.join("usr/bin/extra"), "tampered").unwrap();
    let st = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["check", "extra"])
        .status()
        .unwrap();
    assert!(!st.success());

    // Active lockfile held by our live PID blocks concurrent modifying op
    let lock_dir = root.join("var/lib/yoink");
    fs::create_dir_all(&lock_dir).unwrap();
    fs::write(lock_dir.join("lock"), format!("{}\n", std::process::id())).unwrap();
    let locked_out = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["remove", "extra"])
        .output()
        .unwrap();
    assert!(!locked_out.status.success());
    assert!(String::from_utf8_lossy(&locked_out.stderr).contains("locked by running process"));
    fs::remove_file(lock_dir.join("lock")).unwrap();

    // Multi-target remove: mainapp + extra
    let st = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .args(["remove", "mainapp", "extra"])
        .status()
        .unwrap();
    assert!(st.success());

    // `dep` is now an orphan -> `autoremove` removes it and cleans empty subdirs, keeping usr/share
    let st = yoink_cmd()
        .args(["--root"])
        .arg(&root)
        .arg("autoremove")
        .status()
        .unwrap();
    assert!(st.success());
    assert!(!root.join("usr/share/dep/sub/data.txt").exists());
    assert!(!root.join("usr/share/dep").exists());
    assert!(root.join("usr/share").is_dir());
}
