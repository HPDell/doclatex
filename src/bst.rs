//! BibTeX bibliography-style (.bst) parser and stack-machine interpreter.

use crate::bib::BibEntry;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

const MAX_STEPS: usize = 5_000_000;
const MAX_LOOP_ITERATIONS: usize = 100_000;

#[derive(Clone, Debug)]
pub struct BstItem {
    pub key: String,
    pub label: Option<String>,
    pub source: String,
}

#[derive(Clone, Debug)]
pub struct BstOutput {
    pub items: Vec<BstItem>,
    pub author_year: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
enum Token {
    Word(String),
    Name(String),
    Text(String),
    Int(i32),
    Open,
    Close,
}

type Code = Rc<Vec<Instruction>>;

#[derive(Clone, Debug)]
enum Instruction {
    Push(Value),
    Word(String),
}

#[derive(Clone, Debug)]
enum Value {
    Int(i32),
    Text(String),
    Missing,
    Name(String),
    Code(Code),
}

#[derive(Clone, Debug)]
struct RuntimeEntry {
    data: BibEntry,
    integers: HashMap<String, i32>,
    strings: HashMap<String, String>,
}

struct Machine {
    entries: Vec<RuntimeEntry>,
    globals: HashMap<String, Value>,
    functions: HashMap<String, Code>,
    stack: Vec<Value>,
    current: Option<usize>,
    output: String,
    warnings: Vec<String>,
    steps: usize,
}

pub fn execute_file(path: &Path, entries: &[BibEntry]) -> Result<BstOutput, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read bibliography style {}: {}", path.display(), e))?;
    execute(&source, entries)
}

pub fn execute(source: &str, entries: &[BibEntry]) -> Result<BstOutput, String> {
    let tokens = tokenize(source)?;
    let mut machine = Machine {
        entries: entries
            .iter()
            .cloned()
            .map(|data| RuntimeEntry {
                data,
                integers: HashMap::new(),
                strings: HashMap::new(),
            })
            .collect(),
        globals: HashMap::new(),
        functions: HashMap::new(),
        stack: vec![],
        current: None,
        output: String::new(),
        warnings: vec![],
        steps: 0,
    };
    machine.run(&tokens)?;
    Ok(parse_bbl(&machine.output, machine.warnings))
}

fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = vec![];
    let mut pos = 0;
    while pos < chars.len() {
        match chars[pos] {
            c if c.is_whitespace() => pos += 1,
            '%' => {
                while pos < chars.len() && chars[pos] != '\n' {
                    pos += 1;
                }
            }
            '{' => {
                tokens.push(Token::Open);
                pos += 1;
            }
            '}' => {
                tokens.push(Token::Close);
                pos += 1;
            }
            '"' => {
                pos += 1;
                let mut text = String::new();
                let mut closed = false;
                while pos < chars.len() {
                    if chars[pos] == '"' {
                        pos += 1;
                        closed = true;
                        break;
                    }
                    text.push(chars[pos]);
                    pos += 1;
                }
                if !closed {
                    return Err("unterminated string in bibliography style".into());
                }
                tokens.push(Token::Text(text));
            }
            '\'' => {
                pos += 1;
                let word = read_word(&chars, &mut pos);
                if word.is_empty() {
                    return Err("missing name after quote in bibliography style".into());
                }
                tokens.push(Token::Name(word));
            }
            '#' => {
                pos += 1;
                let word = read_word(&chars, &mut pos);
                let value = word
                    .parse::<i32>()
                    .map_err(|_| format!("invalid integer #{word} in bibliography style"))?;
                tokens.push(Token::Int(value));
            }
            _ => {
                let word = read_word(&chars, &mut pos);
                if word.is_empty() {
                    return Err(format!(
                        "unexpected character '{}' in bibliography style",
                        chars[pos]
                    ));
                }
                tokens.push(Token::Word(word));
            }
        }
    }
    Ok(tokens)
}

fn read_word(chars: &[char], pos: &mut usize) -> String {
    let mut word = String::new();
    while *pos < chars.len()
        && !chars[*pos].is_whitespace()
        && !matches!(chars[*pos], '{' | '}' | '"' | '%' | '\'')
    {
        word.push(chars[*pos]);
        *pos += 1;
    }
    word
}

