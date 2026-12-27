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
  (class_heritage
    (identifier) @type_ref)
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
  (class_heritage
    (extends_clause
      value: (identifier) @type_ref))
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
  (class_heritage
    (extends_clause
      value: (identifier) @type_ref))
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
    node.is_extra() || node.kind() == "decorator"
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
        node.child_by_field_name("declaration")
            .or_else(|| node.child_by_field_name("value"))
            .unwrap_or(node)
    } else {
        node
    }
}

pub(super) fn item_kind(node: Node) -> ItemKind {
    let inner = unwrap_export(node);
    match inner.kind() {
        "class_declaration"
        | "abstract_class_declaration"
        | "class"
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
        "export_statement" => describe(name, field("declaration").or_else(|| field("value"))?),
        "function_declaration"
        | "generator_function_declaration"
        | "function_expression"
        | "generator_function" => {
            name.node(field("name"));
            Some(("function", None))
        }
        "class_declaration" | "abstract_class_declaration" | "class" => {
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
        "function_declaration"
        | "generator_function_declaration"
        | "function_expression"
        | "generator_function" => {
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
        "class_declaration" | "abstract_class_declaration" | "class" => {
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
            | "class"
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        merge::{LineMerge, Versions},
        semantic::{
            SemanticMerge,
            items::{Item, ReferenceKind, extract},
        },
    };
    use std::path::Path;
    use tree_sitter::Parser;

    fn parse(language: Language, source: &str) -> Tree {
        let mut parser = Parser::new();
        parser.set_language(&language.grammar()).unwrap();
        let tree = parser.parse(source, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "invalid {language:?} test input:\n{source}"
        );
        tree
    }

    fn extract_items(language: Language, source: &str) -> Vec<Item> {
        let tree = parse(language, source);
        extract(language, source, &tree)
    }

    fn refs_for(language: Language, source: &str) -> Vec<(String, ReferenceKind)> {
        let tree = parse(language, source);
        references(language, source, &tree)
            .into_iter()
            .map(|r| (r.name, r.kind))
            .collect()
    }

    fn find_item<'a>(items: &'a [Item], path: &str) -> &'a Item {
        items
            .iter()
            .find(|item| item.path == path)
            .unwrap_or_else(|| {
                let paths: Vec<&str> = items.iter().map(|i| i.path.as_str()).collect();
                panic!("missing item {path:?} in {paths:?}");
            })
    }

    fn find_node_by_kind<'tree>(root: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
        let mut cursor = root.walk();
        loop {
            let node = cursor.node();
            if node.kind() == kind {
                return Some(node);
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

    #[test]
    fn default_export_functions_and_generators_handle_named_and_anonymous_forms() {
        for language in [Language::JavaScript, Language::TypeScript, Language::Tsx] {
            let named_fn = "export default function greet() {\n    return 1;\n}\n";
            let items = extract_items(language, named_fn);
            let item = find_item(&items, "function greet");
            assert_eq!(item.kind, ItemKind::FunctionOrValue);
            assert!(!item.container);
            assert_eq!(item.name.as_deref(), Some("greet"));
            assert_eq!(
                item.signature.as_deref(),
                Some("export default function greet()")
            );

            let anon_fn = "export default function() {\n    return 1;\n}\n";
            let items = extract_items(language, anon_fn);
            let item = find_item(&items, "function");
            assert_eq!(item.kind, ItemKind::FunctionOrValue);
            assert!(!item.container);
            assert_eq!(item.name, None);
            assert_eq!(item.signature.as_deref(), Some("export default function()"));

            let anon_async = "export default async function() {\n    return 1;\n}\n";
            let items = extract_items(language, anon_async);
            let item = find_item(&items, "function");
            assert_eq!(item.kind, ItemKind::FunctionOrValue);
            assert!(!item.container);
            assert_eq!(item.name, None);
            assert_eq!(
                item.signature.as_deref(),
                Some("export default async function()")
            );

            let named_gen = "export default function* seq() {\n    yield 1;\n}\n";
            let items = extract_items(language, named_gen);
            let item = find_item(&items, "function seq");
            assert_eq!(item.kind, ItemKind::FunctionOrValue);
            assert!(!item.container);
            assert_eq!(item.name.as_deref(), Some("seq"));
            assert_eq!(
                item.signature.as_deref(),
                Some("export default function* seq()")
            );

            let anon_gen = "export default function*() {\n    yield 1;\n}\n";
            let items = extract_items(language, anon_gen);
            let item = find_item(&items, "function");
            assert_eq!(item.kind, ItemKind::FunctionOrValue);
            assert!(!item.container);
            assert_eq!(item.name, None);
            assert_eq!(
                item.signature.as_deref(),
                Some("export default function*()")
            );

            for expr in ["export default () => 1;\n", "export default existing;\n"] {
                let items = extract_items(language, expr);
                let item = find_item(&items, "export_statement");
                assert_eq!(item.kind, ItemKind::FunctionOrValue);
                assert!(!item.container);
                assert_eq!(item.signature, None);
            }
        }
    }

    #[test]
    fn default_export_classes_are_containers_with_signatures() {
        for language in [Language::JavaScript, Language::TypeScript, Language::Tsx] {
            let named_class =
                "export default class Widget {\n    render() {\n        return 1;\n    }\n}\n";
            let items = extract_items(language, named_class);
            let class_item = find_item(&items, "class Widget");
            assert_eq!(class_item.kind, ItemKind::TypeOrContainer);
            assert!(class_item.container);
            assert_eq!(class_item.name.as_deref(), Some("Widget"));
            assert_eq!(
                class_item.signature.as_deref(),
                Some("export default class Widget {\n    render()\n}")
            );
            let method_item = find_item(&items, "class Widget > method render");
            assert_eq!(method_item.kind, ItemKind::Method);

            let anon_class =
                "export default class {\n    render() {\n        return 1;\n    }\n}\n";
            let items = extract_items(language, anon_class);
            let class_item = find_item(&items, "class");
            assert_eq!(class_item.kind, ItemKind::TypeOrContainer);
            assert!(class_item.container);
            assert_eq!(class_item.name, None);
            assert_eq!(
                class_item.signature.as_deref(),
                Some("export default class {\n    render()\n}")
            );
            let method_item = find_item(&items, "class > method render");
            assert_eq!(method_item.kind, ItemKind::Method);
        }
    }

    #[test]
    fn decorators_are_trivia_and_stay_attached_to_classes_and_methods() {
        let js_source = "\
@sealed
export default class Widget {
    @memo
    render() {
        return 1;
    }
}
";
        let js_tree = parse(Language::JavaScript, js_source);
        let js_dec = find_node_by_kind(js_tree.root_node(), "decorator").unwrap();
        assert!(is_trivia(js_dec));
        let js_items = extract(Language::JavaScript, js_source, &js_tree);
        assert!(
            js_items
                .iter()
                .all(|item| item.location.node_kind != "decorator")
        );
        let js_class = find_item(&js_items, "class Widget");
        assert_eq!(js_class.location.bytes.start, 0);
        assert!(
            js_class
                .signature
                .as_deref()
                .unwrap()
                .starts_with("@sealed\nexport default class Widget")
        );
        assert!(js_class.signature.as_deref().unwrap().contains("@memo"));

        for language in [Language::TypeScript, Language::Tsx] {
            let source = "\
@sealed
class Widget {
    @first
    @second
    render() {
        return 1;
    }
}
";
            let tree = parse(language, source);
            let class_body = find_node_by_kind(tree.root_node(), "class_body").unwrap();
            let mut cursor = class_body.walk();
            let body_decorators: Vec<Node> = class_body
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "decorator")
                .collect();
            assert_eq!(body_decorators.len(), 2);
            for dec in body_decorators {
                assert!(!dec.is_extra());
                assert!(is_trivia(dec));
            }

            let items = extract(language, source, &tree);
            assert!(
                items
                    .iter()
                    .all(|item| item.location.node_kind != "decorator")
            );
            let class_item = find_item(&items, "class Widget");
            let method_item = find_item(&items, "class Widget > method render");
            let first_dec_byte = source.find("@first").unwrap();
            assert_eq!(method_item.location.bytes.start, first_dec_byte);
            assert_eq!(
                class_item.signature.as_deref(),
                Some("@sealed\nclass Widget {\n    @first\n    @second\n    render()\n}")
            );

            let changed_decorator = source.replace("@first", "@updated");
            let changed_items = extract_items(language, &changed_decorator);
            assert_eq!(
                class_item.fingerprint,
                find_item(&changed_items, "class Widget").fingerprint
            );
            assert_ne!(
                method_item.fingerprint,
                find_item(&changed_items, "class Widget > method render").fingerprint
            );
        }
    }

    #[test]
    fn extends_heritage_captures_superclass_references_without_false_positives() {
        let js = "\
class Child extends Base {}
export default class extends DefaultBase {}
class Qualified extends pkg.Other {}
class Dynamic extends getBase() {}
";
        let js_refs = refs_for(Language::JavaScript, js);
        assert!(js_refs.contains(&("Base".to_owned(), ReferenceKind::Type)));
        assert!(js_refs.contains(&("DefaultBase".to_owned(), ReferenceKind::Type)));
        assert!(js_refs.contains(&("pkg".to_owned(), ReferenceKind::CallOrValue)));
        assert!(js_refs.contains(&("getBase".to_owned(), ReferenceKind::CallOrValue)));
        assert!(!js_refs.iter().any(|(name, _)| name == "Other"));
        assert!(!js_refs.iter().any(|(name, _)| name == "Child"));

        let ts = "\
class Child extends Base {}
class Generic extends GenericBase<Arg> implements Contract {}
export default class extends AnonBase<Arg> {}
class Qualified extends pkg.Other<Arg> {}
class Dynamic extends getBase() {}
const Expr = class ExprName extends ExprBase {};
";
        let ts_refs = refs_for(Language::TypeScript, ts);
        for expected in [
            "Base",
            "GenericBase",
            "Arg",
            "Contract",
            "AnonBase",
            "ExprBase",
        ] {
            assert!(
                ts_refs.contains(&(expected.to_owned(), ReferenceKind::Type)),
                "expected TS type ref {expected:?} in {ts_refs:?}"
            );
        }
        assert!(ts_refs.contains(&("pkg".to_owned(), ReferenceKind::CallOrValue)));
        assert!(ts_refs.contains(&("getBase".to_owned(), ReferenceKind::CallOrValue)));
        for excluded in [
            "Child",
            "Generic",
            "Qualified",
            "Dynamic",
            "Other",
            "ExprName",
        ] {
            assert!(
                !ts_refs.iter().any(|(name, _)| name == excluded),
                "unexpected TS ref {excluded:?} in {ts_refs:?}"
            );
        }

        let tsx = "\
export default class Panel extends BasePanel<PanelProps> {
    render() {
        return <Badge />;
    }
}
";
        let tsx_refs = refs_for(Language::Tsx, tsx);
        for expected in ["BasePanel", "PanelProps", "Badge"] {
            assert!(
                tsx_refs.contains(&(expected.to_owned(), ReferenceKind::Type)),
                "expected TSX type ref {expected:?} in {tsx_refs:?}"
            );
        }
        assert!(!tsx_refs.iter().any(|(name, _)| name == "Panel"));
    }

    #[test]
    fn hoists_superclass_signature_for_js_ts_and_tsx_classes() {
        for (path, source) in [
            (
                "panel.js",
                "class Base {\n    open() {\n        return true;\n    }\n}\n\nexport default class Panel extends Base {\n    render() {\n        return 1;\n    }\n}\n",
            ),
            (
                "panel.ts",
                "class Base {\n    open(): boolean {\n        return true;\n    }\n}\n\nexport default class Panel extends Base {\n    render(): number {\n        return 1;\n    }\n}\n",
            ),
            (
                "panel.tsx",
                "class Base {\n    open(): boolean {\n        return true;\n    }\n}\n\nexport default class Panel extends Base {\n    render() {\n        return <div />;\n    }\n}\n",
            ),
        ] {
            let ours = source.replace("extends Base", "extends Base /* ours */");
            let theirs = source.replace("extends Base", "extends Base /* theirs */");
            let versions = Versions {
                base: source.as_bytes().to_vec(),
                ours: ours.as_bytes().to_vec(),
                theirs: theirs.as_bytes().to_vec(),
            };
            let merge = LineMerge::new(&versions).unwrap();
            let semantic = SemanticMerge::analyze(Path::new(path), &merge);
            let (_, state) = semantic.semantic_state().unwrap().unwrap();
            let hoisted: Vec<&str> = state.signatures.iter().map(|s| s.item.as_str()).collect();
            assert_eq!(hoisted, ["class Base"], "failed for {path}");
        }
    }
}
