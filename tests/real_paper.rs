use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;

#[test]
#[ignore = "requires the local paper and assets under target/release/test"]
fn compiles_real_paper_with_graphicspath() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let input = root.join("target/release/test/main.tex");
    assert!(
        input.is_file(),
        "real-paper fixture not found: {}",
        input.display()
    );
    let source = fs::read_to_string(&input).unwrap();
    assert!(source.contains(r"\graphicspath{{figures/}}"));

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output = root.join(format!(
        "target/real-paper-test-{}-{}.docx",
        std::process::id(),
        unique
    ));
    let result = Command::new(env!("CARGO_BIN_EXE_doclatex"))
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .output()
        .expect("failed to run doclatex");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success(),
        "real-paper conversion failed\nstdout:\n{}\nstderr:\n{}",
        stdout,
        stderr
    );
    assert!(
        !stderr.contains("image not found") && !stderr.contains("cannot convert PDF image"),
        "real-paper graphics failed:\n{}",
        stderr
    );

    let file = fs::File::open(&output).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let media: Vec<String> = (0..archive.len())
        .filter_map(|index| {
            let name = archive.by_index(index).ok()?.name().to_string();
            (name.starts_with("word/media/") && !name.ends_with('/')).then_some(name)
        })
        .collect();
    assert_eq!(
        media.len(),
        8,
        "expected all eight figures referenced through graphicspath"
    );

    let mut document = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut document)
        .unwrap();
    assert!(
        document.contains("GeoAggregator applies"),
        "xspace should separate a macro from the following word"
    );
    assert!(
        !document.contains("GeoAggregator \u{a0}"),
        "xspace should not duplicate an explicit nonbreaking space"
    );
    fs::remove_file(output).unwrap();
}
