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
    assert!(
        !stderr.contains("cannot execute bibliography style"),
        "tfcad.bst should be executed without the built-in fallback:\n{}",
        stderr
    );
    assert!(
        document.contains("(Brunsdon, Fotheringham, and Charlton"),
        "BST author-year labels should also control in-text citations"
    );
    assert_eq!(
        document.matches("w:val=\"Bibliography\"").count(),
        35,
        "all cited entries should use the bibliography style"
    );
    assert!(
        !document.contains("<w:t>[1] </w:t>"),
        "author-year entries must not receive numeric list labels"
    );
    assert!(
        document.contains("Brunsdon, Chris, A.\u{a0}Stewart\u{a0}Fotheringham, and Martin\u{a0}E.\u{a0}Charlton. 1996."),
        "BST name formatting should preserve the complete author list"
    );
    assert!(
        document.contains(" 28 (4): 281–298. https://doi.org/")
            && document.contains("10.1111/j.1538-4632.1996.tb00936.x"),
        "BST volume, issue, pages, and DOI formatting should be retained"
    );
    assert!(
        document.contains(
            "<w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\">Geographical Analysis</w:t>"
        ),
        "emphasized journal names in BST output should remain italic"
    );
    fs::remove_file(output).unwrap();
}
