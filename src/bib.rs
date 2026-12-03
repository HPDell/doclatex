//! BibTeX engine: .bib parsing, citation label generation, bibliography
//! rendering in several styles (plain/unsrt/alpha/abbrv, IEEE-like numeric,
//! and author-year for natbib).

use crate::model::{BibItem, FontFamily, Inline};
use crate::progress::Progress;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BibStyle {
    Plain,
    Unsrt,
    Alpha,
    Abbrv,
    Ieeetr,
    Apalike,
    Authoryear,
}

impl BibStyle {
    pub fn from_name(s: &str) -> BibStyle {
        match s {
            "unsrt" => BibStyle::Unsrt,
            "alpha" => BibStyle::Alpha,
            "abbrv" => BibStyle::Abbrv,
            "ieeetr" | "IEEEtran" | "plainnat" | "unsrtnat" => BibStyle::Ieeetr,
            "apalike" | "agsm" | "dcu" | "kluwer" => BibStyle::Apalike,
            "authoryear" => BibStyle::Authoryear,
            _ => BibStyle::Plain,
        }
    }
    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            BibStyle::Plain | BibStyle::Unsrt | BibStyle::Abbrv | BibStyle::Ieeetr
        )
    }

    pub fn is_author_year(&self) -> bool {
        matches!(self, BibStyle::Apalike | BibStyle::Authoryear)
    }
}

#[derive(Clone, Debug)]
pub struct BibEntry {
    pub etype: String,
    pub key: String,
    pub fields: HashMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct BibItemFull {
    pub key: String,
    pub label: String,
    pub number: usize,
    pub content: Vec<Inline>,
    pub anchor: String,
}

#[derive(Debug)]
pub struct BibState {
    pub style: BibStyle,
    pub style_name: String,
    pub files: Vec<String>,
    pub cited: Vec<String>,
    pub nocite_all: bool,
    pub entries: HashMap<String, BibEntry>,
    pub items: Vec<BibItemFull>,
    pub progress: Option<Progress>,
    pub bst_active: bool,
    pub bst_author_year: bool,
    pub warnings: Vec<String>,
}

impl BibState {
    pub fn new() -> BibState {
        BibState {
            style: BibStyle::Plain,
            style_name: "plain".into(),
            files: vec![],
            cited: vec![],
            nocite_all: false,
            entries: HashMap::new(),
            items: vec![],
            progress: None,
            bst_active: false,
            bst_author_year: false,
            warnings: vec![],
        }
    }

    pub fn cite(&mut self, keys: &[String]) {
        for k in keys {
            if k == "*" {
                self.nocite_all = true;
                continue;
            }
            if !self.cited.contains(k) {
                self.cited.push(k.clone());
            }
        }
    }

    pub fn style_name(&self) -> String {
        self.style_name.clone()
    }

    /// Parse .bib files and build bibliography items per the active style.
    pub fn resolve(&mut self, jobname_dir: &std::path::Path) {
        if self.files.is_empty() && !self.items.is_empty() {
            return;
        }
        // Load entries from files (merge; later files override).
        for (index, f) in self.files.iter().enumerate() {
            if let Some(progress) = &self.progress {
                progress.update(index);
            }
            let path = if std::path::Path::new(f).exists() {
                std::path::PathBuf::from(f)
            } else {
                let p = jobname_dir.join(f);
                if p.exists() {
                    p
                } else {
                    let p2 = jobname_dir.join(format!("{}.bib", f));
                    if p2.exists() {
                        p2
                    } else {
                        continue;
                    }
                }
            };
            if let Ok(text) = std::fs::read_to_string(&path) {
                for e in parse_bib(&text) {
                    self.entries.insert(e.key.clone(), e);
                }
            }
            if let Some(progress) = &self.progress {
                progress.update(index + 1);
            }
        }

        let mut keys: Vec<String> = vec![];
        if self.nocite_all {
            let mut all: Vec<String> = self.entries.keys().cloned().collect();
            all.sort();
            keys.extend(all);
        }
        for k in &self.cited {
            if self.entries.contains_key(k) && !keys.contains(k) {
                keys.push(k.clone());
            }
        }

        self.bst_active = false;
        self.bst_author_year = false;
        if let Some(style_path) = find_bst_file(&self.style_name, jobname_dir) {
            let selected: Vec<BibEntry> = keys
                .iter()
                .filter_map(|key| self.entries.get(key).cloned())
                .collect();
            match crate::bst::execute_file(&style_path, &selected) {
                Ok(output) => {
                    self.bst_active = true;
                    self.bst_author_year = output.author_year;
                    self.warnings.extend(output.warnings);
                    self.items = output
                        .items
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let clean_label = item.label.as_deref().map(clean_text);
                            let label = if output.author_year {
                                clean_label.clone().unwrap_or_else(|| "[?]".into())
                            } else if let Some(label) = clean_label {
                                format!("[{}]", label.trim_matches(['[', ']']))
                            } else {
                                format!("[{}]", index + 1)
                            };
                            BibItemFull {
                                key: item.key.clone(),
                                label,
                                number: index + 1,
                                content: bbl_inlines(&item.source),
                                anchor: format!("bibitem-{}", sanitize_anchor(&item.key)),
                            }
                        })
                        .collect();
                    return;
                }
                Err(error) => self.warnings.push(format!(
                    "cannot execute bibliography style {}: {}; using built-in fallback",
                    style_path.display(),
                    error
                )),
            }
        }

