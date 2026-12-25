//! MIR lowering of destructuring patterns, `let ... else`, and parameter
//! prologues.

use crate::body::{Body, BodyKind, LocalKind};
use crate::id::{BasicBlockId, LocalId};
use crate::operand::{Constant, Operand};
use crate::place::Projection;
use crate::rvalue::Rvalue;
use crate::statement::{DropKind, StatementKind};
use crate::terminator::TerminatorKind;

use seal_def::DefKind;

use super::support::{Fixture, assignments, definition, function, local_named, lower_clean};

fn drop_locals(body: &Body, block: BasicBlockId) -> Vec<LocalId> {
    body.block(block)
        .statements
        .iter()
        .filter_map(|statement| match &statement.kind {
            StatementKind::Drop {
                place,
                kind: DropKind::Scope,
            } => place.local_id(),
            _ => None,
        })
        .collect()
}

fn local_names(fixture: &Fixture, body: &Body, locals: &[LocalId]) -> Vec<String> {
    locals
        .iter()
        .map(|local| match body.local(*local).name {
            Some(name) => fixture.symbol(name),
            None => format!("#{}", local.index()),
        })
        .collect()
}

#[test]
fn a_tuple_let_binds_each_element_after_the_test() {
    let (fixture, hir, mir) =
        lower_clean("func main(value: (i32, i32)) -> i32 { let (a, b) = value; a + b }");
    let body = function(&fixture, &hir, &mir, "main");
    let a = local_named(&fixture, body, "a");
    let b = local_named(&fixture, body, "b");
    let value = local_named(&fixture, body, "value");
    let assignments = assignments(body);
    for (binding, index) in [(a, 0u32), (b, 1u32)] {
        let (place, rvalue) = assignments
            .iter()
            .find(|(place, _)| place.local_id() == Some(binding))
            .expect("the binding is assigned");
        assert_eq!(place.local_id(), Some(binding));
        let Rvalue::Use(Operand::Copy(source)) = rvalue else {
            panic!("a Copy field is read without moving");
        };
        assert_eq!(source.local_id(), Some(value));
        assert_eq!(
            source.projections,
            [Projection::TupleField(index)],
            "each binding reads its own tuple field"
        );
    }
}

