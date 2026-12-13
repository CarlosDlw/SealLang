// Four thousand and ninety-six streams repeated into one call: the workload is
// the list, the separator, and the join that turns them into one stream.

@supermacro
func many(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  let mut index: usize = 0;
  while index < 4096 {
    let _ = parts.push(quote_text("1"));
    index = index + 1;
  }
  let stream = quote! { add(#( #parts ),*) };
  ok(Expansion::of(stream))
}

func add(left: i32, right: i32) -> i32 {
  left + right
}

func main() -> i32 {
  many!() as i32
}
