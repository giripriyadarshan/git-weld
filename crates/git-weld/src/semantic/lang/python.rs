use crate::semantic::{
    Language,
    items::{
        Frame, ItemKind, NameBuilder, Reference, ReferenceKind, indent_lines, is_declaration_name,
        slice_signature, text,
    },
};
use std::{collections::HashSet, sync::OnceLock};
use tree_sitter::{Node, Point, Query, QueryCursor, StreamingIterator, Tree};

const REFERENCES_QUERY: &str = r#"
[
  (call
    function: [
      (identifier) @call_ref
      (attribute
        attribute: (identifier) @method_ref)
    ])
  (attribute
    object: (identifier) @call_ref)
  (type) @type_expr
  (argument_list
    (identifier) @call_ref)
  (decorator
    (identifier) @call_ref)
]
"#;

pub(super) fn is_trivia(node: Node) -> bool {
    node.is_extra()
}

pub(super) fn is_atomic(node: Node) -> bool {
    node.kind() == "string"
}

pub(super) fn is_ignored(node: Node) -> bool {
    node.kind() == "line_continuation" || (!node.is_named() && node.kind() == ";")
}

pub(super) fn may_drop_trailing_comma(parent: Node) -> bool {
    !matches!(parent.kind(), "print_statement" | "exec_statement")
}

pub(super) fn trailing_comma_is_optional(frame: &Frame) -> bool {
    matches!(
        frame.node.kind(),
        "argument_list"
            | "parameters"
            | "lambda_parameters"
            | "list"
            | "set"
            | "dictionary"
            | "import_from_statement"
            | "future_import_statement"
            | "list_pattern"
            | "type_parameter"
    )
}

pub(super) fn item_kind(node: Node) -> ItemKind {
    let inner = if node.kind() == "decorated_definition" {
        node.child_by_field_name("definition").unwrap_or(node)
    } else {
        node
    };
    let in_class = node
        .parent()
        .filter(|parent| parent.kind() == "block")
        .and_then(|parent| parent.parent())
        .is_some_and(|owner| owner.kind() == "class_definition");
    match inner.kind() {
        "class_definition" | "type_alias_statement" => ItemKind::TypeOrContainer,
        "function_definition" if in_class => ItemKind::Method,
        _ => ItemKind::FunctionOrValue,
    }
}

pub(super) fn describe<'tree>(
    name: &mut NameBuilder<'_>,
    node: Node<'tree>,
) -> Option<(&'static str, Option<Node<'tree>>)> {
    let field = |field: &str| node.child_by_field_name(field);
    match node.kind() {
        // Decorators stay part of the item; identity comes from the definition.
        "decorated_definition" => describe(name, field("definition")?),
        "function_definition" => {
            name.node(field("name"));
            Some(("def", None))
        }
        "class_definition" => {
            name.node(field("name"));
            Some(("class", field("body")))
        }
        "import_statement" => {
            let mut cursor = node.walk();
            for (index, imported) in node.children_by_field_name("name", &mut cursor).enumerate() {
                if index > 0 {
                    name.text(", ");
                }
                name.node(Some(imported));
            }
            Some(("import", None))
        }
        "future_import_statement" => {
            name.text("__future__");
            Some(("from", None))
        }
        "import_from_statement" => {
            name.node(field("module_name"));
            Some(("from", None))
        }
        "expression_statement" => {
            let expression = node.named_child(0)?;
            match expression.kind() {
                "assignment" | "augmented_assignment" => {
                    name.node(expression.child_by_field_name("left"));
                    Some(("variable", None))
                }
                "call" => {
                    name.node(expression.child_by_field_name("function"));
                    Some(("call", None))
                }
                _ => None,
            }
        }
        "if_statement" => {
            name.node(field("condition"));
            Some(("if", None))
        }
        "type_alias_statement" => {
            name.node(field("left"));
            Some(("type", None))
        }
        _ => None,
    }
}

