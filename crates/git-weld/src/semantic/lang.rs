mod go;
mod js_ts;
mod python;
mod rust;

use super::items::{Frame, ItemKind, NameBuilder, Reference, ReferenceKind, text};
use crate::semantic::Language;
use std::collections::HashSet;
use tree_sitter::{Node, Point, Query, QueryCursor, StreamingIterator, Tree};

pub(super) fn is_trivia(language: Language, node: Node) -> bool {
    match language {
        Language::Rust => rust::is_trivia(node),
        Language::Python => python::is_trivia(node),
        Language::Go => go::is_trivia(node),
        Language::JavaScript | Language::TypeScript | Language::Tsx => js_ts::is_trivia(node),
    }
}

pub(super) fn describe<'tree>(
    language: Language,
    name: &mut NameBuilder<'_>,
    node: Node<'tree>,
) -> Option<(&'static str, Option<Node<'tree>>)> {
    match language {
        Language::Rust => rust::describe(name, node),
        Language::Python => python::describe(name, node),
        Language::Go => go::describe(name, node),
        Language::JavaScript | Language::TypeScript | Language::Tsx => js_ts::describe(name, node),
    }
}

pub(super) fn is_atomic(language: Language, node: Node) -> bool {
    match language {
        Language::Rust => rust::is_atomic(node),
        Language::Python => python::is_atomic(node),
        Language::Go => go::is_atomic(node),
        Language::JavaScript | Language::TypeScript | Language::Tsx => js_ts::is_atomic(node),
    }
}

pub(super) fn is_ignored(language: Language, node: Node) -> bool {
    match language {
        Language::Python => python::is_ignored(node),
        Language::Rust
        | Language::Go
        | Language::JavaScript
        | Language::TypeScript
        | Language::Tsx => false,
    }
}

pub(super) fn may_drop_trailing_comma(language: Language, parent: Node) -> bool {
    match language {
        Language::Rust => rust::may_drop_trailing_comma(parent),
        Language::Python => python::may_drop_trailing_comma(parent),
        Language::Go | Language::JavaScript | Language::TypeScript | Language::Tsx => true,
    }
}

pub(super) fn trailing_comma_is_optional(language: Language, frame: &Frame) -> bool {
    match language {
        Language::Rust => rust::trailing_comma_is_optional(frame),
        Language::Python => python::trailing_comma_is_optional(frame),
        Language::Go => go::trailing_comma_is_optional(frame),
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            js_ts::trailing_comma_is_optional(frame)
        }
    }
}

pub(super) fn item_kind(language: Language, node: Node) -> ItemKind {
    match language {
        Language::Rust => rust::item_kind(node),
        Language::Python => python::item_kind(node),
        Language::Go => go::item_kind(node),
        Language::JavaScript | Language::TypeScript | Language::Tsx => js_ts::item_kind(node),
    }
}

pub(super) fn extract_signature(
    language: Language,
    source: &str,
    start_byte: usize,
    node: Node,
) -> (Option<String>, Option<String>) {
    match language {
        Language::Rust => rust::extract_signature(source, start_byte, node),
        Language::Python => python::extract_signature(source, start_byte, node),
        Language::Go => go::extract_signature(source, start_byte, node),
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            js_ts::extract_signature(source, start_byte, node)
        }
    }
}

pub(super) fn references(language: Language, source: &str, tree: &Tree) -> Vec<Reference> {
    let mut collected = match language {
        Language::Rust => rust::references(source, tree),
        Language::Python => python::references(source, tree),
        Language::Go => go::references(source, tree),
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            js_ts::references(language, source, tree)
        }
    };
    collected.sort_by_key(|reference| (reference.bytes.start, reference.bytes.end));
    collected
}

pub(super) fn extra_syntax_check(language: Language, root: Node) -> Option<Point> {
    match language {
        Language::Python => python::first_empty_block(root),
        Language::Rust
        | Language::Go
        | Language::JavaScript
        | Language::TypeScript
        | Language::Tsx => None,
    }
}

pub(super) fn collect_query_references(
    query: &Query,
    source: &str,
    tree: &Tree,
    transform: impl Fn(&str, Node) -> Option<(String, ReferenceKind)>,
) -> Vec<Reference> {
    let capture_names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source.as_bytes());
    let mut collected = Vec::new();
    let mut seen = HashSet::new();

    while let Some(matched) = matches.next() {
        for capture in matched.captures() {
            let node = capture.node;
            let capture_name = capture_names[capture.index as usize];
            let Some((name, kind)) = transform(capture_name, node) else {
                continue;
            };
            if !name.is_empty()
                && seen.insert((node.start_byte(), node.end_byte(), name.clone(), kind))
            {
                collected.push(Reference {
                    bytes: node.byte_range(),
                    name,
                    kind,
                });
            }
        }
    }
    collected
}

pub(super) fn default_reference(
    capture_name: &str,
    source: &str,
    node: Node,
) -> Option<(String, ReferenceKind)> {
    let kind = match capture_name {
        "type_ref" => ReferenceKind::Type,
        "method_ref" => ReferenceKind::Method,
        _ => ReferenceKind::CallOrValue,
    };
    Some((text(source, node).into_owned(), kind))
}
