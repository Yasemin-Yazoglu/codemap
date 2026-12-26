//! Hand-written explanations for functions and components.
//!
//! They live in `codemap-notes.json` in the project root (commit it), not in the
//! index, which can be deleted at any time. Each note remembers a hash of the
//! code it was written for, so a later change can be flagged.

use crate::{facts, find};
use anyhow::{bail, Context, Result};
use codemap_core::model::{Symbol, SymbolKind};
use codemap_core::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const FILE: &str = "codemap-notes.json";

#[derive(Serialize, Deserialize)]
struct Note {
    text: String,
    code_hash: String,
}

/// Keyed by `path#name`; a BTreeMap keeps the file stable for git diffs.
type Notes = BTreeMap<String, Note>;

fn load(root: &Path) -> Result<Notes> {
    match std::fs::read_to_string(root.join(FILE)) {
        // Never treat a broken file as empty: the next save would erase it.
        Ok(json) => serde_json::from_str(&json).with_context(|| format!("{FILE} is not valid")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Notes::new()),
        Err(e) => Err(e.into()),
    }
}

fn save(root: &Path, notes: &Notes) -> Result<()> {
    let tmp = root.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(notes)? + "\n")?;
    std::fs::rename(tmp, root.join(FILE))?;
    Ok(())
}

/// FNV-1a over the code. Changes in indentation or line breaks do not count.
fn code_hash(code: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for word in code.split_whitespace() {
        for byte in word.bytes().chain(*b" ") {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    format!("{hash:016x}")
}

fn explainable(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Function | SymbolKind::Component | SymbolKind::Hook
    )
}

/// The function or component that `name` refers to inside `file`:
/// defined there, or imported into it.
fn lookup(store: &Store, file: &str, name: &str) -> Result<Option<(String, Symbol)>> {
    let local = store
        .symbols_of_file(file)?
        .into_iter()
        .find(|s| s.name == name);
    let found = match local {
        Some(s) => Some((file.to_string(), s)),
        None => store.resolve_component(file, name)?,
    };
    Ok(found.filter(|(_, s)| explainable(s.kind)))
}

fn required(store: &Store, file: &str, name: &str) -> Result<(String, Symbol)> {
    match lookup(store, file, name)? {
        Some(found) => Ok(found),
        None => bail!("`{name}` is not a function or component known in {file}"),
    }
}

fn describe(root: &Path, notes: &Notes, file: &str, sym: &Symbol) -> Value {
    let note = notes.get(&format!("{file}#{}", sym.name));
    let hash = code_hash(&facts::body(root, file, sym));
    json!({
        "found": true,
        "file": file,
        "name": sym.name,
        "line": sym.start_line,
        "text": note.map(|n| &n.text),
        "stale": note.is_some_and(|n| n.code_hash != hash),
    })
}

pub fn get(store: &Store, root: &Path, file: &str, name: &str) -> Result<Value> {
    Ok(match lookup(store, file, name)? {
        Some((file, sym)) => describe(root, &load(root)?, &file, &sym),
        None => json!({ "found": false }),
    })
}

/// Writes or replaces the explanation; it now belongs to the current code.
pub fn set(store: &Store, root: &Path, file: &str, name: &str, text: &str) -> Result<Value> {
    if text.trim().is_empty() {
        bail!("an explanation must not be empty; use delete to remove it");
    }
    let (file, sym) = required(store, file, name)?;
    let mut notes = load(root)?;
    let note = Note {
        text: text.trim().to_string(),
        code_hash: code_hash(&facts::body(root, &file, &sym)),
    };
    notes.insert(format!("{file}#{}", sym.name), note);
    save(root, &notes)?;
    Ok(describe(root, &notes, &file, &sym))
}

/// "The explanation still holds": keep the text, remember the new code.
pub fn approve(store: &Store, root: &Path, file: &str, name: &str) -> Result<Value> {
    let (def_file, sym) = required(store, file, name)?;
    let notes = load(root)?;
    let Some(note) = notes.get(&format!("{def_file}#{}", sym.name)) else {
        bail!("`{name}` has no explanation to approve");
    };
    set(store, root, file, name, &note.text)
}

pub fn delete(store: &Store, root: &Path, file: &str, name: &str) -> Result<Value> {
    let (file, sym) = required(store, file, name)?;
    let mut notes = load(root)?;
    notes.remove(&format!("{file}#{}", sym.name));
    save(root, &notes)?;
    Ok(describe(root, &notes, &file, &sym))
}

/// All explained functions of one file, for the markers in the editor.
pub fn list(store: &Store, root: &Path, file: &str) -> Result<Value> {
    let notes = load(root)?;
    let found: Vec<Value> = store
        .symbols_of_file(file)?
        .iter()
        .filter(|s| explainable(s.kind))
        .map(|s| describe(root, &notes, file, s))
        .filter(|v| !v["text"].is_null())
        .collect();
    Ok(Value::Array(found))
}

/// Who uses a function or component, and who uses those, as a tree.
pub fn uses(store: &Store, root: &Path, file: &str, name: &str) -> Result<Value> {
    let (file, sym) = required(store, file, name)?;
    let routes = find::route_files(store)?;
    let mut seen = HashSet::from([(file.clone(), sym.start_line)]);
    users(store, root, &routes, &file, &sym, 1, &mut seen)
}

fn users(
    store: &Store,
    root: &Path,
    routes: &[(String, HashSet<String>)],
    file: &str,
    sym: &Symbol,
    depth: usize,
    seen: &mut HashSet<(String, u32)>,
) -> Result<Value> {
    let mut out = Vec::new();
    for caller in facts::callers(store, root, file, sym)? {
        // A closing tag is not a second use.
        if caller.code.starts_with("</") {
            continue;
        }
        if !seen.insert((caller.file.clone(), caller.sym.start_line)) {
            continue;
        }
        let pages: Vec<&String> = routes
            .iter()
            .filter(|(_, files)| files.contains(&caller.file))
            .map(|(url, _)| url)
            .collect();
        let children = if depth < 3 {
            users(
                store,
                root,
                routes,
                &caller.file,
                &caller.sym,
                depth + 1,
                seen,
            )?
        } else {
            json!([])
        };
        out.push(json!({
            "name": caller.sym.name,
            "file": caller.file,
            "line": caller.line,
            "code": caller.code,
            "pages": pages,
            "usedBy": children,
        }));
    }
    Ok(Value::Array(out))
}
