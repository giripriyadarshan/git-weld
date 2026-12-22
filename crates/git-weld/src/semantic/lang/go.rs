use super::{collect_query_references, default_reference};
use crate::semantic::{
    Language,
    items::{Frame, ItemKind, NameBuilder, Reference, slice_signature, text},
};
use std::sync::OnceLock;
use tree_sitter::{Node, Query, Tree};

const REFERENCES_QUERY: &str = r#"
[
  (type_identifier) @type_ref
  (composite_literal
    type: (type_identifier) @type_ref)
  (call_expression
    function: [
      (identifier) @call_ref
      (selector_expression
        field: (field_identifier) @method_ref)
    ])
  (selector_expression
    operand: (identifier) @call_ref)
]
"#;

pub(super) fn is_trivia(node: Node) -> bool {
    node.is_extra()
}

pub(super) fn is_atomic(node: Node) -> bool {
    matches!(
        node.kind(),
        "interpreted_string_literal" | "raw_string_literal" | "rune_literal"
    )
}

pub(super) fn trailing_comma_is_optional(frame: &Frame) -> bool {
    matches!(
        frame.node.kind(),
        "argument_list"
            | "parameter_list"
            | "literal_value"
            | "type_arguments"
            | "type_parameter_list"
    )
}

pub(super) fn item_kind(node: Node) -> ItemKind {
    match node.kind() {
        "type_declaration" => ItemKind::TypeOrContainer,
        "method_declaration" => ItemKind::Method,
        _ => ItemKind::FunctionOrValue,
    }
}

pub(super) fn describe<'tree>(
    name: &mut NameBuilder<'_>,
    node: Node<'tree>,
) -> Option<(&'static str, Option<Node<'tree>>)> {
    let field = |field: &str| node.child_by_field_name(field);
    match node.kind() {
        "package_clause" => {
            let mut cursor = node.walk();
            let pkg = node
                .named_children(&mut cursor)
                .find(|child| child.kind() == "package_identifier");
            name.node(pkg);
            Some(("package", None))
        }
        "import_declaration" => {
            let mut cursor = node.walk();
            let mut wrote = false;
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "import_spec" => {
                        if wrote {
                            name.text(", ");
                        }
                        name.node(child.child_by_field_name("path"));
                        wrote = true;
                    }
                    "import_spec_list" => {
                        let mut inner = child.walk();
                        for spec in child.named_children(&mut inner) {
                            if spec.kind() == "import_spec" {
                                if wrote {
                                    name.text(", ");
                                }
                                name.node(spec.child_by_field_name("path"));
                                wrote = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some(("import", None))
        }
        "function_declaration" => {
            name.node(field("name"));
            Some(("func", None))
        }
        "method_declaration" => {
            if let Some(receiver) = field("receiver").and_then(receiver_type_node) {
                name.text("(");
                name.node(Some(receiver));
                name.text(") ");
            }
            name.node(field("name"));
            Some(("func", None))
        }
        "type_declaration" => {
            append_spec_names(name, node, &["type_spec", "type_alias"]);
            Some(("type", None))
        }
        "const_declaration" => {
            append_spec_names(name, node, &["const_spec"]);
            Some(("const", None))
        }
        "var_declaration" => {
            append_spec_names(name, node, &["var_spec"]);
            Some(("var", None))
        }
        _ => None,
    }
}

fn receiver_type_node(params: Node) -> Option<Node> {
    let mut cursor = params.walk();
    let param = params
        .named_children(&mut cursor)
        .find(|child| child.kind() == "parameter_declaration")?;
    let ty = param.child_by_field_name("type")?;
    base_type_node(ty)
}

fn base_type_node(node: Node) -> Option<Node> {
    match node.kind() {
        "pointer_type" | "generic_type" => {
            let inner = node
                .child_by_field_name("type")
                .or_else(|| node.named_child(0))?;
            base_type_node(inner)
        }
        _ => Some(node),
    }
}

fn append_spec_names(name: &mut NameBuilder<'_>, node: Node, kinds: &[&str]) {
    let mut cursor = node.walk();
    let mut wrote = false;
    for child in node.named_children(&mut cursor) {
        if kinds.contains(&child.kind()) {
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
    match node.kind() {
        "function_declaration" | "method_declaration" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| text(source, n).into_owned())
                .filter(|s| !s.is_empty());
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |body| body.start_byte());
            let sig = slice_signature(source, start_byte..end);
            (name, (!sig.is_empty()).then_some(sig))
        }
        "type_declaration" => {
            let name = single_spec_name(source, node, &["type_spec", "type_alias"]);
            let sig = slice_signature(source, start_byte..node.end_byte());
            (name, (!sig.is_empty()).then_some(sig))
        }
        "const_declaration" => {
            let name = single_spec_name(source, node, &["const_spec"]);
            let sig = name
                .is_some()
                .then(|| slice_signature(source, start_byte..node.end_byte()))
                .filter(|s| !s.is_empty());
            (name, sig)
        }
        "var_declaration" => {
            let name = single_spec_name(source, node, &["var_spec"]);
            let sig = name
                .is_some()
                .then(|| slice_signature(source, start_byte..node.end_byte()))
                .filter(|s| !s.is_empty());
            (name, sig)
        }
        _ => (None, None),
    }
}

fn single_spec_name(source: &str, node: Node, kinds: &[&str]) -> Option<String> {
    let mut cursor = node.walk();
    let specs: Vec<Node> = node
        .named_children(&mut cursor)
        .filter(|child| kinds.contains(&child.kind()))
        .collect();
    if specs.len() != 1 {
        return None;
    }
    specs[0]
        .child_by_field_name("name")
        .map(|n| text(source, n).into_owned())
        .filter(|s| !s.is_empty())
}

pub(super) fn references(source: &str, tree: &Tree) -> Vec<Reference> {
    static QUERY: OnceLock<Query> = OnceLock::new();
    let query = QUERY.get_or_init(|| {
        Query::new(&Language::Go.grammar(), REFERENCES_QUERY).expect("valid Go reference query")
    });
    collect_query_references(query, source, tree, |capture_name, node| {
        if is_go_declaration_name(node) {
            return None;
        }
        default_reference(capture_name, source, node)
    })
}

fn is_go_declaration_name(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    matches!(
        parent.kind(),
        "function_declaration"
            | "method_declaration"
            | "type_spec"
            | "type_alias"
            | "const_spec"
            | "var_spec"
    ) && parent.child_by_field_name("name").map(|n| n.id()) == Some(node.id())
}
