use super::{collect_query_references, default_reference};
use crate::semantic::{
    Language,
    items::{Frame, ItemKind, NameBuilder, Reference, indent_lines, slice_signature, text},
};
use std::sync::OnceLock;
use tree_sitter::{Node, Query, Tree};

// JavaScript does not have `type_identifier`, so JS and TS/TSX use separate queries.
const JS_REFERENCES_QUERY: &str = r#"
[
  (call_expression
    function: [
      (identifier) @call_ref
      (member_expression
        property: (property_identifier) @method_ref)
    ])
  (new_expression
    constructor: (identifier) @type_ref)
  (member_expression
    object: (identifier) @call_ref)
  (arguments
    (identifier) @call_ref)
  (jsx_opening_element
    name: (identifier) @type_ref)
  (jsx_self_closing_element
    name: (identifier) @type_ref)
]
"#;

const TS_REFERENCES_QUERY: &str = r#"
[
  (type_identifier) @type_ref
  (call_expression
    function: [
      (identifier) @call_ref
      (member_expression
        property: (property_identifier) @method_ref)
    ])
  (new_expression
    constructor: (identifier) @type_ref)
  (member_expression
    object: (identifier) @call_ref)
  (arguments
    (identifier) @call_ref)
]
"#;

const TSX_REFERENCES_QUERY: &str = r#"
[
  (type_identifier) @type_ref
  (call_expression
    function: [
      (identifier) @call_ref
      (member_expression
        property: (property_identifier) @method_ref)
    ])
  (new_expression
    constructor: (identifier) @type_ref)
  (member_expression
    object: (identifier) @call_ref)
  (arguments
    (identifier) @call_ref)
  (jsx_opening_element
    name: (identifier) @type_ref)
  (jsx_self_closing_element
    name: (identifier) @type_ref)
]
"#;

pub(super) fn is_trivia(node: Node) -> bool {
    node.is_extra()
}

pub(super) fn is_atomic(node: Node) -> bool {
    matches!(node.kind(), "string" | "template_string" | "regex")
}

pub(super) fn trailing_comma_is_optional(frame: &Frame) -> bool {
    matches!(
        frame.node.kind(),
        "arguments"
            | "formal_parameters"
            | "array"
            | "object"
            | "named_imports"
            | "export_clause"
            | "type_arguments"
            | "type_parameters"
            | "enum_body"
            | "object_type"
    )
}

fn unwrap_export(node: Node) -> Node {
    if node.kind() == "export_statement" {
        node.child_by_field_name("declaration").unwrap_or(node)
    } else {
        node
    }
}

pub(super) fn item_kind(node: Node) -> ItemKind {
    let inner = unwrap_export(node);
    match inner.kind() {
        "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration"
        | "internal_module"
        | "module" => ItemKind::TypeOrContainer,
        "method_definition" | "abstract_method_signature" | "method_signature" => ItemKind::Method,
        _ => ItemKind::FunctionOrValue,
    }
}

pub(super) fn describe<'tree>(
    name: &mut NameBuilder<'_>,
    node: Node<'tree>,
) -> Option<(&'static str, Option<Node<'tree>>)> {
    let field = |field: &str| node.child_by_field_name(field);
    match node.kind() {
        "export_statement" => describe(name, field("declaration")?),
        "function_declaration" | "generator_function_declaration" => {
            name.node(field("name"));
            Some(("function", None))
        }
        "class_declaration" | "abstract_class_declaration" => {
            name.node(field("name"));
            Some(("class", field("body")))
        }
        "method_definition" | "abstract_method_signature" | "method_signature" => {
            name.node(field("name"));
            Some(("method", None))
        }
        "field_definition" | "public_field_definition" => {
            name.node(field("property"));
            Some(("field", None))
        }
        "interface_declaration" => {
            name.node(field("name"));
            Some(("interface", None))
        }
        "type_alias_declaration" => {
            name.node(field("name"));
            Some(("type", None))
        }
        "enum_declaration" => {
            name.node(field("name"));
            Some(("enum", None))
        }
        "internal_module" | "module" => {
            name.node(field("name"));
            Some(("namespace", field("body")))
        }
        "lexical_declaration" | "variable_declaration" => {
            let label = match node.child(0).map(|child| child.kind()) {
                Some("const") => "const",
                Some("let") => "let",
                _ => "var",
            };
            append_declarators(name, node);
            Some((label, None))
        }
        "import_statement" => {
            name.node(field("source"));
            Some(("import", None))
        }
        _ => None,
    }
}

fn append_declarators(name: &mut NameBuilder<'_>, node: Node) {
    let mut cursor = node.walk();
    let mut wrote = false;
    for child in node.named_children(&mut cursor) {
        if child.kind() == "variable_declarator" {
            if wrote {
                name.text(", ");
            }
            name.node(child.child_by_field_name("name"));
            wrote = true;
        }
    }
}

