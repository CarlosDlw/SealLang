// A macro that expands to an item and the import that item needs. The import
// binds for this expansion only, which is why the generated code uses it here
// instead of the caller.
macro import_helper -> item {
    () => {
        use app::helper::doubled;
        public func `generated_value`() -> i32 { doubled(2) }
    }
}

import_helper!();

// A macro that expands inside a body.
macro add_two -> expr {
    ($value:expr) => $value + 2
}

func main() -> i32 {
    add_two!(generated_value())
}
