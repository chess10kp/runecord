//! Instruction counts for building the main window, as a regression gate:
//!   cargo bench --features bench --bench view_instructions
//! Renders each scene below headless under valgrind's callgrind, counting only the instructions
//! spent inside the measured function. Counts are
//! nearly the same on every machine and run, unlike times, so a small tolerance is enough.
//! A count more than `TOLERANCE` over its baseline fails; after an intended change, record new
//! baselines with `UPDATE_BASELINE=1`. Needs `valgrind` on PATH.

use std::path::Path;
use std::process::Command;

/// Scenes and the functions measured in them, each with everything it calls. `bench` is a busy
/// server (2000 messages, 300 online members); `bench-dms` the DM page with 400 conversations.
/// Virtual rows build during layout, after `view` returns, so their builders are measured alone.
const MEASURED: &[(&str, &str)] = &[
    ("bench", "runecord::app::shell::view"),
    ("bench", "runecord::app::people::members::members_view"),
    ("bench", "runecord::app::people::members::member_row"),
    ("bench-dms", "runecord::app::shell::view"),
    ("bench-dms", "runecord::app::navigation::sidebar::channel_line"),
];
const TOLERANCE: f64 = 0.02;
const BASELINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/benches/view_instructions.baseline");

fn main() {
    let dir = std::env::temp_dir().join(format!("runecord-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let counts: Vec<(String, u64)> = MEASURED
        .iter()
        .map(|(scene, f)| (format!("{scene} {f}"), instructions(scene, f, &dir)))
        .collect();
    std::fs::remove_dir_all(&dir).unwrap();

    if std::env::var_os("UPDATE_BASELINE").is_some() {
        let lines: String = counts.iter().map(|(f, n)| format!("{f} {n}\n")).collect();
        std::fs::write(BASELINE, lines).unwrap();
        println!("baseline written to {BASELINE}");
        return;
    }
    let baseline = std::fs::read_to_string(BASELINE)
        .unwrap_or_else(|e| panic!("{BASELINE}: {e}; record one with UPDATE_BASELINE=1"));
    let mut failed = false;
    for (name, count) in counts {
        let base: u64 = baseline
            .lines()
            .find_map(|l| l.strip_prefix(name.as_str())?.strip_prefix(' ')?.parse().ok())
            .unwrap_or_else(|| panic!("no baseline for {name}; record one with UPDATE_BASELINE=1"));
        let change = count as f64 / base as f64 - 1.0;
        let over = change > TOLERANCE;
        failed |= over;
        println!(
            "{name}: {count} instructions ({:+.1}% vs {base}){}",
            change * 100.0,
            if over { "  REGRESSED" } else { "" }
        );
    }
    assert!(!failed, "instruction counts rose more than {:.0}%", TOLERANCE * 100.0);
}

/// Instructions inside `function` (inclusive) while `scene` renders once.
fn instructions(scene: &str, function: &str, dir: &Path) -> u64 {
    let out = dir.join("callgrind.out");
    // An empty home keeps the user's config out of the render.
    let status = Command::new("valgrind")
        .arg("--tool=callgrind")
        .arg("--collect-atstart=no")
        .arg(format!("--toggle-collect={function}"))
        .arg(format!("--callgrind-out-file={}", out.display()))
        .arg(env!("CARGO_BIN_EXE_runecord"))
        .args(["--scene", scene, "--tree"])
        .arg(dir.join("tree.json"))
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("valgrind must be installed to run this benchmark");
    assert!(status.success(), "scene {scene} failed under valgrind ({status})");
    let report = std::fs::read_to_string(&out).unwrap();
    let total = report
        .lines()
        .find_map(|l| l.strip_prefix("totals: ").or_else(|| l.strip_prefix("summary: ")))
        .and_then(|n| n.split_whitespace().next()?.parse().ok())
        .expect("callgrind wrote no totals");
    assert!(total > 0, "{function} never ran: is it inlined or renamed?");
    total
}
