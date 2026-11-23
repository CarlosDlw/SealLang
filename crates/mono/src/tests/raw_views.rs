//! Monomorphization preserves the thin `raw_view` rvalue.

use seal_mir::{Rvalue, StatementKind};

use super::support::collect_clean;

#[test]
fn a_thin_raw_view_is_collected_and_keeps_its_source() {
    let (_fixture, _hir, _mir, program) = collect_clean(
        "func read(pointer: *raw i32) -> i32 {\n\
           let view = unsafe { raw_view(pointer) };\n\
           *view\n\
         }\n\
         func main() -> i32 {
           let value = 1;
           read(&value as *raw i32)
         }",
    );
    let mut views = 0;
    for instance in program.instances() {
        for block in &instance.body.blocks {
            for statement in &block.statements {
                let StatementKind::Assign { rvalue, .. } = &statement.kind else {
                    continue;
                };
                if let Rvalue::RawView { source, .. } = rvalue {
                    views += 1;
                    assert!(source.place().is_some());
                }
            }
        }
    }
    assert_eq!(views, 1);
}
