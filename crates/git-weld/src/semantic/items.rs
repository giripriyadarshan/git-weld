use super::{Language, Location, lang};
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fmt::Write,
    ops::{Range, RangeInclusive},
};
use tree_sitter::{Node, Tree};

const TOP_LEVEL: &str = "(top level)";

// One level of an item's identity, such as `fn get` inside `impl Counter`.
// `occurrence` separates repeated names in the same body, such as a Python
// property getter and its setter.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Segment {
    label: String,
    name: String,
    occurrence: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ReferenceKind {
    Type,
    CallOrValue,
    Method,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Reference {
    pub(super) bytes: Range<usize>,
    pub(super) name: String,
    pub(super) kind: ReferenceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ItemKind {
    TypeOrContainer,
    Method,
    FunctionOrValue,
}

// Containers (impl, trait, mod and extern blocks, and classes) leave their
// child items out of `fingerprint`; every child is compared on its own.
#[derive(Debug)]
pub(super) struct Item {
    pub(super) key: Vec<Segment>,
    pub(super) path: String,
    pub(super) name: Option<String>,
    pub(super) kind: ItemKind,
    pub(super) signature: Option<String>,
    pub(super) location: Location,
    pub(super) fingerprint: String,
    pub(super) container: bool,
}

struct Body<'tree> {
    node: Node<'tree>,
    owner: Node<'tree>,
    trivia: Vec<Node<'tree>>,
    item: usize,
}

struct Declaration<'tree> {
    label: String,
    name: Name,
    body: Option<Node<'tree>>,
}

#[derive(Default)]
struct Name {
    key: String,
    display: String,
}

pub(super) struct NameBuilder<'source> {
    language: Language,
    source: &'source str,
    name: Name,
}

impl NameBuilder<'_> {
    pub(super) fn node(&mut self, node: Option<Node>) {
        if let Some(node) = node {
            write_node(
                &mut self.name.key,
                self.language,
                self.source,
                node,
                &HashSet::new(),
            );
            self.name
                .display
                .push_str(&collapse_whitespace(&text(self.source, node)));
        }
    }

    pub(super) fn text(&mut self, text: &str) {
        push_field(&mut self.name.key, 'S', text);
        self.name.display.push_str(text);
    }
}

pub(super) fn extract(language: Language, source: &str, tree: &Tree) -> Vec<Item> {
    let root = tree.root_node();
    let mut items = vec![Item {
        key: Vec::new(),
        path: TOP_LEVEL.to_owned(),
        name: None,
        kind: ItemKind::TypeOrContainer,
        signature: None,
        location: Location {
            node_kind: root.kind().to_owned(),
            bytes: 0..source.len(),
            lines: 1..=source.lines().count().max(1),
            index: 0,
        },
        fingerprint: String::new(),
        container: true,
    }];
    let mut bodies = vec![Body {
        node: root,
        owner: root,
        trivia: Vec::new(),
        item: 0,
    }];

    while let Some(body) = bodies.pop() {
        let parent_key = items[body.item].key.clone();
        let parent_path = (body.item != 0).then(|| items[body.item].path.clone());
        let mut owned = HashSet::new();
        let mut trivia = Vec::new();
        let mut occurrences = HashMap::new();
        let mut cursor = body.node.walk();

        for child in body.node.named_children(&mut cursor) {
            if lang::is_trivia(language, child) {
                trivia.push(child);
                continue;
            }

            let declaration = describe(language, source, child);
            let count = occurrences
                .entry((declaration.label.clone(), declaration.name.key.clone()))
                .or_insert(0);
            let occurrence = *count;
            *count += 1;

            let mut segment = if declaration.name.display.is_empty() {
                declaration.label.clone()
            } else {
                format!("{} {}", declaration.label, declaration.name.display)
            };
            if occurrence > 0 {
                segment = format!("{segment} #{}", occurrence + 1);
            }
            let path = match &parent_path {
                Some(parent) => format!("{parent} > {segment}"),
                None => segment,
            };
            let mut key = parent_key.clone();
            key.push(Segment {
                label: declaration.label,
                name: declaration.name.key,
                occurrence,
            });

            let start = trivia.first().copied().unwrap_or(child);
            owned.extend(trivia.iter().map(Node::id));
            owned.insert(child.id());
            let leading = std::mem::take(&mut trivia);
            let fingerprint = match declaration.body {
                Some(_) => String::new(),
                None => fingerprint(language, source, &leading, child, &HashSet::new()),
            };
            let (item_name, signature) =
                lang::extract_signature(language, source, start.start_byte(), child);
            let kind = lang::item_kind(language, child);
            items.push(Item {
                key,
                path,
                name: item_name,
                kind,
                signature,
                location: Location {
                    node_kind: child.kind().to_owned(),
                    bytes: start.start_byte()..child.end_byte(),
                    lines: line_span(start, child),
                    index: 0,
                },
                fingerprint,
                container: declaration.body.is_some(),
            });

            if let Some(inner) = declaration.body {
                bodies.push(Body {
                    node: inner,
                    owner: child,
                    trivia: leading,
                    item: items.len() - 1,
                });
            }
        }

        // Trivia after the last item stays with the enclosing container.
        items[body.item].fingerprint =
            fingerprint(language, source, &body.trivia, body.owner, &owned);
    }

    items.sort_by_key(|item| (item.location.bytes.start, Reverse(item.location.bytes.end)));
    for (index, item) in items.iter_mut().enumerate() {
        item.location.index = index;
    }
    items
}

