//! `explain` coverage for the monomorphization codes.
//!
//! Every user-visible code must have long-form text that names the construct
//! and the action a user can take.

use std::process::Command;

#[test]
fn global_data_codes_explain_the_action() {
    let codes = [
        "E1012", "E1013", "E1014", "E2068", "E3056", "E3057", "E3058", "E3059", "E3060", "E3062",
        "E3063", "E3070", "E3071", "E3072", "E3073", "E3074", "E3075", "E4001", "E4002", "E4003",
        "E4004", "E4005", "E4006", "E4007", "E4008", "E4009", "E4010", "E4011", "E4012", "E4013",
        "E4014", "E4015", "E4016", "E4017", "E4018", "E4019", "E4020", "E4021", "E4022", "E4023",
        "E4024", "E4025", "E4026", "E4027", "E4030", "E4031", "E4032", "E5011", "E5012", "E5013",
        "E6004", "E7007",
    ];
    for code in codes {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("{code}: ")),
            "{code} did not explain itself: {text}"
        );
        assert!(text.len() > 100, "{code} explanation is too short: {text}");
    }
}

#[test]
fn default_type_parameter_codes_explain_the_action() {
    for (code, fragment) in [
        ("E3119", "default generic parameter"),
        ("E3120", "default type argument"),
        ("E3121", "public surface"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn const_generic_codes_explain_the_action() {
    for (code, fragment) in [
        ("E3154", "unsupported const parameter type"),
        ("E3155", "const argument type mismatch"),
        ("E3156", "missing or unresolved const argument"),
        ("E3157", "generic argument kind mismatch"),
        ("E3158", "array length out of range"),
        ("E3159", "type-level const needs a concrete value"),
        ("E3160", "const expression is not allowed here"),
        ("E1009", "braced constant expression"),
        ("E3119", "const default"),
        ("E3123", "const NAME<T>: Type;"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("{code}: ")),
            "{code} did not explain itself: {text}"
        );
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn const_method_codes_explain_the_action() {
    let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("explain")
        .arg("E1016")
        .output()
        .expect("the compiler runs");
    assert!(
        output.status.success(),
        "E1016 failed to explain: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        text.contains("Remove `const`") && text.contains("inherent `const func`"),
        "E1016 explanation is missing the action: {text}"
    );
}

#[test]
fn raw_view_codes_explain_the_action() {
    for (code, fragment) in [
        ("E3109", "without attaching an owner loan"),
        ("E4036", "runtime unsafe contract"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn entry_codes_explain_the_action() {
    for (code, fragment) in [
        ("E6001", "`into_exit_code(self: Self) -> i32`"),
        ("E2066", "`EntryReturn`"),
        ("E7003", "there is no caller to supply its type"),
        (
            "E8107",
            "free function with no generic parameters, no parameters, and a unit return type",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn monomorphization_codes_explain_the_action() {
    for (code, fragment) in [
        ("E1002", "The grammar required a specific token"),
        ("E2051", "A generic parameter name must be unique"),
        ("E2065", "needs a finite vtable"),
        ("E2098", "one final sizedness state"),
        ("E2099", "compiler-owned structural bound"),
        ("E3010", "`dyn Trait`"),
        ("E3027", "On a trait object"),
        ("E3029", "shared trait object"),
        ("E3038", "A generic parameter has no value"),
        ("E3041", "A type parameter is opaque inside a generic body"),
        ("E3046", "needs exactly one"),
        ("E3047", "reference kind is preserved"),
        ("E3048", "primitive numeric types only"),
        ("E3049", "no numeric-bound trait"),
        ("E3108", "thin for `i32`"),
        ("E7001", "instance chain that reached it"),
        ("E7002", "selects the implementation"),
        ("E7003", "there is no caller to supply its type"),
        ("E7004", "Reduce the number of distinct instantiations"),
        ("E7005", "missing entry"),
        ("E7006", "vtable collection limit"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn associated_type_codes_explain_the_action() {
    for (code, fragment) in [
        ("E3123", "exactly two forms"),
        ("E3124", "exactly one definition per implementation"),
        (
            "E3125",
            "must name an associated type declared by the trait",
        ),
        ("E3126", "part of the trait's contract"),
        ("E3127", "legal only in a trait path"),
        ("E3128", "checked against those bounds"),
        ("E3129", "always works and states which trait is meant"),
        ("E3130", "write it on the object"),
        ("E3131", "a promise about the implementation"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("{code}: ")),
            "{code} did not explain itself: {text}"
        );
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn deref_codes_explain_the_action() {
    for (code, fragment) in [
        ("E3132", "Make the target strictly smaller"),
        ("E3133", "Implement `DerefMut`"),
        ("E3134", "Box::into_inner"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("{code}: ")),
            "{code} did not explain itself: {text}"
        );
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn owning_unsizing_codes_explain_the_action() {
    for (code, fragment) in [
        ("E3135", "same\nstruct"),
        ("E3136", "repeats on that path"),
        ("E3137", "Construct the wrapper at run time"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let fragment = fragment.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(&fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn variant_import_codes_explain_the_action() {
    for (code, fragment) in [
        ("E2076", "retired"),
        ("E2104", "module or enum"),
        ("E2105", "only where the name is used"),
        ("E2106", "first-class function values"),
        ("E2107", "publishes exactly the names it writes"),
        ("E2108", "segment before the variant must name an enum"),
        ("E2109", "type arguments belong to"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("{code}: ")),
            "{code} did not explain itself: {text}"
        );
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}

#[test]
fn union_codes_explain_the_action() {
    for (code, fragment) in [
        ("E1015", "`extern union`"),
        ("E2110", "Declare at least one named field"),
        ("E2111", "Name exactly one field in the literal"),
        ("E2112", "Use a dropless field type"),
        ("E2114", "Move or copy the whole union instead"),
        ("E2115", "with exactly one named field"),
        ("E2116", "never run"),
        ("E3110", "unsafe { ... }"),
        (
            "E4037",
            "Construct the constant with the field you read active",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("explain")
            .arg(code)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{code} failed to explain: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("{code}: ")),
            "{code} did not explain itself: {text}"
        );
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(fragment),
            "{code} explanation is missing {fragment:?}: {text}"
        );
    }
}