impl Machine {
    fn run(&mut self, tokens: &[Token]) -> Result<(), String> {
        let mut pos = 0;
        while pos < tokens.len() {
            self.tick()?;
            let command = match &tokens[pos] {
                Token::Word(word) => word.as_str(),
                _ => return Err("expected a top-level bibliography style command".into()),
            };
            pos += 1;
            match command {
                "ENTRY" => {
                    read_name_block(tokens, &mut pos)?;
                    let integers = read_name_block(tokens, &mut pos)?;
                    let strings = read_name_block(tokens, &mut pos)?;
                    for entry in &mut self.entries {
                        for name in &integers {
                            entry.integers.insert(name.clone(), 0);
                        }
                        for name in &strings {
                            entry.strings.insert(name.clone(), String::new());
                        }
                    }
                }
                "INTEGERS" => {
                    for name in read_name_block(tokens, &mut pos)? {
                        self.globals.insert(name, Value::Int(0));
                    }
                }
                "STRINGS" => {
                    for name in read_name_block(tokens, &mut pos)? {
                        self.globals.insert(name, Value::Text(String::new()));
                    }
                }
                "FUNCTION" => {
                    let names = read_name_block(tokens, &mut pos)?;
                    let name = names
                        .first()
                        .ok_or_else(|| "FUNCTION requires a name".to_string())?;
                    let code = read_code(tokens, &mut pos)?;
                    self.functions.insert(name.clone(), code);
                }
                "MACRO" => {
                    let names = read_name_block(tokens, &mut pos)?;
                    let name = names
                        .first()
                        .ok_or_else(|| "MACRO requires a name".to_string())?;
                    let value_code = read_code(tokens, &mut pos)?;
                    let value = match value_code.as_slice() {
                        [Instruction::Push(Value::Text(value))] => value.clone(),
                        _ => return Err("MACRO requires a string value".into()),
                    };
                    self.globals.insert(name.clone(), Value::Text(value));
                }
                "READ" => {}
                "EXECUTE" => {
                    let code = read_code(tokens, &mut pos)?;
                    self.current = None;
                    self.execute_code(&code)?;
                }
                "ITERATE" | "REVERSE" => {
                    let code = read_code(tokens, &mut pos)?;
                    self.stack.clear();
                    if command == "ITERATE" {
                        for index in 0..self.entries.len() {
                            self.current = Some(index);
                            self.execute_code(&code)?;
                        }
                    } else {
                        for index in (0..self.entries.len()).rev() {
                            self.current = Some(index);
                            self.execute_code(&code)?;
                        }
                    }
                    self.current = None;
                }
                "SORT" => {
                    self.entries.sort_by(|a, b| {
                        a.strings
                            .get("sort.key$")
                            .cloned()
                            .unwrap_or_default()
                            .cmp(&b.strings.get("sort.key$").cloned().unwrap_or_default())
                    });
                }
                other => return Err(format!("unsupported top-level BST command {other}")),
            }
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            Err("bibliography style exceeded its execution budget".into())
        } else {
            Ok(())
        }
    }

    fn execute_code(&mut self, code: &[Instruction]) -> Result<(), String> {
        for instruction in code {
            self.tick()?;
            match instruction {
                Instruction::Push(value) => self.stack.push(value.clone()),
                Instruction::Word(word) => self.execute_word(word)?,
            }
        }
        Ok(())
    }

    fn execute_word(&mut self, word: &str) -> Result<(), String> {
        if let Some(code) = self.functions.get(word).cloned() {
            return self.execute_code(&code);
        }
        if self.execute_builtin(word)? {
            return Ok(());
        }
        if let Some(value) = self.globals.get(word).cloned() {
            self.stack.push(value);
            return Ok(());
        }
        if word == "global.max$" || word == "entry.max$" {
            self.stack.push(Value::Int(100_000));
            return Ok(());
        }
        if self.current.is_some() {
            let value = self.entry_value(word);
            self.stack.push(value);
            return Ok(());
        }
        Err(format!("unknown BST command or variable {word}"))
    }

