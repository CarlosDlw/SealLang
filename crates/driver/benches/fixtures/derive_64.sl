// A derive that writes one method per field, so the workload is the repetition
// over the struct's fields and the impl builder that assembles the result.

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
  field0: i32,
  field1: i32,
  field2: i32,
  field3: i32,
  field4: i32,
  field5: i32,
  field6: i32,
  field7: i32,
  field8: i32,
  field9: i32,
  field10: i32,
  field11: i32,
  field12: i32,
  field13: i32,
  field14: i32,
  field15: i32,
  field16: i32,
  field17: i32,
  field18: i32,
  field19: i32,
  field20: i32,
  field21: i32,
  field22: i32,
  field23: i32,
  field24: i32,
  field25: i32,
  field26: i32,
  field27: i32,
  field28: i32,
  field29: i32,
  field30: i32,
  field31: i32,
  field32: i32,
  field33: i32,
  field34: i32,
  field35: i32,
  field36: i32,
  field37: i32,
  field38: i32,
  field39: i32,
  field40: i32,
  field41: i32,
  field42: i32,
  field43: i32,
  field44: i32,
  field45: i32,
  field46: i32,
  field47: i32,
  field48: i32,
  field49: i32,
  field50: i32,
  field51: i32,
  field52: i32,
  field53: i32,
  field54: i32,
  field55: i32,
  field56: i32,
  field57: i32,
  field58: i32,
  field59: i32,
  field60: i32,
  field61: i32,
  field62: i32,
  field63: i32,
}

func main() -> i32 {
  0
}
