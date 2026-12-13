// An attribute that appends a field to the item it annotates.
//
// The replacement keeps the name the caller wrote, so `main` still reaches the
// struct: a name introduced by `quote_text` is hygienic and would be invisible
// at the call site. The builder is a declaration builder, which is the shape an
// attribute edits instead of replacing.

@supermacro(form = attribute, capabilities(emit))
func add_field(input: AttributeInput) -> Outcome<Items> {
  let target = decl_of(input.target());
  let node = target.node();
  let fields = node.fields();
  let builder = StructBuilder::new(node.name());
  let _ = builder.visibility(Visibility::Public);
  let mut index: usize = 0;
  while index < fields.len() {
    let _ = builder.field(fields.at(index).tokens());
    index = index + 1;
  }
  let _ = builder.field(quote_text("total: u64"));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(error) => {
      return Outcome::Failed(Diagnostic::error(0, error.rule()));
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@add_field
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 4, total: 5 };
  (user.id + user.total) as i32
}
