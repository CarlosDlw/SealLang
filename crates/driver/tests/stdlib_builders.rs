//! The typed declaration builders of the standard library.
//!
//! Each case compiles a real program through `sealc`, so the typed pieces, the
//! kernel roles, and the expansion all run together. The kernel's own tests pin
//! the assembly order and the rules a malformed piece produces.

mod support;

use std::process::Command;

use support::SourceFile;

/// Builds `source` and returns the exit status of the program it produces.
fn runs(name: &str, source: &str) -> i32 {
    let file = SourceFile::new(name, source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    assert!(
        build.status.success(),
        "{name}: the program did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary)
        .output()
        .expect("the built program runs");
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

mod builders {
    use super::*;

    #[test]
    fn a_struct_builder_accepts_a_typed_field() {
        let source = r#"
use std::supermacro::{
  Cursor, DeclList, Field, Ident, Invocation, Items, Outcome, Parse, StructBuilder, TyView,
  parse_as,
};

@supermacro
func make(input: Invocation) -> Outcome<Items> {
  let ty = match parse_as::<TyView>(Cursor::new(quote_text("i32"))) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return failed("the test type does not parse");
    }
  };
  let builder = StructBuilder::of(Ident::new("Made"));
  let _ = builder.field(Field::new(Ident::new("x"), ty));
  let _ = builder.field(Field::new(Ident::new("y"), ty));
  let list = DeclList::new();
  match builder.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
      Outcome::Ok(list.to_expansion())
    }
    Result::Err(error) => failed(error.rule()),
  }
}

make!(1);

func main() -> i32 {
  let value = Made { x: 20, y: 22 };
  value.x + value.y
}
"#;
        assert_eq!(runs("supermacro-typed-field", source), 42);
    }

    #[test]
    fn a_func_builder_accepts_a_typed_parameter_and_return() {
        let source = r#"
use std::supermacro::{
  Cursor, DeclList, FuncBuilder, Ident, Invocation, Items, Outcome, Param, Parse, TyView,
  parse_as,
};

@supermacro
func make(input: Invocation) -> Outcome<Items> {
  let ty = match parse_as::<TyView>(Cursor::new(quote_text("i32"))) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return failed("the test type does not parse");
    }
  };
  let builder = FuncBuilder::of(Ident::new("double"));
  let value = Ident::from_token(quote_text("value").at(0));
  let _ = builder.param(Param::new(value, ty));
  let _ = builder.return_type(ty.node().tokens());
  let _ = builder.body(quote_text("{ value + value }"));
  let list = DeclList::new();
  match builder.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
      Outcome::Ok(list.to_expansion())
    }
    Result::Err(error) => failed(error.rule()),
  }
}

make!(1);

func main() -> i32 {
  double(21)
}
"#;
        assert_eq!(runs("supermacro-typed-param", source), 42);
    }

    #[test]
    fn a_builder_emits_generic_parameters_and_a_where_clause() {
        let source = r#"
use std::supermacro::{
  Cursor, DeclList, Field, FuncBuilder, GenericParam, Ident, Invocation, Items, Outcome, Param,
  Parse, StructBuilder, TyView, WhereClause, parse_as,
};

@supermacro
func make(input: Invocation) -> Outcome<Items> {
  let parameter = Ident::new("T");
  let ty = match parse_as::<TyView>(Cursor::new(parameter.to_stream())) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return failed("the test type does not parse");
    }
  };
  let pair = StructBuilder::of(Ident::new("Pair"));
  let _ = pair.generic(GenericParam::bounded(parameter, quote_text("Copy")));
  let _ = pair.where_clause(WhereClause::bound(parameter, quote_text("Copy")));
  let _ = pair.field(Field::new(Ident::new("first"), ty));
  let _ = pair.field(Field::new(Ident::new("second"), ty));

  let value = Ident::new("value");
  let identity = FuncBuilder::of(Ident::new("identity"));
  let _ = identity.generic(GenericParam::bounded(parameter, quote_text("Copy")));
  let _ = identity.param(Param::new(value, ty));
  let _ = identity.return_type(ty.node().tokens());
  let _ = identity.where_clause(WhereClause::bound(parameter, quote_text("Copy")));
  let _ = identity.body(quote! { { #value } });

  let list = DeclList::new();
  match pair.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
    }
    Result::Err(error) => {
      return failed(error.rule());
    }
  }
  match identity.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
    }
    Result::Err(error) => {
      return failed(error.rule());
    }
  }
  Outcome::Ok(list.to_expansion())
}

