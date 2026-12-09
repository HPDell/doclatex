# DocLaTeX guide for coding agents

## Project overview

DocLaTeX (`doclatex` 0.1.0) is a Rust command-line program that converts LaTeX source for scholarly documents directly into Microsoft Word `.docx` files. It does not invoke a LaTeX engine or BibTeX. Instead, it implements its own lexer, macro expander, document parser, bibliography processor, math-to-OMML converter, and OOXML writer.

The implementation supports a substantial but incomplete LaTeX subset. Unsupported control sequences and unsupported math commands are generally discarded with a warning rather than causing conversion to fail; ordinary text in their groups is still parsed when possible. Some environments, such as `tikzpicture`, and the lists of figures/tables are explicitly skipped. Do not describe the tool as a complete TeX implementation.

The repository is a single Cargo binary package using Rust edition 2021. There is no library target, web service, plugin system, or long-running runtime. `README.md` contains the English user documentation and `README.zh-Hans.md` is its Simplified Chinese counterpart; keep their feature and limitation descriptions synchronized. The source remains the authoritative description of current behavior.

### Key configuration files

- `Cargo.toml`: package metadata, the sole direct dependency, and Cargo profiles. Development builds disable debuginfo; release builds use `opt-level = 2` and no debuginfo.
- `Cargo.lock`: tracked dependency lockfile; keep it updated when dependencies change.
- `.gitignore`: ignores only `/target`. Example `.aux` and `.docx` files are tracked, not globally ignored.
- `.github/workflows/ci.yml`: GitHub Actions CI checks formatting, compiles all targets, builds the binary, and runs unit tests on stable Rust across Linux, macOS, and Windows. It runs on pushes to `master` and `ci/*` branches and on pull requests targeting `master`; the example integration tests are not run because they require external PDF conversion tools.
- There is no `rust-toolchain` file, minimum supported Rust version declaration, rustfmt configuration, Clippy configuration, or release/deployment configuration.

The only direct Rust dependency is `zip` version 2 with default features disabled and the `deflate` feature enabled. XML and image metadata are handled with hand-written code rather than XML or image libraries.

## Source layout and responsibilities

All Rust code is under `src/` and is wired together as private modules of the binary in `src/main.rs`.

- `src/main.rs`: CLI parsing, path handling, working-directory setup, the two-pass compile orchestration, warning reporting, and final DOCX creation.
- `src/token.rs`: TeX tokens, category codes, and the line-lazy lexer. Lazy lexing matters because catcode changes such as `\makeatletter` must affect characters later in the same source stream.
- `src/engine.rs`: mutable compilation `State`, macro meanings and arguments, counters, conditionals, file inclusion, class/package loading, options, and the native-command table. This is the TeX expansion layer.
- `src/parse.rs`: conversion of expanded tokens into the document model. It handles headings, paragraphs, inline styles, environments, lists, floats, tables, graphics, references, citations, glossaries, theorem environments, and display-math boundaries. It also contains image sizing and PDF-to-SVG conversion helpers.
- `src/math.rs`: LaTeX math parser and direct emission of Office Math Markup Language (OMML) strings. It covers constructs including fractions, radicals, scripts, operators, delimiters, accents, matrices, cases, aligned rows, and user macros in math. Structural commands map directly to OMML elements; alphabets, styles, `\mathchoice`, and similar commands recursively apply their semantics to parsed math nodes.
- `src/model.rs`: the intermediate representation shared by parsing and output. `Document` contains `Block` values; paragraphs and other containers contain `Inline` values. Math is already OMML at this layer. Labels and warnings are also carried here.
- `src/auxiliary.rs`: reading and writing the project-specific `.aux` representation for labels, citations, bibliography files, and bibliography style. The source filename avoids the Windows-reserved device name `AUX`.
- `src/bib.rs`: internal BibTeX-file parser, citation ordering and compression, label generation, and entry formatting for numeric, alpha, and author-year styles. It resolves `\bibliographystyle` files and also supports manually written `thebibliography` content through the parser.
- `src/bst.rs`: bounded interpreter for BibTeX bibliography-style stack programs. It executes local `.bst` files to control entry sorting, names, citation labels, and formatted `.bbl` content, with warnings and built-in fallback handled by `bib.rs`.
- `src/docx.rs`: OOXML string generation and ZIP packaging. It writes the document, relationships, styles, numbering, footnotes, settings, properties, content types, and media parts. Cross-references, equation sequence numbers, and the table of contents use Word fields with cached text.

Unit tests are inline `#[cfg(test)]` modules in the source files. `tests/examples.rs` contains two end-to-end tests whose LaTeX inputs and assets come only from `examples/`: the compact demo and the multi-file *Attention Is All You Need* project. Each test copies the examples to a unique temporary directory before invoking the CLI, so checked-in `.aux` and `.docx` outputs are not modified.