    fn execute_builtin(&mut self, word: &str) -> Result<bool, String> {
        match word {
            "skip$" => {}
            "pop$" => {
                self.pop()?;
            }
            "duplicate$" => {
                let value = self
                    .stack
                    .last()
                    .cloned()
                    .ok_or_else(|| "stack underflow in duplicate$".to_string())?;
                self.stack.push(value);
            }
            "swap$" => {
                if self.stack.len() < 2 {
                    return Err("stack underflow in swap$".into());
                }
                let len = self.stack.len();
                self.stack.swap(len - 1, len - 2);
            }
            ":=" => {
                let name = match self.pop()? {
                    Value::Name(name) => name,
                    _ => return Err(":= requires a quoted variable name".into()),
                };
                let value = self.pop()?;
                self.assign(name, value)?;
            }
            "*" => {
                let right = self.pop()?.into_string();
                let left = self.pop()?.into_string();
                self.stack.push(Value::Text(left + &right));
            }
            "+" | "-" => {
                let right = self.pop()?.into_int()?;
                let left = self.pop()?.into_int()?;
                self.stack.push(Value::Int(if word == "+" {
                    left + right
                } else {
                    left - right
                }));
            }
            "=" | ">" | "<" => {
                let right = self.pop()?;
                let left = self.pop()?;
                let ordering = match (&left, &right) {
                    (Value::Int(a), Value::Int(b)) => a.cmp(b),
                    _ => left.into_string().cmp(&right.into_string()),
                };
                let result = match word {
                    "=" => ordering == std::cmp::Ordering::Equal,
                    ">" => ordering == std::cmp::Ordering::Greater,
                    "<" => ordering == std::cmp::Ordering::Less,
                    _ => unreachable!(),
                };
                self.stack.push(Value::Int(result as i32));
            }
            "empty$" => {
                let empty = match self.pop()? {
                    Value::Missing => true,
                    Value::Text(text) => text.trim().is_empty(),
                    _ => false,
                };
                self.stack.push(Value::Int(empty as i32));
            }
            "missing$" => {
                let missing = matches!(self.pop()?, Value::Missing);
                self.stack.push(Value::Int(missing as i32));
            }
            "if$" => {
                let otherwise = self.pop()?;
                let then = self.pop()?;
                let condition = self.pop()?.into_int()?;
                self.execute_branch(if condition != 0 { then } else { otherwise })?;
            }
            "while$" => {
                let body = self.pop()?;
                let condition = self.pop()?;
                let mut iterations = 0;
                loop {
                    self.execute_branch(condition.clone())?;
                    if self.pop()?.into_int()? == 0 {
                        break;
                    }
                    self.execute_branch(body.clone())?;
                    iterations += 1;
                    if iterations > MAX_LOOP_ITERATIONS {
                        return Err("bibliography style while$ loop exceeded its budget".into());
                    }
                }
            }
            "write$" => {
                let text = self.pop()?.into_string();
                self.output.push_str(&text);
            }
            "newline$" => self.output.push('\n'),
            "warning$" => {
                let warning = self.pop()?.into_string();
                self.warnings.push(warning);
            }
            "add.period$" => {
                let text = self.pop()?.into_string();
                self.stack.push(Value::Text(add_period(&text)));
            }
            "int.to.str$" => {
                let value = self.pop()?.into_int()?;
                self.stack.push(Value::Text(value.to_string()));
            }
            "int.to.chr$" => {
                let value = self.pop()?.into_int()?;
                let character = char::from_u32(value.max(0) as u32).unwrap_or('\0');
                self.stack.push(Value::Text(character.to_string()));
            }
            "chr.to.int$" => {
                let text = self.pop()?.into_string();
                let value = text.chars().next().unwrap_or('\0') as i32;
                self.stack.push(Value::Int(value));
            }
            "substring$" => {
                let length = self.pop()?.into_int()?;
                let start = self.pop()?.into_int()?;
                let text = self.pop()?.into_string();
                self.stack
                    .push(Value::Text(substring(&text, start, length)));
            }
            "text.length$" | "width$" => {
                let text = self.pop()?.into_string();
                let length = text.chars().filter(|c| !matches!(c, '{' | '}')).count();
                self.stack.push(Value::Int(length as i32));
            }
            "change.case$" => {
                let mode = self.pop()?.into_string();
                let text = self.pop()?.into_string();
                self.stack.push(Value::Text(change_case(&text, &mode)));
            }
            "purify$" => {
                let text = self.pop()?.into_string();
                self.stack.push(Value::Text(purify(&text)));
            }
            "num.names$" => {
                let text = self.pop()?.into_string();
                self.stack.push(Value::Int(split_names(&text).len() as i32));
            }
            "format.name$" => {
                let pattern = self.pop()?.into_string();
                let index = self.pop()?.into_int()?;
                let text = self.pop()?.into_string();
                self.stack
                    .push(Value::Text(format_name(&text, index, &pattern)));
            }
            "cite$" => {
                let key = self
                    .entries
                    .get(
                        self.current
                            .ok_or_else(|| "cite$ used outside an entry".to_string())?,
                    )
                    .map(|entry| entry.data.key.clone())
                    .unwrap_or_default();
                self.stack.push(Value::Text(key));
            }
            "type$" => {
                let etype = self
                    .entries
                    .get(
                        self.current
                            .ok_or_else(|| "type$ used outside an entry".to_string())?,
                    )
                    .map(|entry| entry.data.etype.clone())
                    .unwrap_or_default();
                self.stack.push(Value::Text(etype));
            }
            "call.type$" => {
                let etype = self
                    .entries
                    .get(
                        self.current
                            .ok_or_else(|| "call.type$ used outside an entry".to_string())?,
                    )
                    .map(|entry| entry.data.etype.clone())
                    .unwrap_or_else(|| "misc".into());
                let function = if self.functions.contains_key(&etype) {
                    etype
                } else {
                    "misc".into()
                };
                let code = self
                    .functions
                    .get(&function)
                    .cloned()
                    .ok_or_else(|| format!("BST entry function {function} is not defined"))?;
                self.execute_code(&code)?;
            }
            "preamble$" => self.stack.push(Value::Text(String::new())),
            "quote$" => self.stack.push(Value::Text("\"".into())),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn execute_branch(&mut self, value: Value) -> Result<(), String> {
        match value {
            Value::Code(code) => self.execute_code(&code),
            Value::Name(name) => self.execute_word(&name),
            _ => Err("expected a function body or quoted function name".into()),
        }
    }

    fn pop(&mut self) -> Result<Value, String> {
        self.stack.pop().ok_or_else(|| "BST stack underflow".into())
    }

    fn entry_value(&self, name: &str) -> Value {
        let Some(entry) = self.current.and_then(|index| self.entries.get(index)) else {
            return Value::Missing;
        };
        if let Some(value) = entry.integers.get(name) {
            return Value::Int(*value);
        }
        if let Some(value) = entry.strings.get(name) {
            return Value::Text(value.clone());
        }
        match entry.data.fields.get(name) {
            Some(value) if !value.is_empty() => Value::Text(value.clone()),
            Some(_) => Value::Text(String::new()),
            None => Value::Missing,
        }
    }

    fn assign(&mut self, name: String, value: Value) -> Result<(), String> {
        if self.globals.contains_key(&name) || self.current.is_none() {
            self.globals.insert(name, value);
            return Ok(());
        }
        let entry = self
            .current
            .and_then(|index| self.entries.get_mut(index))
            .ok_or_else(|| "entry variable assignment outside an entry".to_string())?;
        match value {
            Value::Int(value) => {
                entry.integers.insert(name, value);
            }
            value => {
                entry.strings.insert(name, value.into_string());
            }
        }
        Ok(())
    }
}

impl Value {
    fn into_string(self) -> String {
        match self {
            Value::Text(text) => text,
            Value::Int(value) => value.to_string(),
            Value::Missing => String::new(),
            Value::Name(name) => name,
            Value::Code(_) => String::new(),
        }
    }

    fn into_int(self) -> Result<i32, String> {
        match self {
            Value::Int(value) => Ok(value),
            _ => Err("expected an integer on the BST stack".into()),
        }
    }
}

fn read_name_block(tokens: &[Token], pos: &mut usize) -> Result<Vec<String>, String> {
    let code = read_code(tokens, pos)?;
    code.iter()
        .map(|instruction| match instruction {
            Instruction::Word(word) => Ok(word.clone()),
            _ => Err("expected a name in the BST declaration".into()),
        })
        .collect()
}

fn read_code(tokens: &[Token], pos: &mut usize) -> Result<Code, String> {
    if !matches!(tokens.get(*pos), Some(Token::Open)) {
        return Err("expected an opening brace in bibliography style".into());
    }
    *pos += 1;
    let mut code = vec![];
    while let Some(token) = tokens.get(*pos) {
        match token {
            Token::Close => {
                *pos += 1;
                return Ok(Rc::new(code));
            }
            Token::Open => {
                code.push(Instruction::Push(Value::Code(read_code(tokens, pos)?)));
            }
            Token::Word(word) => {
                code.push(Instruction::Word(word.clone()));
                *pos += 1;
            }
            Token::Name(name) => {
                code.push(Instruction::Push(Value::Name(name.clone())));
                *pos += 1;
            }
            Token::Text(text) => {
                code.push(Instruction::Push(Value::Text(text.clone())));
                *pos += 1;
            }
            Token::Int(value) => {
                code.push(Instruction::Push(Value::Int(*value)));
                *pos += 1;
            }
        }
    }
    Err("unterminated function body in bibliography style".into())
}

fn add_period(text: &str) -> String {
    let trimmed = text.trim_end();
    let last = trimmed
        .chars()
        .rev()
        .find(|c| !matches!(c, '}' | '\'' | '"'));
    if matches!(last, Some('.' | '?' | '!')) {
        text.to_string()
    } else {
        format!("{text}.")
    }
}

fn substring(text: &str, start: i32, length: i32) -> String {
    let chars: Vec<char> = text.chars().collect();
    if length <= 0 || chars.is_empty() {
        return String::new();
    }
    let first = if start > 0 {
        start as usize - 1
    } else if start < 0 {
        chars.len().saturating_sub(start.unsigned_abs() as usize)
    } else {
        return String::new();
    };
    chars
        .into_iter()
        .skip(first)
        .take(length as usize)
        .collect()
}

fn change_case(text: &str, mode: &str) -> String {
    let mut output = String::new();
    let mut depth = 0i32;
    let mut seen_text = false;
    for character in text.chars() {
        match character {
            '{' => {
                depth += 1;
                output.push(character);
            }
            '}' => {
                depth -= 1;
                output.push(character);
            }
            c if depth == 0 => {
                if mode == "u" {
                    if !seen_text && c.is_alphabetic() {
                        output.extend(c.to_uppercase());
                        seen_text = true;
                    } else {
                        output.push(c);
                    }
                } else if c.is_alphabetic() {
                    if mode == "t" && !seen_text {
                        output.extend(c.to_uppercase());
                    } else {
                        output.extend(c.to_lowercase());
                    }
                    seen_text = true;
                } else {
                    output.push(c);
                }
            }
            c => output.push(c),
        }
    }
    output
}

fn purify(text: &str) -> String {
    let mut output = String::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                if chars.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    while chars.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                        chars.next();
                    }
                }
            }
            c if c.is_alphanumeric() || c.is_whitespace() => output.push(c),
            _ => {}
        }
    }
    output
}

