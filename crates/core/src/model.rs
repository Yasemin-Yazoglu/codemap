use serde::{Deserialize, Serialize};
use std::fmt;

/// A React/Next.js module-level directive (`"use client"` / `"use server"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Directive {
    None,
    UseClient,
    UseServer,
}

impl Directive {
    pub fn as_str(self) -> &'static str {
        match self {
            Directive::None => "none",
            Directive::UseClient => "use client",
            Directive::UseServer => "use server",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "use client" => Directive::UseClient,
            "use server" => Directive::UseServer,
            _ => Directive::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolKind {
    Function,
    /// Capitalised function (heuristic: we do not yet verify it returns JSX).
    Component,
    /// `useXxx` function.
    Hook,
    Class,
    Variable,
    Type,
}

impl SymbolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Component => "component",
            SymbolKind::Hook => "hook",
            SymbolKind::Class => "class",
            SymbolKind::Variable => "variable",
            SymbolKind::Type => "type",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "component" => SymbolKind::Component,
            "hook" => SymbolKind::Hook,
            "class" => SymbolKind::Class,
            "variable" => SymbolKind::Variable,
            "type" => SymbolKind::Type,
            _ => SymbolKind::Function,
        }
    }
}

impl fmt::Display for SymbolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub exported: bool,
    pub is_default: bool,
    /// 1-based, inclusive.
    pub start_line: u32,
    pub end_line: u32,
}

/// One imported binding. `imported` is the exported name, `"default"` or `"*"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Specifier {
    pub imported: String,
    pub local: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Import {
    pub source: String,
    /// Project-relative path if the import points at a file inside the project.
    pub resolved: Option<String>,
    pub specifiers: Vec<Specifier>,
    pub line: u32,
}

/// Everything extracted from one source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIndex {
    /// Project-relative, forward slashes.
    pub path: String,
    pub hash: String,
    pub directive: Directive,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<Import>,
    pub jsx: Vec<JsxElement>,
    pub locals: Vec<LocalVar>,
    /// `(symbol index, text)` of `/** ... */` comments.
    pub docs: Vec<(usize, String)>,
    pub hooks: Vec<HookCall>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JsxProp {
    Attribute(JsxAttribute),
    Spread(String),
}

// Jsx attribute values
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttrValue {
    None,
    StringFragment(String),
    JsxExpression(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsxAttribute {
    pub name: String,
    pub value: AttrValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsxElement {
    pub name: String,
    pub line: u32,
    pub props: Vec<JsxProp>,
    pub parent: Option<usize>,
    pub in_attribute: Option<String>,
    pub owner: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalVar {
    pub name: String,
    pub value: String,
    pub owner: usize,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookCall {
    pub name: String,
    pub line: u32,
    pub owner: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_tooltip_example_by_hand() {
        let elements: Vec<JsxElement> = vec![
            JsxElement {
                name: "BarChart".to_string(),
                line: 9,
                props: vec![
                    JsxProp::Attribute(JsxAttribute {
                        name: "width".to_string(),
                        value: AttrValue::JsxExpression(600.to_string()),
                    }),
                    JsxProp::Attribute(JsxAttribute {
                        name: "height".to_string(),
                        value: AttrValue::JsxExpression(300.to_string()),
                    }),
                    JsxProp::Attribute(JsxAttribute {
                        name: "data".to_string(),
                        value: AttrValue::JsxExpression("data".to_string()),
                    }),
                ],
                parent: None,
                in_attribute: None,
                owner: None,
            },
            JsxElement {
                name: "Tooltip".to_string(),
                line: 12,
                props: vec![JsxProp::Attribute(JsxAttribute {
                    name: "content".to_string(),
                    value: AttrValue::JsxExpression("<CustomTooltip />".to_string()),
                })],
                parent: Some(0),
                in_attribute: None,
                owner: None,
            },
            JsxElement {
                name: "CustomTooltip".to_string(),
                line: 12,
                props: Vec::new(),
                parent: Some(1),
                in_attribute: Some("content".to_string()),
                owner: None,
            },
        ];
        assert_eq!(elements[2].in_attribute, Some("content".to_string()));
    }
}