        // ordering
        match self.style {
            BibStyle::Unsrt | BibStyle::Ieeetr => {
                // order of citation
                keys.sort_by_key(|k| self.cited.iter().position(|c| c == k).unwrap_or(usize::MAX));
            }
            _ => {
                let mut keys2 = keys.clone();
                keys2.sort_by(|a, b| {
                    let ea = self.entries.get(a).unwrap();
                    let eb = self.entries.get(b).unwrap();
                    let sa = (
                        author_sort(ea).to_lowercase(),
                        year_of(eb).cmp(&year_of(ea)),
                    );
                    let sb = (
                        author_sort(eb).to_lowercase(),
                        year_of(ea).cmp(&year_of(eb)),
                    );
                    // primary: author; tie: year; then title
                    let r = sa.0.cmp(&sb.0);
                    if r != std::cmp::Ordering::Equal {
                        return r;
                    }
                    year_of(ea).cmp(&year_of(eb)).then_with(|| {
                        clean_text(ea.fields.get("title").map(|s| s.as_str()).unwrap_or("")).cmp(
                            &clean_text(eb.fields.get("title").map(|s| s.as_str()).unwrap_or("")),
                        )
                    })
                });
                keys = keys2;
            }
        }

        // numbers & labels
        let mut number_of: HashMap<String, usize> = HashMap::new();
        let mut label_of: HashMap<String, String> = HashMap::new();
        for (i, k) in keys.iter().enumerate() {
            number_of.insert(k.clone(), i + 1);
            let e = self.entries.get(k).unwrap();
            let label = match self.style {
                BibStyle::Alpha => alpha_label(e),
                BibStyle::Apalike | BibStyle::Authoryear => author_year_label(e),
                _ => format!("[{}]", i + 1),
            };
            label_of.insert(k.clone(), label);
        }

        // citation compression table for numeric styles
        self.items = keys
            .iter()
            .map(|k| {
                let e = self.entries.get(k).unwrap();
                BibItemFull {
                    key: k.clone(),
                    label: label_of.get(k).unwrap().clone(),
                    number: *number_of.get(k).unwrap(),
                    content: format_entry(e, self.style),
                    anchor: format!("bibitem-{}", sanitize_anchor(k)),
                }
            })
            .collect();
    }

    pub fn number_of(&self, key: &str) -> Option<usize> {
        self.items.iter().find(|i| i.key == key).map(|i| i.number)
    }

    pub fn label_of(&self, key: &str) -> Option<String> {
        self.items
            .iter()
            .find(|i| i.key == key)
            .map(|i| i.label.clone())
    }

    pub fn citation_author(&self, key: &str) -> Option<String> {
        if self.bst_active && self.bst_author_year {
            if let Some(label) = self.label_of(key) {
                if let Some((authors, _)) = crate::bst::author_year_parts(&label) {
                    return Some(authors.trim().to_string());
                }
            }
        }
        self.entries.get(key).map(short_authors)
    }

    pub fn citation_year(&self, key: &str) -> Option<String> {
        if self.bst_active && self.bst_author_year {
            if let Some(label) = self.label_of(key) {
                if let Some((_, year)) = crate::bst::author_year_parts(&label) {
                    return Some(year.to_string());
                }
            }
        }
        self.entries.get(key).map(year_of)
    }

    /// Render a \cite for keys: "[1,2]" numeric / "[ABC04]" / "(Author, 2024)".
    /// Returns (text, links).
    pub fn render_cite(&self, keys: &[String], textual: bool) -> (String, Vec<(String, String)>) {
        let mut links = vec![];
        let valid: Vec<String> = keys
            .iter()
            .filter(|k| self.items.iter().any(|i| i.key == **k))
            .cloned()
            .collect();
        for k in &valid {
            if let Some(it) = self.items.iter().find(|i| i.key == *k) {
                links.push((format!("#{}", it.anchor), it.label.clone()));
            }
        }
        if valid.is_empty() {
            return ("[?]".to_string(), links);
        }
        if self.bst_active && self.bst_author_year {
            let mut rendered = vec![];
            for key in &valid {
                let Some(item) = self.items.iter().find(|item| item.key == *key) else {
                    continue;
                };
                if let Some((authors, year)) = crate::bst::author_year_parts(&item.label) {
                    rendered.push(if textual {
                        format!("{} ({})", authors.trim(), year)
                    } else {
                        format!("{}, {}", authors.trim(), year)
                    });
                } else {
                    rendered.push(item.label.clone());
                }
            }
            return if textual {
                (rendered.join("; "), links)
            } else {
                (format!("({})", rendered.join("; ")), links)
            };
        }
        if self.style.is_numeric() {
            let mut nums: Vec<usize> = valid.iter().filter_map(|k| self.number_of(k)).collect();
            nums.sort();
            let s = compress_ranges(&nums);
            (format!("[{}]", s), links)
        } else if textual {
            // \citet: Author (Year)
            let mut v = vec![];
            for k in &valid {
                let e = self.entries.get(k).unwrap();
                v.push(format!("{} ({})", short_authors(e), year_of(e)));
            }
            (v.join("; "), links)
        } else {
            // \citep: (Author, Year; Author2, Year2)
            let mut v = vec![];
            for k in &valid {
                let e = self.entries.get(k).unwrap();
                v.push(format!("{}, {}", short_authors(e), year_of(e)));
            }
            (format!("({})", v.join("; ")), links)
        }
    }

    pub fn to_model_items(&self) -> Vec<BibItem> {
        self.items
            .iter()
            .map(|i| BibItem {
                key: i.key.clone(),
                label: if (self.bst_active && self.bst_author_year)
                    || (!self.bst_active && self.style.is_author_year())
                {
                    String::new()
                } else {
                    i.label.clone()
                },
                content: i.content.clone(),
            })
            .collect()
    }
}

