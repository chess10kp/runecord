//! Run separately because the display mode is process-wide.
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn compact_chat_keeps_the_author_inline_even_on_grouped_messages() {
    let dir = std::env::temp_dir().join(format!("runecord-compact-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.toml");
    fs::write(&config, "compact = true\n").unwrap();
    let tree = dir.join("tree.json");
    let output = Command::new(env!("CARGO_BIN_EXE_runecord"))
        .args(["--scene", "hover-actions", "--size", "1280x800", "--tree"])
        .arg(&tree)
        .env("HOME", &dir)
        .env("RUNECORD_CONFIG", config)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let json: Value = serde_json::from_slice(&fs::read(tree).unwrap()).unwrap();
    fs::remove_dir_all(dir).unwrap();

    let elements = json["elements"].as_array().unwrap();
    for start in ["Here is the loop:", "Login, servers"] {
        let line = elements.iter().filter_map(|e| e["text"].as_str())
            .find(|text| text.contains(start)).expect("message text");
        assert_eq!(line.split_once(start).unwrap().0.trim(), "Ann");
    }
}