#[derive(Default)]
struct PersonName {
    first: String,
    von: String,
    last: String,
    junior: String,
}

fn split_names(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut names = vec![];
    let mut start = 0;
    let mut depth = 0i32;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0
            && index + 5 <= chars.len()
            && chars[index..index + 5] == [' ', 'a', 'n', 'd', ' ']
        {
            names.push(
                chars[start..index]
                    .iter()
                    .collect::<String>()
                    .trim()
                    .to_string(),
            );
            index += 5;
            start = index;
        } else {
            index += 1;
        }
    }
    if start < chars.len() || names.is_empty() {
        names.push(chars[start..].iter().collect::<String>().trim().to_string());
    }
    names.into_iter().filter(|name| !name.is_empty()).collect()
}

fn parse_person(text: &str) -> PersonName {
    let comma_parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if comma_parts.len() >= 2 {
        return PersonName {
            last: comma_parts[0].to_string(),
            first: if comma_parts.len() >= 3 {
                comma_parts[2..].join(", ")
            } else {
                comma_parts[1].to_string()
            },
            junior: if comma_parts.len() >= 3 {
                comma_parts[1].to_string()
            } else {
                String::new()
            },
            von: String::new(),
        };
    }
    let words = split_name_words(text);
    if words.is_empty() {
        return PersonName::default();
    }
    let last = words.last().cloned().unwrap_or_default();
    let first = words[..words.len() - 1].join(" ");
    PersonName {
        first,
        last,
        ..PersonName::default()
    }
}

