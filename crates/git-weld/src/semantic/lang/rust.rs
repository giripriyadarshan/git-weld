use super::{collect_query_references, default_reference};
use crate::semantic::{
    Language,
    items::{
        Frame, ItemKind, NameBuilder, Reference, ReferenceKind, indent_lines, is_declaration_name,
        slice_signature, text,
    },
};
use std::sync::OnceLock;
use tree_sitter::{Node, Query, Tree};

const REFERENCES_QUERY: &str = r#"
[
  (type_identifier) @type_ref
  (call_expression
    function: [
      (identifier) @call_ref
      (field_expression
        field: (field_identifier) @method_ref)
      (scoped_identifier
        name: (identifier) @call_ref)
      (generic_function
        function: [
          (identifier) @call_ref
          (field_expression
            field: (field_identifier) @method_ref)
          (scoped_identifier
            name: (identifier) @call_ref)
        ])
    ])
  (scoped_identifier
    path: (identifier) @call_ref)
  (scoped_type_identifier
    path: (identifier) @type_ref)
  (macro_invocation
    macro: (identifier) @call_ref)
  (arguments
    (identifier) @call_ref)
]
"#;

pub(super) fn is_trivia(node: Node) -> bool {
    node.is_extra() || node.kind() == "attribute_item"
}

pub(super) fn is_atomic(node: Node) -> bool {
    matches!(
        node.kind(),
        "string_literal" | "raw_string_literal" | "char_literal"
    )
}

pub(super) fn may_drop_trailing_comma(parent: Node) -> bool {
    !parent.kind().starts_with("token_")
}

pub(super) fn trailing_comma_is_optional(frame: &Frame) -> bool {
    matches!(
        frame.node.kind(),
        "arguments"
            | "parameters"
            | "closure_parameters"
            | "type_arguments"
            | "type_parameters"
            | "field_declaration_list"
            | "ordered_field_declaration_list"
            | "field_initializer_list"
            | "enum_variant_list"
            | "use_list"
            | "where_clause"
            | "array_expression"
            | "tuple_struct_pattern"
            | "struct_pattern"
            | "slice_pattern"
            | "match_arm"
            | "last_match_arm"
    )
}

pub(super) fn item_kind(node: Node) -> ItemKind {
    let in_method_container = node
        .parent()
        .filter(|parent| parent.kind() == "declaration_list")
        .and_then(|parent| parent.parent())
        .is_some_and(|owner| matches!(owner.kind(), "impl_item" | "trait_item"));
    match node.kind() {
        "struct_item" | "enum_item" | "union_item" | "trait_item" | "impl_item" | "mod_item"
        | "type_item" | "associated_type" => ItemKind::TypeOrContainer,
        "function_item" | "function_signature_item" if in_method_container => ItemKind::Method,
        _ => ItemKind::FunctionOrValue,
    }
}

pub(super) fn describe<'tree>(
    name: &mut NameBuilder<'_>,
    node: Node<'tree>,
) -> Option<(&'static str, Option<Node<'tree>>)> {
    let field = |field: &str| node.child_by_field_name(field);
    let named = match node.kind() {
        "function_item" | "function_signature_item" => Some("fn"),
        "struct_item" => Some("struct"),
        "enum_item" => Some("enum"),
        "union_item" => Some("union"),
        "trait_item" => Some("trait"),
        "mod_item" => Some("mod"),
        "const_item" => Some("const"),
        "static_item" => Some("static"),
        "type_item" | "associated_type" => Some("type"),
        "macro_definition" => Some("macro_rules!"),
        "extern_crate_declaration" => Some("extern crate"),
        _ => None,
    };

    let label = if let Some(label) = named {
        name.node(field("name"));
        label
    } else {
        match node.kind() {
            "impl_item" => {
                if let Some(implemented) = field("trait") {
                    name.node(Some(implemented));
                    name.text(" for ");
                }
                name.node(field("type"));
                "impl"
            }
            "foreign_mod_item" => {
                let mut cursor = node.walk();
                let abi = node
                    .named_children(&mut cursor)
                    .find(|child| child.kind() == "extern_modifier")
                    .and_then(|modifier| modifier.named_child(0));
                name.node(abi);
                "extern"
            }
            "use_declaration" => {
                match field("argument") {
                    Some(argument) if argument.kind() == "scoped_use_list" => {
                        name.node(argument.child_by_field_name("path"));
                        name.text("::{..}");
                    }
                    Some(argument) if argument.kind() == "use_list" => name.text("{..}"),
                    argument => name.node(argument),
                }
                "use"
            }
            "macro_invocation" => {
                name.node(field("macro"));
                name.text("!");
                "macro"
            }
            "expression_statement" => {
                let invocation = node
                    .named_child(0)
                    .filter(|child| child.kind() == "macro_invocation")?;
                name.node(invocation.child_by_field_name("macro"));
                name.text("!");
                "macro"
            }
            "inner_attribute_item" => {
                let path = node
                    .named_child(0)
                    .filter(|attribute| attribute.kind() == "attribute")
                    .and_then(|attribute| attribute.named_child(0));
                name.node(path);
                "inner attribute"
            }
            _ => return None,
        }
    };

    let body = matches!(
        node.kind(),
        "impl_item" | "trait_item" | "mod_item" | "foreign_mod_item"
    )
    .then(|| field("body"))
    .flatten()
    .filter(|body| body.kind() == "declaration_list");
    Some((label, body))
}