fn find_bst_file(style: &str, job_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let style = style.trim();
    if style.is_empty() {
        return None;
    }
    let relative = std::path::Path::new(style);
    let mut candidates = vec![];
    if relative.is_absolute() {
        candidates.push(relative.to_path_buf());
    } else {
        candidates.push(job_dir.join(relative));
        if let Some(paths) = std::env::var_os("BSTINPUTS") {
            for directory in std::env::split_paths(&paths) {
                candidates.push(directory.join(relative));
            }
        }
    }
    let mut expanded = vec![];
    for candidate in candidates {
        if candidate.extension().is_some() {
            expanded.push(candidate);
        } else {
            expanded.push(candidate.with_extension("bst"));
            expanded.push(candidate);
        }
    }
    expanded.into_iter().find(|path| path.is_file())
}

pub fn sanitize_anchor(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.len() > 36 {
        out.truncate(36);
    }
    out
}

/// "[1,2,3]" -> "[1-3]"
fn compress_ranges(nums: &[usize]) -> String {
    let mut out = vec![];
    let mut i = 0;
    while i < nums.len() {
        let mut j = i;
        while j + 1 < nums.len() && nums[j + 1] == nums[j] + 1 {
            j += 1;
        }
        if j - i >= 2 {
            out.push(format!("{}-{}", nums[i], nums[j]));
        } else {
            for k in i..=j {
                out.push(nums[k].to_string());
            }
        }
        i = j + 1;
    }
    out.join(",")
}

// ---------------------------------------------------------------------------
// .bib parsing
// ---------------------------------------------------------------------------

pub fn parse_bib(text: &str) -> Vec<BibEntry> {
    let chars: Vec<char> = text.chars().collect();
    let mut pos = 0;
    let mut entries = vec![];
    let mut strings: HashMap<String, String> = HashMap::new();
    while pos < chars.len() {
        // find '@'
        while pos < chars.len() && chars[pos] != '@' {
            pos += 1;
        }
        if pos >= chars.len() {
            break;
        }
        pos += 1;
        let mut etype = String::new();
        while pos < chars.len() && (chars[pos].is_ascii_alphanumeric()) {
            etype.push(chars[pos]);
            pos += 1;
        }
        let etype_lc = etype.to_lowercase();
        // skip whitespace and comments
        while pos < chars.len() && (chars[pos].is_whitespace() || chars[pos] == '%') {
            if chars[pos] == '%' {
                while pos < chars.len() && chars[pos] != '\n' {
                    pos += 1;
                }
            } else {
                pos += 1;
            }
        }
        if etype_lc == "string" {
            if pos < chars.len() && chars[pos] == '{' {
                pos += 1;
                let (name, val, np) = parse_bib_field(&chars, pos, &strings);
                pos = np;
                if let (Some(n), Some(v)) = (name, val) {
                    strings.insert(n, v);
                }
            }
            continue;
        }
        if etype_lc == "preamble" || etype_lc == "comment" {
            if pos < chars.len() && chars[pos] == '{' {
                let mut depth = 0;
                while pos < chars.len() {
                    if chars[pos] == '{' {
                        depth += 1;
                    } else if chars[pos] == '}' {
                        depth -= 1;
                        if depth == 0 {
                            pos += 1;
                            break;
                        }
                    }
                    pos += 1;
                }
            }
            continue;
        }
        if pos >= chars.len() || chars[pos] != '{' {
            continue;
        }
        pos += 1;
        // entry key up to ','
        let mut key = String::new();
        while pos < chars.len() && chars[pos] != ',' {
            if !chars[pos].is_whitespace() {
                key.push(chars[pos]);
            }
            pos += 1;
        }
        if pos < chars.len() {
            pos += 1; // skip ','
        }
        let mut fields = HashMap::new();
        loop {
            let field_start = pos;
            // skip whitespace
            while pos < chars.len() && chars[pos].is_whitespace() {
                pos += 1;
            }
            if pos >= chars.len() || chars[pos] == '}' {
                if pos < chars.len() {
                    pos += 1;
                }
                break;
            }
            // read field name
            let mut fname = String::new();
            while pos < chars.len()
                && (chars[pos].is_ascii_alphanumeric()
                    || matches!(chars[pos], '-' | '_' | ':' | '+'))
            {
                fname.push(chars[pos]);
                pos += 1;
            }
            while pos < chars.len() && chars[pos].is_whitespace() {
                pos += 1;
            }
            if pos < chars.len() && chars[pos] == '=' {
                pos += 1;
            }
            let (val, np) = parse_bib_value(&chars, pos, &strings);
            pos = np;
            if !fname.is_empty() {
                if let Some(v) = val {
                    fields.insert(fname.to_lowercase(), v);
                }
            }
            // skip whitespace, then ',' or '}'
            while pos < chars.len() && chars[pos].is_whitespace() {
                pos += 1;
            }
            if pos < chars.len() && chars[pos] == ',' {
                pos += 1;
            } else if pos < chars.len() && chars[pos] == '}' {
                pos += 1;
                break;
            } else if pos >= chars.len() {
                break;
            }
            if pos == field_start {
                pos += 1;
            }
        }
        entries.push(BibEntry {
            etype: etype_lc,
            key,
            fields,
        });
    }
    entries
}