fn split_name_words(text: &str) -> Vec<String> {
    let mut words = vec![];
    let mut current = String::new();
    let mut depth = 0i32;
    for character in text.chars() {
        match character {
            '{' => {
                depth += 1;
                current.push(character);
            }
            '}' => {
                depth -= 1;
                current.push(character);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn format_name(text: &str, index: i32, pattern: &str) -> String {
    let names = split_names(text);
    if index <= 0 || index as usize > names.len() {
        return String::new();
    }
    let person = parse_person(&names[index as usize - 1]);
    format_name_pattern(pattern, &person)
}

fn format_name_pattern(pattern: &str, person: &PersonName) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut output = String::new();
    let mut pos = 0;
    while pos < chars.len() {
        if chars[pos] != '{' {
            output.push(chars[pos]);
            pos += 1;
            continue;
        }
        let start = pos + 1;
        let mut depth = 1;
        pos += 1;
        while pos < chars.len() && depth > 0 {
            match chars[pos] {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            pos += 1;
        }
        let end = pos.saturating_sub(1);
        if depth != 0 {
            break;
        }
        let template: String = chars[start..end]
            .iter()
            .filter(|c| !matches!(c, '{' | '}'))
            .collect();
        if template_has_field(&template) {
            let expanded = expand_name_fields(&template, person);
            if name_fields_available(&template, person) {
                output.push_str(&expanded);
            }
        } else {
            output.push_str(&template);
        }
    }
    output
}

fn template_has_field(template: &str) -> bool {
    ["ff", "vv", "ll", "jj", "f", "v", "l", "j"]
        .iter()
        .any(|field| template.contains(field))
}

fn name_fields_available(template: &str, person: &PersonName) -> bool {
    let fields = [
        ("ff", &person.first),
        ("vv", &person.von),
        ("ll", &person.last),
        ("jj", &person.junior),
    ];
    for (field, value) in fields {
        if template.contains(field) {
            return !value.is_empty();
        }
    }
    if template.contains('f') {
        return !person.first.is_empty();
    }
    if template.contains('v') {
        return !person.von.is_empty();
    }
    if template.contains('l') {
        return !person.last.is_empty();
    }
    if template.contains('j') {
        return !person.junior.is_empty();
    }
    true
}

fn expand_name_fields(template: &str, person: &PersonName) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut output = String::new();
    let mut pos = 0;
    while pos < chars.len() {
        let rest = &template[pos..];
        let mut matched = false;
        for (field, value) in [
            ("ff", person.first.clone()),
            ("vv", person.von.clone()),
            ("ll", person.last.clone()),
            ("jj", person.junior.clone()),
        ] {
            if rest.starts_with(field) {
                if matches!(field, "ff" | "vv") {
                    output.push_str(&value.split_whitespace().collect::<Vec<_>>().join("~"));
                } else {
                    output.push_str(&value);
                }
                pos += field.len();
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        match chars[pos] {
            'f' => output.push_str(&initials(&person.first)),
            'v' => output.push_str(&person.von),
            'l' => output.push_str(&person.last),
            'j' => output.push_str(&person.junior),
            c => output.push(c),
        }
        pos += 1;
    }
    output
}

fn initials(text: &str) -> String {
    split_name_words(text)
        .iter()
        .filter_map(|word| word.chars().find(|c| c.is_alphabetic()))
        .map(|c| format!("{c}."))
        .collect::<Vec<_>>()
        .join("~")
}

fn parse_bbl(output: &str, warnings: Vec<String>) -> BstOutput {
    let mut items = vec![];
    let mut pos = 0;
    while let Some(found) = output[pos..].find("\\bibitem") {
        let start = pos + found + "\\bibitem".len();
        let (label, after_label) = if output[start..].starts_with('[') {
            match take_delimited(output, start, '[', ']') {
                Some((label, next)) => (Some(label), next),
                None => break,
            }
        } else {
            (None, start)
        };
        let Some((key, content_start)) = take_delimited(output, after_label, '{', '}') else {
            break;
        };
        let content_end = output[content_start..]
            .find("\\bibitem")
            .map(|next| content_start + next)
            .or_else(|| {
                output[content_start..]
                    .find("\\end{thebibliography}")
                    .map(|next| content_start + next)
            })
            .unwrap_or(output.len());
        items.push(BstItem {
            key: key.trim().to_string(),
            label,
            source: output[content_start..content_end].trim().to_string(),
        });
        pos = content_end;
    }
    let author_year = !items.is_empty()
        && items
            .iter()
            .all(|item| item.label.as_deref().and_then(author_year_parts).is_some());
    BstOutput {
        items,
        author_year,
        warnings,
    }
}

fn take_delimited(text: &str, start: usize, open: char, close: char) -> Option<(String, usize)> {
    let mut chars = text[start..].char_indices();
    let (_, first) = chars.next()?;
    if first != open {
        return None;
    }
    let mut depth = 1;
    let mut braces = 0i32;
    for (offset, character) in chars {
        if open == '[' {
            match character {
                '{' => braces += 1,
                '}' => braces -= 1,
                _ => {}
            }
        }
        if braces > 0 {
            continue;
        }
        if character == open {
            depth += 1;
        } else if character == close {
            depth -= 1;
            if depth == 0 {
                let content_start = start + open.len_utf8();
                let content_end = start + offset;
                return Some((
                    text[content_start..content_end].to_string(),
                    start + offset + close.len_utf8(),
                ));
            }
        }
    }
    None
}

pub fn author_year_parts(label: &str) -> Option<(&str, &str)> {
    let open = label.rfind('(')?;
    if !label.ends_with(')') || open == 0 {
        return None;
    }
    Some((&label[..open], &label[open + 1..label.len() - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_bst_functions_conditionals_and_entry_output() {
        let source = r#"
            ENTRY { author title year } { } { label }
            INTEGERS { before.all }
            STRINGS { s }
            FUNCTION {init} { #0 'before.all := }
            FUNCTION {article} {
              "\bibitem[" write$
              author write$
              "(" write$ year write$ ")" write$
              "]{" write$ cite$ write$ "}" write$ newline$
              author 's :=
              s empty$ { "Anonymous" } { s } if$
              write$ ". " write$ title write$ " " write$ year write$ "." write$
            }
            FUNCTION {misc} { article }
            EXECUTE {init}
            READ
            ITERATE {call.type$}
        "#;
        let entries =
            crate::bib::parse_bib("@article{a, author={Doe, Jane}, title={A Title}, year={2024}}");
        let result = execute(source, &entries).unwrap();
        assert!(result.author_year);
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].key, "a");
        assert_eq!(result.items[0].label.as_deref(), Some("Doe, Jane(2024)"));
        assert_eq!(result.items[0].source, "Doe, Jane. A Title 2024.");
    }

    #[test]
    fn executes_sorting_name_formatting_loops_and_missing_fields() {
        let source = r#"
            ENTRY { author title year } { remaining } { sort.key$ names }
            FUNCTION {year.label} {
              year missing$ { "(n.d.)" } { "(" year ")" * * } if$
            }
            FUNCTION {count.names} {
              author num.names$ 'remaining :=
              "" 'names :=
              { remaining #0 > }
              { names remaining int.to.str$ * 'names :=
                remaining #1 - 'remaining := }
              while$
              names
            }
            FUNCTION {misc} {
              "\bibitem[" write$
              author #1 "{ll}" format.name$ write$
              year.label write$ "]{" write$ cite$ write$ "}" write$ newline$
              author #1 "{ff~}{vv~}{ll}" format.name$ write$ ". " write$
              title write$ ". " write$ count.names write$
            }
            FUNCTION {article} { misc }
            FUNCTION {presort} { author 'sort.key$ := }
            READ
            ITERATE {presort}
            SORT
            ITERATE {call.type$}
        "#;
        let entries = crate::bib::parse_bib(
            r#"
            @article{z, author={de la Cruz, Juan and Smith, Ana}, title={Second}, year={2024}}
            @misc{a, author={Doe, Jane}, title={First}}
            "#,
        );
        let result = execute(source, &entries).unwrap();
        assert_eq!(result.items.len(), 2);
        assert_eq!(result.items[0].key, "a");
        assert_eq!(result.items[0].label.as_deref(), Some("Doe(n.d.)"));
        assert_eq!(result.items[0].source, "Jane~Doe. First. 1");
        assert_eq!(result.items[1].key, "z");
        assert_eq!(result.items[1].label.as_deref(), Some("de la Cruz(2024)"));
        assert_eq!(result.items[1].source, "Juan~de la Cruz. Second. 21");
    }
}
