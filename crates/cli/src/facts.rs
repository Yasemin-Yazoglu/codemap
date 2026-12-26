//! What a function does and why it exists, derived from its source and its callers.

use anyhow::Result;
use codemap_core::model::{AttrValue, JsxProp, Symbol};
use codemap_core::store::{ImportTarget, Store};
use std::collections::HashSet;
use std::path::Path;

/// The source lines of a symbol.
pub fn body(root: &Path, file: &str, sym: &Symbol) -> String {
    let source = std::fs::read_to_string(root.join(file)).unwrap_or_default();
    let lines: Vec<&str> = source
        .lines()
        .skip(sym.start_line as usize - 1)
        .take((sym.end_line - sym.start_line + 1) as usize)
        .collect();
    lines.join("\n")
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .any(|w| w == word)
}

/// Common JavaScript operations, described in plain English.
const STEPS: &[(&str, &str)] = &[
    ("fetch(", "requests data over the network"),
    (".filter(", "keeps only the items that match a condition"),
    (".map(", "transforms each item of a list"),
    (".reduce(", "combines a list into one result"),
    (".sort(", "sorts a list"),
    (".find(", "looks up a single item"),
    (".slice(", "takes a part of a list or text"),
    ("new Map", "groups or looks up values by key (Map)"),
    ("new Set", "removes duplicates (Set)"),
    ("new Date", "works with dates"),
    ("DateTimeFormat", "formats a date for display"),
    ("toLocaleDateString", "formats a date for display"),
    ("NumberFormat", "formats a number for display"),
    (".toFixed(", "rounds a number to fixed decimals"),
    (".replace(", "replaces parts of a text"),
    (".toLowerCase(", "normalizes text to lower case"),
    ("Math.", "does numeric calculations"),
    ("await ", "waits for asynchronous work"),
    ("throw ", "raises an error in invalid cases"),
];

pub fn steps(body: &str) -> Vec<&'static str> {
    let mut found: Vec<&str> = Vec::new();
    for (pattern, text) in STEPS {
        if body.contains(pattern) && !found.contains(text) {
            found.push(text);
        }
    }
    found
}

/// The declaration up to the opening brace of the body, on one line.
pub fn signature(body: &str) -> String {
    let mut head = Vec::new();
    for line in body.lines().map(str::trim) {
        head.push(line);
        if line.ends_with('{') || line.ends_with("=>") || line.ends_with(';') {
            break;
        }
    }
    head.join(" ")
        .trim_end_matches(['{', ';'])
        .trim()
        .to_string()
}

/// Project functions that `body` calls, as `(name, file)`.
pub fn calls(store: &Store, file: &str, name: &str, body: &str) -> Result<Vec<(String, String)>> {
    let mut seen = HashSet::from([name.to_string()]);
    let mut out = Vec::new();
    for (at, _) in body.match_indices('(') {
        let callee: String = body[..at]
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if callee.is_empty() || !seen.insert(callee.clone()) {
            continue;
        }
        if let Some(ImportTarget::Project(path)) = store.import_target(file, &callee)? {
            out.push((callee, path));
        } else if store
            .symbols_of_file(file)?
            .iter()
            .any(|s| s.name == callee)
        {
            out.push((callee, file.to_string()));
        }
    }
    Ok(out)
}

/// A place that uses a function.
pub struct Caller {
    pub file: String,
    pub sym: Symbol,
    pub line: u32,
    pub code: String,
}

pub fn callers(store: &Store, root: &Path, file: &str, target: &Symbol) -> Result<Vec<Caller>> {
    let importers = store.importers_of(file)?;
    let mut out = Vec::new();
    for summary in store.file_summaries()? {
        let path = summary.path;
        // Under which local names does this file know the function?
        let mut names: Vec<String> = importers
            .iter()
            .filter(|i| i.file == path)
            .flat_map(|i| &i.specifiers)
            .filter(|s| s.imported == target.name || (target.is_default && s.imported == "default"))
            .map(|s| s.local.clone())
            .collect();
        let via_barrel = matches!(
            store.import_target(&path, &target.name)?,
            Some(ImportTarget::Project(ref p)) if p == file
        );
        if path == file || via_barrel {
            names.push(target.name.clone());
        }
        if names.is_empty() {
            continue;
        }
        for sym in store.symbols_of_file(&path)? {
            if path == file && sym.start_line == target.start_line {
                continue;
            }
            for (i, code) in body(root, &path, &sym).lines().enumerate() {
                let code = code.trim();
                let comment = code.starts_with("//") || code.starts_with('*');
                if !comment && names.iter().any(|n| has_word(code, n)) {
                    out.push(Caller {
                        file: path.clone(),
                        sym: sym.clone(),
                        line: sym.start_line + i as u32,
                        code: code.to_string(),
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Where does the result go? Follows local variables into JSX props.
pub fn result_flow(store: &Store, caller: &Caller, name: &str) -> Result<Vec<String>> {
    let mut names = vec![name.to_string()];
    let mut out = Vec::new();
    let locals = store.all_locals()?;
    let own: Vec<_> = locals
        .iter()
        .filter(|l| l.file == caller.file && l.owner == caller.sym.name)
        .collect();
    // Two rounds: `a = f()`, then `b = g(a)`.
    for _ in 0..2 {
        for l in &own {
            if !names.contains(&l.name) && names.iter().any(|n| has_word(&l.value, n)) {
                names.push(l.name.clone());
                out.push(format!("stored in `{}`", l.name));
            }
        }
    }
    for (file, owner, element, line, id) in store.all_elements()? {
        if file != caller.file || owner != caller.sym.name {
            continue;
        }
        for prop in store.jsx_props(id)? {
            let JsxProp::Attribute(a) = prop else {
                continue;
            };
            let AttrValue::JsxExpression(value) = a.value else {
                continue;
            };
            if names.iter().any(|n| has_word(&value, n)) {
                out.push(format!("passed to <{element} {}> (line {line})", a.name));
            }
        }
    }
    Ok(out)
}
