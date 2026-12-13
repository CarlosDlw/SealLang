//! The standard library's declarations against the compiler's table.
//!
//! The two halves of the boundary are written in different languages: the
//! declarations in Seal, the handlers in Rust. A drift between them would show up
//! as a call that compiles and fails inside a user's build, so the tests here make
//! it a build failure instead.

use crate::capability::Capability;
use crate::op::{ArgKind, OpTable};
use crate::tests::support::{Declaration, declarations};
use crate::{HostError, HostValue};
use seal_attributes::Capability as DeclaredCapability;
use seal_span::Span;

#[test]
fn every_raw_declaration_has_a_handler() {
    let declared = declarations();
    assert!(!declared.is_empty(), "`raw.sl` declares the operations");
    for declaration in &declared {
        assert!(
            OpTable::lookup(&declaration.op).is_some(),
            "`{}` is declared but has no handler",
            declaration.op
        );
    }
}

#[test]
fn every_handler_has_a_declaration() {
    let declared = declarations();
    for operation in OpTable::operations() {
        assert!(
            declared
                .iter()
                .any(|declaration| declaration.op == operation.name),
            "`{}` has a handler but no declaration",
            operation.name
        );
    }
    assert_eq!(declared.len(), OpTable::operations().len());
}

#[test]
fn every_operation_reaches_a_handler() {
    // The table and the dispatch are two hand-written lists, and a name in one
    // but not the other would compile and then fail inside a user's build. Calling
    // every operation with a placeholder of the declared kind reaches the handler:
    // the answer may be a refusal, because a placeholder names nothing, but never
    // `Unsupported`, which is what a name with no arm answers with.
    let fixture = crate::tests::support::Fixture::new();
    let mut kernel = fixture.kernel();
    for operation in OpTable::operations() {
        let args: Vec<HostValue> = operation
            .args
            .iter()
            .map(|kind| placeholder(*kind))
            .collect();
        if let Err(HostError::Unsupported { op }) =
            kernel.call_spec(operation, &args, Span::default())
        {
            panic!("`{op}` is in the table and has no handler");
        }
    }
}

/// Returns the value a placeholder of `kind` travels as.
///
/// A placeholder names nothing, so the handler refuses it; that is the point.
fn placeholder(kind: ArgKind) -> HostValue {
    match kind {
        ArgKind::Int => HostValue::Int(0),
        ArgKind::UInt => HostValue::UInt(0),
        ArgKind::Bool => HostValue::Bool(false),
        ArgKind::Char => HostValue::Char('a'),
        ArgKind::Text => HostValue::Text(String::new()),
        ArgKind::Usize
        | ArgKind::Stream
        | ArgKind::Token
        | ArgKind::Span
        | ArgKind::Cursor
        | ArgKind::Diagnostic
        | ArgKind::Syntax
        | ArgKind::SyntaxList
        | ArgKind::Builder
        | ArgKind::Type
        | ArgKind::Query
        | ArgKind::Def
        | ArgKind::DefList => HostValue::Usize(0),
    }
}

#[test]
fn arities_match() {
    for declaration in declarations() {
        let spec = OpTable::lookup(&declaration.op)
            .unwrap_or_else(|| panic!("`{}` has no handler", declaration.op));
        assert_eq!(
            declaration.params.len(),
            spec.arity(),
            "`{}` declares {} parameter(s) and takes {}",
            declaration.op,
            declaration.params.len(),
            spec.arity()
        );
        for (position, (declared, kind)) in declaration.params.iter().zip(spec.args).enumerate() {
            assert!(
                Declaration::accepts(*declared, *kind),
                "`{}` declares argument {position} as {:?} and the table takes {}",
                declaration.op,
                declared,
                kind.name()
            );
        }
        assert!(
            Declaration::accepts(declaration.ret, spec.ret),
            "`{}` declares a {:?} result and the table returns {}",
            declaration.op,
            declaration.ret,
            spec.ret.name()
        );
    }
}

#[test]
fn the_declaration_catalog_matches_the_runtime_vocabulary() {
    let declared: Vec<&str> = DeclaredCapability::ALL
        .iter()
        .map(|capability| capability.name())
        .collect();
    let runtime: Vec<&str> = Capability::ALL
        .iter()
        .map(|capability| capability.name())
        .collect();
    assert_eq!(declared, runtime);
    for capability in DeclaredCapability::ALL {
        let runtime = Capability::from_name(capability.name())
            .unwrap_or_else(|| panic!("`{}` has no runtime capability", capability.name()));
        assert_eq!(
            capability.is_always_granted(),
            Capability::ALWAYS.contains(&runtime),
            "the declaration and runtime disagree about `{}`",
            capability.name()
        );
    }
}

#[test]
fn capabilities_match() {
    for operation in OpTable::operations() {
        assert!(
            Capability::ALL.contains(&operation.capability),
            "`{}` needs a capability that is not in the vocabulary",
            operation.name
        );
        // A handle or a token crosses only as a word, so no operation may claim
        // to return text without declaring `*str`.
        if operation.ret == ArgKind::Text {
            let declaration = declarations()
                .into_iter()
                .find(|declaration| declaration.op == operation.name)
                .unwrap_or_else(|| panic!("`{}` has no declaration", operation.name));
            assert_eq!(declaration.ret, crate::tests::support::Declared::Text);
        }
    }
    // Reading source text is the authority the default grant withholds: the
    // declared file read, the span accessor, and the tree printer need it.
    let source: Vec<&str> = OpTable::operations()
        .iter()
        .filter(|operation| operation.capability == Capability::Source)
        .map(|operation| operation.name)
        .collect();
    assert_eq!(source, ["source.read", "span.text", "syntax.text"]);
}

#[test]
fn the_op_table_is_sorted_and_unique() {
    let operations = OpTable::operations();
    for pair in operations.windows(2) {
        assert!(
            pair[0].name < pair[1].name,
            "`{}` must precede `{}`",
            pair[0].name,
            pair[1].name
        );
    }
    // A lookup finds every entry, which is what makes the binary search sound.
    for operation in operations {
        let found = OpTable::lookup(operation.name).expect("every entry is found");
        assert_eq!(found.name, operation.name);
    }
    assert!(OpTable::lookup("token").is_none());
    assert!(OpTable::lookup("token.lex ").is_none());
    assert!(OpTable::lookup("Token.lex").is_none());
}
