//! Renders the `quote` headless scene and checks the element tree it produces.

use serde_json::Value;
use std::process::Command;

#[test]
fn quote_scene_renders_grouped_blockquotes_and_plain_comparisons() {
    let dir = std::env::temp_dir().join(format!("runecord-quote-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tree = dir.join("tree.json");
    // An empty home keeps the user's config out of the render.
    let output = Command::new(env!("CARGO_BIN_EXE_runecord"))
        .args(["--scene", "quote", "--tree"])
        .arg(&tree)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&std::fs::read(&tree).unwrap()).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    let elements = json["elements"].as_array().unwrap();
    let path = |e: &Value| e["path"].as_str().unwrap().to_owned();
    let quotes: Vec<String> = elements
        .iter()
        .filter(|e| e["role"] == "blockquote")
        .map(path)
        .collect();
    assert_eq!(
        quotes.len(),
        2,
        "adjacent quoted lines group into one block"
    );
    let texts = |quoted: bool| -> Vec<&str> {
        elements
            .iter()
            .filter(|e| quotes.iter().any(|q| path(e).starts_with(&format!("{q}/"))) == quoted)
            .filter_map(|e| e["text"].as_str())
            .collect()
    };
    // Markers are consumed and inline Markdown is applied inside the quote.
    // The trailing "link" is the link's own accessibility node.
    assert_eq!(
        texts(true),
        ["first bold line\nsecond link", "quoted > code", "link"]
    );
    assert!(texts(false).contains(&"1 > 0 stays ordinary"));
}