fn parse_bib_field(
    chars: &[char],
    mut pos: usize,
    strings: &HashMap<String, String>,
) -> (Option<String>, Option<String>, usize) {
    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    let mut name = String::new();
    while pos < chars.len()
        && (chars[pos].is_ascii_alphanumeric() || matches!(chars[pos], '-' | '_' | ':' | '+'))
    {
        name.push(chars[pos]);
        pos += 1;
    }
    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    if pos < chars.len() && chars[pos] == '=' {
        pos += 1;
    }
    let (val, pos) = parse_bib_value(chars, pos, strings);
    (Some(name), val, pos)
}

/// Parse a value: braced {...} (nested), "quoted", number, or macro name;
/// supports # concatenation.
fn parse_bib_value(
    chars: &[char],
    mut pos: usize,
    strings: &HashMap<String, String>,
) -> (Option<String>, usize) {
    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    let mut out = String::new();
    let mut have = false;
    loop {
        while pos < chars.len() && chars[pos].is_whitespace() {
            pos += 1;
        }
        if pos >= chars.len() {
            break;
        }
        match chars[pos] {
            '{' => {
                pos += 1;
                let mut depth = 1;
                while pos < chars.len() && depth > 0 {
                    if chars[pos] == '{' {
                        depth += 1;
                        out.push('{');
                    } else if chars[pos] == '}' {
                        depth -= 1;
                        if depth > 0 {
                            out.push('}');
                        }
                    } else {
                        out.push(chars[pos]);
                    }
                    pos += 1;
                }
                have = true;
            }
            '"' => {
                pos += 1;
                while pos < chars.len() && chars[pos] != '"' {
                    out.push(chars[pos]);
                    pos += 1;
                }
                pos += 1;
                have = true;
            }
            '0'..='9' => {
                while pos < chars.len() && chars[pos].is_ascii_digit() {
                    out.push(chars[pos]);
                    pos += 1;
                }
                have = true;
            }
            c if c.is_ascii_alphabetic() => {
                let mut name = String::new();
                while pos < chars.len()
                    && (chars[pos].is_ascii_alphanumeric()
                        || matches!(chars[pos], '-' | '_' | ':' | '+'))
                {
                    name.push(chars[pos]);
                    pos += 1;
                }
                if let Some(v) = strings
                    .get(&name.to_lowercase())
                    .or_else(|| strings.get(&name))
                {
                    out.push_str(v);
                } else if let Some(m) = month_name(&name) {
                    out.push_str(m);
                }
                have = true;
            }
            _ => break,
        }
        // # concatenation?
        let mut look = pos;
        while look < chars.len() && chars[look].is_whitespace() {
            look += 1;
        }
        if look < chars.len() && chars[look] == '#' {
            pos = look + 1;
        } else {
            pos = look;
            break;
        }
    }
    if have {
        (Some(out), pos)
    } else {
        (None, pos)
    }
}

fn month_name(m: &str) -> Option<&'static str> {
    Some(match m.to_lowercase().as_str() {
        "jan" => "January",
        "feb" => "February",
        "mar" => "March",
        "apr" => "April",
        "may" => "May",
        "jun" => "June",
        "jul" => "July",
        "aug" => "August",
        "sep" => "September",
        "oct" => "October",
        "nov" => "November",
        "dec" => "December",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Strip LaTeX markup from a field value for display.
pub fn clean_text(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // control word: copy letters then one braced group content
                let mut name = String::new();
                while let Some(&d) = chars.peek() {
                    if d.is_ascii_alphabetic() {
                        name.push(d);
                        chars.next();
                    } else {
                        break;
                    }
                }
                match name.as_str() {
                    "emph" | "textit" | "textbf" | "texttt" | "textsc" | "url" | "href" => {
                        // href: skip first group (url), keep second
                        if name == "href" {
                            skip_braced(&mut chars);
                        }
                        if let Some(&d) = chars.peek() {
                            if d == '{' {
                                out.push_str(&braced_content(&mut chars));
                            }
                        }
                    }
                    "LaTeX" => out.push_str("LaTeX"),
                    "TeX" => out.push_str("TeX"),
                    "" => {
                        // control symbol
                        if let Some(&d) = chars.peek() {
                            if d == '{'
                                || d == '}'
                                || d == '$'
                                || d == '%'
                                || d == '&'
                                || d == '#'
                                || d == '_'
                            {
                                out.push(d);
                                chars.next();
                            }
                        }
                    }
                    _ => {}
                }
            }
            '{' | '}' => {}
            '~' => out.push(' '),
            '$' => {}
            '`' => {
                if chars.peek() == Some(&'`') {
                    chars.next();
                    out.push('“');
                } else {
                    out.push('‘');
                }
            }
            '\'' => {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('”');
                } else {
                    out.push('’');
                }
            }
            '-' => {
                if chars.peek() == Some(&'-') {
                    chars.next();
                    if chars.peek() == Some(&'-') {
                        chars.next();
                        out.push('—');
                    } else {
                        out.push('–');
                    }
                } else {
                    out.push('-');
                }
            }
            c => out.push(c),
        }
    }
    // collapse whitespace
    let mut collapsed = String::new();
    let mut last_ws = false;
    for c in out.chars() {
        if c.is_whitespace() {
            if !last_ws {
                collapsed.push(' ');
            }
            last_ws = true;
        } else {
            collapsed.push(c);
            last_ws = false;
        }
    }
    collapsed.trim().to_string()
}

fn skip_braced(chars: &mut std::iter::Peekable<std::str::Chars>) {
    if chars.peek() == Some(&'{') {
        let _ = braced_content(chars);
    }
}

