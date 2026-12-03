use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

struct ExampleOutput {
    directory: PathBuf,
    document: PathBuf,
    stderr: String,
}

impl Drop for ExampleOutput {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn copy_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn compile_example(name: &str, input: &str) -> ExampleOutput {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = root.join(format!(
        "target/example-test-{}-{}-{}",
        name,
        std::process::id(),
        unique
    ));
    copy_tree(&root.join("examples"), &directory);

    let document = directory.join(format!("{name}.docx"));
    let result = Command::new(env!("CARGO_BIN_EXE_doclatex"))
        .arg(directory.join(input))
        .arg("--output")
        .arg(&document)
        .output()
        .expect("failed to run doclatex");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert!(
        result.status.success(),
        "example conversion failed\nstdout:\n{}\nstderr:\n{}",
        stdout,
        stderr
    );
    ExampleOutput {
        directory,
        document,
        stderr,
    }
}

impl ExampleOutput {
    fn document_xml(&self) -> String {
        let file = fs::File::open(&self.document).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut document = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut document)
            .unwrap();
        document
    }

    fn media_names(&self) -> Vec<String> {
        let file = fs::File::open(&self.document).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        (0..archive.len())
            .filter_map(|index| {
                let name = archive.by_index(index).ok()?.name().to_string();
                (name.starts_with("word/media/") && !name.ends_with('/')).then_some(name)
            })
            .collect()
    }
}

#[test]
fn compiles_demo_example() {
    let output = compile_example("demo", "demo.tex");
    assert!(
        !output.stderr.contains("image not found")
            && !output.stderr.contains("cannot convert PDF image"),
        "demo graphics failed:\n{}",
        output.stderr
    );
    let document = output.document_xml();
    assert!(document.contains("DocLaTeX Feature Demonstration"));
    assert!(document.contains("Hello LaTeX, user!"));
    assert!(document.contains("Application Programming Interface"));
    assert!(document.contains("Knuth"));
    let media = output.media_names();
    assert!(media.iter().any(|name| name.ends_with(".png")));
    assert!(media.iter().any(|name| name.ends_with(".svg")));
}

#[test]
fn compiles_multifile_attention_example() {
    let output = compile_example("attention", "attention-is-all-you-need/ms.tex");
    assert!(
        !output.stderr.contains("image not found")
            && !output.stderr.contains("cannot convert PDF image"),
        "attention graphics failed:\n{}",
        output.stderr
    );
    let document = output.document_xml();
    assert!(document.contains("Attention Is All You Need"));
    assert!(document.contains("Scaled Dot-Product Attention"));
    assert!(document.contains("anaphora resolution"));
    let media = output.media_names();
    assert!(media.iter().any(|name| name.ends_with(".png")));
    assert!(media.iter().any(|name| name.ends_with(".svg")));
}