pub(super) fn references(language: Language, source: &str, tree: &Tree) -> Vec<Reference> {
    lang::references(language, source, tree)
}

fn describe<'tree>(language: Language, source: &str, node: Node<'tree>) -> Declaration<'tree> {
    let mut name = NameBuilder {
        language,
        source,
        name: Name::default(),
    };
    match lang::describe(language, &mut name, node) {
        Some((label, body)) => Declaration {
            label: label.to_owned(),
            name: name.name,
            body,
        },
        None => Declaration {
            label: node.kind().to_owned(),
            name: Name::default(),
            body: None,
        },
    }
}

fn line_span(start: Node, end: Node) -> RangeInclusive<usize> {
    let first = start.start_position().row + 1;
    let end = end.end_position();
    let last = if end.column == 0 && end.row >= first {
        end.row
    } else {
        end.row + 1
    };
    first..=last.max(first)
}

fn fingerprint(
    language: Language,
    source: &str,
    trivia: &[Node],
    node: Node,
    skip: &HashSet<usize>,
) -> String {
    let mut output = String::new();
    for &leading in trivia {
        write_node(&mut output, language, source, leading, skip);
    }
    write_node(&mut output, language, source, node, skip);
    output
}

pub(super) struct Frame<'tree> {
    pub(super) node: Node<'tree>,
    end: usize,
    commas: usize,
    // Set after a comma that may be an optional trailing comma. It collects
    // the comments that follow until the next token decides.
    pending: Option<String>,
}

impl<'tree> Frame<'tree> {
    fn new(node: Node<'tree>) -> Self {
        Self {
            node,
            end: node.start_byte(),
            commas: 0,
            pending: None,
        }
    }
}

