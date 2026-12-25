//! Hover for locals, literals, and expressions.
//!
//! Body facts come from the semantic snapshot, so this module never lowers a
//! package or holds a compiler value. Subject selection follows the canonical
//! rule: an identifier, literal, or declaration wins over the expression that
//! contains it; an operator or whitespace selects the smallest expression.

use seal_ide_db::{ExpressionCategory, ExpressionFacts, LocalFacts, LocalKind, RootDatabase};
use seal_vfs::{FileId, TextRange};

use super::{Hover, HoverCode, HoverFact, HoverKind, HoverSubject, LayoutFact, Mutability};

/// Builds hover for the local declaration or use covering `offset`.
pub(crate) fn local_hover(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    offset: u32,
) -> Option<Hover> {
    let snapshot = db.semantic_snapshot(file)?;
    let (local, range) = snapshot.file.local_at(offset)?;
    Some(local_model(text, local, range))
}

/// Builds hover for a literal covering `offset`.
pub(crate) fn literal_hover(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    offset: u32,
) -> Option<Hover> {
    let snapshot = db.semantic_snapshot(file)?;
    let expression = snapshot.file.expression_at(offset)?;
    if expression.category != ExpressionCategory::Literal {
        return None;
    }
    Some(expression_model(text, expression))
}

/// Builds hover for the smallest expression covering `offset`.
pub(crate) fn expression_hover(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    offset: u32,
) -> Option<Hover> {
    let snapshot = db.semantic_snapshot(file)?;
    let expression = snapshot.file.expression_at(offset)?;
    Some(expression_model(text, expression))
}

fn local_model(text: &str, local: &LocalFacts, range: TextRange) -> Hover {
    let kind = match local.kind {
        LocalKind::Parameter => HoverKind::Parameter,
        LocalKind::Binding => HoverKind::Local,
        LocalKind::Capture => HoverKind::Capture,
        LocalKind::Const => HoverKind::Const,
        LocalKind::ConstParameter => HoverKind::ConstParameter,
        LocalKind::Static => HoverKind::Static,
    };
    let mut facts = vec![HoverFact::Kind(kind)];
    if let Some(ty) = &local.ty {
        facts.push(HoverFact::Type(ty.clone()));
    }
    if let Some(initializer) = local
        .initializer
        .and_then(|range| source(text, range))
        .map(str::trim)
        .filter(|initializer| !initializer.is_empty())
    {
        facts.push(HoverFact::Initializer(initializer.to_owned()));
    }
    if let Some(layout) = local.layout {
        facts.push(HoverFact::Layout(LayoutFact {
            size: layout.size,
            align: layout.align,
        }));
    }
    if matches!(
        local.kind,
        LocalKind::Binding | LocalKind::Parameter | LocalKind::Static | LocalKind::ConstParameter
    ) {
        facts.push(HoverFact::Mutability(if local.mutable {
            Mutability::Mutable
        } else {
            Mutability::Immutable
        }));
    }
    if let Some(mode) = local.binding_mode {
        facts.push(HoverFact::BindingMode(mode));
    }
    if !local.scope.is_empty() {
        facts.push(HoverFact::Scope(local.scope.clone()));
    }
    let headline = match local.capture_storage {
        Some(storage) => format!("{} (captured {})", local.name, storage.label()),
        None => local.name.clone(),
    };
    let signature = (local.kind == LocalKind::ConstParameter).then(|| HoverCode {
        language: "seal",
        text: format!(
            "const {}: {}",
            local.name,
            local.ty.as_deref().unwrap_or("_")
        ),
    });
    Hover {
        range,
        subject: HoverSubject::Local,
        kind,
        headline,
        signature,
        docs: None,
        facts,
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    }
}

fn expression_model(text: &str, expression: &ExpressionFacts) -> Hover {
    let literal = expression.category == ExpressionCategory::Literal;
    let (kind, subject) = if literal {
        (HoverKind::Literal, HoverSubject::Literal)
    } else {
        (HoverKind::Expression, HoverSubject::Expression)
    };
    let headline = if literal {
        source(text, expression.range)
            .map(str::trim)
            .filter(|spelling| !spelling.is_empty())
            .map(str::to_owned)
            .or_else(|| expression.literal.clone())
            .unwrap_or_else(|| "literal".to_owned())
    } else if expression.category == ExpressionCategory::Cast {
        match (&expression.cast_from, &expression.ty) {
            (Some(from), Some(to)) => format!("cast from {from} to {to}"),
            (Some(from), None) => format!("cast from {from}"),
            _ => expression.category.label().to_owned(),
        }
    } else {
        match &expression.operation {
            Some(operation) => format!("{} {operation}", expression.category.label()),
            None => expression.category.label().to_owned(),
        }
    };
    let mut facts = vec![HoverFact::Kind(kind)];
    if let Some(ty) = &expression.ty {
        facts.push(HoverFact::Type(ty.clone()));
    }
    if let Some(value) = &expression.literal {
        facts.push(HoverFact::Value(value.clone()));
    }
    if let Some(layout) = expression.layout {
        facts.push(HoverFact::Layout(LayoutFact {
            size: layout.size,
            align: layout.align,
        }));
    }
    Hover {
        range: expression.range,
        subject,
        kind,
        headline,
        signature: None,
        docs: None,
        facts,
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    }
}

fn source(text: &str, range: TextRange) -> Option<&str> {
    text.get(range.start as usize..range.end as usize)
}