`examples/demo.tex` is the compact feature demonstration. It uses `refs.bib`, `pixel.png`, and `vector.pdf`; its checked-in `demo.aux` and `demo.docx` are example outputs, not automatically compared golden files. `examples/attention-is-all-you-need/` is a larger multi-file example with a custom `.sty`, local graphics, recursive `\input` files, and a checked-in `.docx`.

## Build and run commands

Use normal Cargo workflows from the repository root:

```sh
cargo build
cargo test
cargo fmt --check
```

Format changes with `cargo fmt`. Build an optimized local binary with:

```sh
cargo build --release
```

The resulting executable is `target/release/doclatex`; the debug executable is `target/debug/doclatex` after `cargo build` or `cargo run`. No exact Rust toolchain is pinned by the repository.

CLI usage is:

```text
doclatex <input.tex> [-o <output.docx>] [-v]
doclatex --help
doclatex --version
```

`--output` is the long form of `-o`. Without it, output is the input path with a `.docx` extension. `-v`/`--verbose` enables per-operation progress on standard error: token activity during expansion, token percentages during parsing, files during bibliography resolution, and blocks/package parts during DOCX generation. It updates in place on a terminal and falls back to throttled plain lines when redirected; warnings and the final output path are printed regardless of this flag. Relative input and output paths are resolved against the caller's original working directory. The input and output must be different files.

To run the demo without modifying the tracked example outputs, copy its inputs to a temporary directory:

```sh
tmpdir=$(mktemp -d)
cp examples/demo.tex examples/refs.bib examples/pixel.png examples/vector.pdf "$tmpdir"/
cargo run -- "$tmpdir/demo.tex" --output "$tmpdir/result.docx"
# Inspect "$tmpdir/result.docx" and "$tmpdir/demo.aux" before removing the directory.
```

This demo includes a PDF figure, so it needs either `pdftocairo` or `mutool` on `PATH`. PNG, JPEG, and SVG handling does not invoke those converters. PDF conversion uses only the first page, tries `pdftocairo -svg` first, falls back to `mutool draw`, and uses a temporary SVG file.

## Runtime architecture and invariants

A compile is a single process with two full expansion/parse passes:

1. `main` reads the root `.tex` file, resolves input/output paths, and changes the process working directory to the input file's parent directory.
2. A fresh `State` and `Expander` expand the source. The expander lazily lexes source, executes user macros and primitives, executes local `.sty`/`.cls` source rather than merely scanning definitions, and leaves parser-native commands in the token stream. Class/package output is isolated from the document. Each definition file has a 100000-step and 100000-output-token budget; exhaustion rolls back its state and output and emits a warning. Successfully loaded files cannot permanently override parser-native commands internally, while later user redefinitions in the document body remain effective. Grouping currently restores category codes, not the complete TeX macro/register scope model.
3. `parse_document` builds the first `Document`. The program writes the sibling `.aux`, then resolves bibliography entries.
4. The `.aux` is read back. A second fresh `State` expands and parses the original source with the first-pass labels available, while carrying forward the bibliography state. Bibliography resolution and `.aux` writing happen again.
5. `docx::write_docx_with_progress` renders the second document and overwrites/creates the requested output; `docx::write_docx` remains the non-reporting wrapper. Warnings are sorted and deduplicated before being printed to stderr; undefined-reference warnings from the completed second pass are filtered out. Fatal errors are printed with a `doclatex:` prefix and exit status 1.

Preserve this two-pass behavior when changing numbering, labels, citations, or macro state. Do not accidentally reuse the first-pass `State` in the second pass.

File lookup is path-sensitive:

- The root input's directory becomes the process working directory.
- Nested `\input`, package, and class lookup considers the current source file's directory, the working directory, and colon-separated directories in `TEXINPUTS`.
- Graphics and bibliography paths are resolved in the job-directory context established by `main`. Graphics lookup tries the literal path first, then each directory declared by `\graphicspath`, and finally supported extensions when the filename has none. Bibliography-style lookup checks the job directory and `BSTINPUTS`; successfully executed `.bst` output takes precedence over the built-in entry formatter.
- The `.aux` path is always the input path with its extension replaced by `.aux`, regardless of `-o`.

The DOCX writer emits Word fields marked dirty and enables `updateFields` in settings. Cached values are still written into the document. Visual verification in Word or another compatible editor may require updating fields, especially for the table of contents and page references.

## Development conventions