// Serializes the syntax tree without its layout. Whitespace between tokens,
// line continuations, Python `;` separators, spacing inside comments, CRLF line
// endings, and optional trailing commas do not affect the result. Nodes in
// `skip` (a container's child items) are left out.
fn write_node(
    output: &mut String,
    language: Language,
    source: &str,
    root: Node,
    skip: &HashSet<usize>,
) {
    if lang::is_ignored(language, root) {
        return;
    }
    if is_atomic(language, root) {
        write_leaf(output, source, root);
        return;
    }

    push_field(output, 'O', root.kind());
    let mut frames = vec![Frame::new(root)];
    let mut cursor = root.walk();
    let mut at_child = cursor.goto_first_child();

    loop {
        if at_child {
            let node = cursor.node();
            let frame = frames.last_mut().expect("the parent node has a frame");
            let gap = gap(source, frame.end, node.start_byte());
            frame.end = node.end_byte();
            let skipped = skip.contains(&node.id());

            if node.is_extra() || skipped {
                let target = match frame.pending.as_mut() {
                    Some(pending) => pending,
                    None => &mut *output,
                };
                push_gap(target, gap);
                if !skipped && !lang::is_ignored(language, node) {
                    write_leaf(target, source, node);
                }
            } else {
                if let Some(pending) = frame.pending.take() {
                    if !(is_closer(node) && trailing_comma_is_optional(language, frame)) {
                        write_comma(output);
                    }
                    output.push_str(&pending);
                }
                push_gap(output, gap);

                if is_comma(node) {
                    frame.commas += 1;
                    if lang::may_drop_trailing_comma(language, frame.node) {
                        frame.pending = Some(String::new());
                    } else {
                        write_comma(output);
                    }
                } else if !lang::is_ignored(language, node) {
                    if is_atomic(language, node) {
                        write_leaf(output, source, node);
                    } else {
                        push_field(output, 'O', node.kind());
                        frames.push(Frame::new(node));
                        if cursor.goto_first_child() {
                            continue;
                        }
                        let frame = frames.pop().expect("the frame was just pushed");
                        close_frame(output, language, source, &frame);
                    }
                }
            }
        }

        loop {
            if cursor.goto_next_sibling() {
                at_child = true;
                break;
            }
            let frame = frames.pop().expect("every open node has a frame");
            close_frame(output, language, source, &frame);
            if frames.is_empty() {
                return;
            }
            cursor.goto_parent();
        }
    }
}

fn close_frame(output: &mut String, language: Language, source: &str, frame: &Frame) {
    if let Some(pending) = &frame.pending {
        if !trailing_comma_is_optional(language, frame) {
            write_comma(output);
        }
        output.push_str(pending);
    }
    push_gap(output, gap(source, frame.end, frame.node.end_byte()));
    output.push('C');
}

fn is_atomic(language: Language, node: Node) -> bool {
    node.child_count() == 0 || node.is_extra() || lang::is_atomic(language, node)
}

fn is_comma(node: Node) -> bool {
    !node.is_named() && node.kind() == ","
}

fn is_closer(node: Node) -> bool {
    !node.is_named() && matches!(node.kind(), ")" | "]" | "}" | ">" | "|")
}

// A trailing comma after two or more elements never changes the meaning. After
// a single element it can (`(u8,)` is a tuple type and `x[a,]` indexes with a
// tuple), so there it is only dropped in lists where it is always optional.
fn trailing_comma_is_optional(language: Language, frame: &Frame) -> bool {
    frame.commas >= 2 || lang::trailing_comma_is_optional(language, frame)
}

fn write_leaf(output: &mut String, source: &str, node: Node) {
    let raw = text(source, node);
    let content = if node.is_extra() {
        Cow::Owned(collapse_whitespace(&raw))
    } else if raw.contains('\r') {
        Cow::Owned(raw.replace("\r\n", "\n"))
    } else {
        raw
    };
    push_field(output, 'L', node.kind());
    push_field(output, '=', &content);
}

fn write_comma(output: &mut String) {
    push_field(output, 'L', ",");
    push_field(output, '=', ",");
}

// Text between child nodes that no child covers (hidden grammar tokens).
fn gap(source: &str, start: usize, end: usize) -> Option<String> {
    let text = source.get(start..end)?;
    (!text.trim().is_empty()).then(|| collapse_whitespace(text))
}

fn push_gap(output: &mut String, gap: Option<String>) {
    if let Some(gap) = gap {
        push_field(output, 'G', &gap);
    }
}

// Length prefixes keep the encoding unambiguous for any token text.
fn push_field(output: &mut String, tag: char, value: &str) {
    // Writing to a String cannot fail.
    let _ = write!(output, "{tag}{}:", value.len());
    output.push_str(value);
}

