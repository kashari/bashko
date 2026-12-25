//! Web references that no language server resolves: HTML `class` / `id`
//! attributes to the CSS selectors that style them, `href="#id"` to the element
//! with that id, and `var(--x)` to the custom property's declarations.
//!
//! Definitions (`.card`, `#main`, `--accent`) come from stylesheets and the
//! `<style>` elements of HTML documents and feed the symbol index (see
//! [`super::Syntax::tags`]), so a lookup is an exact index query. A `--name` symbol carries
//! its declared value as its container.

use super::lines::LineIndex;
use super::{Grammar, parse};
use crate::SymbolTag;
use ide_core::SymbolKind;
use tree_sitter::{Node, Tree};

/// Index symbol kinds of web definitions; names carry the CSS sigil. None is type-like:
/// like IDEA, Go to Class leaves selectors to Go to Symbol.
pub const CSS_CLASS: SymbolKind = SymbolKind::Property;
pub(crate) const CSS_ID: SymbolKind = SymbolKind::Field;
pub(crate) const CSS_VARIABLE: SymbolKind = SymbolKind::Variable;

/// Grammars whose documents carry web definitions and references.
pub(crate) fn is_web_grammar(name: &str) -> bool {
    matches!(name, "css" | "html")
}

/// Stylesheet text embedded in a document: `(byte offset, text)`.
fn css_regions<'t>(grammar: &str, tree: &Tree, text: &'t str) -> Vec<(usize, &'t str)> {
    match grammar {
        "css" => vec![(0, text)],
        "html" => {
            let mut out = Vec::new();
            walk(tree.root_node(), &mut |n| {
                if n.kind() == "style_element" {
                    let mut c = n.walk();
                    for raw in n.children(&mut c).filter(|c| c.kind() == "raw_text") {
                        out.push((raw.start_byte(), &text[raw.start_byte()..raw.end_byte()]));
                    }
                    return false;
                }
                true
            });
            out
        }
        _ => Vec::new(),
    }
}

/// Pre-order walk; `f` returns whether to descend.
pub(crate) fn walk<'t>(n: Node<'t>, f: &mut dyn FnMut(Node<'t>) -> bool) {
    let mut cursor = n.walk();
    loop {
        if f(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn text_of<'t>(n: Node, text: &'t str) -> &'t str {
    text.get(n.start_byte()..n.end_byte()).unwrap_or_default()
}

/// `.name`, `#name` and `--name` definitions in `text` (a stylesheet, or a document with `<style>`).
pub(crate) fn definitions(g: &Grammar, css: Option<&Grammar>, tree: &Tree, text: &str) -> Vec<SymbolTag> {
    let idx = LineIndex::new(text);
    let mut out = Vec::new();
    for (base, css_text) in css_regions(g.spec.name, tree, text) {
        let parsed;
        let css_tree = if base == 0 && g.spec.name == "css" {
            tree
        } else {
            let Some(css) = css else { continue };
            let Some(t) = parse(&css.language, css_text, None) else { continue };
            parsed = t;
            &parsed
        };
        walk(css_tree.root_node(), &mut |n| {
            let def = match n.kind() {
                "class_name" if n.parent().is_some_and(|p| p.kind() == "class_selector") => {
                    Some((format!(".{}", text_of(n, css_text)), CSS_CLASS, None))
                }
                "id_name" => Some((format!("#{}", text_of(n, css_text)), CSS_ID, None)),
                "property_name" if text_of(n, css_text).starts_with("--") => {
                    Some((text_of(n, css_text).to_owned(), CSS_VARIABLE, declared_value(n, css_text)))
                }
                _ => None,
            };
            if let Some((name, kind, container)) = def {
                let range = idx.range(base + n.start_byte(), base + n.end_byte());
                out.push(SymbolTag { name, kind, container, range, definition: true, bases: Vec::new(), flavor: None });
            }
            true
        });
    }
    out
}

/// The value a custom property declares (`n` is its `property_name`), whitespace collapsed and
/// cut at [`MAX_VALUE_CHARS`]: the container of its `--name` symbol, so completion and hover
/// show it without reading the file.
fn declared_value(n: Node, text: &str) -> Option<String> {
    let decl = n.parent().filter(|p| p.kind() == "declaration")?;
    let rest = text.get(n.end_byte()..decl.end_byte())?.trim_start().strip_prefix(':')?;
    let value = rest.trim().trim_end_matches(';').split_whitespace().collect::<Vec<_>>().join(" ");
    (!value.is_empty()).then(|| value.chars().take(MAX_VALUE_CHARS).collect())
}

const MAX_VALUE_CHARS: usize = 120;
