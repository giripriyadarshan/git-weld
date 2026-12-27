# Supported Languages

`git-weld` selects a bundled `tree-sitter` grammar based on the file extension of the logical working-tree path (`%P`). Extension matching is exact and case-sensitive.

## Extension to Grammar Matrix

| Language | Extensions | `tree-sitter` Grammar |
|----------|------------|-----------------------|
| Rust | `.rs` | `tree-sitter-rust` |
| Python | `.py` | `tree-sitter-python` |
| Go | `.go` | `tree-sitter-go` |
| JavaScript / JSX | `.js`, `.jsx`, `.mjs`, `.cjs` | `tree-sitter-javascript` |
| TypeScript | `.ts`, `.mts`, `.cts` | `tree-sitter-typescript` (TypeScript grammar) |
| TSX | `.tsx` | `tree-sitter-typescript` (TSX grammar) |

Files with any other extension fall back safely to standard diff3 line-merge conflict markers (exit code `1`) without calling a provider.

## Rust (`.rs`)

- **Recognized items:** `fn` (and trait function signatures), `struct`, `enum`, `union`, `trait`, `impl`, `mod`, `extern`, `const`, `static`, `type` (including associated types), `macro_rules!`, `extern crate`, `use`, macro invocations, and inner attributes (`#![...]`).
- **Containers (members chunked individually):** `impl`, `trait`, `mod`, and `extern` blocks. Conflicts touching the container header or delimiters widen to the entire container.
- **Trivia attached to items:** comments, doc comments, and outer attributes (`#[...]`).
- **Hoisted signatures:** functions, traits, `impl` blocks, modules, `extern` blocks, structs, enums, unions, type aliases, associated types, `const`, and `static` items. Container signatures include member signatures one level deep without function bodies.
- **Reference resolution:** `Self` inside an `impl` block resolves to the implemented type name so the corresponding type definition is hoisted.
- **Atomic literals in formatting comparison:** `string_literal`, `raw_string_literal`, and `char_literal`.

## Python (`.py`)

- **Recognized items:** `def` (including decorated functions), `class` (including decorated classes), `import`, `from ... import` (including `__future__`), top-level variable assignments and calls, `if` statements, and `type` alias statements.
- **Containers (members chunked individually):** `class` definitions. Decorators stay attached to their definition.
- **Hoisted signatures:** function headers (with decorators), class headers plus one level of member headers, class-level assignments, and type aliases.
- **Extra syntax verification:** `tree-sitter-python` accepts an empty indented block (for example, a class whose only method was removed), whereas Python itself rejects it. `git-weld` explicitly checks for empty blocks in all three versions and in the stitched output, falling back to manual resolution when one occurs.
- **Formatting comparison:** line continuations (`\`) and trailing semicolons are ignored when comparing formatting-only changes; `string` literals are compared atomically.

## Go (`.go`)

- **Recognized items:** `package`, `import`, `func`, receiver methods (`func (T) Name`, with pointer and generic wrappers stripped for the path), `type`, `const`, and `var` declarations.
- **Hoisted signatures:** function and method headers without bodies, plus single-spec `type`, `const`, and `var` declarations. (Grouped multi-spec `const`/`var`/`type` blocks are excluded from single-spec hoisting.)
- **Atomic literals in formatting comparison:** `interpreted_string_literal`, `raw_string_literal`, and `rune_literal`.

## JavaScript, JSX, TypeScript, and TSX

Covers `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.mts`, `.cts`, and `.tsx`.

- **Recognized items:** exported (including named and anonymous `export default`) and non-exported `function` (including generator functions), `class`, `abstract class`, `method`, `field`/`public_field`, `interface`, `type` alias, `enum`, `namespace`/`module`, `const`/`let`/`var` lexical declarations, and `import` statements.
- **Containers (members chunked individually):** `class` (including anonymous `export default class`), `abstract class`, and `namespace`/`module` declarations.
- **Trivia attached to items:** comments and `decorator` nodes (so TypeScript and TSX method decorators remain attached to their method instead of becoming standalone items).
- **Hoisted signatures:** functions (including named and anonymous default exports), methods (and abstract/interface method signatures, keeping leading decorators attached), classes and namespaces with one level of member signatures, interfaces, type aliases, enums, and single-declarator `const`/`let`/`var` bindings (cutting off arrow function and function expression bodies at the statement block).
- **Reference queries:** JavaScript, TypeScript, and TSX use separate `tree-sitter` queries. All three collect superclass identifiers in `class ... extends ...` heritage clauses (including generic `extends Base<T>` clauses in TypeScript and TSX). TypeScript and TSX also collect `type_identifier` references, and JavaScript/JSX and TSX also collect JSX opening and self-closing element component names.
- **Atomic literals in formatting comparison:** `string`, `template_string`, and `regex`.

## Combined-Item Formatting Rules

When both sides modify different lines of the same item without overlapping, `git-weld` ignores formatting-only edits before deciding whether to emit a combined-item note:

- Whitespace, indentation, and line breaks
- Spacing inside comments
- LF vs CRLF line endings
- Optional trailing commas in language-specific lists (for example, Rust parameter lists and struct fields, Python argument lists and dicts, Go parameter lists and composite literals, JS/TS arguments, arrays, objects, imports, and type parameters)

Atomic string, character, rune, template, and regex literals are always compared character for character.
