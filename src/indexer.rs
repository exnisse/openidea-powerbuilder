//! Background document indexer for PowerScript files.
//!
//! Publishes cross-file definitions, references, and inheritance aliases so
//! OpenIDEA can resolve Go to Definition / Declaration, Find Usages, and
//! Rename across the entire project without scanning files or running an
//! external language server.
//!
//! Key schema (all lowercased since PowerScript is case-insensitive):
//! - Types / classes / structures: `type#<name>`
//! - Functions / subroutines / events: `sym#<name>`
//! - Inheritance aliases: `type#<child>#` -> `type#<parent>#`
//!
//! Every anchor range covers **exactly** the identifier name in 0-based
//! UTF-16 columns, as required by OpenIDEA's Rename & Find Usages contract.

use crate::powerscript::{self, Kind, LineIndex, is_keyword, is_primitive_type, next_sig, prev_on_line};
use openidea_plugin::indexing::{Alias, Anchor, Document, Edges};
use openidea_plugin::syntax::SymbolKind;
use std::collections::HashSet;

const MAX_ANCHORS: usize = 4096;
const MAX_ALIASES: usize = 256;

pub fn index(doc: &Document) -> Edges {
    let src = &doc.text;
    let lines = LineIndex::new(src);
    let lexemes = powerscript::lex(src);
    let symbols = powerscript::outline(src);

    let mut edges = Edges::default();
    let mut def_spans: HashSet<(usize, usize)> = HashSet::new();

    // 1. Definitions from outline (types, structs, functions, subroutines, events)
    for sym in &symbols {
        let lower = sym.name.to_ascii_lowercase();
        let key = match sym.kind {
            SymbolKind::Class | SymbolKind::Struct => format!("type#{lower}"),
            SymbolKind::Function | SymbolKind::Method | SymbolKind::Event => format!("sym#{lower}"),
            _ => continue,
        };
        let range = lines.range(src, sym.name_range.start, sym.name_range.end);
        def_spans.insert((sym.name_range.start, sym.name_range.end));
        edges.definitions.push(Anchor { key, range });
    }

    // 2. References and inheritance aliases (skip `forward` and `prototypes` sections)
    let mut in_forward = false;
    let mut in_prototypes = false;
    let mut in_type_body = false;

    for (idx, lx) in lexemes.iter().enumerate() {
        if lx.kind != Kind::Ident {
            continue;
        }

        let raw = lx.text(src);
        let lower = raw.to_ascii_lowercase();
        let prev = prev_on_line(&lexemes, idx).map(|p| lexemes[p].text(src).to_ascii_lowercase());
        let next = next_sig(&lexemes, idx + 1).map(|n| lexemes[n].text(src));
        let next_lower = next.map(str::to_ascii_lowercase);

        if lower == "end" {
            match next_lower.as_deref() {
                Some("forward") => in_forward = false,
                Some("prototypes") => in_prototypes = false,
                Some("type") => in_type_body = false,
                _ => {}
            }
            continue;
        }
        if prev.as_deref() == Some("end") {
            continue;
        }
        if lower == "forward" && prev.is_none() {
            if next_lower.as_deref() == Some("prototypes") {
                in_prototypes = true;
            } else {
                in_forward = true;
            }
            continue;
        }
        if lower == "type" && next_lower.as_deref() == Some("prototypes") {
            in_prototypes = true;
            continue;
        }
        if lower == "type"
            && next_lower.as_deref() != Some("variables")
            && next_sig(&lexemes, idx + 1)
                .and_then(|n| next_sig(&lexemes, n + 1))
                .is_some_and(|f| lexemes[f].text(src).eq_ignore_ascii_case("from"))
        {
            in_type_body = true;
        }
        if in_forward || in_prototypes {
            continue;
        }
        if in_type_body && prev.as_deref() != Some("from") {
            continue;
        }

        if def_spans.contains(&(lx.start, lx.end)) {
            continue;
        }
        if is_keyword(&lower) || is_primitive_type(&lower) {
            continue;
        }

        // `type Child from Parent` -> reference `type#parent` + inheritance alias
        if prev.as_deref() == Some("from") {
            let parent_key = format!("type#{lower}");
            edges.references.push(Anchor {
                key: parent_key,
                range: lines.range(src, lx.start, lx.end),
            });
            // Find the enclosing `type <Child> from` on the same line
            if let Some(from_idx) = prev_on_line(&lexemes, idx)
                && let Some(child_idx) = prev_on_line(&lexemes, from_idx)
                && lexemes[child_idx].kind == Kind::Ident
            {
                let child_lower = lexemes[child_idx].text(src).to_ascii_lowercase();
                if child_lower != lower && !is_keyword(&child_lower) {
                    edges.aliases.push(Alias {
                        prefix: format!("type#{child_lower}#"),
                        target: format!("type#{lower}#"),
                    });
                }
            }
            continue;
        }

        // `obj = create MyClass` or `throw create MyError`
        if prev.as_deref() == Some("create") {
            edges.references.push(Anchor {
                key: format!("type#{lower}"),
                range: lines.range(src, lx.start, lx.end),
            });
            continue;
        }

        // Function / method / event call: `foo(` or `super::foo`
        if next == Some("(") || prev.as_deref() == Some("::") {
            edges.references.push(Anchor {
                key: format!("sym#{lower}"),
                range: lines.range(src, lx.start, lx.end),
            });
            continue;
        }

        // Type reference in a variable declaration: `n_myclass lnv_obj`
        if let Some(next_idx) = next_sig(&lexemes, idx + 1)
            && lexemes[next_idx].kind == Kind::Ident
        {
            let next_raw = lexemes[next_idx].text(src);
            let next_lower = next_raw.to_ascii_lowercase();
            let at_type_pos = matches!(
                prev.as_deref(),
                None | Some("public")
                    | Some("private")
                    | Some("protected")
                    | Some("global")
                    | Some("shared")
                    | Some("ref")
                    | Some("readonly")
                    | Some("(")
                    | Some(",")
            );
            if at_type_pos
                && !is_keyword(&next_lower)
                && !is_primitive_type(&next_lower)
                && !matches!(next_raw, "end" | "from" | "to" | "then")
            {
                edges.references.push(Anchor {
                    key: format!("type#{lower}"),
                    range: lines.range(src, lx.start, lx.end),
                });
            }
        }
    }

    // Respect OpenIDEA host limits (4,096 defs/refs, 256 aliases per document)
    edges.definitions.truncate(MAX_ANCHORS);
    edges.references.truncate(MAX_ANCHORS);
    edges.aliases.truncate(MAX_ALIASES);

    edges
}
