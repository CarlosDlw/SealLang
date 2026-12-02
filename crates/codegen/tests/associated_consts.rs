//! Runtime behavior of associated constants.
//!
//! Every scenario compiles and runs a real program at `-O0` and `-O2`, so what
//! is observed is the value the process computes, not the shape of the emitted
//! IR. The encoded value of an associated constant is the value of the
//! implementation selected for its instance: one constant instantiated at two
//! types is two values, and inheriting a default evaluates the default under the
//! implementing type.
//!
//! Two properties beyond returning the right number are pinned here. A constant
//! whose value holds an address keeps an allocation, and that allocation stays
//! private: no symbol of the feature is externally visible. And an artifact for a
//! program that uses the feature is still byte-identical across builds.

use std::path::Path;
use std::process::Command;

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

fn assert_returns(name: &str, source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new(name);
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "{name} returned the wrong value at {opt_level:?}"
        );
    }
}

#[test]
fn a_scalar_constant_keeps_its_value_and_width() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const MAX: i32 = 40; const SIZE: usize = 2; } \
        func main() -> i32 { Counter::MAX + Counter::SIZE as i32 }";
    assert_returns("scalar-constant", source, 42);
}

#[test]
fn a_struct_constant_is_encoded_field_by_field() {
    let source = "\
        struct Pair { left: i32, right: i32 } \
        struct Frame { pair: Pair, scale: i32 } \
        impl Frame { \
            const FRAME: Frame = Frame { pair: Pair { left: 20, right: 1 }, scale: 2 }; \
        } \
        func main() -> i32 { \
            let frame = Frame::FRAME; \
            let pair = frame.pair; \
            pair.left * frame.scale + pair.right \
        }";
    assert_returns("struct-constant", source, 41);
}

#[test]
fn an_array_constant_keeps_every_element() {
    let source = "\
        struct Holder { slot: i32 } \
        impl Holder { const TABLE: [i32; 3] = [1, 2, 4]; } \
        func main() -> i32 { \
            let table = Holder::TABLE; \
            table[0] * 100 + table[1] * 10 + table[2] \
        }";
    assert_returns("array-constant", source, 124);
}

#[test]
fn a_reference_constant_points_at_its_data() {
    let source = "\
        static DATA: [i32; 3] = [1, 2, 3]; \
        struct Counter { hits: i32 } \
        impl Counter { const VALUES: *[i32] = &DATA; const NAME: *str = \"seal\"; } \
        func main() -> i32 { \
            let values = Counter::VALUES; \
            let name = Counter::NAME; \
            let sum = values[0] + values[1] + values[2]; \
            let bonus = if name == \"seal\" { 36 } else { 0 }; \
            sum + bonus \
        }";
    assert_returns("reference-constant", source, 42);
}

#[test]
fn a_trait_object_constant_keeps_its_vtable() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; } \
        struct Square { side: i32 } \
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } } \
        static SQUARE: Square = Square { side: 40 }; \
        struct Counter { hits: i32 } \
        impl Counter { const SHAPE: *dyn Shape = &SQUARE; } \
        func main() -> i32 { \
            let shape = Counter::SHAPE; \
            shape.area() + 2 \
        }";
    assert_returns("trait-object-constant", source, 42);
}

#[test]
fn a_default_is_inherited_by_the_implementation() {
    let source = "\
        struct Counter { hits: i32 } \
        trait Limit { const MAX: i32; const MIN: i32 = 2; } \
        impl Limit for Counter { const MAX: i32 = 40; } \
        func main() -> i32 { Counter::MAX + Counter::MIN }";
    assert_returns("inherited-default", source, 42);
}

#[test]
fn a_generic_default_is_evaluated_for_each_instance() {
    let source = "\
        struct Wrap<T> { value: T } \
        trait Bits { const SIZE: usize; const HALF: usize = Self::SIZE / 2; } \
        impl<T> Bits for Wrap<T> { const SIZE: usize = size_of::<T>() * 4; } \
        func main() -> i32 { \
            <Wrap<u8> as Bits>::HALF as i32 + <Wrap<u16> as Bits>::HALF as i32 \
        }";
    assert_returns("generic-default", source, 6);
}

#[test]
fn a_generic_implementation_is_encoded_once_per_instance() {
    let source = "\
        struct Wrap<T> { value: T } \
        trait Bits { const SIZE: usize; } \
        impl<T> Bits for Wrap<T> { const SIZE: usize = size_of::<T>(); } \
        func main() -> i32 { \
            <Wrap<u8> as Bits>::SIZE as i32 \
                + <Wrap<u32> as Bits>::SIZE as i32 \
                + <Wrap<u64> as Bits>::SIZE as i32 \
                + 29 \
        }";
    assert_returns("per-instance-size", source, 42);
}