- Follow standard `rustfmt` formatting and the existing Rust naming conventions: `snake_case` functions/modules, `CamelCase` types, and uppercase constants.
- Match the existing module-level `//!` documentation and large section-comment style where useful. Most implementation code is intentionally direct and lightly commented.
- Keep the stages separate: tokenization in `token.rs`, expansion and mutable TeX state in `engine.rs`, document semantics in `parse.rs`, shared data types in `model.rs`, and Word packaging in `docx.rs`.
- A new parser-handled control sequence may need to be added to `is_native` in `engine.rs` so expansion does not consume or alter it. Add its semantics in `parse.rs`, reuse or extend model variants, and add corresponding OOXML rendering. Standard LaTeX/amsmath commands already understood by `math.rs` are additionally protected by `is_math_native`, preventing package definitions from reducing them to low-level typesetting fragments. Math-specific behavior belongs in `math.rs`.
- The expander and parser use token vectors and cursor positions extensively. When consuming, restoring, or splicing tokens, preserve group balance, source ordering, and unconsumed input.
- Nonfatal unsupported constructs and missing assets generally use `State::warn` and conversion continues. Reserve returned errors for failures that prevent the requested compile from completing. Keep warning messages consistent with the existing lowercase style.
- OOXML and OMML are assembled as strings. Escape dynamic text and attributes with the existing helpers, preserve namespace prefixes, and keep relationship IDs, content-type declarations, bookmark names, and media filenames synchronized with the parts actually written.
- Avoid introducing another XML/ZIP stack without a concrete need; the current writer and its tests assume direct string generation and `zip::ZipWriter`.

The current codebase compiles and tests successfully but emits existing compiler warnings, primarily for unused fields, variants, variables, and methods. Do not claim a warning-free build or make an unrelated warning cleanup part of a focused change. There is no configured `clippy -D warnings` gate.

## Testing instructions

Run the full suite after changes:

```sh
cargo test
cargo fmt --check
```

There are currently 82 unit tests, all in `src/main.rs`'s module tree. They cover lexer behavior, macro expansion, recursive class/package loading, expansion rollback, native-command restoration, category-code grouping, counters, math OMML fragments, parser edge cases, text accents and glue consumption, context-sensitive `xspace` spacing, image lookup through `\graphicspath`, image sizing, auxiliary data, manual-bibliography preservation across passes, citation optional arguments, bibliography formatting, bounded BST execution (including conditionals, loops, sorting, name formatting, and missing fields), and Word style selection.

The integration tests run by default and read only from `examples/`. They compile both the demo and the multi-file Attention paper through the actual CLI, check expected text and graphics in the generated DOCX packages, and remove their temporary copies after completion. Run them independently with:

```sh
cargo test --test examples
```

Run a focused test by its full test name or a substring, for example:

```sh
cargo test engine::tests::def_with_args
cargo test math::tests::expanded_macros_preserve_math_structure
```

Add tests beside the module being changed, following the existing inline-test pattern. Test at the narrowest useful layer: token assertions for lexing, detokenized expansion for macros, `Document`/`Block`/`Inline` assertions for parsing, OMML substring/structure assertions for math, and OOXML helper or package assertions for Word output.

Unit tests are not sufficient for DOCX writer changes. Also compile a representative example and inspect the resulting archive and XML. At minimum, check that the ZIP is readable, XML parts are well-formed, expected document text/media are present, and relationship/content-type entries agree. Open the document in Word or a compatible editor when layout, fields, numbering, footnotes, or images change. The checked-in `.docx` files are not opened or validated by `cargo test`.

For tests that read or write files, use unique temporary directories and clean them up, as the engine tests do. Do not run examples in place unless intentionally updating their tracked `.aux` or `.docx` outputs.

## Security and file-safety considerations

- Conversion is not sandboxed. LaTeX input can cause local reads through `\input`, class/package loading, graphics, and bibliography paths. `TEXINPUTS` expands the search scope. Treat documents and custom style/class files as untrusted input when choosing what to compile.
- `filecontents` environments write files using the supplied name in the conversion context. Review path handling carefully before changing this behavior or running untrusted documents.
- The output file and sibling `.aux` are overwritten. Use temporary copies for smoke tests and never overwrite a user's input with the output; `main` explicitly rejects identical input/output paths.
- PDF conversion launches fixed executable names with separate argument arrays, not a shell. Preserve that separation and avoid interpolating document-controlled text into shell commands.
- Preserve XML escaping and anchor sanitization when adding text, links, bookmarks, relationships, or attributes. A syntactically valid ZIP alone does not prove that dynamic content is safely encoded.
- No network service, authentication code, telemetry, or secret-management flow is present in this repository.

## Release and deployment

There is no automated publishing or deployment process. Distribution is currently the Cargo-built native CLI. Use `cargo build --release` for a local optimized artifact. GitHub Actions provides cross-platform build checks, but do not assume crates.io publication, installers, containers, or a server deployment exist unless they are added to the repository and documented here.
