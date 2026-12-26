use crate::model::*;
use anyhow::{Context, Result};
use rusqlite::OptionalExtension;
use rusqlite::{params, Connection};
use std::collections::HashSet;
use std::path::Path;

const SCHEMA_VERSION: &str = "4";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY, hash TEXT NOT NULL, directive TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS symbols (
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    name TEXT NOT NULL, kind TEXT NOT NULL,
    exported INTEGER NOT NULL, is_default INTEGER NOT NULL,
    start_line INTEGER NOT NULL, end_line INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file);
CREATE TABLE IF NOT EXISTS docs (
    owner INTEGER PRIMARY KEY REFERENCES symbols(id) ON DELETE CASCADE,
    text TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS hooks (
    name TEXT NOT NULL,
    line INTEGER NOT NULL,
    owner INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS locals (
    line INTEGER NOT NULL,
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    value TEXT NOT NULL,
    owner INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS jsx_elements (
    id INTEGER PRIMARY KEY,
    idx INTEGER NOT NULL,
    file TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    name TEXT NOT NULL,
    line INTEGER NOT NULL,
    parent INTEGER REFERENCES jsx_elements(id) ON DELETE CASCADE,
    in_attribute TEXT,
    owner INTEGER REFERENCES symbols(id) ON DELETE CASCADE,
    UNIQUE(file, idx)
);
CREATE TABLE IF NOT EXISTS jsx_props (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('attribute', 'spread')),
    name TEXT,
    value TEXT,
    value_kind TEXT CHECK (value_kind IN ('none', 'string', 'expression') OR value_kind IS NULL),
    jsx_id INTEGER NOT NULL REFERENCES jsx_elements(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    UNIQUE(jsx_id, idx),
    CONSTRAINT valid_shape CHECK (
        (kind = 'attribute' 
            AND name IS NOT NULL 
            AND value_kind IS NOT NULL
            AND (
                (value IS NULL AND value_kind = 'none') 
                OR 
                (value IS NOT NULL AND value_kind <> 'none')
            )
        )
        OR
        (kind = 'spread' AND name IS NULL AND value IS NOT NULL AND value_kind IS NULL)
    )
);
CREATE TABLE IF NOT EXISTS imports (
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    source TEXT NOT NULL, resolved TEXT, line INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_imports_resolved ON imports(resolved);
CREATE TABLE IF NOT EXISTS import_specifiers (
    import_id INTEGER NOT NULL REFERENCES imports(id) ON DELETE CASCADE,
    imported TEXT NOT NULL, local TEXT NOT NULL);
";

const DROP_ALL: &str = "
DROP TABLE IF EXISTS import_specifiers; 
DROP TABLE IF EXISTS imports;
DROP TABLE IF EXISTS jsx_props;
DROP TABLE IF EXISTS jsx_elements;
DROP TABLE IF EXISTS docs;
DROP TABLE IF EXISTS hooks;
DROP TABLE IF EXISTS locals;
DROP TABLE IF EXISTS symbols; 
DROP TABLE IF EXISTS files; 
DROP TABLE IF EXISTS meta;
";

/// A file that imports some other file, with the bindings it imports.
#[derive(Debug, Clone)]
pub struct Importer {
    pub file: String,
    pub line: u32,
    pub specifiers: Vec<Specifier>,
}

#[derive(Debug, Clone)]
pub struct FileSummary {
    pub path: String,
    pub directive: Directive,
    pub exports: Vec<String>,
}

/// One JSX element as stored in the database (ids are row ids, not list positions).
#[derive(Debug, Clone)]
pub struct JsxRow {
    pub id: i64,
    pub parent: Option<i64>,
    pub name: String,
    pub line: u32,
    pub in_attribute: Option<String>,
}

/// Eine Stelle, an der eine Komonente gerendert wird
#[derive(Debug, Clone)]
pub struct JsxUsage {
    pub file: String,
    pub owner: String,
    pub owner_start_line: u32,
    pub element_id: i64,
    pub line: u32,
    pub in_attribute: Option<String>,
    pub parent_name: Option<String>,
}

/// (Quelle, aufgelöster Pfad, importierter Name, Mitglied)
type ImportRow = (String, Option<String>, String, Option<String>);

/// A local variable inside a top-level declaration.
pub struct LocalRow {
    pub file: String,
    pub owner: String,
    pub name: String,
    pub value: String,
    pub line: u32,
}

/// `(file, owner, element name, line, id)`
pub type ElementRow = (String, String, String, u32, i64);

pub struct Store {
    conn: Connection,
}

pub enum ImportTarget {
    Project(String),
    Package(String),
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        // The index is derived data: on a schema change we rebuild instead of migrating.
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |r| r.get(0),
            )
            .ok();
        if version.as_deref().is_some_and(|v| v != SCHEMA_VERSION) {
            conn.execute_batch(DROP_ALL)?;
        }
        conn.execute_batch(SCHEMA)?;
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('schema_version', ?1)",
            [SCHEMA_VERSION],
        )?;
        Ok(Self { conn })
    }

    pub fn file_hash(&self, path: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT hash FROM files WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .ok())
    }

    pub fn known_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM files ORDER BY path")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn remove_file(&self, path: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    /// Replace everything stored for `f.path` atomically.
    pub fn upsert_file(&mut self, f: &FileIndex) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM files WHERE path = ?1", [&f.path])?;
        tx.execute(
            "INSERT INTO files(path, hash, directive) VALUES (?1, ?2, ?3)",
            params![f.path, f.hash, f.directive.as_str()],
        )?;
        let mut symbol_ids: Vec<i64> = Vec::with_capacity(f.symbols.len());
        {
            let mut stmt = tx.prepare(
                "INSERT INTO symbols(file, name, kind, exported, is_default, start_line, end_line)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for s in &f.symbols {
                stmt.execute(params![
                    f.path,
                    s.name,
                    s.kind.as_str(),
                    s.exported,
                    s.is_default,
                    s.start_line,
                    s.end_line
                ])?;
                let id = tx.last_insert_rowid();
                symbol_ids.push(id);
            }
        }
        for imp in &f.imports {
            tx.execute(
                "INSERT INTO imports(file, source, resolved, line) VALUES (?1, ?2, ?3, ?4)",
                params![f.path, imp.source, imp.resolved, imp.line],
            )?;
            let id = tx.last_insert_rowid();
            for sp in &imp.specifiers {
                tx.execute(
                    "INSERT INTO import_specifiers(import_id, imported, local) VALUES (?1, ?2, ?3)",
                    params![id, sp.imported, sp.local],
                )?;
            }
        }
        let mut jsx_ids: Vec<i64> = Vec::with_capacity(f.jsx.len());
        for (idx, jsx) in f.jsx.iter().enumerate() {
            let parent = jsx.parent.map(|p| jsx_ids[p]);
            let owner = jsx.owner.map(|o| symbol_ids[o]);

            tx.execute(
                "INSERT INTO jsx_elements
                    (idx, file, name, line, parent, in_attribute, owner) 
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    idx as i64,
                    f.path,
                    jsx.name,
                    jsx.line,
                    parent,
                    jsx.in_attribute,
                    owner,
                ],
            )?;

            let jsx_id = tx.last_insert_rowid();
            jsx_ids.push(jsx_id);

            for (prop_idx, prop) in jsx.props.iter().enumerate() {
                let (kind, name, value, value_kind): (
                    &str,
                    Option<&str>,
                    Option<&str>,
                    Option<&str>,
                ) = match prop {
                    JsxProp::Attribute(attr) => match &attr.value {
                        AttrValue::None => {
                            ("attribute", Some(attr.name.as_str()), None, Some("none"))
                        }
                        AttrValue::StringFragment(value) => (
                            "attribute",
                            Some(attr.name.as_str()),
                            Some(value.as_str()),
                            Some("string"),
                        ),
                        AttrValue::JsxExpression(value) => (
                            "attribute",
                            Some(attr.name.as_str()),
                            Some(value.as_str()),
                            Some("expression"),
                        ),
                    },

                    JsxProp::Spread(expression) => {
                        ("spread", None, Some(expression.as_str()), None)
                    }
                };

                tx.execute(
                    "INSERT INTO jsx_props
                        (kind, name, value, value_kind, jsx_id, idx) 
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![kind, name, value, value_kind, jsx_id, prop_idx as i64,],
                )?;
            }
        }
        for l in &f.locals {
            tx.execute(
                "INSERT INTO locals(name, value, owner, line) VALUES (?1, ?2, ?3, ?4)",
                params![l.name, l.value, symbol_ids[l.owner], l.line],
            )?;
        }
        for (owner, text) in &f.docs {
            tx.execute(
                "INSERT INTO docs(owner, text) VALUES (?1, ?2)",
                params![symbol_ids[*owner], text],
            )?;
        }
        for h in &f.hooks {
            tx.execute(
                "INSERT INTO hooks(name, line, owner) VALUES (?1, ?2, ?3)",
                params![h.name, h.line, symbol_ids[h.owner]],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Symbols matching `name`: exact (case-sensitive) or, if `fuzzy`, substring (case-insensitive).
    pub fn find_symbols(&self, name: &str, fuzzy: bool) -> Result<Vec<(String, Symbol)>> {
        let sql = if fuzzy {
            "SELECT file, name, kind, exported, is_default, start_line, end_line FROM symbols
             WHERE instr(lower(name), lower(?1)) > 0 ORDER BY name, file, start_line"
        } else {
            "SELECT file, name, kind, exported, is_default, start_line, end_line FROM symbols
             WHERE name = ?1 ORDER BY file, start_line"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([name], |r| {
            Ok((
                r.get::<_, String>(0)?,
                Symbol {
                    name: r.get(1)?,
                    kind: SymbolKind::parse(&r.get::<_, String>(2)?),
                    exported: r.get(3)?,
                    is_default: r.get(4)?,
                    start_line: r.get(5)?,
                    end_line: r.get(6)?,
                },
            ))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn directive_of(&self, path: &str) -> Result<Directive> {
        let d: Option<String> = self
            .conn
            .query_row("SELECT directive FROM files WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .ok();
        Ok(d.map(|s| Directive::parse(&s)).unwrap_or(Directive::None))
    }

    pub fn importers_of(&self, path: &str) -> Result<Vec<Importer>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, file, line FROM imports WHERE resolved = ?1 ORDER BY file, line",
        )?;
        let heads: Vec<(i64, String, u32)> = stmt
            .query_map([path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut spec_stmt = self
            .conn
            .prepare("SELECT imported, local FROM import_specifiers WHERE import_id = ?1")?;
        let mut out = Vec::new();
        for (id, file, line) in heads {
            let specifiers = spec_stmt
                .query_map([id], |r| {
                    Ok(Specifier {
                        imported: r.get(0)?,
                        local: r.get(1)?,
                    })
                })?
                .collect::<std::result::Result<_, _>>()?;
            out.push(Importer {
                file,
                line,
                specifiers,
            });
        }
        Ok(out)
    }

    /// JSX elements owned by one symbol, in document order (parents before children).
    pub fn jsx_of_symbol(&self, file: &str, name: &str, start_line: u32) -> Result<Vec<JsxRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.id, e.parent, e.name, e.line, e.in_attribute
            FROM jsx_elements e JOIN symbols s ON e.owner = s.id
            WHERE s.file = ?1 AND s.name = ?2 AND s.start_line = ?3
            ORDER BY e.idx",
        )?;
        let rows = stmt.query_map(params![file, name, start_line], |r| {
            Ok(JsxRow {
                id: r.get(0)?,
                parent: r.get(1)?,
                name: r.get(2)?,
                line: r.get(3)?,
                in_attribute: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Findet die Definition eines Exports, auch über Re-Exports hinweg.
    fn find_export(
        &self,
        file: &str,
        name: &str,
        seen: &mut HashSet<(String, String)>,
    ) -> Result<Option<(String, Symbol)>> {
        if !seen.insert((file.to_string(), name.to_string())) {
            return Ok(None);
        }
        let own = self.symbols_of_file(file)?.into_iter().find(|s| {
            s.exported
                && if name == "default" {
                    s.is_default
                } else {
                    s.name == name
                }
        });
        if let Some(s) = own {
            return Ok(Some((file.to_string(), s)));
        }
        // `export { x } from`, `import x` + `export { x }`, `export * from`
        let mut stmt = self.conn.prepare(
            "SELECT i.resolved, s.imported
            FROM imports i JOIN import_specifiers s ON s.import_id = i.id
            WHERE i.file = ?1 AND i.resolved IS NOT NULL
            AND (s.local = ?2 OR (s.local = '*' AND ?2 <> 'default'))",
        )?;
        let hops = stmt
            .query_map(params![file, name], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (next, imported) in hops {
            let next_name = if imported == "*" {
                name
            } else {
                imported.as_str()
            };
            if let Some(found) = self.find_export(&next, next_name, seen)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// (Quelle, Pfad, importierter Name, Mitglied) für `Foo` oder `Foo.Bar`.
    fn import_of(&self, file: &str, name: &str) -> Result<Option<ImportRow>> {
        let (base, member) = match name.split_once('.') {
            Some((b, m)) => (b, Some(m.to_string())),
            None => (name, None),
        };
        Ok(self
            .conn
            .query_row(
                "SELECT i.source, i.resolved, s.imported
                FROM imports i JOIN import_specifiers s ON s.import_id = i.id
                WHERE i.file = ?1 AND s.local = ?2
                LIMIT 1",
                params![file, base],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, member.clone())),
            )
            .optional()?)
    }

    /// Welche Komponente im Projekt steckt hinter diesem JSX-Namen?
    pub fn resolve_component(&self, file: &str, name: &str) -> Result<Option<(String, Symbol)>> {
        let Some((_, resolved, imported, member)) = self.import_of(file, name)? else {
            // Kein Import: in derselben Datei definiert
            return Ok(self
                .symbols_of_file(file)?
                .into_iter()
                .find(|s| s.name == name && s.kind == SymbolKind::Component)
                .map(|s| (file.to_string(), s)));
        };
        let Some(path) = resolved else {
            return Ok(None);
        };
        let wanted = match (imported.as_str(), member) {
            ("*", Some(m)) => m,             // import * as UI  ->  <UI.Card>
            (_, Some(_)) => return Ok(None), // <Card.Header>: noch nicht auflösbar
            _ => imported,
        };
        self.find_export(&path, &wanted, &mut HashSet::new())
    }

    pub fn import_target(&self, file: &str, name: &str) -> Result<Option<ImportTarget>> {
        let Some((source, resolved, _, _)) = self.import_of(file, name)? else {
            return Ok(None);
        };
        let Some(path) = resolved else {
            return Ok(Some(ImportTarget::Package(source)));
        };
        let real = self.resolve_component(file, name)?.map(|(f, _)| f);
        Ok(Some(ImportTarget::Project(real.unwrap_or(path))))
    }

    pub fn jsx_usages(&self, file: &str, name: &str, is_default: bool) -> Result<Vec<JsxUsage>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.file, s.name, s.start_line, e.id, e.line, e.in_attribute, p.name, e.name
            FROM jsx_elements e
            JOIN symbols s ON s.id = e.owner
            LEFT JOIN jsx_elements p ON p.id = e.parent
            ORDER BY s.file, e.idx",
        )?;
        let all = stmt
            .query_map([], |r| {
                Ok((
                    JsxUsage {
                        file: r.get(0)?,
                        owner: r.get(1)?,
                        owner_start_line: r.get(2)?,
                        element_id: r.get(3)?,
                        line: r.get(4)?,
                        in_attribute: r.get(5)?,
                        parent_name: r.get(6)?,
                    },
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut out = Vec::new();
        for (usage, element) in all {
            if let Some((f, s)) = self.resolve_component(&usage.file, &element)? {
                if f == file && (s.name == name || (is_default && s.is_default)) {
                    out.push(usage);
                }
            }
        }
        Ok(out)
    }

    /// Every file with its directive and the names it exports (`default` included).
    pub fn file_summaries(&self) -> Result<Vec<FileSummary>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, directive FROM files ORDER BY path")?;
        let files: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut sym_stmt = self.conn.prepare(
            "SELECT name, is_default FROM symbols WHERE file = ?1 AND exported = 1 ORDER BY name",
        )?;
        let mut out = Vec::new();
        for (path, directive) in files {
            let mut exports = Vec::new();
            let rows = sym_stmt.query_map([&path], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            })?;
            for row in rows {
                let (name, is_default) = row?;
                exports.push(name);
                if is_default {
                    exports.push("default".to_string());
                }
            }
            out.push(FileSummary {
                path,
                directive: Directive::parse(&directive),
                exports,
            });
        }
        Ok(out)
    }

    pub fn counts(&self) -> Result<(i64, i64, i64)> {
        let q = |t: &str| -> Result<i64> {
            Ok(self
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?)
        };
        Ok((q("files")?, q("symbols")?, q("imports")?))
    }

    pub fn jsx_props(&self, jsx_id: i64) -> Result<Vec<JsxProp>> {
        let mut stmt = self.conn.prepare(
            "SELECT kind, name, value, value_kind
            FROM jsx_props
            WHERE jsx_id = ?1
            ORDER BY idx",
        )?;
        let rows = stmt.query_map(params![jsx_id], |r| {
            let kind: String = r.get(0)?;
            if kind == "spread" {
                return Ok(JsxProp::Spread(r.get(2)?));
            }
            let value_kind: String = r.get(3)?;
            let value = match value_kind.as_str() {
                "string" => AttrValue::StringFragment(r.get(2)?),
                "expression" => AttrValue::JsxExpression(r.get(2)?),
                _ => AttrValue::None,
            };
            Ok(JsxProp::Attribute(JsxAttribute {
                name: r.get(1)?,
                value,
            }))
        })?;

        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Alle Symbole einer Datei.
    pub fn symbols_of_file(&self, file: &str) -> Result<Vec<Symbol>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, kind, exported, is_default, start_line, end_line
            FROM symbols WHERE file = ?1 ORDER BY start_line",
        )?;
        let rows = stmt.query_map(params![file], |r| {
            Ok(Symbol {
                name: r.get(0)?,
                kind: SymbolKind::parse(&r.get::<_, String>(1)?),
                exported: r.get(2)?,
                is_default: r.get(3)?,
                start_line: r.get(4)?,
                end_line: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn doc_of(&self, file: &str, start_line: u32) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT d.text FROM docs d JOIN symbols s ON s.id = d.owner
                 WHERE s.file = ?1 AND s.start_line = ?2",
                params![file, start_line],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn hooks_of(&self, file: &str, start_line: u32) -> Result<Vec<(String, u32)>> {
        let mut stmt = self.conn.prepare(
            "SELECT h.name, h.line FROM hooks h JOIN symbols s ON s.id = h.owner
             WHERE s.file = ?1 AND s.start_line = ?2 ORDER BY h.line",
        )?;
        let rows = stmt.query_map(params![file, start_line], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn all_locals(&self) -> Result<Vec<LocalRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.file, s.name, l.name, l.value, l.line
             FROM locals l JOIN symbols s ON s.id = l.owner ORDER BY s.file, l.line",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(LocalRow {
                file: r.get(0)?,
                owner: r.get(1)?,
                name: r.get(2)?,
                value: r.get(3)?,
                line: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Every JSX element as `(file, owner, element name, line, id)`.
    pub fn all_elements(&self) -> Result<Vec<ElementRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.file, s.name, e.name, e.line, e.id
             FROM jsx_elements e JOIN symbols s ON s.id = e.owner ORDER BY s.file, e.idx",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn local_value(
        &self,
        file: &str,
        owner_start_line: u32,
        name: &str,
    ) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT l.value FROM locals l JOIN symbols s ON l.owner = s.id
                 WHERE s.file = ?1 AND s.start_line = ?2 AND l.name = ?3",
                params![file, owner_start_line, name],
                |r| r.get(0),
            )
            .optional()?)
    }
}