pub(super) fn extract_signature(
    source: &str,
    start_byte: usize,
    node: Node,
) -> (Option<String>, Option<String>) {
    let item_name = match node.kind() {
        "impl_item" => node
            .child_by_field_name("type")
            .and_then(|ty| first_type_identifier(source, ty)),
        _ => node
            .child_by_field_name("name")
            .map(|n| text(source, n).into_owned())
            .filter(|s| !s.is_empty()),
    };

    let signature = match node.kind() {
        "function_item" => {
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |body| body.start_byte());
            Some(slice_signature(source, start_byte..end))
        }
        "function_signature_item"
        | "struct_item"
        | "enum_item"
        | "union_item"
        | "type_item"
        | "associated_type"
        | "const_item"
        | "static_item" => Some(slice_signature(source, start_byte..node.end_byte())),
        "trait_item" | "impl_item" | "mod_item" | "foreign_mod_item" => {
            Some(container_signature(source, start_byte, node))
        }
        _ => None,
    };

    (item_name, signature.filter(|s| !s.is_empty()))
}

fn container_signature(source: &str, start_byte: usize, node: Node) -> String {
    let Some(body) = node.child_by_field_name("body") else {
        return slice_signature(source, start_byte..node.end_byte());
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
            "function_item" => {
                let end = child
                    .child_by_field_name("body")
                    .map_or(child.end_byte(), |block| block.start_byte());
                format!("{};", slice_signature(source, member_start..end))
            }
            "function_signature_item"
            | "associated_type"
            | "const_item"
            | "static_item"
            | "type_item"
            | "struct_item"
            | "enum_item"
            | "union_item" => slice_signature(source, member_start..child.end_byte()),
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

pub(super) fn references(source: &str, tree: &Tree) -> Vec<Reference> {
    static QUERY: OnceLock<Query> = OnceLock::new();
    let query = QUERY.get_or_init(|| {
        Query::new(&Language::Rust.grammar(), REFERENCES_QUERY).expect("valid Rust reference query")
    });
    collect_query_references(query, source, tree, |capture_name, node| {
        if is_declaration_name(node) {
            return None;
        }
        let raw = text(source, node);
        if raw == "Self" {
            return enclosing_impl_type(source, node).map(|name| (name, ReferenceKind::Type));
        }
        default_reference(capture_name, source, node)
    })
}

fn enclosing_impl_type(source: &str, mut node: Node) -> Option<String> {
    while let Some(parent) = node.parent() {
        if parent.kind() == "impl_item" {
            let ty = parent.child_by_field_name("type")?;
            return first_type_identifier(source, ty);
        }
        node = parent;
    }
    None
}

fn first_type_identifier(source: &str, root: Node) -> Option<String> {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "type_identifier" {
            return Some(text(source, node).into_owned());
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == root.id() {
                return None;
            }
        }
    }
}