#[test]
fn a_constant_holding_an_address_reads_its_allocation() {
    let source = "\
        const DATA: [i32; 3] = [7, 7, 7]; \
        struct Wrap<T> { value: T } \
        trait Table { const VALUES: *[i32]; } \
        impl<T> Table for Wrap<T> { const VALUES: *[i32] = &DATA; } \
        func read<T: Table>(value: *T) -> i32 { \
            let values = T::VALUES; \
            values[0] + values[1] + values[2] \
        } \
        func main() -> i32 { \
            let narrow: Wrap<u8> = Wrap { value: 0 }; \
            let broad: Wrap<u64> = Wrap { value: 0 }; \
            read(&narrow) + read(&broad) \
        }";
    assert_returns("instance-allocation", source, 42);
}

#[test]
fn a_constant_instance_feeds_a_static_initializer() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const MAX: i32 = 42; } \
        static VALUE: i32 = Counter::MAX; \
        func main() -> i32 { VALUE }";
    assert_returns("constant-in-static", source, 42);
}

#[test]
fn a_non_copy_constant_is_read_twice() {
    let source = "\
        struct Owned { value: i32 } \
        struct Counter { hits: i32 } \
        impl Counter { const OWNED: Owned = Owned { value: 21 }; } \
        func main() -> i32 { \
            let first = Counter::OWNED; \
            let second = Counter::OWNED; \
            first.value + second.value \
        }";
    assert_returns("non-copy-constant", source, 42);
}

#[test]
fn the_entry_point_returns_an_associated_constant() {
    let source = "\
        struct Counter { hits: i32 } \
        trait Limit { const MAX: i32; } \
        impl Limit for Counter { const MAX: i32 = 42; } \
        func main() -> i32 { Counter::MAX }";
    assert_returns("entry-return", source, 42);
}

#[test]
fn constant_storage_stays_private() {
    // A constant is encoded from its value; what it keeps is its own storage,
    // and that storage must never be linkable. The static proves the check is
    // looking at something: it is built from an associated constant and its own
    // symbol is one of the storage symbols counted here.
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const MAX: i32 = 40; const SIZE: usize = 2; } \
        static VALUE: i32 = Counter::MAX; \
        func read() -> i32 { Counter::MAX + Counter::SIZE as i32 } \
        func main() -> i32 { read() + VALUE - 40 }";
    let output = TempOutput::new("private-storage");
    compile(source, output.path(), Emit::Object, OptLevel::O0, false)
        .unwrap_or_else(|error| panic!("the object is written: {error}"));
    let storage: Vec<Symbol> = defined_symbols(output.path())
        .into_iter()
        .filter(|symbol| {
            [
                "seal.value.",
                "seal.const.",
                "seal.promoted.",
                "seal.static.",
                "seal.constfn.",
            ]
            .iter()
            .any(|prefix| symbol.name.starts_with(prefix))
        })
        .collect();
    assert!(
        !storage.is_empty(),
        "the object declares the storage the constants need"
    );
    for symbol in storage {
        assert!(
            symbol.local,
            "the constant leaked the externally visible symbol `{}`",
            symbol.name
        );
    }
}

#[test]
fn two_builds_of_one_program_produce_the_same_bytes() {
    let source = "\
        struct Wrap<T> { value: T } \
        static DATA: [i32; 3] = [1, 2, 3]; \
        trait Table { const VALUES: *[i32]; const SIZE: usize; } \
        impl<T> Table for Wrap<T> { \
            const VALUES: *[i32] = &DATA; \
            const SIZE: usize = size_of::<T>(); \
        } \
        func main() -> i32 { \
            let values = <Wrap<u8> as Table>::VALUES; \
            values[0] + values[1] + values[2] + <Wrap<u8> as Table>::SIZE as i32 \
        }";
    let first = TempOutput::new("repro-first");
    let second = TempOutput::new("repro-second");
    for output in [&first, &second] {
        compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
            .unwrap_or_else(|error| panic!("the executable is written: {error}"));
    }
    let left = std::fs::read(first.path()).expect("the first artifact is readable");
    let right = std::fs::read(second.path()).expect("the second artifact is readable");
    assert!(
        left == right,
        "two builds of one program produced different artifacts: {} vs {} bytes",
        left.len(),
        right.len()
    );
}

/// One symbol of an object file.
struct Symbol {
    name: String,
    /// Whether the symbol has internal or local binding.
    local: bool,
}

/// Returns the defined symbols of `path`, or none when `nm` is unavailable.
///
/// The check is a no-op on a host without `nm`, where symbol inspection is not
/// part of the test environment.
fn defined_symbols(path: &Path) -> Vec<Symbol> {
    let output = match Command::new("nm").arg("--defined-only").arg(path).output() {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let _address = fields.next()?;
            let kind = fields.next()?;
            let name = fields.next()?;
            Some(Symbol {
                name: name.to_owned(),
                // A lower-case type letter is a local symbol; an upper-case one
                // is visible to the linker.
                local: kind.chars().all(|letter| letter.is_ascii_lowercase()),
            })
        })
        .collect()
}
