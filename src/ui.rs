use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
}

static COLOR_SETTING: AtomicU8 = AtomicU8::new(0); // 0=Auto, 1=Always, 2=Never
static ASSUME_YES: AtomicBool = AtomicBool::new(false);

pub fn set_assume_yes(yes: bool) {
    ASSUME_YES.store(yes, Ordering::Relaxed);
}

pub fn confirm(prompt: &str) -> anyhow::Result<bool> {
    if ASSUME_YES.load(Ordering::Relaxed) || !io::stdin().is_terminal() {
        return Ok(true);
    }
    print!("{} {} [Y/n] ", cyan("::"), bold(prompt));
    io::stdout().flush()?;
    let mut input = String::new();
    let n = io::stdin().read_line(&mut input)?;
    if n == 0 {
        println!();
    }
    let answer = input.trim().to_ascii_lowercase();
    Ok(matches!(answer.as_str(), "" | "y" | "yes" | "t" | "tak"))
}

pub fn set_color_mode(mode: ColorMode) {
    let val = match mode {
        ColorMode::Auto => 0,
        ColorMode::Always => 1,
        ColorMode::Never => 2,
    };
    COLOR_SETTING.store(val, Ordering::Relaxed);
}

pub fn use_color() -> bool {
    match COLOR_SETTING.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
    }
}

fn paint(code: &str, text: &str) -> String {
    if use_color() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub fn bold(text: &str) -> String {
    paint("1", text)
}

pub fn dim(text: &str) -> String {
    paint("2", text)
}

pub fn cyan(text: &str) -> String {
    paint("1;36", text)
}

pub fn blue(text: &str) -> String {
    paint("1;34", text)
}

pub fn green(text: &str) -> String {
    paint("1;32", text)
}

pub fn yellow(text: &str) -> String {
    paint("1;33", text)
}

pub fn red(text: &str) -> String {
    paint("1;31", text)
}

pub fn action(msg: &str) {
    println!("{} {}", cyan("::"), bold(msg));
}

pub fn step(msg: &str) {
    println!(" {} {msg}", blue("->"));
}

pub fn ok(msg: &str) {
    println!(" {} {msg}", green("✓"));
}

pub fn warn(msg: &str) {
    eprintln!("{} {msg}", yellow("warning:"));
}

pub fn format_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn print_progress(label: &str, downloaded: u64, total: Option<u64>) {
    if !io::stderr().is_terminal() {
        return;
    }
    match total {
        Some(t) if t > 0 => {
            let pct = ((downloaded as f64 / t as f64) * 100.0).min(100.0);
            let width = 20usize;
            let filled = ((pct / 100.0) * width as f64).round() as usize;
            let bar = format!(
                "{}{}",
                "#".repeat(filled),
                "-".repeat(width.saturating_sub(filled))
            );
            eprint!(
                "\r {} {label} [{bar}] {:>3.0}% ({}/{})",
                blue("->"),
                pct,
                format_size(downloaded),
                format_size(t)
            );
        }
        _ => {
            eprint!("\r {} {label} ({})", blue("->"), format_size(downloaded));
        }
    }
    let _ = io::stderr().flush();
}

pub fn finish_progress() {
    if io::stderr().is_terminal() {
        eprintln!();
    }
}
