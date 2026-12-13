// A bang macro that repeats a list between arguments.
//
// The list is the driver: one iteration per stream, in push order, with the
// separator between iterations and nowhere else. This is the template shape a
// macro uses to build a call whose argument count the caller decides.

use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

func add(left: i32, right: i32) -> i32 {
  left + right
}

@supermacro
func call(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote("20")));
  parts.push(TokenStream::from_handle(token_quote("22")));
  let stream = quote! { add(#( #parts ),*) };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  call!() as i32
}
