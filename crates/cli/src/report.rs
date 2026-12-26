//! Human-readable output for the CLI commands.
use anyhow::Result;
use codemap_core::model::{AttrValue, Directive, JsxProp, Symbol};
use codemap_core::store::ImportTarget;
use codemap_core::store::JsxUsage;
use codemap_core::store::Store;
use codemap_nextjs::{analyze, InterceptorKind, RouteFile, SourceFile};
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt::Write;

fn tag(d: Directive) -> &'static str {
    match d {
        Directive::UseClient => " [client]",
        Directive::UseServer => " [server actions]",
        Directive::None => "",
    }
}

fn describe(f: &RouteFile) -> String {
    format!("{}{}", f.path, tag(f.directive))
}

pub fn routes(store: &Store) -> Result<String> {
    let files: Vec<SourceFile> = store
        .file_summaries()?
        .into_iter()
        .map(|s| SourceFile {
            path: s.path,
            directive: s.directive,
            exports: s.exports,
        })
        .collect();
    let app = analyze(&files);
    let mut out = String::new();

    match &app.app_root {
        Some(root) => writeln!(out, "App Router: {root}/")?,
        None => {
            writeln!(out, "No App Router directory (`app/` or `src/app/`) found.")?;
        }
    }
    if let Some(i) = &app.interceptor {
        let kind = match i.kind {
            InterceptorKind::Proxy => "proxy",
            InterceptorKind::Middleware => "middleware (legacy name)",
        };
        writeln!(
            out,
            "Request interceptor: {} ({kind}); matcher analysis not implemented yet",
            i.path
        )?;
    }
    if app.routes.is_empty() {
        return Ok(out);
    }
    writeln!(out)?;
    let width = app
        .routes
        .iter()
        .map(|r| r.url.len())
        .max()
        .unwrap_or(0)
        .max(8);
    for r in &app.routes {
        let methods = if r.methods.is_empty() {
            String::new()
        } else {
            format!("  {{{}}}", r.methods.join(", "))
        };
        writeln!(out, "{:<width$}  {}{}", r.url, describe(&r.entry), methods)?;
        if !r.layouts.is_empty() {
            let l: Vec<_> = r.layouts.iter().map(describe).collect();
            writeln!(out, "{:<width$}    layouts: {}", "", l.join(" > "))?;
        }
        if !r.boundaries.is_empty() {
            let b: Vec<_> = r
                .boundaries
                .iter()
                .map(|b| format!("{} {}", b.kind.as_str(), b.path))
                .collect();
            writeln!(out, "{:<width$}    also:    {}", "", b.join(", "))?;
        }
    }
    Ok(out)
}

pub fn show(store: &Store, name: &str) -> Result<String> {
    let mut found = store.find_symbols(name, false)?;
    let mut fuzzy = false;
    if found.is_empty() {
        found = store.find_symbols(name, true)?;
        fuzzy = true;
    }
    let mut out = String::new();
    if found.is_empty() {
        writeln!(
            out,
            "No symbol matching `{name}`. Run `codemap index` if the project changed."
        )?;
        return Ok(out);
    }
    if fuzzy {
        writeln!(out, "No exact match for `{name}`; closest by substring:\n")?;
    }
    for (file, sym) in &found {
        write_symbol(&mut out, store, file, sym)?;
    }
    Ok(out)
}

