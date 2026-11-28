use lsp_types::{
    Diagnostic as LspDiagnostic, DiagnosticSeverity, DocumentSymbol as LspDocumentSymbol,
    NumberOrString, Position, Range, SymbolKind as LspSymbolKind,
};
use seal_ide::{Diagnostic, DocumentSymbol, Severity, SymbolKind};
use seal_vfs::{LineIndex, PositionEncoding, TextRange};

/// Converts a byte offset into a protocol position.
pub(crate) fn position(index: &LineIndex, offset: u32, encoding: PositionEncoding) -> Position {
    let (line, character) = index.position(offset, encoding);
    Position::new(line, character)
}

/// Converts a byte range into a protocol range.
pub(crate) fn range(index: &LineIndex, range: TextRange, encoding: PositionEncoding) -> Range {
    Range {
        start: position(index, range.start, encoding),
        end: position(index, range.end, encoding),
    }
}

/// Converts a document symbol and its children.
#[allow(deprecated)]
pub(crate) fn document_symbol(
    index: &LineIndex,
    encoding: PositionEncoding,
    symbol: &DocumentSymbol,
) -> LspDocumentSymbol {
    LspDocumentSymbol {
        name: symbol.name.clone(),
        detail: symbol.detail.clone(),
        kind: symbol_kind(symbol.kind),
        tags: None,
        deprecated: None,
        range: range(index, symbol.range, encoding),
        selection_range: range(index, symbol.selection_range, encoding),
        children: if symbol.children.is_empty() {
            None
        } else {
            Some(
                symbol
                    .children
                    .iter()
                    .map(|child| document_symbol(index, encoding, child))
                    .collect(),
            )
        },
    }
}

/// Converts a diagnostic.
pub(crate) fn diagnostic(
    index: &LineIndex,
    encoding: PositionEncoding,
    diagnostic: &Diagnostic,
) -> LspDiagnostic {
    LspDiagnostic {
        range: range(index, diagnostic.range, encoding),
        severity: Some(severity(diagnostic.severity)),
        code: diagnostic.code.clone().map(NumberOrString::String),
        code_description: None,
        source: Some("seal".to_owned()),
        message: diagnostic.message.clone(),
        related_information: None,
        tags: None,
        data: None,
    }
}

/// Maps an editor-neutral symbol kind to its protocol value.
pub(crate) fn symbol_kind(kind: SymbolKind) -> LspSymbolKind {
    match kind {
        SymbolKind::Module => LspSymbolKind::NAMESPACE,
        SymbolKind::Function => LspSymbolKind::FUNCTION,
        SymbolKind::Constant => LspSymbolKind::CONSTANT,
        SymbolKind::Struct => LspSymbolKind::STRUCT,
        SymbolKind::Enum => LspSymbolKind::ENUM,
        SymbolKind::Interface => LspSymbolKind::INTERFACE,
        SymbolKind::TypeAlias => LspSymbolKind::TYPE_PARAMETER,
        SymbolKind::Macro => LspSymbolKind::OBJECT,
        SymbolKind::Other => LspSymbolKind::OBJECT,
    }
}

/// Maps a severity to its protocol value.
pub(crate) fn severity(severity: Severity) -> DiagnosticSeverity {
    match severity {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
        Severity::Information => DiagnosticSeverity::INFORMATION,
        Severity::Hint => DiagnosticSeverity::HINT,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{DiagnosticSeverity, SymbolKind as LspSymbolKind};
    use seal_ide::SymbolKind;
    use seal_vfs::{LineIndex, PositionEncoding, TextRange};

    use super::{document_symbol, symbol_kind};
    use seal_ide::DocumentSymbol;

    fn index(text: &str) -> LineIndex {
        LineIndex::new(Arc::from(text)).expect("index")
    }

    #[test]
    fn byte_offsets_become_utf16_positions() {
        let index = index("a\u{1f600}b\nnext");
        let symbol = DocumentSymbol {
            name: "s".to_owned(),
            detail: None,
            kind: SymbolKind::Struct,
            range: TextRange::new(0, 6),
            selection_range: TextRange::new(5, 6),
            children: Vec::new(),
        };
        let converted = document_symbol(&index, PositionEncoding::Utf16, &symbol);
        assert_eq!(converted.range.start, lsp_types::Position::new(0, 0));
        assert_eq!(converted.range.end, lsp_types::Position::new(0, 4));
        assert_eq!(
            converted.selection_range.start,
            lsp_types::Position::new(0, 3)
        );
    }

    #[test]
    fn symbol_kinds_have_protocol_values() {
        assert_eq!(symbol_kind(SymbolKind::Function), LspSymbolKind::FUNCTION);
        assert_eq!(symbol_kind(SymbolKind::Enum), LspSymbolKind::ENUM);
        assert_eq!(symbol_kind(SymbolKind::Other), LspSymbolKind::OBJECT);
    }

    #[test]
    fn severity_maps_to_the_protocol_scale() {
        assert_eq!(
            super::severity(seal_ide::Severity::Error),
            DiagnosticSeverity::ERROR
        );
    }
}
