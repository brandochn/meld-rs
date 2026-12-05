//! Extract `tr!(...)` message ids from meld-rs sources into a gettext POT.
//!
//! The tool walks `src/**/*.rs`, collects every `tr!("literal")`, and adds the
//! fixed strings declared in `config.toml` that reach `tr!` through a helper or
//! an array. `--check` compares the generated template with `po/meld-rs.pot`
//! ignoring `#:` location lines, so line-number shifts do not break CI.

use anyhow::{bail, Context, Result};
use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;

/// Fixed timestamp so the generated POT is byte-reproducible.
const POT_DATE: &str = "1970-01-01 00:00+0000";

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    wrappers: Vec<Wrapper>,
    #[serde(default)]
    arrays: Vec<ArraySource>,
    #[serde(default)]
    extra: Vec<ExtraMsgid>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    allow_dynamic: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wrapper {
    name: String,
    #[serde(default)]
    args: Vec<usize>,
    #[serde(default)]
    options_arg: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArraySource {
    file: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtraMsgid {
    value: String,
    source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Site {
    file: String,
    line: usize,
}

#[derive(Debug)]
struct DynamicSite {
    file: String,
    line: usize,
    function: Option<String>,
}

#[derive(Default)]
struct Extracted {
    msgids: BTreeMap<String, BTreeSet<Site>>,
    dynamic: Vec<DynamicSite>,
}

impl Extracted {
    fn add(&mut self, value: String, file: &str, line: usize) {
        if value.is_empty() {
            return;
        }
        self.msgids.entry(value).or_default().insert(Site {
            file: file.to_string(),
            line,
        });
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let config = load_config()?;
    let mut check = false;
    let mut output: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => check = true,
            "--output" => {
                i += 1;
                let Some(path) = args.get(i) else {
                    bail!("--output requires a path");
                };
                output = Some(PathBuf::from(path));
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }
    if !check && output.is_none() {
        bail!("usage: extract-msgids --output <pot> | --check");
    }

    let extracted = extract(&config)?;
    report_dynamic(&extracted, &config);
    let generated = render_pot(&extracted);

    if check {
        check_pot(&generated)?;
        eprintln!("POT is up to date ({} msgids)", extracted.msgids.len());
    }
    if let Some(path) = output {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create {}", parent.display()))?;
            }
        }
        std::fs::write(&path, generated).with_context(|| format!("write {}", path.display()))?;
        eprintln!(
            "wrote {} msgids to {}",
            extracted.msgids.len(),
            path.display()
        );
    }
    Ok(())
}

fn load_config() -> Result<Config> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.toml");
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parse {}", path.display()))
}

fn extract(config: &Config) -> Result<Extracted> {
    let mut out = Extracted::default();
    let mut found_wrappers: BTreeSet<String> = BTreeSet::new();
    let mut found_arrays: BTreeSet<(String, String)> = BTreeSet::new();
    let mut found_extras: BTreeSet<String> = BTreeSet::new();

    let src_dir = repo_root().join("src");
    for path in rust_sources(&src_dir)? {
        let relative = path
            .strip_prefix(&src_dir)
            .map_err(|_| anyhow::anyhow!("{} is outside {}", path.display(), src_dir.display()))?;
        let rel = format!("src/{}", relative.to_string_lossy().replace('\\', "/"));
        if rel.ends_with("_tests.rs") || rel.contains("fuzz_tests") {
            continue;
        }
        let text = std::fs::read_to_string(&path).with_context(|| format!("read {rel}"))?;
        let tokens = TokenStream::from_str(&text)
            .map_err(|error| anyhow::anyhow!("tokenize {rel}: {error}"))?;
        let all: Vec<TokenTree> = tokens.into_iter().collect();

        walk_for_tr(&all, &rel, &text, test_module_start(&text), &mut out);

        for wrapper in &config.wrappers {
            extract_wrapper(
                &all,
                &rel,
                wrapper,
                &config.exclude,
                &mut out,
                &mut found_wrappers,
            );
        }

        for array in config.arrays.iter().filter(|array| array.file == rel) {
            let group = find_array_initializer(&all, &array.name)
                .with_context(|| format!("array '{}' not found in {}", array.name, rel))?;
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            for (value, line) in collect_string_literals(&inner) {
                if accept_array_literal(&value, &config.exclude) {
                    out.add(value, &rel, line);
                }
            }
            found_arrays.insert((array.file.clone(), array.name.clone()));
        }

        if config.extra.iter().any(|extra| extra.source == rel) {
            let literals = collect_string_literals(&all);
            for extra in config.extra.iter().filter(|extra| extra.source == rel) {
                let mut matched = false;
                for (value, line) in &literals {
                    if value == &extra.value {
                        out.add(value.clone(), &rel, *line);
                        matched = true;
                    }
                }
                if matched {
                    found_extras.insert(extra.value.clone());
                }
            }
        }
    }

    for wrapper in &config.wrappers {
        if !found_wrappers.contains(&wrapper.name) {
            bail!(
                "configured wrapper '{}' was not found in src/",
                wrapper.name
            );
        }
    }
    for array in &config.arrays {
        if !found_arrays.contains(&(array.file.clone(), array.name.clone())) {
            bail!(
                "configured array '{}' was not found in {}",
                array.name,
                array.file
            );
        }
    }
    for extra in &config.extra {
        if !found_extras.contains(&extra.value) {
            bail!(
                "configured extra msgid {:?} was not found in {}",
                extra.value,
                extra.source
            );
        }
    }

    Ok(out)
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_sources(src_dir: &Path) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in
            std::fs::read_dir(dir).with_context(|| format!("read dir {}", dir.display()))?
        {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    walk(src_dir, &mut files)?;
    files.sort();
    Ok(files)
}

/// Test modules are conventionally at the end of the file, so skipping from the
/// first `#[cfg(test)]` line to EOF avoids extracting test-only strings.
fn test_module_start(text: &str) -> Option<usize> {
    text.lines()
        .position(|line| line.contains("#[cfg(test)]"))
        .map(|index| index + 1)
}

fn walk_for_tr(
    tokens: &[TokenTree],
    file: &str,
    text: &str,
    test_from: Option<usize>,
    out: &mut Extracted,
) {
    let mut i = 0;
    while i < tokens.len() {
        if let TokenTree::Ident(ident) = &tokens[i] {
            if ident == "tr" && i + 2 < tokens.len() {
                if let TokenTree::Punct(punct) = &tokens[i + 1] {
                    if punct.as_char() == '!' {
                        if let TokenTree::Group(group) = &tokens[i + 2] {
                            if group.delimiter() == Delimiter::Parenthesis {
                                handle_tr_call(ident, group, file, text, test_from, out);
                            }
                        }
                    }
                }
            }
        }
        if let TokenTree::Group(group) = &tokens[i] {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            walk_for_tr(&inner, file, text, test_from, out);
        }
        i += 1;
    }
}

fn handle_tr_call(
    ident: &proc_macro2::Ident,
    group: &Group,
    file: &str,
    text: &str,
    test_from: Option<usize>,
    out: &mut Extracted,
) {
    let line = ident.span().start().line;
    if test_from.is_some_and(|start| line >= start) {
        return;
    }
    let inner: Vec<TokenTree> = group.stream().into_iter().collect();
    let literal = match inner.first() {
        Some(TokenTree::Literal(literal)) => decode_rust_string(&literal.to_string())
            .map(|value| (value, literal.span().start().line)),
        _ => None,
    };
    match literal {
        Some((value, literal_line)) => out.add(value, file, literal_line),
        None => out.dynamic.push(DynamicSite {
            file: file.to_string(),
            line,
            function: enclosing_function(text, line),
        }),
    }
}

fn enclosing_function(text: &str, line: usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let end = line.min(lines.len());
    for index in (0..end).rev() {
        let current = lines[index];
        if let Some(pos) = current.find("fn ") {
            let name: String = current[pos + 3..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn extract_wrapper(
    tokens: &[TokenTree],
    file: &str,
    wrapper: &Wrapper,
    exclude: &[String],
    out: &mut Extracted,
    found: &mut BTreeSet<String>,
) {
    let mut i = 0;
    while i < tokens.len() {
        if let TokenTree::Ident(ident) = &tokens[i] {
            if ident == wrapper.name.as_str() && i + 1 < tokens.len() {
                if let TokenTree::Group(group) = &tokens[i + 1] {
                    if group.delimiter() == Delimiter::Parenthesis {
                        let args = split_args(group);
                        for &pos in &wrapper.args {
                            if let Some(arg) = args.get(pos) {
                                if let Some((value, line)) = first_string_literal(arg) {
                                    out.add(value, file, line);
                                }
                            }
                        }
                        if let Some(pos) = wrapper.options_arg {
                            if let Some(arg) = args.get(pos) {
                                for (value, line) in collect_string_literals(arg) {
                                    if accept_array_literal(&value, exclude) {
                                        out.add(value, file, line);
                                    }
                                }
                            }
                        }
                        found.insert(wrapper.name.clone());
                    }
                }
            }
        }
        if let TokenTree::Group(group) = &tokens[i] {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            extract_wrapper(&inner, file, wrapper, exclude, out, found);
        }
        i += 1;
    }
}

fn split_args(group: &Group) -> Vec<Vec<TokenTree>> {
    let mut args = Vec::new();
    let mut current = Vec::new();
    for token in group.stream() {
        if let TokenTree::Punct(punct) = &token {
            if punct.as_char() == ',' {
                args.push(std::mem::take(&mut current));
                continue;
            }
        }
        current.push(token);
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn first_string_literal(tokens: &[TokenTree]) -> Option<(String, usize)> {
    for token in tokens {
        match token {
            TokenTree::Literal(literal) => {
                if let Some(value) = decode_rust_string(&literal.to_string()) {
                    return Some((value, literal.span().start().line));
                }
            }
            TokenTree::Group(group) => {
                let inner: Vec<TokenTree> = group.stream().into_iter().collect();
                if let Some(found) = first_string_literal(&inner) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn collect_string_literals(tokens: &[TokenTree]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for token in tokens {
        match token {
            TokenTree::Literal(literal) => {
                if let Some(value) = decode_rust_string(&literal.to_string()) {
                    out.push((value, literal.span().start().line));
                }
            }
            TokenTree::Group(group) => {
                let inner: Vec<TokenTree> = group.stream().into_iter().collect();
                out.extend(collect_string_literals(&inner));
            }
            _ => {}
        }
    }
    out
}

fn find_array_initializer(tokens: &[TokenTree], name: &str) -> Option<Group> {
    let mut i = 0;
    while i < tokens.len() {
        if let TokenTree::Ident(ident) = &tokens[i] {
            if ident == name {
                if let Some(group) = initializer_after(tokens, i) {
                    return Some(group);
                }
            }
        }
        if let TokenTree::Group(group) = &tokens[i] {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            if let Some(found) = find_array_initializer(&inner, name) {
                return Some(found);
            }
        }
        i += 1;
    }
    None
}

fn initializer_after(tokens: &[TokenTree], ident_index: usize) -> Option<Group> {
    let mut i = ident_index + 1;
    while i < tokens.len() {
        match &tokens[i] {
            TokenTree::Punct(punct) if punct.as_char() == '=' => {
                let mut j = i + 1;
                while j < tokens.len() {
                    match &tokens[j] {
                        TokenTree::Punct(punct) if punct.as_char() == '&' => j += 1,
                        TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket => {
                            return Some(group.clone());
                        }
                        _ => break,
                    }
                }
                return None;
            }
            TokenTree::Punct(punct) if punct.as_char() == ';' => return None,
            _ => i += 1,
        }
    }
    None
}

/// Drops action names, accelerator strings and lowercase ids so only UI text
/// from the configured arrays survives.
fn accept_array_literal(value: &str, exclude: &[String]) -> bool {
    if value.is_empty() || value.starts_with('<') {
        return false;
    }
    if exclude.iter().any(|entry| entry == value) {
        return false;
    }
    let Some(first) = value.chars().next() else {
        return false;
    };
    if first.is_ascii_lowercase() {
        let is_path_or_id = value.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_' || c == '-'
        });
        if is_path_or_id {
            return false;
        }
    }
    true
}

fn decode_rust_string(literal: &str) -> Option<String> {
    let literal = literal.trim();
    if literal.starts_with("b\"")
        || literal.starts_with("br")
        || literal.starts_with("c\"")
        || literal.starts_with("cr")
    {
        return None;
    }
    if let Some(rest) = literal.strip_prefix('r') {
        return decode_raw_string(rest);
    }
    decode_quoted_string(literal)
}

fn decode_raw_string(rest: &str) -> Option<String> {
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    let rest = &rest[hashes..];
    let body = rest.strip_prefix('"')?;
    let closing = format!("\"{}", "#".repeat(hashes));
    let body = body.strip_suffix(&closing)?;
    Some(body.to_string())
}

fn decode_quoted_string(literal: &str) -> Option<String> {
    let body = literal.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            '0' => out.push('\0'),
            'x' => {
                let high = chars.next()?;
                let low = chars.next()?;
                let value = u8::from_str_radix(&format!("{high}{low}"), 16).ok()?;
                if !value.is_ascii() {
                    return None;
                }
                out.push(value as char);
            }
            'u' => {
                if chars.next()? != '{' {
                    return None;
                }
                let mut hex = String::new();
                loop {
                    let next = chars.next()?;
                    if next == '}' {
                        break;
                    }
                    hex.push(next);
                }
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            '\n' => skip_horizontal_whitespace(&mut chars),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                skip_horizontal_whitespace(&mut chars);
            }
            other => out.push(other),
        }
    }
    Some(out)
}

/// Rust removes the escaped newline and the spaces/tabs that start the next
/// line; a second newline is a real character and must be kept.
fn skip_horizontal_whitespace(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(&next) = chars.peek() {
        if next == ' ' || next == '\t' {
            chars.next();
        } else {
            break;
        }
    }
}

fn po_escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\u{0b}' => out.push_str("\\v"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn render_pot(extracted: &Extracted) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Translation template for meld-rs.");
    let _ = writeln!(
        out,
        "# Generated by tools/extract-msgids; do not edit manually."
    );
    let _ = writeln!(out, "msgid \"\"");
    let _ = writeln!(out, "msgstr \"\"");
    let header = [
        "Project-Id-Version: meld-rs".to_string(),
        "Report-Msgid-Bugs-To: https://github.com/brandochn/meld-rs/issues".to_string(),
        format!("POT-Creation-Date: {POT_DATE}"),
        format!("PO-Revision-Date: {POT_DATE}"),
        "Last-Translator: meld-rs contributors".to_string(),
        "Language-Team: meld-rs contributors".to_string(),
        "Language: en".to_string(),
        "MIME-Version: 1.0".to_string(),
        "Content-Type: text/plain; charset=UTF-8".to_string(),
        "Content-Transfer-Encoding: 8bit".to_string(),
    ];
    for field in header {
        let _ = writeln!(out, "\"{field}\\n\"");
    }
    let _ = writeln!(out);
    for (msgid, sites) in &extracted.msgids {
        let refs: Vec<String> = sites
            .iter()
            .map(|site| format!("{}:{}", site.file, site.line))
            .collect();
        let _ = writeln!(out, "#: {}", refs.join(" "));
        let _ = writeln!(out, "msgid \"{}\"", po_escape(msgid));
        let _ = writeln!(out, "msgstr \"\"");
        let _ = writeln!(out);
    }
    out
}

fn report_dynamic(extracted: &Extracted, config: &Config) {
    if extracted.dynamic.is_empty() {
        return;
    }
    let mut dynamic: Vec<&DynamicSite> = extracted.dynamic.iter().collect();
    dynamic.sort_by(|left, right| {
        (left.file.as_str(), left.line).cmp(&(right.file.as_str(), right.line))
    });
    eprintln!("dynamic tr! sites (no literal argument):");
    for site in dynamic {
        let function = site.function.as_deref().unwrap_or("?");
        let key = format!("{}::{}", site.file, function);
        let allowed = config
            .allow_dynamic
            .iter()
            .any(|entry| entry == &site.file || entry == &key);
        let suffix = if allowed { " (allowed)" } else { "" };
        eprintln!("  {}:{} in {}{}", site.file, site.line, function, suffix);
    }
}

fn check_pot(generated: &str) -> Result<()> {
    let path = repo_root().join("po/meld-rs.pot");
    let committed = std::fs::read_to_string(&path)
        .with_context(|| format!("read {} (generate it first)", path.display()))?;
    let (generated_header, generated_ids) = parse_pot(generated);
    let (committed_header, committed_ids) = parse_pot(&committed);

    let mut ok = true;
    if generated_header != committed_header {
        ok = false;
        eprintln!(
            "POT header differs between generated output and {}",
            path.display()
        );
    }
    for missing in generated_ids.difference(&committed_ids) {
        ok = false;
        eprintln!("missing from {}: {missing:?}", path.display());
    }
    for stale in committed_ids.difference(&generated_ids) {
        ok = false;
        eprintln!("stale in {}: {stale:?}", path.display());
    }
    if !ok {
        bail!("{} is not up to date", path.display());
    }
    Ok(())
}

fn parse_pot(text: &str) -> (Vec<String>, BTreeSet<String>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut header = Vec::new();
    let mut i = 0;
    while i < lines.len() && lines[i].trim() != "msgid \"\"" {
        i += 1;
    }
    if i < lines.len() {
        i += 1;
        if i < lines.len() && lines[i].trim_start().starts_with("msgstr") {
            i += 1;
        }
        while i < lines.len() && lines[i].starts_with('"') {
            header.push(lines[i].trim_end().to_string());
            i += 1;
        }
    }

    let mut msgids = BTreeSet::new();
    let mut current: Option<String> = None;
    let mut in_msgid = false;
    for line in &lines[i..] {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("msgid ") {
            if let Some(previous) = current.take() {
                if !previous.is_empty() {
                    msgids.insert(previous);
                }
            }
            let value = rest.trim();
            if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
                current = Some(value[1..value.len() - 1].to_string());
                in_msgid = true;
            } else {
                current = None;
                in_msgid = false;
            }
        } else if in_msgid && line.starts_with('"') && line.ends_with('"') && line.len() >= 2 {
            if let Some(current) = current.as_mut() {
                current.push_str(&line[1..line.len() - 1]);
            }
        } else {
            if let Some(previous) = current.take() {
                if !previous.is_empty() {
                    msgids.insert(previous);
                }
            }
            in_msgid = false;
        }
    }
    if let Some(previous) = current {
        if !previous.is_empty() {
            msgids.insert(previous);
        }
    }
    (header, msgids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_basic_escapes() {
        let literal = r#""a\nb\t\"c\\d""#;
        assert_eq!(decode_rust_string(literal).as_deref(), Some("a\nb\t\"c\\d"));
    }

    #[test]
    fn decodes_unicode_and_raw_strings() {
        assert_eq!(
            decode_rust_string(r#""\u{2014} end""#).as_deref(),
            Some("— end")
        );
        assert_eq!(decode_rust_string(r##"r#"a"b"#"##).as_deref(), Some("a\"b"));
    }

    #[test]
    fn decodes_line_continuation() {
        let literal = "\"a \\\n   b\"";
        assert_eq!(decode_rust_string(literal).as_deref(), Some("a b"));
    }

    #[test]
    fn keeps_a_second_newline_after_continuation() {
        let literal = "\"a \\\n\n b\"";
        assert_eq!(decode_rust_string(literal).as_deref(), Some("a \n b"));
    }

    #[test]
    fn config_rejects_unknown_fields() {
        let error = toml::from_str::<Config>("unknown = 1\n").unwrap_err();
        assert!(error.to_string().contains("unknown"));
    }

    #[test]
    fn parse_pot_ignores_location_lines() {
        let a =
            "msgid \"\"\nmsgstr \"\"\n\"X: y\\n\"\n\n#: src/a.rs:1\nmsgid \"Hi\"\nmsgstr \"\"\n";
        let b = a.replace("src/a.rs:1", "src/b.rs:99");
        let (header_a, ids_a) = parse_pot(a);
        let (header_b, ids_b) = parse_pot(&b);
        assert_eq!(header_a, header_b);
        assert_eq!(ids_a, ids_b);
        assert!(ids_a.contains("Hi"));
    }

    #[test]
    fn renders_deterministic_pot_with_escapes() {
        let mut extracted = Extracted::default();
        extracted.add("Pane {number}".to_string(), "src/a.rs", 1);
        extracted.add("a\nb\t\"c\\d".to_string(), "src/b.rs", 2);
        let pot = render_pot(&extracted);
        assert!(pot.starts_with("# Translation template for meld-rs.\n"));
        assert!(pot.contains("msgid \"Pane {number}\""));
        assert!(pot.contains("msgid \"a\\nb\\t\\\"c\\\\d\""));
        assert!(pot.contains("#: src/b.rs:2"));
        assert_eq!(pot, render_pot(&extracted));
    }

    #[test]
    fn po_escapes_controls_and_keeps_unicode() {
        assert_eq!(po_escape("a\nb\t\"c\\d"), "a\\nb\\t\\\"c\\\\d");
        assert_eq!(po_escape("—"), "—");
    }

    #[test]
    fn filters_paths_ids_and_accels() {
        assert!(!accept_array_literal("view.save-as", &[]));
        assert!(!accept_array_literal("<Primary>S", &[]));
        assert!(accept_array_literal("Save As", &[]));
        assert!(!accept_array_literal(
            "modification time",
            &["modification time".to_string()]
        ));
    }
}
