use std::supermacro::{
    Diagnostic, Expansion, FuncBuilder, Ident, ImplBuilder, Invocation, Items, Outcome,
    StructBuilder, Visibility, items,
};

@supermacro
func record(input: Invocation) -> Outcome<Items> {
    let tokens = input.tokens();
    if tokens.len() != 7 {
        return Outcome::Failed(Diagnostic::error(
            0,
            "record! expects `Struct, function, constructor, accessor`",
        ));
    }

    let record_name = Ident::from_token(tokens.at(0));
    let make_name = Ident::from_token(tokens.at(2));
    let new_name = Ident::from_token(tokens.at(4));
    let get_name = Ident::from_token(tokens.at(6));
    let record_stream = quote! { #record_name };

    let struct_builder = StructBuilder::new(record_name.to_token());
    let _ = struct_builder.visibility(Visibility::Public);
    let _ = struct_builder.field(quote_text("value: i32"));
    let struct_decl = match struct_builder.build() {
        Result::Ok(decl) => decl,
        Result::Err(error) => {
            return Outcome::Failed(Diagnostic::error(0, error.rule()));
        }
    };

    let new_builder = FuncBuilder::new(new_name.to_token());
    let _ = new_builder.visibility(Visibility::Public);
    let _ = new_builder.param(quote_text("value: i32"));
    let _ = new_builder.return_type(record_stream);
    let _ = new_builder.body(quote! { { #record_name { value: value } } });
    let new_decl = match new_builder.build() {
        Result::Ok(decl) => decl,
        Result::Err(error) => {
            return Outcome::Failed(Diagnostic::error(0, error.rule()));
        }
    };

    let get_builder = FuncBuilder::new(get_name.to_token());
    let _ = get_builder.visibility(Visibility::Public);
    let _ = get_builder.param(quote! { self: *#record_name });
    let _ = get_builder.return_type(quote_text("i32"));
    let _ = get_builder.body(quote_text("{ (*self).value }"));
    let get_decl = match get_builder.build() {
        Result::Ok(decl) => decl,
        Result::Err(error) => {
            return Outcome::Failed(Diagnostic::error(0, error.rule()));
        }
    };

    let impl_builder = ImplBuilder::new(record_stream);
    let _ = impl_builder.self_type(record_stream);
    let _ = impl_builder.item(new_decl.to_tokens());
    let _ = impl_builder.item(get_decl.to_tokens());
    let impl_decl = match impl_builder.build() {
        Result::Ok(decl) => decl,
        Result::Err(error) => {
            return Outcome::Failed(Diagnostic::error(0, error.rule()));
        }
    };

    let make_builder = FuncBuilder::new(make_name.to_token());
    let _ = make_builder.visibility(Visibility::Public);
    let _ = make_builder.param(quote_text("value: i32"));
    let _ = make_builder.return_type(record_stream);
    let _ = make_builder.body(quote! { { #record_name::#new_name(value) } });
    let make_decl = match make_builder.build() {
        Result::Ok(decl) => decl,
        Result::Err(error) => {
            return Outcome::Failed(Diagnostic::error(0, error.rule()));
        }
    };

    let declarations = items();
    let _ = declarations.push(struct_decl);
    let _ = declarations.push(impl_decl);
    let _ = declarations.push(make_decl);
    Outcome::Ok(Expansion::of(declarations.to_tokens()))
}

record!(Record, make_record, new, get);

func main() -> i32 {
    let value = make_record(7);
    value.get()
}
