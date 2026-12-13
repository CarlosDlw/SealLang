// A derive that writes one method per field.
//
// The template splices each field's name, and a name read from the annotated
// type is the caller's token, not the template's: this fixture pins both halves
// of a derive — the repetition over the fields and the provenance of the names
// it repeats.

@supermacro(form = derive, capabilities(emit))
func total(input: DeriveInput) -> Outcome<Items> {
  let target = decl_of(input.target());
  let node = target.node();
  let fields = node.fields();
  let parts = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let field = fields.at(index).name();
    let part = quote! { self.#field };
    let _ = parts.push(part);
    index = index + 1;
  }
  let body = quote_repeat(parts, quote_text("+"));
  let method = quote! { func total(self: *Counter) -> i32 { #body } };
  let builder = ImplBuilder::new(quote_text("Counter"));
  let _ = builder.self_type(quote_text("Counter"));
  let _ = builder.item(method);
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(error) => {
      return failed("the impl builder refused the output");
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@derive(total)
struct Counter {
  first: i32,
  second: i32,
  third: i32,
}

func main() -> i32 {
  let counter = Counter { first: 1, second: 2, third: 3 };
  counter.total()
}