fn write_symbol(out: &mut String, store: &Store, file: &str, sym: &Symbol) -> Result<()> {
    let dir = store.directive_of(file)?;
    let mut flags = Vec::new();
    if sym.is_default {
        flags.push("default export");
    } else if sym.exported {
        flags.push("exported");
    } else {
        flags.push("local");
    }
    writeln!(out, "{} {}  ({})", sym.kind, sym.name, flags.join(", "))?;
    writeln!(
        out,
        "  {file}:{}-{}{}",
        sym.start_line,
        sym.end_line,
        tag(dir)
    )?;

    if !sym.exported {
        writeln!(
            out,
            "  used only inside this file (cross-file usage needs the semantic pass)\n"
        )?;
        return Ok(());
    }
    let importers: Vec<_> = store
        .importers_of(file)?
        .into_iter()
        .filter_map(|imp| {
            let hits: Vec<String> = imp
                .specifiers
                .iter()
                .filter(|s| {
                    s.imported == "*"
                        || s.imported == sym.name
                        || (sym.is_default && s.imported == "default")
                })
                .map(|s| {
                    if s.imported == "*" {
                        format!("namespace `{}`", s.local)
                    } else if s.local != sym.name {
                        format!("as `{}`", s.local)
                    } else {
                        String::new()
                    }
                })
                .collect();
            (!hits.is_empty()).then_some((imp.file, imp.line, hits))
        })
        .collect();
    if importers.is_empty() {
        writeln!(
            out,
            "  imported by: nobody (entry point, framework-loaded, or unused)\n"
        )?;
    } else {
        writeln!(out, "  imported by:")?;
        for (f, line, hits) in importers {
            let extra = hits
                .into_iter()
                .filter(|h| !h.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let extra = if extra.is_empty() {
                String::new()
            } else {
                format!("  ({extra})")
            };
            writeln!(out, "    {f}:{line}{extra}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub fn tree(store: &Store, name: &str) -> Result<String> {
    let symbols = store.find_symbols(name, false)?;
    let mut out = String::new();
    if symbols.is_empty() {
        writeln!(
            out,
            "No symbol `{name}`. Run `codemap index` if the project changed."
        )?;
        return Ok(out);
    }
    for (i, (file, sym)) in symbols.iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        let dir = store.directive_of(file)?;
        writeln!(
            out,
            "{}  {file}:{}-{}{}",
            sym.name,
            sym.start_line,
            sym.end_line,
            tag(dir)
        )?;

        let rows = store.jsx_of_symbol(file, &sym.name, sym.start_line)?;
        if rows.is_empty() {
            writeln!(out, "  (renders no JSX)")?;
            continue;
        }
        // Parents come before their children, so one pass is enough to compute depths.
        let mut depth_of: HashMap<i64, usize> = HashMap::new();
        for row in &rows {
            let import_target = store.import_target(file, &row.name)?;
            let depth = row
                .parent
                .and_then(|p| depth_of.get(&p))
                .map_or(0, |d| d + 1);
            depth_of.insert(row.id, depth);
            write!(out, "{}{}  :{}", "  ".repeat(depth + 1), row.name, row.line)?;
            if let Some(attr) = &row.in_attribute {
                write!(out, "  (in {attr})")?;
            }
            if let Some(import_target) = import_target {
                match import_target {
                    ImportTarget::Project(path) => write!(out, "  -> {path}")?,
                    ImportTarget::Package(name) => write!(out, "  -> {name}")?,
                }
            }
            writeln!(out)?;
        }
    }
    Ok(out)
}

pub fn usages(store: &Store, name: &str) -> Result<String> {
    let symbols = store.find_symbols(name, false)?;
    let mut out = String::new();
    if symbols.is_empty() {
        writeln!(
            out,
            "No symbol `{name}`. Run `codemap index` if the project changed."
        )?;
        return Ok(out);
    }

    let files: Vec<SourceFile> = store
        .file_summaries()?
        .into_iter()
        .map(|s| SourceFile {
            path: s.path,
            directive: s.directive,
            exports: s.exports,
        })
        .collect();

    let routes: HashMap<String, String> = analyze(&files)
        .routes
        .iter()
        .map(|r| (r.entry.path.clone(), r.url.clone()))
        .collect();

    for (file, sym) in &symbols {
        writeln!(
            out,
            "{}  {file}:{}-{}",
            sym.name, sym.start_line, sym.end_line
        )?;
        let mut visited = HashSet::new();
        visited.insert((file.clone(), sym.start_line));
        write_usages(&mut out, store, &routes, file, sym, 1, &mut visited)?;
    }

    Ok(out)
}

fn write_usages(
    out: &mut String,
    store: &Store,
    routes: &HashMap<String, String>,
    file: &str,
    sym: &Symbol,
    depth: usize,
    visited: &mut HashSet<(String, u32)>,
) -> Result<()> {
    let indent = "  ".repeat(depth);

    if sym.is_default {
        if let Some(url) = routes.get(file) {
            writeln!(out, "{indent}Route {url}")?;
        }
    }

    for u in store.jsx_usages(file, &sym.name, sym.is_default)? {
        write!(out, "{indent}{}  {}:{}", u.owner, u.file, u.line)?;
        if let (Some(parent), Some(attr)) = (&u.parent_name, &u.in_attribute) {
            write!(out, "  (als {parent} {attr})")?;
        }
        writeln!(out)?;

        let key = (u.file.clone(), u.owner_start_line);
        if !visited.insert(key.clone()) {
            continue; // Zyklus
        }
        let owner = store
            .find_symbols(&u.owner, false)?
            .into_iter()
            .find(|(f, s)| *f == u.file && s.start_line == u.owner_start_line);
        if let Some((owner_file, owner_sym)) = owner {
            write_usages(
                out,
                store,
                routes,
                &owner_file,
                &owner_sym,
                depth + 1,
                visited,
            )?;
        }
        visited.remove(&key);
    }
    Ok(())
}

pub fn props(store: &Store, name: &str) -> Result<String> {
    let mut out = String::new();
    for (file, sym) in &store.find_symbols(name, false)? {
        writeln!(
            out,
            "{}  {file}:{}-{}",
            sym.name, sym.start_line, sym.end_line
        )?;
        for u in store.jsx_usages(file, &sym.name, sym.is_default)? {
            writeln!(out, "  {}  {}:{}", u.owner, u.file, u.line)?;
            for prop in store.jsx_props(u.element_id)? {
                let expr = match &prop {
                    JsxProp::Attribute(a) => match &a.value {
                        AttrValue::StringFragment(v) => {
                            writeln!(out, "    {}=\"{v}\"", a.name)?;
                            None
                        }
                        AttrValue::JsxExpression(v) => {
                            writeln!(out, "    {}={{{v}}}", a.name)?;
                            Some(v)
                        }
                        AttrValue::None => {
                            writeln!(out, "    {}", a.name)?;
                            None
                        }
                    },
                    JsxProp::Spread(v) => {
                        writeln!(out, "    {{...{v}}}")?;
                        Some(v)
                    }
                };
                let Some(expr) = expr else { continue };
                write_sources(&mut out, store, &u, expr, 3, &mut HashSet::new())?;
            }
        }
    }

    Ok(out)
}

pub fn flow(store: &Store, url: &str) -> Result<String> {
    let files: Vec<SourceFile> = store
        .file_summaries()?
        .into_iter()
        .map(|s| SourceFile {
            path: s.path,
            directive: s.directive,
            exports: s.exports,
        })
        .collect();
    let app = analyze(&files);
    let mut out = String::new();

    let Some(route) = app.routes.iter().find(|r| r.url == url) else {
        writeln!(
            out,
            "No route `{url}`. Run `codemap routes` to list all routes."
        )?;
        return Ok(out);
    };

    writeln!(out, "Route {url}")?;
    if let Some(i) = &app.interceptor {
        writeln!(out, "  interceptor  {} (matcher not analyzed)", i.path)?;
    }
    for layout in &route.layouts {
        writeln!(out, "  layout  {}", describe(layout))?;
        write_entry(&mut out, store, &layout.path)?;
    }
    for b in &route.boundaries {
        writeln!(out, "  {}  {}", b.kind.as_str(), b.path)?;
    }
    if route.methods.is_empty() {
        writeln!(out, "  page  {}", describe(&route.entry))?;
        write_entry(&mut out, store, &route.entry.path)?;
    } else {
        let methods = route.methods.join(", ");
        writeln!(out, "  handler  {}  {{{methods}}}", route.entry.path)?;
    }
    Ok(out)
}

/// Gibt den Default-Export einer Page oder eines Layouts samt Baum aus.
fn write_entry(out: &mut String, store: &Store, file: &str) -> Result<()> {
    let symbols = store.symbols_of_file(file)?;
    if let Some(sym) = symbols.iter().find(|s| s.is_default) {
        writeln!(out, "    {}", sym.name)?;
        let mut visited = HashSet::new();
        write_component(out, store, file, sym, 3, &mut visited)?;
    }
    Ok(())
}

fn write_component(
    out: &mut String,
    store: &Store,
    file: &str,
    sym: &Symbol,
    depth: usize,
    visited: &mut HashSet<(String, u32)>,
) -> Result<()> {
    let key = (file.to_string(), sym.start_line);
    if !visited.insert(key.clone()) {
        return Ok(()); // Zyklus
    }
    let rows = store.jsx_of_symbol(file, &sym.name, sym.start_line)?;
    // Ids der JSX-Elemente, deren Kinder noch ausgegeben werden müssen
    let mut stack: Vec<(usize, usize)> = (0..rows.len())
        .rev()
        .filter(|&i| rows[i].parent.is_none())
        .map(|i| (i, depth))
        .collect();

    while let Some((i, level)) = stack.pop() {
        let row = &rows[i];
        write!(out, "{}{}", "  ".repeat(level), row.name)?;
        match store.import_target(file, &row.name)? {
            Some(ImportTarget::Project(path)) => {
                let dir = store.directive_of(&path)?;
                writeln!(out, "  -> {path}{}", tag(dir))?;
            }
            Some(ImportTarget::Package(name)) => writeln!(out, "  -> {name}")?,
            None => writeln!(out)?,
        }
        // Zuerst in die Komponente hinein ...
        if let Some((child_file, child)) = store.resolve_component(file, &row.name)? {
            write_component(out, store, &child_file, &child, level + 1, visited)?;
        }
        // ... danach die Kinder, die hier im JSX stehen.
        for j in (0..rows.len()).rev() {
            if rows[j].parent == Some(row.id) {
                stack.push((j, level + 1));
            }
        }
    }
    visited.remove(&key);
    Ok(())
}

fn write_sources(
    out: &mut String,
    store: &Store,
    u: &JsxUsage,
    expr: &str,
    depth: usize,
    seen: &mut HashSet<String>,
) -> Result<()> {
    let indent = "  ".repeat(depth);
    for ident in expr.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        if !seen.insert(ident.to_string()) {
            continue;
        }
        if let Some(value) = store.local_value(&u.file, u.owner_start_line, ident)? {
            writeln!(out, "{indent}{ident} = {value}")?;
            write_sources(out, store, u, &value, depth + 1, seen)?;
        } else {
            match store.import_target(&u.file, ident)? {
                Some(ImportTarget::Project(path)) => writeln!(out, "{indent}{ident}  -> {path}")?,
                Some(ImportTarget::Package(pkg)) => writeln!(out, "{indent}{ident}  -> {pkg}")?,
                None => write_from_parent(out, store, u, ident, depth, seen)?,
            }
        }
    }
    Ok(())
}

/// `ident` is neither local nor imported: maybe a prop that a parent passes in.
fn write_from_parent(
    out: &mut String,
    store: &Store,
    u: &JsxUsage,
    ident: &str,
    depth: usize,
    seen: &mut HashSet<String>,
) -> Result<()> {
    let owner = store
        .symbols_of_file(&u.file)?
        .into_iter()
        .find(|s| s.start_line == u.owner_start_line);
    let Some(owner) = owner else { return Ok(()) };
    for parent in store.jsx_usages(&u.file, &owner.name, owner.is_default)? {
        for prop in store.jsx_props(parent.element_id)? {
            let JsxProp::Attribute(a) = prop else {
                continue;
            };
            let AttrValue::JsxExpression(value) = a.value else {
                continue;
            };
            if a.name != ident || !seen.insert(format!("{}:{ident}", parent.element_id)) {
                continue;
            }
            writeln!(
                out,
                "{}{ident} <- {} {}:{}  {{{value}}}",
                "  ".repeat(depth),
                parent.owner,
                parent.file,
                parent.line
            )?;
            // Names mean something else in the parent's file, so start fresh.
            let mut inner = HashSet::new();
            write_sources(out, store, &parent, &value, depth + 1, &mut inner)?;
        }
    }
    Ok(())
}