#[test]
fn a_variant_let_else_tests_the_tag_and_lowers_the_failure_path() {
    let (fixture, hir, mir) = lower_clean(
        "enum Option { None, Some(i32) } \
         func main(value: Option) -> i32 { \
           let Option::Some(inner) = value else { return 0; }; \
           inner \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    local_named(&fixture, body, "inner");
    let switch = body
        .blocks
        .iter()
        .find(|block| matches!(block.terminator.kind, TerminatorKind::SwitchInt { .. }))
        .expect("the variant test branches");
    let TerminatorKind::SwitchInt { otherwise, .. } = &switch.terminator.kind else {
        unreachable!();
    };
    let failure = body.block(*otherwise);
    assert!(
        matches!(failure.terminator.kind, TerminatorKind::Return),
        "the failed variant test goes directly to the returning else block"
    );
    assert!(
        !body
            .blocks
            .iter()
            .any(|block| matches!(block.terminator.kind, TerminatorKind::Unreachable)),
        "a let-else failure path is reachable and lowers the else block"
    );
}

#[test]
fn an_irrefutable_let_has_a_dead_failure_block() {
    let (fixture, hir, mir) = lower_clean(
        "struct Pair { x: i32, y: i32 } \
         func main(value: Pair) -> i32 { let Pair { x, y } = value; x + y }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    local_named(&fixture, body, "x");
    local_named(&fixture, body, "y");
    assert!(
        body.blocks
            .iter()
            .any(|block| matches!(block.terminator.kind, TerminatorKind::Unreachable)),
        "the impossible failure block ends at Unreachable"
    );
}

#[test]
fn an_or_pattern_tests_each_alternative_and_binds_on_success() {
    let (fixture, hir, mir) = lower_clean(
        "func main(value: (i32, i32)) -> i32 { \
           let (0, b) | (b, 0) = value else { return -1; }; \
           b \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let b = local_named(&fixture, body, "b");
    let assigned = assignments(body)
        .into_iter()
        .filter(|(place, _)| place.local_id() == Some(b))
        .count();
    assert_eq!(assigned, 2, "each alternative assigns the shared binding");
    let switches = body
        .blocks
        .iter()
        .filter(|block| matches!(block.terminator.kind, TerminatorKind::SwitchInt { .. }))
        .count();
    assert!(
        switches >= 2,
        "each literal test branches to the next alternative"
    );
}

#[test]
fn a_let_else_failure_reads_the_place_subject_without_moving_it() {
    let (fixture, hir, mir) = lower_clean(
        "func main(value: (i32, i32)) -> i32 { \
           let (a, 0) = value else { return value.1; }; \
           a \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let value = local_named(&fixture, body, "value");
    let reads_subject = body.blocks.iter().any(|block| {
        matches!(block.terminator.kind, TerminatorKind::Return)
            && block.statements.iter().any(|statement| {
                matches!(
                    &statement.kind,
                    StatementKind::Assign {
                        rvalue: Rvalue::Use(Operand::Copy(place)),
                        ..
                    } if place.local_id() == Some(value)
                        && place.projections == [Projection::TupleField(1)]
                )
            })
    });
    assert!(
        reads_subject,
        "the failure block reads the intact place subject"
    );
}

#[test]
fn a_wildcard_let_does_not_move_the_place_subject() {
    let (fixture, hir, mir) =
        lower_clean("func main<T>(value: T) { let _ = value; let moved = value; }");
    let body = function(&fixture, &hir, &mir, "main");
    let value = local_named(&fixture, body, "value");
    let moved = local_named(&fixture, body, "moved");
    for block in body.blocks.iter() {
        for statement in &block.statements {
            if let StatementKind::Assign { place, rvalue } = &statement.kind
                && let Rvalue::Use(Operand::Move(source)) = rvalue
                && source.local_id() == Some(value)
            {
                assert_eq!(
                    place.local_id(),
                    Some(moved),
                    "the wildcard leaves value unmoved until the later binding"
                );
            }
        }
    }
    assert!(
        body.locals.iter().all(|declaration| declaration
            .name
            .is_none_or(|name| fixture.symbol(name) != "_")),
        "a wildcard creates no binding local"
    );
}

#[test]
fn an_owned_let_subject_drops_once_on_success() {
    let (fixture, hir, mut mir) =
        lower_clean("func main<T>(first: T, second: T) -> T { let (a, _) = (first, second); a }");
    let body = function(&fixture, &hir, &mir, "main");
    let subject = body
        .locals
        .iter_enumerated()
        .find_map(|(local, declaration)| {
            let is_tuple = fixture.ty_text(&hir, declaration.ty).starts_with('(');
            (declaration.kind == LocalKind::Temp && is_tuple).then_some(local)
        })
        .expect("the value initializer uses a temporary subject");
    let drops = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| {
            matches!(
                &statement.kind,
                StatementKind::Drop { place, .. } if place.local_id() == Some(subject)
            )
        })
        .count();
    assert_eq!(drops, 1, "the owned subject drops once on the success path");
    crate::elaborate_drops(&hir, &mut mir).expect("drop elaboration succeeds");
    mir.validate_with(&hir)
        .expect("elaborated MIR keeps its invariants");
}

#[test]
fn a_diverging_initializer_never_lowers_the_pattern_or_else() {
    let (fixture, hir, mir) =
        lower_clean("func main() { let (a, b) = panic(\"unreachable\") else { return; }; }");
    let body = function(&fixture, &hir, &mir, "main");
    assert!(
        body.locals
            .iter()
            .all(|declaration| declaration.name.is_none_or(|name| {
                let name = fixture.symbol(name);
                name != "a" && name != "b"
            })),
        "no binding is declared after a diverging initializer"
    );
    assert!(
        body.blocks
            .iter()
            .all(|block| !matches!(block.terminator.kind, TerminatorKind::Return)),
        "the impossible else block is not lowered"
    );
}

#[test]
fn a_let_else_break_does_not_drop_the_uninitialized_binding() {
    let source = "\
struct Token { tag: i32 }
impl Drop for Token {
  func drop(self: *mut Token) { unsafe { COUNT = COUNT + 1; } }
}
static mut COUNT: i32 = 0;
enum Slot { Value(Token), Empty }
func make() -> Slot { Slot::Value(Token { tag: 1 }) }
func main() -> i32 {
  let mut total = 0;
  while total < 3 {
    let Slot::Value(token) = make() else { break; };
    total += 1;
  }
  total
}";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let token = local_named(&fixture, body, "token");
    for (block, data) in body.blocks.iter_enumerated() {
        if matches!(data.terminator.kind, TerminatorKind::Goto(_))
            && matches!(
                &data.terminator.kind,
                TerminatorKind::Goto(target) if matches!(
                    body.block(*target).terminator.kind,
                    TerminatorKind::Return
                ) || body.block(*target).statements.iter().any(|statement| matches!(
                    statement.kind,
                    StatementKind::Assign {
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Int { .. })),
                        ..
                    }
                ))
            )
        {
            assert!(
                !drop_locals(body, block).contains(&token),
                "a break in the else block never drops the token binding"
            );
        }
    }
}
#[test]
fn a_parameter_pattern_prologue_binds_before_the_body() {
    let (fixture, hir, mir) = lower_clean(
        "struct Pair { x: i32, y: i32 } \
         func main(Pair { x, y }: Pair) -> i32 { x + y }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let x = local_named(&fixture, body, "x");
    let y = local_named(&fixture, body, "y");
    let hidden = body
        .locals
        .iter_enumerated()
        .find(|(_, declaration)| declaration.kind == LocalKind::Arg && declaration.name.is_none())
        .map(|(local, _)| local)
        .expect("the ABI slot is hidden");
    let assigned: Vec<_> = assignments(body)
        .into_iter()
        .filter_map(|(place, rvalue)| match (place.local_id(), rvalue) {
            (Some(local), Rvalue::Use(Operand::Copy(source))) if local == x || local == y => {
                Some((local, source.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(assigned.len(), 2, "both fields are bound in the prologue");
    let pair = definition(&fixture, &hir, DefKind::Struct, "Pair");
    let fields: Vec<_> = hir
        .ty_ctxt()
        .adt(hir.adt(pair).expect("Pair is an aggregate"))
        .fields
        .iter()
        .map(|field| field.def)
        .collect();
    for (local, source) in assigned {
        assert_eq!(source.local_id(), Some(hidden));
        let index = if local == x { 0 } else { 1 };
        assert_eq!(source.projections, [Projection::Field(fields[index])]);
    }
}

#[test]
fn a_closure_parameter_prologue_binds_before_the_closure_body() {
    let (fixture, hir, mir) = lower_clean(
        "func main() -> i32 { \
           let closure = |(a, b): (i32, i32)| a + b; \
           closure((1, 2)) \
         }",
    );
    let closure_body = mir
        .bodies()
        .iter()
        .find(|body| body.kind == BodyKind::Closure)
        .expect("the closure has a body");
    assert!(
        closure_body
            .locals
            .iter()
            .any(|declaration| declaration.kind == LocalKind::Arg && declaration.name.is_none()),
        "the closure ABI slot is hidden"
    );
    local_named(&fixture, closure_body, "a");
    local_named(&fixture, closure_body, "b");
    let _ = &hir;
}

#[test]
fn a_generic_parameter_pattern_lowers_and_keeps_the_abi_shape() {
    let (fixture, hir, mir) = lower_clean(
        "struct Pair<T> { first: T, second: T } \
         func swap<T>(Pair { first, second }: Pair<T>) -> Pair<T> { \
           Pair { first: second, second: first } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "swap");
    assert_eq!(body.arg_count, 1);
    assert!(
        body.locals
            .iter()
            .any(|declaration| declaration.kind == LocalKind::Arg && declaration.name.is_none()),
        "the synthetic parameter keeps one ABI slot"
    );
    local_named(&fixture, body, "first");
    local_named(&fixture, body, "second");
}

#[test]
fn a_parameter_pattern_drops_body_then_bindings_then_remaining_fields() {
    let (fixture, hir, mir) =
        lower_clean("func main<T>((first, _): (T, T)) { let local: T = first; }");
    let body = function(&fixture, &hir, &mir, "main");
    let local = local_named(&fixture, body, "local");
    let hidden = body
        .locals
        .iter_enumerated()
        .find(|(_, declaration)| declaration.kind == LocalKind::Arg && declaration.name.is_none())
        .map(|(local, _)| local)
        .expect("the hidden parameter");
    let return_block = body
        .blocks
        .iter_enumerated()
        .find_map(|(id, block)| {
            matches!(block.terminator.kind, TerminatorKind::Return).then_some(id)
        })
        .expect("the body returns");
    let names = local_names(&fixture, body, &drop_locals(body, return_block));
    let local_pos = names
        .iter()
        .position(|name| name == &"local".to_owned())
        .expect("body local drops");
    let first_pos = names
        .iter()
        .position(|name| name == &"first".to_owned())
        .expect("pattern binding drops");
    let hidden_name = format!("#{}", hidden.index());
    let hidden_pos = names
        .iter()
        .position(|name| name == &hidden_name)
        .expect("hidden parameter drops");
    assert!(
        local_pos < first_pos && first_pos < hidden_pos,
        "drop order is body locals, binding locals, then remaining parameter fields: {names:?}"
    );
    assert!(
        drop_locals(body, return_block).contains(&local),
        "the source local is dropped"
    );
}
#[test]
fn a_custom_dst_pattern_projects_prefix_and_tail() {
    let (fixture, hir, mir) = lower_clean(
        "struct SliceBox<T: ?Sized> { head: i32, tail: T } \
         func prefix(value: *SliceBox<[i32]>) -> i32 { \
           let SliceBox { head, ref tail } = value; \
           let _ = tail; \
           head \
         }",
    );
    let body = function(&fixture, &hir, &mir, "prefix");
    let head = local_named(&fixture, body, "head");
    let tail = local_named(&fixture, body, "tail");
    let values = assignments(body);
    let (_, head_rvalue) = values
        .iter()
        .find(|(place, _)| place.local_id() == Some(head))
        .expect("the prefix field is bound");
    assert!(matches!(
        head_rvalue,
        Rvalue::Use(Operand::Copy(place))
            if matches!(place.projections.as_slice(), [_, Projection::Field(_)])
    ));
    let (_, tail_rvalue) = values
        .iter()
        .find(|(place, _)| place.local_id() == Some(tail))
        .expect("the tail field is bound");
    assert!(
        matches!(
            tail_rvalue,
            Rvalue::Ref {
                place,
                kind: seal_ty::RefKind::Shared,
            } if matches!(place.projections.as_slice(), [_, Projection::Field(_)])
        ),
        "the unsized tail is bound by reference through the dereferenced DST"
    );
}
