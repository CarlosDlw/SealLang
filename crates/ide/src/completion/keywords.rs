//! Context-specific keywords and structural snippets.

use crate::{CompletionKind, CompletionOrigin};

use super::CompletionOptions;
use super::context::{AggregateKind, Cursor, CursorContext, ItemContainer};
use super::ranking::{Bucket, Candidate};

/// Adds the keywords and snippets legal at the cursor.
pub(crate) fn collect(
    cursor: &Cursor<'_>,
    options: CompletionOptions,
    push: &mut impl FnMut(Candidate),
) {
    match &cursor.context {
        CursorContext::Expression(position) => {
            for spelling in [
                "if", "match", "while", "for", "let", "const", "static", "return", "break",
                "continue", "unsafe", "true", "false", "move",
            ] {
                push(keyword_candidate(spelling));
            }
            if position.after_if {
                push(keyword_candidate("else"));
            }
            if position.after_for {
                push(keyword_candidate("in"));
            }
            if !position.statement_start {
                push(keyword_candidate("as"));
            }
            if options.snippets {
                for snippet in EXPRESSION_SNIPPETS {
                    if snippet_allowed(cursor.prefix, snippet.label) {
                        push(snippet_candidate(*snippet));
                    }
                }
            }
        }
        CursorContext::Type(_) => {
            push(keyword_candidate("dyn"));
        }
        CursorContext::Parameter(context) => {
            if context.method {
                push(keyword_candidate("self"));
            }
            for spelling in ["_", "ref", "mut", "ref mut"] {
                push(keyword_candidate(spelling));
            }
            if options.snippets {
                for snippet in PARAMETER_SNIPPETS {
                    if snippet_allowed(cursor.prefix, snippet.label) {
                        push(snippet_candidate(*snippet));
                    }
                }
                if context.method {
                    for snippet in RECEIVER_SNIPPETS {
                        if snippet_allowed(cursor.prefix, snippet.label) {
                            push(snippet_candidate(*snippet));
                        }
                    }
                }
            }
        }
        CursorContext::ItemPrefix(context) => {
            for spelling in item_keywords(context.container) {
                push(keyword_candidate(spelling));
            }
            if options.snippets {
                for snippet in item_snippets(context.container) {
                    if snippet_allowed(cursor.prefix, snippet.label) {
                        push(snippet_candidate(snippet));
                    }
                }
            }
        }
        CursorContext::AggregateBody(context) => {
            if !options.snippets {
                return;
            }
            let snippets: &[Snippet] = match context.kind {
                AggregateKind::Struct | AggregateKind::Union => {
                    &[Snippet::new("field", "field: $0")]
                }
                AggregateKind::Enum => &[
                    Snippet::new("Variant", "$0"),
                    Snippet::new("Variant(T)", "$0($1)"),
                    Snippet::new("Variant { field: T }", "$0 { $1: $2 }"),
                ],
            };
            for snippet in snippets {
                if snippet_allowed(cursor.prefix, snippet.label) {
                    push(snippet_candidate(*snippet));
                }
            }
        }
        _ => {}
    }
}

/// Returns the keyword candidate.
fn keyword_candidate(label: &str) -> Candidate {
    Candidate::new(
        label,
        CompletionKind::Keyword,
        Bucket::Keyword,
        CompletionOrigin::CurrentFile,
    )
    .with_scope("keyword")
}

/// Returns the item keywords for a container.
fn item_keywords(container: ItemContainer) -> &'static [&'static str] {
    match container {
        ItemContainer::TopLevel => &[
            "func",
            "const",
            "const func",
            "static",
            "struct",
            "enum",
            "union",
            "trait",
            "impl",
            "type",
            "use",
            "module",
            "extern",
            "macro",
            "unsafe",
            "public",
            "internal",
            "private",
        ],
        ItemContainer::Impl => &["func", "const", "type", "public", "internal", "private"],
        ItemContainer::Trait => &["func", "type", "public", "internal", "private"],
        ItemContainer::Extern => &["func", "static", "public", "internal", "private"],
    }
}

/// One structural snippet.
#[derive(Clone, Copy)]
struct Snippet {
    label: &'static str,
    body: &'static str,
}

