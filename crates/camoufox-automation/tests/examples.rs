//! Every script in examples/automation/ must parse, have a valid
//! config() block and a schedule.

#[test]
fn example_automations_parse() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/automation");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rhai") {
            continue;
        }
        let script = std::fs::read_to_string(&path).unwrap();
        let name = path.file_stem().unwrap().to_str().unwrap();
        let config = camoufox_automation::config::parse_config(&script)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            config.id.as_deref(),
            Some(name),
            "id should match the file name"
        );
        config.schedule().unwrap_or_else(|e| panic!("{name}: {e}"));
        rhai::Engine::new()
            .compile(&script)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        seen += 1;
    }
    assert!(seen >= 5, "only {seen} examples found");
}

#[test]
fn rhai_snippets_used_in_examples() {
    let engine = rhai::Engine::new();
    let price: f64 = engine
        .eval(
            r#"let text = "R$ 1.299,90"; let digits = "";
               for c in text.chars() { if c >= '0' && c <= '9' { digits += c; } }
               parse_int(digits) / 100.0"#,
        )
        .unwrap();
    assert!((price - 1299.9).abs() < 1e-9);
    let joined: String = engine
        .eval(r#"let lines = ["a", "b"]; lines.reduce(|acc, l| if acc == () { l } else { acc + "\n" + l })"#)
        .unwrap();
    assert_eq!(joined, "a\nb");
    let n: i64 = engine.eval("min(7, 5)").unwrap();
    assert_eq!(n, 5);
}