fn braced_content(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut out = String::new();
    if chars.peek() != Some(&'{') {
        return out;
    }
    chars.next();
    let mut depth = 1;
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                depth += 1;
                out.push('{');
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                out.push('}');
            }
            c => out.push(c),
        }
    }
    clean_text(&out)
}

fn year_of(e: &BibEntry) -> String {
    e.fields.get("year").cloned().unwrap_or_default()
}

fn author_sort(e: &BibEntry) -> String {
    let a = e
        .fields
        .get("author")
        .or_else(|| e.fields.get("editor"))
        .cloned()
        .unwrap_or_default();
    let first = a.split(" and ").next().unwrap_or("");
    if let Some(idx) = first.find(',') {
        first[..idx].trim().to_string()
    } else {
        first.trim().to_string()
    }
}

#[derive(Clone)]
struct Name {
    first: String,
    last: String,
}

fn parse_names(s: &str) -> Vec<Name> {
    s.split(" and ")
        .map(|part| {
            let part = part.trim();
            if let Some(idx) = part.find(',') {
                Name {
                    last: part[..idx].trim().to_string(),
                    first: part[idx + 1..].trim().to_string(),
                }
            } else {
                // "First M. Last"
                let words: Vec<&str> = part.split_whitespace().collect();
                if words.len() <= 1 {
                    Name {
                        first: String::new(),
                        last: part.to_string(),
                    }
                } else {
                    Name {
                        first: words[..words.len() - 1].join(" "),
                        last: words[words.len() - 1].to_string(),
                    }
                }
            }
        })
        .collect()
}

