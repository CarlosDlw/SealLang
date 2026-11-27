//! End-to-end code generation for the `Deref` protocols.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

/// Compiles `source` at `O0` and `O2` and asserts the executable's exit code.
fn assert_result(source: &str, expected: i32, stem: &str) {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, format!("{stem}-debug")),
        (OptLevel::O2, false, format!("{stem}-release")),
    ] {
        let output = TempOutput::new(&suffix);
        compile(
            source,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .unwrap_or_else(|error| panic!("{stem} failed to compile at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "{stem} produced the wrong result at {opt_level:?}"
        );
    }
}

const WRAPPER: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut i32 { &mut (*self).value } \
}";

const CONTENT: &str = "\
struct Content { value: i32 } \
impl Content { \
    func read(self: *Content) -> i32 { (*self).value } \
    func bump(self: *mut Content) { (*self).value += 1; } \
}";

const WRAPPER_CONTENT_MUT: &str = "\
struct Wrapper { content: Content } \
impl Deref for Wrapper { \
    type Target = Content; \
    func deref(self: *Wrapper) -> *Content { &(*self).content } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut Content { &mut (*self).content } \
}";

#[test]
fn autoderef_calls_a_target_method_at_o0_and_o2() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 42 }} }}; \
             wrapper.read() \
         }}"
    );
    assert_result(&source, 42, "autoderef-read");
}

#[test]
fn autoderef_calls_deref_mut_for_a_target_mutation_at_o0_and_o2() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() -> i32 {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 41 }} }}; \
             wrapper.bump(); \
             wrapper.read() \
         }}"
    );
    assert_result(&source, 42, "autoderef-write");
}

#[test]
fn a_value_layer_method_wins_over_a_same_named_target_method_at_o0_and_o2() {
    let source = "\
        struct Content { value: i32 } \
        impl Content { func read(self: *Content) -> i32 { 99 } } \
        struct Box { content: Content } \
        impl Box { func read(self: *Box) -> i32 { (*self).content.value } } \
        impl Deref for Box { \
            type Target = Content; \
            func deref(self: *Box) -> *Content { &(*self).content } \
        } \
        func main() -> i32 { \
            let boxed = Box { content: Content { value: 42 } }; \
            boxed.read() \
        }";
    assert_result(source, 42, "autoderef-shadow");
}

#[test]
fn autoderef_works_for_a_generic_deref_bound_at_o0_and_o2() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} \
         func call<T: Deref<Target = Content>>(value: *T) -> i32 {{ value.read() }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 42 }} }}; \
             call(&wrapper) \
         }}"
    );
    assert_result(&source, 42, "autoderef-generic");
}

#[test]
fn the_deref_operator_reads_and_writes_at_o0_and_o2() {
    let source = format!(
        "{WRAPPER} func main() -> i32 {{ \
             let mut value = Wrapper {{ value: 41 }}; \
             *value = *value + 1; \
             *value \
         }}"
    );
    assert_result(&source, 42, "deref-operator");
}

#[test]
fn the_deref_operator_preserves_the_pointer_forms_at_o0_and_o2() {
    let source = "\
        func main() -> i32 { \
            let mut value = 41; \
            let reference: *i32 = &value; \
            let pointer: *raw i32 = reference as *raw i32; \
            let read = *reference; \
            let raw = unsafe { *pointer }; \
            read + raw - 40 \
        }";
    assert_result(source, 42, "deref-builtins");
}
