//! `explain`: what is it (tool), what does it do (your comment), where is it used (tool).

use crate::{facts, find};
use anyhow::Result;
use codemap_core::model::{Symbol, SymbolKind};
use codemap_core::store::Store;
use std::collections::HashSet;
use std::fmt::Write;
use std::path::Path;

fn kind_text(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Component => "A React component: a function that returns JSX.",
        SymbolKind::Hook => "A React hook: a function for reusing stateful logic in components.",
        SymbolKind::Function => "A JavaScript function.",
        SymbolKind::Class => "A JavaScript class.",
        SymbolKind::Variable => "A top-level variable or constant.",
        SymbolKind::Type => "A TypeScript type. It only exists at compile time.",
    }
}

fn hook_text(name: &str) -> &'static str {
    match name {
        "useState" => "keeps a value between renders; changing it re-renders the component",
        "useEffect" => "runs code after rendering, e.g. to sync with something outside React",
        "useMemo" => "caches a computed value until a dependency changes",
        "useCallback" => "caches a function until a dependency changes",
        "useRef" => "holds a value that does not trigger a re-render",
        "useContext" => "reads a value from a context provider further up the tree",
        "useReducer" => "manages state through a reducer function",
        _ => "a hook from a library or your project",
    }
}

pub fn explain(store: &Store, root: &Path, name: &str) -> Result<String> {
    let mut out = String::new();
    let routes = find::route_files(store)?;
    for (file, sym) in &store.find_symbols(name, false)? {
        let body = facts::body(root, file, sym);
        writeln!(out, "{}  ({})", sym.name, kind_text(sym.kind))?;
        writeln!(out, "{file}:{}-{}", sym.start_line, sym.end_line)?;

        writeln!(out, "\nWHAT IT DOES")?;
        match store.doc_of(file, sym.start_line)? {
            Some(doc) => {
                for line in doc.lines() {
                    writeln!(out, "  {line}")?;
                }
            }
            None => writeln!(out, "  (no comment; derived from the code)")?,
        }
        if sym.kind != SymbolKind::Type {
            writeln!(out, "  Declared as: {}", facts::signature(&body))?;
            for step in facts::steps(&body) {
                writeln!(out, "  - {step}")?;
            }
            for (callee, path) in facts::calls(store, file, &sym.name, &body)? {
                writeln!(out, "  - calls {callee}  ({path})")?;
            }
        }
        for (hook, line) in store.hooks_of(file, sym.start_line)? {
            writeln!(out, "  - {hook} (line {line}): {}", hook_text(&hook))?;
        }

        writeln!(out, "\nWHY IT EXISTS")?;
        let mut seen = HashSet::from([(file.clone(), sym.start_line)]);
        let before = out.len();
        why(&mut out, store, root, &routes, file, sym, 1, &mut seen)?;
        if out.len() == before {
            writeln!(
                out,
                "  No caller found. It is unused or called by the framework."
            )?;
        }
        writeln!(out)?;
    }
    for l in store.all_locals()?.iter().filter(|l| l.name == name) {
        writeln!(out, "{}  {}:{}", l.name, l.file, l.line)?;
        writeln!(
            out,
            "\nWhat is it?\n  A local variable inside `{}`.",
            l.owner
        )?;
        writeln!(out, "  Value: {}", l.value)?;
        let callee = l.value.split(['(', '<']).next().unwrap_or("");
        if callee.starts_with("use") {
            writeln!(out, "  {callee}: {}", hook_text(callee))?;
        }
        writeln!(out)?;
    }
    if out.is_empty() {
        writeln!(out, "Nothing named `{name}` found.")?;
    }
    Ok(out)
}

/// Who needs this symbol, what happens with its result, and on which page.
#[allow(clippy::too_many_arguments)]
fn why(
    out: &mut String,
    store: &Store,
    root: &Path,
    routes: &[(String, HashSet<String>)],
    file: &str,
    sym: &Symbol,
    depth: usize,
    seen: &mut HashSet<(String, u32)>,
) -> Result<()> {
    let indent = "  ".repeat(depth);
    for (url, files) in routes {
        if depth == 1 && files.contains(file) {
            writeln!(out, "{indent}Part of the page {url}")?;
        }
    }
    for caller in facts::callers(store, root, file, sym)? {
        if !seen.insert((caller.file.clone(), caller.sym.start_line)) {
            continue;
        }
        writeln!(
            out,
            "{indent}Needed by {}  {}:{}",
            caller.sym.name, caller.file, caller.line
        )?;
        writeln!(out, "{indent}  {}", caller.code)?;
        for step in facts::result_flow(store, &caller, &sym.name)? {
            writeln!(out, "{indent}  -> {step}")?;
        }
        for (url, files) in routes {
            if files.contains(&caller.file) {
                writeln!(out, "{indent}  -> shown on page {url}")?;
            }
        }
        // A helper only matters through whoever calls it.
        if depth < 3 && caller.sym.kind != SymbolKind::Component {
            why(
                out,
                store,
                root,
                routes,
                &caller.file,
                &caller.sym,
                depth + 1,
                seen,
            )?;
        }
    }
    Ok(())
}

/// Components, hooks and functions that have no `/** */` comment yet.
pub fn undocumented(store: &Store) -> Result<String> {
    let mut out = String::new();
    for summary in store.file_summaries()? {
        for s in store.symbols_of_file(&summary.path)? {
            let relevant = matches!(
                s.kind,
                SymbolKind::Component | SymbolKind::Hook | SymbolKind::Function
            );
            if relevant && store.doc_of(&summary.path, s.start_line)?.is_none() {
                writeln!(out, "{}:{}  {}", summary.path, s.start_line, s.name)?;
            }
        }
    }
    Ok(out)
}