pub(super) fn extract_signature(
    source: &str,
    start_byte: usize,
    node: Node,
) -> (Option<String>, Option<String>) {
    let definition = if node.kind() == "decorated_definition" {
        let Some(inner) = node.child_by_field_name("definition") else {
            return (None, None);
        };
        inner
    } else {
        node
    };

    let item_name = definition
        .child_by_field_name("name")
        .map(|n| text(source, n).into_owned())
        .filter(|s| !s.is_empty());

    let signature = match definition.kind() {
        "function_definition" => Some(header(source, start_byte, definition)),
        "class_definition" => Some(class_signature(source, start_byte, definition)),
        _ => None,
    };

    (item_name, signature.filter(|s| !s.is_empty()))
}

fn header(source: &str, start_byte: usize, definition: Node) -> String {
    let end = match definition.child_by_field_name("body") {
        Some(body) => {
            let mut end = body.start_byte();
            let mut prev = body.prev_sibling();
            while let Some(sibling) = prev {
                if !sibling.is_extra() {
                    end = sibling.end_byte();
                    break;
                }
                prev = sibling.prev_sibling();
            }
            end
        }
        None => definition.end_byte(),
    };
    slice_signature(source, start_byte..end)
}

fn class_signature(source: &str, start_byte: usize, definition: Node) -> String {
    let class_header = header(source, start_byte, definition);
    let Some(body) = definition.child_by_field_name("body") else {
        return class_header;
    };

    let mut members = Vec::new();
    let mut trivia: Vec<Node> = Vec::new();
    let mut cursor = body.walk();

    for child in body.named_children(&mut cursor) {
        if is_trivia(child) {
            trivia.push(child);
            continue;
        }
        let member_start = trivia.first().copied().unwrap_or(child).start_byte();
        trivia.clear();
        let inner = if child.kind() == "decorated_definition" {
            child.child_by_field_name("definition").unwrap_or(child)
        } else {
            child
        };
        let member = match inner.kind() {
            "function_definition" => Some(header(source, member_start, inner)),
            "expression_statement" => inner.named_child(0).and_then(|expr| {
                matches!(expr.kind(), "assignment" | "augmented_assignment")
                    .then(|| slice_signature(source, member_start..child.end_byte()))
            }),
            "type_alias_statement" => Some(slice_signature(source, member_start..child.end_byte())),
            _ => None,
        };
        if let Some(member) = member
            && !member.is_empty()
        {
            members.push(indent_lines(&member, "    "));
        }
    }

    if members.is_empty() {
        class_header
    } else {
        format!("{class_header}\n{}", members.join("\n"))
    }
}

pub(super) fn references(source: &str, tree: &Tree) -> Vec<Reference> {
    static QUERY: OnceLock<Query> = OnceLock::new();
    let query = QUERY.get_or_init(|| {
        Query::new(&Language::Python.grammar(), REFERENCES_QUERY)
            .expect("valid Python reference query")
    });
    let capture_names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source.as_bytes());
    let mut collected = Vec::new();
    let mut seen = HashSet::new();

    while let Some(matched) = matches.next() {
        for capture in matched.captures() {
            let node = capture.node;
            if node.kind() == "type" {
                collect_type_identifiers(source, node, &mut seen, &mut collected);
                continue;
            }
            if is_declaration_name(node) {
                continue;
            }
            let kind = match capture_names[capture.index as usize] {
                "method_ref" => ReferenceKind::Method,
                _ => ReferenceKind::CallOrValue,
            };
            let name = text(source, node).into_owned();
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

fn collect_type_identifiers(
    source: &str,
    root: Node,
    seen: &mut HashSet<(usize, usize, String, ReferenceKind)>,
    collected: &mut Vec<Reference>,
) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "identifier" {
            let name = text(source, node).into_owned();
            if !name.is_empty()
                && seen.insert((
                    node.start_byte(),
                    node.end_byte(),
                    name.clone(),
                    ReferenceKind::Type,
                ))
            {
                collected.push(Reference {
                    bytes: node.byte_range(),
                    name,
                    kind: ReferenceKind::Type,
                });
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == root.id() {
                return;
            }
        }
    }
}

// tree-sitter-python accepts a block without statements, such as a class
// whose only method was removed, but Python rejects it ("expected an indented
// block").
pub(super) fn first_empty_block(root: Node) -> Option<Point> {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "block"
            && !node
                .named_children(&mut node.walk())
                .any(|child| !child.is_extra())
        {
            return Some(node.start_position());
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return None;
            }
        }
    }
}