impl Snippet {
    const fn new(label: &'static str, body: &'static str) -> Self {
        Self { label, body }
    }
}

/// The snippets legal in an expression.
const EXPRESSION_SNIPPETS: &[Snippet] = &[
    Snippet::new("let", "let ${1:name}: ${2:Type} = $0;"),
    Snippet::new("if", "if ${1:condition} {\n\t$0\n}"),
    Snippet::new("if let", "if let ${1:pattern} = ${2:value} {\n\t$0\n}"),
    Snippet::new("match", "match ${1:value} {\n\t${2:_} => $0,\n}"),
    Snippet::new("for", "for ${1:item} in ${2:values} {\n\t$0\n}"),
    Snippet::new("while", "while ${1:condition} {\n\t$0\n}"),
    Snippet::new(
        "while let",
        "while let ${1:pattern} = ${2:value} {\n\t$0\n}",
    ),
    Snippet::new("unsafe", "unsafe {\n\t$0\n}"),
];

/// The snippets legal in a declaration parameter list.
const PARAMETER_SNIPPETS: &[Snippet] = &[Snippet::new("name", "${1:name}: ${2:Type}")];

/// The methods' receiver snippets, offered only inside an `impl` or `trait`.
const RECEIVER_SNIPPETS: &[Snippet] = &[
    Snippet::new("self", "*${1:self}"),
    Snippet::new("self mut", "*mut ${1:self}"),
];

/// Returns the snippets legal at an item prefix.
fn item_snippets(container: ItemContainer) -> Vec<Snippet> {
    match container {
        ItemContainer::TopLevel => vec![
            Snippet::new("func", "func ${1:name}(${2:args}) {\n\t$0\n}"),
            Snippet::new("func main", "func main() -> i32 {\n\t$0\n}"),
            Snippet::new("struct", "struct ${1:Name} {\n\t${2:field}: ${3:Type},\n}"),
            Snippet::new("union", "union ${1:Name} {\n\t${2:field}: ${3:Type},\n}"),
            Snippet::new("trait", "trait ${1:Name} {\n\t$0\n}"),
            Snippet::new("impl", "impl ${1:Type} {\n\t$0\n}"),
            Snippet::new("impl trait", "impl ${1:Trait} for ${2:Type} {\n\t$0\n}"),
            Snippet::new("type", "type ${1:Name} = ${2:Type};"),
            Snippet::new("const", "const ${1:NAME}: ${2:Type} = ${3:value};"),
            Snippet::new("static", "static ${1:NAME}: ${2:Type} = ${3:value};"),
            Snippet::new("use", "use ${1:root}::${2:module};"),
            Snippet::new("module", "module ${1:name};"),
            Snippet::new("extern", "extern \"c\" {\n\t$0\n}"),
            Snippet::new("macro", "macro ${1:name} {\n\t$0\n}"),
            Snippet::new("test", "@test\nfunc ${1:name}() {\n\t$0\n}"),
        ],
        ItemContainer::Impl => vec![
            Snippet::new("func", "func ${1:name}(${2:args}) {\n\t$0\n}"),
            Snippet::new("const", "const ${1:NAME}: ${2:Type} = ${3:value};"),
            Snippet::new("type", "type ${1:Name} = ${2:Type};"),
        ],
        ItemContainer::Trait => vec![
            Snippet::new("func", "func ${1:name}(${2:args});"),
            Snippet::new("type", "type ${1:Name};"),
        ],
        ItemContainer::Extern => vec![
            Snippet::new("func", "func ${1:name}(${2:args});"),
            Snippet::new("static", "static ${1:NAME}: ${2:Type};"),
        ],
    }
}

/// Returns whether a snippet label is an acceptable prefix match.
fn snippet_allowed(prefix: &str, label: &str) -> bool {
    prefix.is_empty() || label.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// Builds the candidate for a snippet.
fn snippet_candidate(snippet: Snippet) -> Candidate {
    Candidate::new(
        snippet.label,
        CompletionKind::Snippet,
        Bucket::Snippet,
        CompletionOrigin::CurrentFile,
    )
    .with_insert(crate::CompletionInsert::Snippet(snippet.body.to_owned()))
    .with_scope("snippet")
}