fn initials(first: &str) -> String {
    first
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .map(|c| format!("{}.", c))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_names(names: &[Name], abbrv: bool) -> String {
    let mut parts: Vec<String> = names
        .iter()
        .map(|n| {
            if abbrv {
                let init = initials(&n.first);
                if init.is_empty() {
                    n.last.clone()
                } else {
                    format!("{}, {}", n.last, init)
                }
            } else if n.first.is_empty() {
                n.last.clone()
            } else {
                format!("{} {}", n.first, n.last)
            }
        })
        .collect();
    match parts.len() {
        0 => String::new(),
        1 => parts[0].clone(),
        2 => format!("{} and {}", parts[0], parts[1]),
        _ => {
            let last = parts.pop().unwrap();
            format!("{}, and {}", parts.join(", "), last)
        }
    }
}

pub fn short_authors_pub(e: &BibEntry) -> String {
    short_authors(e)
}

pub fn year_of_pub(e: &BibEntry) -> String {
    year_of(e)
}

fn short_authors(e: &BibEntry) -> String {
    let names = parse_names(
        &e.fields
            .get("author")
            .or_else(|| e.fields.get("editor"))
            .cloned()
            .unwrap_or_default(),
    );
    match names.len() {
        0 => String::new(),
        1 => names[0].last.clone(),
        2 => format!("{} and {}", names[0].last, names[1].last),
        _ => format!("{} et al.", names[0].last),
    }
}

fn alpha_label(e: &BibEntry) -> String {
    let authors = e
        .fields
        .get("author")
        .map(|s| clean_text(s))
        .unwrap_or_default();
    let names = parse_names(&authors);
    let mut lab: String = if names.is_empty() {
        author_sort(e)
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .take(3)
            .collect()
    } else {
        names
            .iter()
            .filter_map(|n| n.last.chars().find(|c| c.is_ascii_alphabetic()))
            .collect()
    };
    let y = year_of(e);
    let yy: String = y.chars().skip(y.len().saturating_sub(2)).collect();
    lab.push_str(&yy);
    if lab.is_empty() {
        "[?]".into()
    } else {
        format!("[{}]", lab)
    }
}

fn author_year_label(e: &BibEntry) -> String {
    format!("{} ({})", short_authors(e), year_of(e))
}

fn bbl_inlines(source: &str) -> Vec<Inline> {
    BblInlineParser::new(source).parse_scope(false, false, false)
}

struct BblInlineParser {
    chars: Vec<char>,
    pos: usize,
}

impl BblInlineParser {
    fn new(source: &str) -> Self {
        Self {
            chars: source.chars().collect(),
            pos: 0,
        }
    }

    fn parse_scope(
        &mut self,
        stop_at_group_end: bool,
        mut italic: bool,
        mut bold: bool,
    ) -> Vec<Inline> {
        let mut out = vec![];
        let mut buf = String::new();
        while self.pos < self.chars.len() {
            let character = self.chars[self.pos];
            match character {
                '}' if stop_at_group_end => {
                    self.pos += 1;
                    break;
                }
                '{' => {
                    flush_bbl_text(&mut out, &mut buf, italic, bold);
                    self.pos += 1;
                    out.extend(self.parse_scope(true, italic, bold));
                }
                '\\' => {
                    flush_bbl_text(&mut out, &mut buf, italic, bold);
                    self.pos += 1;
                    let name = self.read_control_name();
                    match name.as_str() {
                        "emph" | "textit" | "em" if name != "em" => {
                            if let Some(raw) = self.read_raw_group() {
                                let inner =
                                    BblInlineParser::new(&raw).parse_scope(false, false, false);
                                out.push(style_bbl_inlines(inner, true, bold));
                            }
                        }
                        "textbf" => {
                            if let Some(raw) = self.read_raw_group() {
                                let inner =
                                    BblInlineParser::new(&raw).parse_scope(false, false, false);
                                out.push(style_bbl_inlines(inner, italic, true));
                            }
                        }
                        "texttt" => {
                            if let Some(raw) = self.read_raw_group() {
                                let inner =
                                    BblInlineParser::new(&raw).parse_scope(false, false, false);
                                out.push(Inline::Family(FontFamily::Tt, inner));
                            }
                        }
                        "url" | "path" | "nolinkurl" => {
                            if let Some(raw) = self.read_raw_group() {
                                let url = clean_text(&raw);
                                out.push(Inline::Link {
                                    url: url.clone(),
                                    content: vec![Inline::Family(
                                        FontFamily::Tt,
                                        vec![Inline::Text(url)],
                                    )],
                                    external: true,
                                });
                            }
                        }
                        "href" => {
                            let url = self.read_raw_group().map(|url| clean_text(&url));
                            if let Some(raw) = self.read_raw_group() {
                                let inner =
                                    BblInlineParser::new(&raw).parse_scope(false, false, false);
                                if let Some(url) = url {
                                    out.push(Inline::Link {
                                        url,
                                        content: inner,
                                        external: true,
                                    });
                                } else {
                                    out.extend(inner);
                                }
                            }
                        }
                        "enquote" => {
                            if let Some(raw) = self.read_raw_group() {
                                buf.push('“');
                                buf.push_str(&crate::model::inlines_to_text(
                                    &BblInlineParser::new(&raw).parse_scope(false, false, false),
                                ));
                                buf.push('”');
                            }
                        }
                        "natexlab" | "normalfont" | "textrm" | "textup" | "relax" => {
                            if matches!(self.chars.get(self.pos), Some('{')) {
                                if let Some(raw) = self.read_raw_group() {
                                    out.extend(
                                        BblInlineParser::new(&raw).parse_scope(false, false, false),
                                    );
                                }
                            }
                        }
                        "em" | "it" | "itshape" => {
                            italic = true;
                        }
                        "bf" | "bfseries" => bold = true,
                        "rm" | "rmfamily" | "upshape" => {
                            italic = false;
                            bold = false;
                        }
                        "newblock" => buf.push(' '),
                        "'" | "`" | "\"" | "^" | "~" | "=" | "." | "c" | "v" | "H" | "r" | "k"
                        | "d" | "b" | "u" => {
                            let base = self.read_accent_base();
                            buf.push_str(&bbl_accent(&name, &base));
                        }
                        "&" | "%" | "#" | "_" | "{" | "}" => buf.push_str(&name),
                        " " | "@" => buf.push(' '),
                        "LaTeX" => buf.push_str("LaTeX"),
                        "TeX" => buf.push_str("TeX"),
                        _ => {}
                    }
                }
                '~' => {
                    buf.push('\u{00a0}');
                    self.pos += 1;
                }
                '`' => {
                    self.pos += 1;
                    if matches!(self.chars.get(self.pos), Some('`')) {
                        self.pos += 1;
                        buf.push('“');
                    } else {
                        buf.push('‘');
                    }
                }
                '\'' => {
                    self.pos += 1;
                    if matches!(self.chars.get(self.pos), Some('\'')) {
                        self.pos += 1;
                        buf.push('”');
                    } else {
                        buf.push('’');
                    }
                }
                '-' => {
                    self.pos += 1;
                    if matches!(self.chars.get(self.pos), Some('-')) {
                        self.pos += 1;
                        if matches!(self.chars.get(self.pos), Some('-')) {
                            self.pos += 1;
                            buf.push('—');
                        } else {
                            buf.push('–');
                        }
                    } else {
                        buf.push('-');
                    }
                }
                '$' => self.pos += 1,
                c if c.is_whitespace() => {
                    self.pos += 1;
                    if !buf.ends_with(' ') && (!buf.is_empty() || !out.is_empty()) {
                        buf.push(' ');
                    }
                }
                c => {
                    buf.push(c);
                    self.pos += 1;
                }
            }
        }
        flush_bbl_text(&mut out, &mut buf, italic, bold);
        out
    }

    fn read_control_name(&mut self) -> String {
        let mut name = String::new();
        while self
            .chars
            .get(self.pos)
            .is_some_and(|c| c.is_ascii_alphabetic())
        {
            name.push(self.chars[self.pos]);
            self.pos += 1;
        }
        if name.is_empty() && self.pos < self.chars.len() {
            name.push(self.chars[self.pos]);
            self.pos += 1;
        }
        name
    }

    fn read_raw_group(&mut self) -> Option<String> {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
        if self.chars.get(self.pos) != Some(&'{') {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        let mut depth = 1;
        while self.pos < self.chars.len() {
            match self.chars[self.pos] {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        let value = self.chars[start..self.pos].iter().collect();
                        self.pos += 1;
                        return Some(value);
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        None
    }

    fn read_accent_base(&mut self) -> String {
        if let Some(raw) = self.read_raw_group() {
            return raw;
        }
        if self.pos < self.chars.len() {
            let character = self.chars[self.pos];
            self.pos += 1;
            character.to_string()
        } else {
            String::new()
        }
    }
}

fn flush_bbl_text(out: &mut Vec<Inline>, buf: &mut String, italic: bool, bold: bool) {
    if buf.is_empty() {
        return;
    }
    let text = Inline::Text(std::mem::take(buf));
    out.push(match (italic, bold) {
        (true, true) => Inline::BoldItalic(vec![text]),
        (true, false) => Inline::Italic(vec![text]),
        (false, true) => Inline::Bold(vec![text]),
        (false, false) => text,
    });
}

fn style_bbl_inlines(content: Vec<Inline>, italic: bool, bold: bool) -> Inline {
    match (italic, bold) {
        (true, true) => Inline::BoldItalic(content),
        (true, false) => Inline::Italic(content),
        (false, true) => Inline::Bold(content),
        (false, false) => Inline::Group(content),
    }
}

fn bbl_accent(accent: &str, base: &str) -> String {
    let base = clean_text(base);
    let mut chars = base.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let composed = match (accent, first) {
        ("'", 'a') => Some('á'),
        ("'", 'e') => Some('é'),
        ("'", 'i') => Some('í'),
        ("'", 'o') => Some('ó'),
        ("'", 'u') => Some('ú'),
        ("'", 'y') => Some('ý'),
        ("'", 'A') => Some('Á'),
        ("'", 'E') => Some('É'),
        ("'", 'I') => Some('Í'),
        ("'", 'O') => Some('Ó'),
        ("'", 'U') => Some('Ú'),
        ("`", 'a') => Some('à'),
        ("`", 'e') => Some('è'),
        ("`", 'i') => Some('ì'),
        ("`", 'o') => Some('ò'),
        ("`", 'u') => Some('ù'),
        ("\"", 'a') => Some('ä'),
        ("\"", 'e') => Some('ë'),
        ("\"", 'i') => Some('ï'),
        ("\"", 'o') => Some('ö'),
        ("\"", 'u') => Some('ü'),
        ("\"", 'y') => Some('ÿ'),
        ("\"", 'A') => Some('Ä'),
        ("\"", 'O') => Some('Ö'),
        ("\"", 'U') => Some('Ü'),
        ("^", 'a') => Some('â'),
        ("^", 'e') => Some('ê'),
        ("^", 'i') => Some('î'),
        ("^", 'o') => Some('ô'),
        ("^", 'u') => Some('û'),
        ("~", 'a') => Some('ã'),
        ("~", 'n') => Some('ñ'),
        ("~", 'o') => Some('õ'),
        ("~", 'A') => Some('Ã'),
        ("~", 'N') => Some('Ñ'),
        ("~", 'O') => Some('Õ'),
        ("c", 'c') => Some('ç'),
        ("c", 'C') => Some('Ç'),
        ("v", 'c') => Some('č'),
        ("v", 's') => Some('š'),
        ("v", 'z') => Some('ž'),
        ("v", 'C') => Some('Č'),
        ("v", 'S') => Some('Š'),
        ("v", 'Z') => Some('Ž'),
        ("r", 'a') => Some('å'),
        ("r", 'A') => Some('Å'),
        _ => None,
    };
    let mut output = String::new();
    if let Some(character) = composed {
        output.push(character);
    } else {
        output.push(first);
        let mark = match accent {
            "'" => '\u{0301}',
            "`" => '\u{0300}',
            "\"" => '\u{0308}',
            "^" => '\u{0302}',
            "~" => '\u{0303}',
            "=" => '\u{0304}',
            "." => '\u{0307}',
            "u" => '\u{0306}',
            "v" => '\u{030c}',
            "H" => '\u{030b}',
            "c" => '\u{0327}',
            "d" => '\u{0323}',
            "b" => '\u{0331}',
            "r" => '\u{030a}',
            "k" => '\u{0328}',
            _ => return base,
        };
        output.push(mark);
    }
    output.extend(chars);
    output
}

fn format_entry(e: &BibEntry, style: BibStyle) -> Vec<Inline> {
    let mut text = String::new();
    let abbrv = style == BibStyle::Abbrv;
    let author_year = matches!(style, BibStyle::Apalike | BibStyle::Authoryear);
    let f = |k: &str| clean_text(e.fields.get(k).map(|s| s.as_str()).unwrap_or(""));

    let authors = f("author");
    let title = f("title");
    if author_year {
        if !authors.is_empty() {
            text.push_str(&short_authors(e));
            text.push_str(" (");
            text.push_str(&year_of(e));
            text.push_str("). ");
        }
    } else {
        if !authors.is_empty() {
            let names = parse_names(&authors);
            text.push_str(&format_names(&names, abbrv));
            text.push_str(". ");
        }
    }
    match e.etype.as_str() {
        "article" => {
            if !title.is_empty() {
                text.push_str(&title);
                text.push('.');
            }
            let journal = f("journal");
            if !journal.is_empty() {
                text.push(' ');
                text.push_str(&journal);
            }
            let vol = f("volume");
            let num = f("number");
            if !vol.is_empty() {
                text.push_str(&format!(", vol. {}", vol));
                if !num.is_empty() {
                    text.push_str(&format!("({})", num));
                }
            } else if !num.is_empty() {
                text.push_str(&format!(", no. {}", num));
            }
            let pages = f("pages");
            if !pages.is_empty() {
                let p = pages.replace("--", "–");
                text.push_str(&format!(", pp. {}", p));
            }
            if !author_year {
                let y = year_of(e);
                if !y.is_empty() {
                    text.push_str(&format!(", {}", y));
                }
            }
            text.push('.');
        }
        "book" | "proceedings" | "manual" | "report" => {
            if !title.is_empty() {
                text.push_str(&title);
                text.push('.');
            }
            let publisher = f("publisher");
            let school = f("school");
            let inst = f("institution");
            let org = f("organization");
            let addr = f("address");
            if !publisher.is_empty() {
                text.push(' ');
                text.push_str(&publisher);
            } else if !school.is_empty() {
                text.push(' ');
                text.push_str(&school);
            } else if !inst.is_empty() {
                text.push(' ');
                text.push_str(&inst);
            } else if !org.is_empty() {
                text.push(' ');
                text.push_str(&org);
            }
            if !addr.is_empty() {
                if !publisher.is_empty()
                    || !school.is_empty()
                    || !inst.is_empty()
                    || !org.is_empty()
                {
                    text.push_str(", ");
                }
                text.push_str(&addr);
            }
            if !author_year {
                let y = year_of(e);
                if !y.is_empty() {
                    text.push_str(&format!(", {}", y));
                }
            }
            text.push('.');
        }
        "inproceedings" | "incollection" | "conference" => {
            if !title.is_empty() {
                text.push_str(&title);
                text.push('.');
            }
            let book = f("booktitle");
            if !book.is_empty() {
                text.push_str(" In ");
                text.push_str(&book);
            }
            let publisher = f("publisher");
            let addr = f("address");
            if !publisher.is_empty() {
                text.push_str(&format!(", {}", publisher));
            }
            if !addr.is_empty() {
                text.push_str(&format!(", {}", addr));
            }
            let pages = f("pages");
            if !pages.is_empty() {
                text.push_str(&format!(", pp. {}", pages.replace("--", "–")));
            }
            if !author_year {
                let y = year_of(e);
                if !y.is_empty() {
                    text.push_str(&format!(", {}", y));
                }
            }
            text.push('.');
        }
        "phdthesis" | "mastersthesis" => {
            if !title.is_empty() {
                text.push_str(&title);
                text.push('.');
            }
            let school = f("school");
            if !school.is_empty() {
                text.push(' ');
                text.push_str(&school);
            }
            if !author_year {
                let y = year_of(e);
                if !y.is_empty() {
                    text.push_str(&format!(", {}", y));
                }
            }
            text.push('.');
        }
        "misc" | "online" | "webpage" => {
            if !title.is_empty() {
                text.push_str(&title);
                text.push('.');
            }
            let how = f("howpublished");
            if !how.is_empty() {
                text.push(' ');
                text.push_str(&how);
            }
            let note = f("note");
            if !note.is_empty() {
                text.push(' ');
                text.push_str(&note);
            }
            let url = f("url");
            if !url.is_empty() {
                text.push(' ');
                text.push_str(&url);
            }
            if !author_year {
                let y = year_of(e);
                if !y.is_empty() {
                    text.push_str(&format!(", {}", y));
                }
            }
            text.push('.');
        }
        _ => {
            if !title.is_empty() {
                text.push_str(&title);
                text.push('.');
            }
            let note = f("note");
            if !note.is_empty() {
                text.push(' ');
                text.push_str(&note);
            }
            if !author_year {
                let y = year_of(e);
                if !y.is_empty() {
                    text.push_str(&format!(", {}", y));
                }
            }
            text.push('.');
        }
    }
    vec![Inline::Text(text)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_bib() {
        let src = r#"
@article{knuth1984,
  author  = "Knuth, Donald E. and others",
  title   = {Literate Programming},
  journal = {The Computer Journal},
  volume  = {27},
  number  = {2},
  pages   = {97--111},
  year    = 1984
}
@string{journal-physics = "Journal of Physics"}
@misc{x1, howpublished = journal-physics # " Online"}
"#;
        let entries = parse_bib(src);
        assert_eq!(entries.len(), 2);
        let e = &entries[0];
        assert_eq!(e.fields["title"], "Literate Programming");
        assert_eq!(e.fields["year"], "1984");
        let e2 = &entries[1];
        assert_eq!(e2.fields["howpublished"], "Journal of Physics Online");
    }

    #[test]
    fn hyphenated_fields_and_invalid_tokens_cannot_stall_parser() {
        let entries = parse_bib(
            r#"@article{sample,
               article-number = {104271},
               unique-id = {WOS:000579860600013},
               title = {A title}
            }
            @article{invalid, title = %invalid, author = {Alice A}}"#,
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].fields["article-number"], "104271");
        assert_eq!(entries[0].fields["unique-id"], "WOS:000579860600013");
        assert_eq!(entries[0].fields["title"], "A title");
        assert_eq!(entries[1].fields["author"], "Alice A");
    }

    #[test]
    fn style_labels_and_cite() {
        let mut bs = BibState::new();
        bs.entries = parse_bib(
            r#"@article{a, author={Alice A}, title={T1}, journal={J}, year={2020}}
               @article{b, author={Bob B}, title={T2}, journal={J}, year={2021}}
               @article{c, author={Carol C}, title={T3}, journal={J}, year={2022}}"#,
        )
        .into_iter()
        .map(|e| (e.key.clone(), e))
        .collect();
        bs.files = vec![];
        bs.cited = vec!["a".into(), "b".into(), "c".into()];
        bs.resolve(std::path::Path::new("."));
        let (txt, _) = bs.render_cite(&["a".into(), "b".into(), "c".into()], false);
        assert_eq!(txt, "[1-3]");
        let (txt, _) = bs.render_cite(&["c".into(), "a".into()], false);
        assert_eq!(txt, "[1,3]");
    }

    #[test]
    fn alpha_style() {
        let mut bs = BibState::new();
        bs.style = BibStyle::Alpha;
        bs.entries =
            parse_bib(r#"@article{a, author={Alice A}, title={T1}, journal={J}, year={2020}}"#)
                .into_iter()
                .map(|e| (e.key.clone(), e))
                .collect();
        bs.cited = vec!["a".into()];
        bs.resolve(std::path::Path::new("."));
        assert_eq!(bs.label_of("a").unwrap(), "[A20]");
    }
}
