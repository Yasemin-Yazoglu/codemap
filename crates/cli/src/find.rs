//! `find`: turn a sentence like "change the x-axis ticks on the analytics page"
//! into ranked places in the code. Rule based: no model, no network.

use crate::facts;
use anyhow::Result;
use codemap_core::model::{AttrValue, JsxProp, SymbolKind};
use codemap_core::store::{ElementRow, Store};
use codemap_nextjs::{analyze, SourceFile};
use std::collections::{HashSet, VecDeque};
use std::fmt::Write;
use std::path::Path;

const FILLER: &str = "a an the i we you want need would like to of in on at for from with and or \
is are be do does how what which where why code my this that it its can should change adjust \
modify update edit fix make show please page component";

/// General UI vocabulary. Words in one group match each other.
const SYNONYMS: &[&[&str]] = &[
    &["chart", "graph", "diagram", "plot"],
    &["tooltip", "hover", "popup"],
    &["color", "colour", "fill", "stroke"],
    &["text", "label", "title", "caption", "message"],
    &["format", "formatter"],
    &["button", "toggle"],
    &["navbar", "navigation", "nav", "menu", "header"],
    &["data", "value"],
];

/// Lower-case words; splits camelCase, paths and punctuation, drops plural `s`.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut lower_before = false;
    for c in text.chars() {
        let boundary = !c.is_alphanumeric() || (c.is_uppercase() && lower_before);
        if boundary && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        lower_before = c.is_lowercase();
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
    }
    out.push(word);
    for w in &mut out {
        if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("is") {
            w.pop();
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn matches(query: &str, word: &str) -> bool {
    query == word
        || (query.len() >= 4 && word.starts_with(query))
        || SYNONYMS
            .iter()
            .any(|g| g.contains(&query) && g.contains(&word))
}

struct Item {
    file: String,
    line: u32,
    title: String,
    function: bool,
    /// Words naming the thing itself.
    own: Vec<String>,
    /// Words around it: owner, file path, comment.
    context: Vec<String>,
}

/// All project files that take part in rendering `entry`.
fn files_of(elements: &[ElementRow], store: &Store, entry: &str) -> Result<HashSet<String>> {
    let mut seen = HashSet::from([entry.to_string()]);
    let mut queue = VecDeque::from([entry.to_string()]);
    while let Some(file) = queue.pop_front() {
        for (_, _, name, _, _) in elements.iter().filter(|e| e.0 == file) {
            if let Some((next, _)) = store.resolve_component(&file, name)? {
                if seen.insert(next.clone()) {
                    queue.push_back(next);
                }
            }
        }
    }
    Ok(seen)
}

/// For every page: its URL and the files that take part in rendering it.
pub(crate) fn route_files(store: &Store) -> Result<Vec<(String, HashSet<String>)>> {
    let sources: Vec<SourceFile> = store
        .file_summaries()?
        .into_iter()
        .map(|s| SourceFile {
            path: s.path,
            directive: s.directive,
            exports: s.exports,
        })
        .collect();
    let elements = store.all_elements()?;
    let mut out = Vec::new();
    for route in analyze(&sources).routes {
        out.push((route.url, files_of(&elements, store, &route.entry.path)?));
    }
    Ok(out)
}

pub fn find(store: &Store, root: &Path, question: &str) -> Result<String> {
    let filler = words(FILLER);
    let mut query: Vec<String> = words(question)
        .into_iter()
        .filter(|w| !filler.contains(w))
        .collect();
    let mut out = String::new();
    let elements = store.all_elements()?;
    let summaries = store.file_summaries()?;

    // Step 1: does the sentence name a route? Then only look at what that page renders.
    let mut scope = None;
    for (url, files) in route_files(store)? {
        let segments = words(&url);
        if !segments.is_empty() && segments.iter().all(|s| query.contains(s)) {
            writeln!(out, "Searching only the page {url}\n")?;
            query.retain(|q| !segments.contains(q));
            scope = Some(files);
            break;
        }
    }

    // Step 2: collect everything that could be meant.
    let mut items = Vec::new();
    for s in &summaries {
        for sym in store.symbols_of_file(&s.path)? {
            let doc = store.doc_of(&s.path, sym.start_line)?.unwrap_or_default();
            items.push(Item {
                file: s.path.clone(),
                line: sym.start_line,
                title: format!("{} {}", sym.kind, sym.name),
                function: sym.kind != SymbolKind::Type,
                own: words(&format!("{} {doc}", sym.name)),
                // Words in the body let you search for what a function does.
                context: words(&format!(
                    "{} {} {}",
                    s.path,
                    facts::body(root, &s.path, &sym),
                    facts::steps(&facts::body(root, &s.path, &sym)).join(" ")
                )),
            });
        }
    }
    for (file, owner, name, line, id) in &elements {
        let mut own = words(name);
        let mut shown = Vec::new();
        for prop in store.jsx_props(*id)? {
            if let JsxProp::Attribute(a) = prop {
                if a.name == "className" {
                    continue;
                }
                own.extend(words(&a.name));
                if let AttrValue::JsxExpression(v) | AttrValue::StringFragment(v) = &a.value {
                    own.extend(words(v));
                }
                shown.push(a.name);
            }
        }
        // Plain HTML tags without props say nothing.
        if shown.is_empty() && name.starts_with(char::is_lowercase) {
            continue;
        }
        items.push(Item {
            file: file.clone(),
            line: *line,
            title: format!("<{name}> element in {owner}"),
            function: false,
            own,
            context: words(&format!("{owner} {file}")),
        });
    }
    for l in store.all_locals()? {
        items.push(Item {
            own: words(&format!("{} {}", l.name, l.value)),
            context: words(&format!("{} {}", l.owner, l.file)),
            title: format!("variable {} in {}", l.name, l.owner),
            function: false,
            file: l.file,
            line: l.line,
        });
    }
    if let Some(files) = &scope {
        items.retain(|i| files.contains(&i.file));
    }

    // Step 3: score. Rare words count more than words that match everywhere.
    let weights: Vec<f64> = query
        .iter()
        .map(|q| {
            let hits = items
                .iter()
                .filter(|i| i.own.iter().any(|w| matches(q, w)))
                .count();
            (1.0 + items.len() as f64 / (1.0 + hits as f64)).ln()
        })
        .collect();
    let mut ranked: Vec<(f64, Vec<&str>, &Item)> = Vec::new();
    for item in &items {
        let mut score = 0.0;
        let mut why = Vec::new();
        let mut direct = false;
        for (q, weight) in query.iter().zip(&weights) {
            if item.own.iter().any(|w| matches(q, w)) {
                score += weight;
                direct = true;
            } else if item.context.iter().any(|w| matches(q, w)) {
                score += weight * 0.4;
            } else {
                continue;
            }
            why.push(q.as_str());
        }
        if direct || (item.function && why.len() >= 2) {
            ranked.push((score, why, item));
        }
    }
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| (&a.2.file, a.2.line).cmp(&(&b.2.file, b.2.line)))
    });

    if ranked.is_empty() {
        writeln!(
            out,
            "Nothing matched. Try words that appear in the code or comments."
        )?;
    }
    // Functions first, then single places. One hit per line.
    ranked.sort_by_key(|r| !r.2.function);
    let mut shown: Vec<&Item> = Vec::new();
    let mut functions = 0;
    for (_, why, item) in &ranked {
        let near = shown
            .iter()
            .any(|s| !item.function && !s.function && s.file == item.file && s.line == item.line);
        if near || (item.function && functions == 4) {
            continue;
        }
        functions += usize::from(item.function);
        shown.push(item);
        let source = std::fs::read_to_string(root.join(&item.file)).unwrap_or_default();
        let code = source.lines().nth(item.line as usize - 1).unwrap_or("");
        let code: String = code.trim().chars().take(80).collect();
        writeln!(out, "{}. {}", shown.len(), item.title)?;
        writeln!(out, "   {}:{}", item.file, item.line)?;
        writeln!(out, "   {code}")?;
        writeln!(out, "   (matches: {})\n", why.join(", "))?;
        if shown.len() == 8 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names_into_words() {
        assert_eq!(words("weekStartTicks"), ["week", "start", "tick"]);
        assert_eq!(words("x-axis XAxis"), ["x", "axis", "xaxis"]);
    }
}
