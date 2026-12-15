//! Attribute names and their configuration catalogs.
//!
//! The compiler owns the attribute table, so names, named arguments, and the
//! `cfg` keys come from `seal-attributes` instead of a second list here. The
//! values of a `cfg` string come from the package's own configuration.

use seal_ast::Ast;
use seal_attributes::{
    ArgumentSpec, BUILTIN_ATTRIBUTES, BudgetArgument, Capability, MacroForm, SignatureKind,
    SupermacroArgument,
};
use seal_ide_db::RootDatabase;
use seal_vfs::FileId;

use crate::{CompletionInsert, CompletionKind, CompletionLabelDetail, CompletionOrigin};

use super::CompletionOptions;
use super::context::{AttributeContext, CfgValueKind, CursorContext};
use super::ranking::{Bucket, Candidate, escape_snippet};

/// The keys a `cfg(...)` condition accepts.
const CFG_ATOMS: [&str; 6] = [
    "feature",
    "env",
    "target",
    "debug_assertions",
    "test",
    "bench",
];

/// The keys written after `target.`.
const CFG_TARGET_KEYS: [&str; 4] = ["os", "arch", "env", "pointer_width"];

/// Adds the attribute, condition, and value names legal at the cursor.
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    ast: &Ast,
    offset: u32,
    context: &CursorContext,
    options: CompletionOptions,
    push: &mut impl FnMut(Candidate),
) {
    let CursorContext::Attribute(context) = context else {
        return;
    };
    match context {
        AttributeContext::Name { at } => {
            for spec in BUILTIN_ATTRIBUTES {
                push(
                    Candidate::new(
                        spec.name,
                        CompletionKind::Keyword,
                        Bucket::Module,
                        CompletionOrigin::Intrinsic,
                    )
                    .with_detail("attribute")
                    .with_label_detail(CompletionLabelDetail {
                        detail: None,
                        description: Some("builtin attribute".to_owned()),
                    })
                    .with_scope("attribute"),
                );
            }
            super::supermacros::attribute_names(db, file, push);
            super::supermacros::helper_names(db, file, ast, offset, Some(*at), push);
        }
        AttributeContext::Derive { written } => {
            super::supermacros::derive_names(db, file, written, push);
        }
        AttributeContext::CfgAtom => {
            for atom in CFG_ATOMS {
                push(catalog_candidate(
                    atom,
                    "configuration key",
                    "cfg",
                    CompletionOrigin::Intrinsic,
                ));
            }
        }
        AttributeContext::CfgTargetKey => {
            for key in CFG_TARGET_KEYS {
                push(catalog_candidate(
                    key,
                    "target key",
                    "cfg",
                    CompletionOrigin::Intrinsic,
                ));
            }
        }
        AttributeContext::CfgValue(kind) => {
            for value in cfg_values(db, file, *kind) {
                push(
                    Candidate::new(
                        value.clone(),
                        CompletionKind::Constant,
                        Bucket::Module,
                        CompletionOrigin::Workspace,
                    )
                    .with_detail(value.clone())
                    .with_insert(CompletionInsert::Text(value))
                    .with_scope("cfg-value"),
                );
            }
        }
        AttributeContext::SupermacroArgument => {
            for argument in SupermacroArgument::ALL {
                push(supermacro_argument_candidate(*argument, options));
            }
        }
        AttributeContext::SupermacroCapabilities { written } => {
            for capability in Capability::ALL {
                if written.iter().any(|name| name == capability.name()) {
                    continue;
                }
                push(catalog_candidate(
                    capability.name(),
                    "capability",
                    "supermacro-capability",
                    CompletionOrigin::Intrinsic,
                ));
            }
        }
        AttributeContext::SupermacroBudget => {
            for argument in BudgetArgument::ALL {
                let insert = if options.snippets {
                    CompletionInsert::Snippet(format!("{} = $0", argument.name()))
                } else {
                    CompletionInsert::Text(argument.name().to_owned())
                };
                push(
                    catalog_candidate(
                        argument.name(),
                        "budget key",
                        "supermacro-budget",
                        CompletionOrigin::Intrinsic,
                    )
                    .with_insert(insert),
                );
            }
        }
        AttributeContext::SupermacroForm => {
            for form in MacroForm::ALL {
                push(catalog_candidate(
                    form.name(),
                    "macro form",
                    "supermacro-form",
                    CompletionOrigin::Intrinsic,
                ));
            }
        }
        AttributeContext::SupermacroSignatureKind => {
            for kind in SignatureKind::ALL {
                push(
                    catalog_candidate(
                        kind.name(),
                        kind.shape(),
                        "supermacro-signature-kind",
                        CompletionOrigin::Intrinsic,
                    )
                    .with_detail("signature kind"),
                );
            }
        }
        AttributeContext::SupermacroSignatureMarker => {
            for (marker, detail) in [("*", "zero or more"), ("?", "zero or one")] {
                push(
                    catalog_candidate(
                        marker,
                        detail,
                        "supermacro-signature-marker",
                        CompletionOrigin::Intrinsic,
                    )
                    .with_detail("cardinality marker"),
                );
            }
        }
        AttributeContext::SupermacroHelper => {
            if options.snippets {
                push(
                    Candidate::new(
                        "helper",
                        CompletionKind::Snippet,
                        Bucket::Module,
                        CompletionOrigin::Intrinsic,
                    )
                    .with_insert(CompletionInsert::Snippet("@$0".to_owned()))
                    .with_detail("helper attribute syntax")
                    .with_label_detail(CompletionLabelDetail {
                        detail: None,
                        description: Some("helper attribute (`@name` or `name`)".to_owned()),
                    })
                    .with_scope("supermacro-helper"),
                );
            }
        }
        AttributeContext::DeprecatedArgument => {
            let Some(spec) = seal_attributes::lookup("deprecated") else {
                return;
            };
            let ArgumentSpec::Named(arguments) = spec.arguments else {
                return;
            };
            for argument in arguments {
                let insert = if options.snippets {
                    CompletionInsert::Snippet(format!("{} = \"$0\"", escape_snippet(argument.name)))
                } else {
                    CompletionInsert::Text(argument.name.to_owned())
                };
                push(
                    Candidate::new(
                        argument.name,
                        CompletionKind::Field,
                        Bucket::Import,
                        CompletionOrigin::Intrinsic,
                    )
                    .with_insert(insert)
                    .with_scope("deprecated-argument"),
                );
            }
        }
        AttributeContext::Arguments => {}
    }
}