make!(1);

func main() -> i32 {
  let pair = Pair { first: 20, second: 22 };
  let first = identity(pair.first);
  first + pair.second
}
"#;
        assert_eq!(runs("supermacro-generic-builder", source), 42);
    }

    #[test]
    fn every_typed_member_piece_reaches_its_builder() {
        let source = r#"
use std::supermacro::{
  AttributePiece, DeclList, EnumBuilder, Ident, Invocation, ItemPiece, Items, Outcome,
  TraitBuilder, Variant,
};

@supermacro
func make(input: Invocation) -> Outcome<Items> {
  let enumeration = EnumBuilder::of(Ident::new("E"));
  let _ = enumeration.attribute(AttributePiece::of(quote_text("@deprecated(since = \"0.1.0\")")));
  let _ = enumeration.variant(Variant::new(Ident::new("A")));
  let _ = enumeration.variant(Variant::of(quote_text("B(i32)")));

  let contract = TraitBuilder::of(Ident::new("Contract"));
  let _ = contract.item(ItemPiece::of(quote_text("func f();")));

  let list = DeclList::new();
  match enumeration.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
    }
    Result::Err(error) => {
      return failed(error.rule());
    }
  }
  match contract.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
    }
    Result::Err(error) => {
      return failed(error.rule());
    }
  }
  Outcome::Ok(list.to_expansion())
}

make!(1);

func main() -> i32 {
  let value = E::A;
  match value {
    E::A => 42,
    E::B(number) => number,
  }
}
"#;
        assert_eq!(runs("supermacro-typed-members", source), 42);
    }

    #[test]
    fn a_token_stream_piece_still_works() {
        let source = r#"
use std::supermacro::{
  DeclList, FieldBuilder, Ident, Invocation, Items, Outcome, StructBuilder,
};

@supermacro
func make(input: Invocation) -> Outcome<Items> {
  let builder = StructBuilder::of(Ident::new("Made"));
  let _ = builder.field(quote_text("x: i32"));
  let _ = builder.field(FieldBuilder::of(quote_text("y: i32")));
  let list = DeclList::new();
  match builder.build() {
    Result::Ok(decl) => {
      let _ = list.push(decl);
      Outcome::Ok(list.to_expansion())
    }
    Result::Err(error) => failed(error.rule()),
  }
}

make!(1);

func main() -> i32 {
  let value = Made { x: 20, y: 22 };
  value.x + value.y
}
"#;
        assert_eq!(runs("supermacro-token-piece", source), 42);
    }

    #[test]
    fn a_view_builder_anchors_at_the_view_name() {
        let source = r#"
use std::supermacro::{Decl, Expansion, Expr, Outcome, StructView};

@supermacro
func probe(input: Decl) -> Outcome<Expr> {
  let view = StructView::cast(input.node());
  let builder = view.builder();
  let fields = view.node().fields();
  let mut index: usize = 0;
  while index < fields.len() {
    let _ = builder.field(fields.at(index).tokens());
    index += 1;
  }
  match builder.build() {
    Result::Ok(decl) => {
      if span_start(decl.node().name().span()) == span_start(view.node().name().span())
        && span_end(decl.node().name().span()) == span_end(view.node().name().span())
        && decl.node().fields().len() == fields.len() {
        Outcome::Ok(Expansion::of(quote_text("42")))
      } else {
        Outcome::Ok(Expansion::of(quote_text("0")))
      }
    }
    Result::Err(error) => failed(error.rule()),
  }
}

func main() -> i32 {
  probe!(struct Original { x: i32, y: bool }) as i32
}
"#;
        assert_eq!(runs("supermacro-view-builder", source), 42);
    }
}
