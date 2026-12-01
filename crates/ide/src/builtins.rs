//! The compiler's expression builtins, in one table.
//!
//! Completion offers every builtin in expression position and shows its
//! documentation-shaped `signature` as the item detail; signature help renders
//! the same builtin's call-site label. The parts are stored separately so the
//! label's parameter ranges are computed while it is built, never recovered by
//! searching the rendered text, and `signature` is the single view both
//! consumers agree on — a test asserts the rendered form equals it, so the two
//! cannot drift.

use seal_ide_db::{ParameterBrackets, SignatureFacts, SignatureParameterFacts};

/// One builtin expression.
pub(crate) struct Builtin {
    /// The source name.
    pub(crate) name: &'static str,
    /// The generic parameters, brackets included.
    pub(crate) generics: &'static str,
    /// The parameters in declaration order, as `(name, type)`.
    pub(crate) parameters: &'static [(&'static str, &'static str)],
    /// The rendered return type, or `None` when it is unit.
    pub(crate) return_ty: Option<&'static str>,
    /// The signature completion shows as the item's detail.
    pub(crate) signature: &'static str,
}

impl Builtin {
    /// Returns the structured call-site signature of the builtin.
    pub(crate) fn callable(&self) -> SignatureFacts {
        SignatureFacts {
            header: format!("{}{}", self.name, self.generics),
            brackets: ParameterBrackets::Parentheses,
            parameters: self
                .parameters
                .iter()
                .map(|(name, ty)| SignatureParameterFacts {
                    name: Some((*name).to_owned()),
                    ty: (*ty).to_owned(),
                    receiver: false,
                })
                .collect(),
            return_ty: self.return_ty.map(str::to_owned),
        }
    }
}

/// Every builtin offered in expression position.
pub(crate) const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "len",
        generics: "",
        parameters: &[("value", "T")],
        return_ty: Some("usize"),
        signature: "len(value: T) -> usize",
    },
    Builtin {
        name: "drop",
        generics: "",
        parameters: &[("value", "T")],
        return_ty: None,
        signature: "drop(value: T)",
    },
    Builtin {
        name: "assert",
        generics: "",
        parameters: &[("condition", "bool")],
        return_ty: None,
        signature: "assert(condition: bool)",
    },
    Builtin {
        name: "assert_eq",
        generics: "",
        parameters: &[("left", "T"), ("right", "T")],
        return_ty: None,
        signature: "assert_eq(left: T, right: T)",
    },
    Builtin {
        name: "assert_ne",
        generics: "",
        parameters: &[("left", "T"), ("right", "T")],
        return_ty: None,
        signature: "assert_ne(left: T, right: T)",
    },
    Builtin {
        name: "panic",
        generics: "",
        parameters: &[("message", "*raw u8")],
        return_ty: None,
        signature: "panic(message: *raw u8)",
    },
    Builtin {
        name: "exit",
        generics: "",
        parameters: &[("code", "i32")],
        return_ty: None,
        signature: "exit(code: i32)",
    },
    Builtin {
        name: "type_name",
        generics: "<T>",
        parameters: &[],
        return_ty: Some("*raw u8"),
        signature: "type_name<T>() -> *raw u8",
    },
    Builtin {
        name: "type_of",
        generics: "",
        parameters: &[("value", "T")],
        return_ty: Some("TypeId"),
        signature: "type_of(value: T) -> TypeId",
    },
    Builtin {
        name: "size_of",
        generics: "<T>",
        parameters: &[],
        return_ty: Some("usize"),
        signature: "size_of<T>() -> usize",
    },
    Builtin {
        name: "align_of",
        generics: "<T>",
        parameters: &[],
        return_ty: Some("usize"),
        signature: "align_of<T>() -> usize",
    },
    Builtin {
        name: "size_of_val",
        generics: "",
        parameters: &[("value", "T")],
        return_ty: Some("usize"),
        signature: "size_of_val(value: T) -> usize",
    },
    Builtin {
        name: "align_of_val",
        generics: "",
        parameters: &[("value", "T")],
        return_ty: Some("usize"),
        signature: "align_of_val(value: T) -> usize",
    },
    Builtin {
        name: "needs_drop",
        generics: "<T>",
        parameters: &[],
        return_ty: Some("bool"),
        signature: "needs_drop<T>() -> bool",
    },
    Builtin {
        name: "offset_of",
        generics: "<T>",
        parameters: &[("field", "*raw u8")],
        return_ty: Some("usize"),
        signature: "offset_of<T>(field: *raw u8) -> usize",
    },
];

/// Returns the builtin named `name`.
pub(crate) fn find(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|builtin| builtin.name == name)
}

#[cfg(test)]
mod tests {
    use super::BUILTINS;

    #[test]
    fn the_builtin_parameter_list_matches_its_signature() {
        for builtin in BUILTINS {
            let rendered = builtin.callable().declaration();
            assert_eq!(rendered.text, builtin.signature, "{}", builtin.name);
            let labels: Vec<&str> = rendered
                .parameters
                .iter()
                .map(|range| &rendered.text[range.start as usize..range.end as usize])
                .collect();
            let written: Vec<String> = builtin
                .parameters
                .iter()
                .map(|(name, ty)| format!("{name}: {ty}"))
                .collect();
            assert_eq!(labels, written, "{}", builtin.name);
        }
    }
}