/// Builds the candidate for one top-level `@supermacro` argument.
fn supermacro_argument_candidate(
    argument: SupermacroArgument,
    options: CompletionOptions,
) -> Candidate {
    let insert = if options.snippets {
        CompletionInsert::Snippet(
            match argument {
                SupermacroArgument::Api => "api = $0",
                SupermacroArgument::Capabilities => "capabilities($0)",
                SupermacroArgument::Budget => "budget($0)",
                SupermacroArgument::Form => "form = $0",
                SupermacroArgument::Signature => "signature($0)",
                SupermacroArgument::Helper => "helper($0)",
            }
            .to_owned(),
        )
    } else {
        CompletionInsert::Text(argument.name().to_owned())
    };
    catalog_candidate(
        argument.name(),
        "supermacro argument",
        "supermacro-argument",
        CompletionOrigin::Intrinsic,
    )
    .with_insert(insert)
}

/// Returns the values of one configuration catalog.
fn cfg_values(db: &RootDatabase, file: FileId, kind: CfgValueKind) -> Vec<String> {
    let Some(project) = db.project() else {
        return Vec::new();
    };
    let Some(package) = db.package_of(file) else {
        return Vec::new();
    };
    let cfg = &project.packages[package].cfg;
    match kind {
        CfgValueKind::Feature => cfg.features.iter().cloned().collect(),
        CfgValueKind::Env => cfg.env.keys().cloned().collect(),
        CfgValueKind::Os => vec![cfg.target_os.clone()],
        CfgValueKind::Arch => vec![cfg.target_arch.clone()],
        CfgValueKind::TargetEnv => vec![cfg.target_env.clone()],
        CfgValueKind::PointerWidth => vec![cfg.pointer_width.to_string()],
    }
}

/// Builds the candidate for one catalog entry.
fn catalog_candidate(
    label: &str,
    detail: &str,
    scope: &str,
    origin: CompletionOrigin,
) -> Candidate {
    Candidate::new(label, CompletionKind::Keyword, Bucket::Module, origin)
        .with_detail(detail)
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(detail.to_owned()),
        })
        .with_scope(scope)
}