pub(super) fn text<'source>(source: &'source str, node: Node) -> Cow<'source, str> {
    let range = node.byte_range();
    match source.get(range.clone()) {
        Some(text) => Cow::Borrowed(text),
        None => String::from_utf8_lossy(source.as_bytes().get(range).unwrap_or_default()),
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn is_declaration_name(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    matches!(
        parent.kind(),
        "function_item"
            | "function_signature_item"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "trait_item"
            | "type_item"
            | "associated_type"
            | "const_item"
            | "static_item"
            | "mod_item"
            | "macro_definition"
            | "function_definition"
            | "class_definition"
    ) && parent.child_by_field_name("name").map(|n| n.id()) == Some(node.id())
}

pub(super) fn slice_signature(source: &str, bytes: Range<usize>) -> String {
    let mut start = bytes.start.min(source.len());
    while start > 0 && matches!(source.as_bytes()[start - 1], b' ' | b'\t') {
        start -= 1;
    }
    let raw = source
        .get(start..bytes.end)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    dedent(raw.trim_end())
}

pub(super) fn dedent(text: &str) -> String {
    let indentation = |line: &str| {
        let content = line.trim_start_matches([' ', '\t']);
        line.len() - content.len()
    };
    let common = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| &line[..indentation(line)])
        .reduce(|common, indent| {
            let shared = common
                .bytes()
                .zip(indent.bytes())
                .take_while(|(left, right)| left == right)
                .count();
            &common[..shared]
        })
        .unwrap_or_default();
    text.lines()
        .map(|line| {
            line.strip_prefix(common)
                .unwrap_or_else(|| line.trim_start_matches([' ', '\t']))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn indent_lines(text: &str, prefix: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tree_sitter::Parser;

    fn parse(language: Language, source: &str) -> Tree {
        let mut parser = Parser::new();
        parser.set_language(&language.grammar()).unwrap();
        let tree = parser.parse(source, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "invalid test input:\n{source}"
        );
        tree
    }

    fn items(language: Language, source: &str) -> Vec<Item> {
        let tree = parse(language, source);
        extract(language, source, &tree)
    }

    fn outline(language: Language, source: &str) -> Vec<(String, String, String)> {
        items(language, source)
            .into_iter()
            .map(|item| {
                let start = item.location.bytes.start;
                let first_line = source[start..].lines().next().unwrap_or_default();
                (item.path, item.location.node_kind, first_line.to_owned())
            })
            .collect()
    }

    // Keys and fingerprints of every item, independent of item order.
    fn content(language: Language, source: &str) -> BTreeMap<Vec<Segment>, String> {
        items(language, source)
            .into_iter()
            .map(|item| (item.key, item.fingerprint))
            .collect()
    }

    fn outline_row(path: &str, kind: &str, first_line: &str) -> (String, String, String) {
        (path.to_owned(), kind.to_owned(), first_line.to_owned())
    }

    #[test]
    fn extracts_rust_items_with_attached_comments_and_attributes() {
        let source = "\
//! Crate docs.
#![allow(dead_code)]

use std::fmt;
use std::{collections::HashMap, io};

/// A counter.
#[derive(Debug)]
pub struct Counter {
    value: u32,
}

impl fmt::Display for Counter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, \"{}\", self.value)
    }
}

mod tests {
    #[test]
    fn works() {}
}

thread_local! {
    static DEPTH: u32 = 0;
}
";
        assert_eq!(
            outline(Language::Rust, source),
            [
                outline_row("(top level)", "source_file", "//! Crate docs."),
                outline_row(
                    "inner attribute allow",
                    "inner_attribute_item",
                    "//! Crate docs."
                ),
                outline_row("use std::fmt", "use_declaration", "use std::fmt;"),
                outline_row(
                    "use std::{..}",
                    "use_declaration",
                    "use std::{collections::HashMap, io};"
                ),
                outline_row("struct Counter", "struct_item", "/// A counter."),
                outline_row(
                    "impl fmt::Display for Counter",
                    "impl_item",
                    "impl fmt::Display for Counter {"
                ),
                outline_row(
                    "impl fmt::Display for Counter > fn fmt",
                    "function_item",
                    "fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {"
                ),
                outline_row("mod tests", "mod_item", "mod tests {"),
                outline_row("mod tests > fn works", "function_item", "#[test]"),
                outline_row("macro thread_local!", "macro_invocation", "thread_local! {"),
            ]
        );
    }

    #[test]
    fn extracts_go_items_and_signatures() {
        let source = "\
package demo

import \"fmt\"

// Store keeps values.
type Store struct {
    count int
}

func (s *Store) Get() int {
    return s.count
}

func Helper(s *Store) string {
    return fmt.Sprintf(\"%d\", s.Get())
}
";
        let extracted = items(Language::Go, source);
        let paths: Vec<&str> = extracted.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "(top level)",
                "package demo",
                "import \"fmt\"",
                "type Store",
                "func (Store) Get",
                "func Helper",
            ]
        );
        let get = extracted
            .iter()
            .find(|i| i.path == "func (Store) Get")
            .unwrap();
        assert_eq!(get.kind, ItemKind::Method);
        assert_eq!(get.signature.as_deref(), Some("func (s *Store) Get() int"));
        let store = extracted.iter().find(|i| i.path == "type Store").unwrap();
        assert_eq!(store.kind, ItemKind::TypeOrContainer);
        assert!(
            store
                .signature
                .as_deref()
                .unwrap()
                .starts_with("// Store keeps values.")
        );

        let refs = references(Language::Go, source, &parse(Language::Go, source));
        assert!(
            refs.iter()
                .any(|r| r.name == "Store" && r.kind == ReferenceKind::Type)
        );
        assert!(
            refs.iter()
                .any(|r| r.name == "Get" && r.kind == ReferenceKind::Method)
        );
    }

    #[test]
    fn extracts_js_ts_and_tsx_items_and_compiles_all_reference_queries() {
        let js = "\
import { log } from './log';

export class Widget {
    render(x) {
        return new Box(x);
    }
}

export const helper = (w) => {
    return w.render(1);
};
";
        let js_items = items(Language::JavaScript, js);
        let js_paths: Vec<&str> = js_items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            js_paths,
            [
                "(top level)",
                "import './log'",
                "class Widget",
                "class Widget > method render",
                "const helper",
            ]
        );
        let js_refs = references(Language::JavaScript, js, &parse(Language::JavaScript, js));
        assert!(
            js_refs
                .iter()
                .any(|r| r.name == "Box" && r.kind == ReferenceKind::Type)
        );
        assert!(
            js_refs
                .iter()
                .any(|r| r.name == "render" && r.kind == ReferenceKind::Method)
        );

        let ts = "\
export interface User {
    id: number;
}

