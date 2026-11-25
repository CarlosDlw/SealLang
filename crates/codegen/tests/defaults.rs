//! Default type arguments survive the whole pipeline in both spellings.

mod support;

use seal_codegen::Emit;
use seal_session::OptLevel;

use support::{TempOutput, compile, run};

const SOURCE: &str = "\
struct Pair<T, U = i32> { first: T, second: U } \
impl<T, U> Pair<T, U> { \
    func new(first: T, second: U) -> Pair<T, U> { Pair { first: first, second: second } } \
} \
enum Maybe<T, E = ()> { Some(T), None } \
type PairAlias<T = bool> = Pair<T>; \
trait Add<Rhs = Self> { func add(self: *Self, other: Rhs) -> Self; } \
struct Point { x: i32 } \
impl Add for Point { \
    func add(self: *Point, other: Point) -> Point { Point { x: (*self).x + other.x } } \
} \
func discard(value: Maybe<bool>) -> i32 { 0 } \
func main() -> i32 { \
    let literal: Pair<bool> = Pair::<bool> { first: true, second: 10 }; \
    let associated: Pair<bool> = Pair::<bool>::new(true, 20); \
    let variant: Maybe<bool> = Maybe::<bool>::Some(true); \
    let alias: Pair<bool> = PairAlias::<bool> { first: true, second: 5 }; \
    let first = Point { x: 1 }; \
    let second = Point { x: 2 }; \
    let sum = first.add(second); \
    literal.second + associated.second + alias.second + sum.x + discard(variant) \
}";

#[test]
fn default_type_arguments_run_identically_at_both_optimization_levels() {
    for level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new("default-type-arguments");
        compile(SOURCE, output.path(), Emit::Executable, level, false)
            .expect("code generation succeeds");
        assert_eq!(
            run(output.path()).code(),
            Some(38),
            "the defaulted constructors keep their values"
        );
    }
}