pub(super) fn extract_signature(
    source: &str,
    start_byte: usize,
    node: Node,
) -> (Option<String>, Option<String>) {
    let inner = unwrap_export(node);
    match inner.kind() {
        "function_declaration" | "generator_function_declaration" => {
            let name = inner
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let end = inner
                .child_by_field_name("body")
                .map_or(inner.end_byte(), |body| body.start_byte());
            let sig = slice_signature(source, start_byte..end);
            (name, (!sig.is_empty()).then_some(sig))
        }
        "method_definition" => {
            let name = inner
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let end = inner
                .child_by_field_name("body")
                .map_or(inner.end_byte(), |body| body.start_byte());
            let sig = slice_signature(source, start_byte..end);
            (name, (!sig.is_empty()).then_some(sig))
        }
        "abstract_method_signature" | "method_signature" => {
            let name = inner
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let sig = slice_signature(source, start_byte..inner.end_byte());
            (name, (!sig.is_empty()).then_some(sig))
        }
        "class_declaration" | "abstract_class_declaration" => {
            let name = inner
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let sig = class_signature(source, start_byte, inner);
            (name, (!sig.is_empty()).then_some(sig))
        }
        "interface_declaration" | "type_alias_declaration" | "enum_declaration" => {
            let name = inner
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let sig = slice_signature(source, start_byte..node.end_byte());
            (name, (!sig.is_empty()).then_some(sig))
        }
        "internal_module" | "module" => {
            let name = inner
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let sig = namespace_signature(source, start_byte, inner);
            (name, (!sig.is_empty()).then_some(sig))
        }
        "lexical_declaration" | "variable_declaration" => {
            lexical_signature(source, start_byte, node, inner)
        }
        _ => (None, None),
    }
}

fn class_signature(source: &str, start_byte: usize, class_node: Node) -> String {
    let Some(body) = class_node.child_by_field_name("body") else {
        return slice_signature(source, start_byte..class_node.end_byte());
    };
    let header = slice_signature(source, start_byte..body.start_byte());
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
        let member = match child.kind() {
            "method_definition" => {
                let end = child
                    .child_by_field_name("body")
                    .map_or(child.end_byte(), |block| block.start_byte());
                slice_signature(source, member_start..end)
            }
            "abstract_method_signature"
            | "method_signature"
            | "field_definition"
            | "public_field_definition" => slice_signature(source, member_start..child.end_byte()),
            _ => continue,
        };
        if !member.is_empty() {
            members.push(indent_lines(&member, "    "));
        }
    }

    if members.is_empty() {
        format!("{header} {{}}")
    } else {
        format!("{header} {{\n{}\n}}", members.join("\n"))
    }
}

fn namespace_signature(source: &str, start_byte: usize, ns_node: Node) -> String {
    let Some(body) = ns_node.child_by_field_name("body") else {
        return slice_signature(source, start_byte..ns_node.end_byte());
    };
    let header = slice_signature(source, start_byte..body.start_byte());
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
        if let (_, Some(sig)) = extract_signature(source, member_start, child) {
            members.push(indent_lines(&sig, "    "));
        }
    }

    if members.is_empty() {
        format!("{header} {{}}")
    } else {
        format!("{header} {{\n{}\n}}", members.join("\n"))
    }
}

fn lexical_signature(
    source: &str,
    start_byte: usize,
    outer: Node,
    decl: Node,
) -> (Option<String>, Option<String>) {
    let mut cursor = decl.walk();
    let declarators: Vec<Node> = decl
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "variable_declarator")
        .collect();
    if declarators.len() != 1 {
        return (None, None);
    }
    let declarator = declarators[0];
    let name = declarator
        .child_by_field_name("name")
        .map(|n| text(source, n).into_owned())
        .filter(|s| !s.is_empty());
    let end = declarator
        .child_by_field_name("value")
        .filter(|value| matches!(value.kind(), "arrow_function" | "function_expression"))
        .and_then(|value| value.child_by_field_name("body"))
        .filter(|body| body.kind() == "statement_block")
        .map_or(outer.end_byte(), |body| body.start_byte());
    let sig = slice_signature(source, start_byte..end);
    (name, (!sig.is_empty()).then_some(sig))
}

pub(super) fn references(language: Language, source: &str, tree: &Tree) -> Vec<Reference> {
    static JS_QUERY: OnceLock<Query> = OnceLock::new();
    static TS_QUERY: OnceLock<Query> = OnceLock::new();
    static TSX_QUERY: OnceLock<Query> = OnceLock::new();

    let query = match language {
        Language::JavaScript => JS_QUERY.get_or_init(|| {
            Query::new(&Language::JavaScript.grammar(), JS_REFERENCES_QUERY)
                .expect("valid JavaScript reference query")
        }),
        Language::TypeScript => TS_QUERY.get_or_init(|| {
            Query::new(&Language::TypeScript.grammar(), TS_REFERENCES_QUERY)
                .expect("valid TypeScript reference query")
        }),
        Language::Tsx => TSX_QUERY.get_or_init(|| {
            Query::new(&Language::Tsx.grammar(), TSX_REFERENCES_QUERY)
                .expect("valid TSX reference query")
        }),
        _ => unreachable!("js_ts::references called for non-JS/TS language"),
    };
    collect_query_references(query, source, tree, |capture_name, node| {
        if is_js_ts_declaration_name(node) {
            return None;
        }
        default_reference(capture_name, source, node)
    })
}

fn is_js_ts_declaration_name(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    matches!(
        parent.kind(),
        "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "internal_module"
            | "module"
            | "method_definition"
            | "abstract_method_signature"
            | "method_signature"
    ) && parent.child_by_field_name("name").map(|n| n.id()) == Some(node.id())
}