export function greet(user: User): string {
    return `hi ${user.id}`;
}
";
        let ts_items = items(Language::TypeScript, ts);
        assert!(ts_items.iter().any(|i| i.path == "interface User"));
        let greet = ts_items
            .iter()
            .find(|i| i.path == "function greet")
            .unwrap();
        assert_eq!(
            greet.signature.as_deref(),
            Some("export function greet(user: User): string")
        );
        let ts_refs = references(Language::TypeScript, ts, &parse(Language::TypeScript, ts));
        assert!(
            ts_refs
                .iter()
                .any(|r| r.name == "User" && r.kind == ReferenceKind::Type)
        );

        let tsx = "\
function Badge({ label }: { label: string }) {
    return <span>{label}</span>;
}

export function App() {
    return <Badge label=\"ok\" />;
}
";
        let tsx_refs = references(Language::Tsx, tsx, &parse(Language::Tsx, tsx));
        assert!(
            tsx_refs
                .iter()
                .any(|r| r.name == "Badge" && r.kind == ReferenceKind::Type)
        );
    }

    #[test]
    fn reports_item_ranges_and_lines() {
        let source = "fn a() {}\n\n/// Docs.\n#[inline]\nfn b() {\n    a();\n}\n";
        let items = items(Language::Rust, source);
        let b = items.iter().find(|item| item.path == "fn b").unwrap();
        let start = source.find("/// Docs.").unwrap();
        assert_eq!(b.location.bytes, start..source.len() - 1);
        assert_eq!(b.location.lines, 3..=7);
        assert_eq!(items[0].location.bytes, 0..source.len());
        assert_eq!(items[0].location.lines, 1..=7);
    }

    #[test]
    fn extracts_python_items_with_decorators_and_module_statements() {
        let source = "\
\"\"\"Module docs.\"\"\"
from __future__ import annotations

import os, sys
from typing import List

__all__ = [\"Greeter\"]


@dataclass
class Greeter:
    name: str = \"world\"

    # Greets.
    def hello(self):
        return f\"hello {self.name}\"

    @property
    def size(self):
        return 1

    @size.setter
    def size(self, value):
        pass


def main():
    Greeter().hello()


if __name__ == \"__main__\":
    main()
";
        assert_eq!(
            outline(Language::Python, source),
            [
                outline_row("(top level)", "module", "\"\"\"Module docs.\"\"\""),
                outline_row(
                    "expression_statement",
                    "expression_statement",
                    "\"\"\"Module docs.\"\"\""
                ),
                outline_row(
                    "from __future__",
                    "future_import_statement",
                    "from __future__ import annotations"
                ),
                outline_row("import os, sys", "import_statement", "import os, sys"),
                outline_row(
                    "from typing",
                    "import_from_statement",
                    "from typing import List"
                ),
                outline_row(
                    "variable __all__",
                    "expression_statement",
                    "__all__ = [\"Greeter\"]"
                ),
                outline_row("class Greeter", "decorated_definition", "@dataclass"),
                outline_row(
                    "class Greeter > variable name",
                    "expression_statement",
                    "name: str = \"world\""
                ),
                outline_row(
                    "class Greeter > def hello",
                    "function_definition",
                    "# Greets."
                ),
                outline_row(
                    "class Greeter > def size",
                    "decorated_definition",
                    "@property"
                ),
                outline_row(
                    "class Greeter > def size #2",
                    "decorated_definition",
                    "@size.setter"
                ),
                outline_row("def main", "function_definition", "def main():"),
                outline_row(
                    "if __name__ == \"__main__\"",
                    "if_statement",
                    "if __name__ == \"__main__\":"
                ),
            ]
        );
    }

    #[test]
    fn containers_exclude_their_child_items() {
        let base = "impl Counter {\n    fn get(&self) -> u32 {\n        1\n    }\n}\n";
        let edited = base.replace("        1\n", "        2\n");
        let (base, edited) = (items(Language::Rust, base), items(Language::Rust, &edited));
        let fingerprint = |items: &[Item], path: &str| {
            items
                .iter()
                .find(|item| item.path == path)
                .unwrap()
                .fingerprint
                .clone()
        };
        assert_eq!(
            fingerprint(&base, "impl Counter"),
            fingerprint(&edited, "impl Counter")
        );
        assert_ne!(
            fingerprint(&base, "impl Counter > fn get"),
            fingerprint(&edited, "impl Counter > fn get")
        );
    }

    #[test]
    fn formatting_changes_do_not_change_rust_items() {
        for (original, reformatted) in [
            (
                "fn f(a: u32, b: u32) -> u32 {\n    a + b\n}\n",
                "fn f(a:u32,b:u32)->u32{a+b}\n",
            ),
            (
                "fn f() {\n    g(a, b);\n}\n",
                "fn f() {\n    g(\n        a,\n        b,\n    );\n}\n",
            ),
            (
                "fn f() {\n    g(a);\n}\n",
                "fn f() {\n    g(\n        a,\n    );\n}\n",
            ),
            ("struct S {\n    a: u8,\n}\n", "struct S { a: u8 }\n"),
            ("enum E {\n    A,\n    B,\n}\n", "enum E { A, B }\n"),
            (
                "use std::{fmt, io};\n",
                "use std::{\n    fmt,\n    io,\n};\n",
            ),
            (
                "fn f(x: u8) -> u8 {\n    match x {\n        0 => 1,\n        _ => 2,\n    }\n}\n",
                "fn f(x: u8) -> u8 { match x { 0 => 1, _ => 2 } }\n",
            ),
            (
                "fn f(x: u8) {\n    match x {\n        0 => {\n            g();\n        },\n        _ => {}\n    }\n}\n",
                "fn f(x: u8) {\n    match x {\n        0 => {\n            g();\n        }\n        _ => {}\n    }\n}\n",
            ),
            (
                "fn f<T>()\nwhere\n    T: Clone,\n{\n}\n",
                "fn f<T>() where T: Clone {}\n",
            ),
            ("// A  note.\nfn f() {}\n", "//   A note.   \nfn f() {}\n"),
            (
                "/// Docs\n/// here.\nfn f() {}\n",
                "///   Docs\n///  here.\nfn f() {}\n",
            ),
            ("fn f() {\r\n    1;\r\n}\r\n", "fn f() {\n    1;\n}\n"),
            ("fn a() {}\nfn b() {}\n", "fn b() {}\n\n\nfn a() {}\n"),
            (
                "fn f() {\n    let x = vec![1, 2];\n}\n",
                "fn f() {\n    let x = vec![1,2];\n}\n",
            ),
        ] {
            assert_eq!(
                content(Language::Rust, original),
                content(Language::Rust, reformatted),
                "{original:?} should match {reformatted:?}"
            );
        }
    }

    #[test]
    fn formatting_changes_do_not_change_python_items() {
        for (original, reformatted) in [
            (
                "def f(a, b):\n    return a + b\n",
                "def f(a,b):\n  return a+b\n",
            ),
            ("x = f(a)\n", "x = f(\n    a,\n)\n"),
            ("x = f(a, b)\n", "x = f(\n    a,\n    b,\n)\n"),
            ("items = [1, 2]\n", "items = [\n    1,\n    2,\n]\n"),
            ("def f(a):\n    pass\n", "def f(\n    a,\n):\n    pass\n"),
            (
                "from x import (a, b)\n",
                "from x import (\n    a,\n    b,\n)\n",
            ),
            ("x = 1 + 2\n", "x = 1 + \\\n    2\n"),
            ("a = 1\nb = 2\n", "a = 1; b = 2\n"),
            ("# A  note.\nx = 1\n", "#   A note.\nx = 1\n"),
            (
                "def f():\n    return 1\n\n\ndef g():\n    pass\n",
                "def g():\n    pass\ndef f():\n    return 1\n",
            ),
            (
                "class C:\n    def f(self):\n        pass\n",
                "class C:\n\n    def f(self):\n        pass\n\n\n",
            ),
        ] {
            assert_eq!(
                content(Language::Python, original),
                content(Language::Python, reformatted),
                "{original:?} should match {reformatted:?}"
            );
        }
    }

    #[test]
    fn meaningful_edits_change_rust_items() {
        for (original, edited) in [
            (
                "fn f() -> &'static str {\n    \"a b\"\n}\n",
                "fn f() -> &'static str {\n    \"a  b\"\n}\n",
            ),
            (
                "fn f() -> &'static str {\n    r\"a b\"\n}\n",
                "fn f() -> &'static str {\n    r\"a\n b\"\n}\n",
            ),
            (
                "fn f() {\n    m!(a, b,);\n}\n",
                "fn f() {\n    m!(a, b);\n}\n",
            ),
            ("type T = (u8,);\n", "type T = (u8);\n"),
            (
                "fn f() {\n    let (a,) = x;\n}\n",
                "fn f() {\n    let (a) = x;\n}\n",
            ),
            ("// A note.\nfn f() {}\n", "// Another note.\nfn f() {}\n"),
            ("// A note.\nfn f() {}\n", "/// A note.\nfn f() {}\n"),
            ("#[inline]\nfn f() {}\n", "fn f() {}\n"),
            (
                "fn f() {\n    a(); b();\n}\n",
                "fn f() {\n    b(); a();\n}\n",
            ),
        ] {
            assert_ne!(
                content(Language::Rust, original),
                content(Language::Rust, edited),
                "{original:?} should differ from {edited:?}"
            );
        }
    }

    #[test]
    fn meaningful_edits_change_python_items() {
        for (original, edited) in [
            (
                "def f():\n    if a:\n        b()\n    c()\n",
                "def f():\n    if a:\n        b()\n        c()\n",
            ),
            ("x = y[a,]\n", "x = y[a]\n"),
            ("x = (a,)\n", "x = (a)\n"),
            ("x = a,\n", "x = a\n"),
            (
                "def f():\n    \"\"\"A  b.\"\"\"\n",
                "def f():\n    \"\"\"A b.\"\"\"\n",
            ),
            ("x = 'a'\n", "x = \"a\"\n"),
            ("x = f\"{a = }\"\n", "x = f\"{a=}\"\n"),
            ("# A note.\nx = 1\n", "# Another note.\nx = 1\n"),
            ("@cache\ndef f():\n    pass\n", "def f():\n    pass\n"),
        ] {
            assert_ne!(
                content(Language::Python, original),
                content(Language::Python, edited),
                "{original:?} should differ from {edited:?}"
            );
        }
    }
}
