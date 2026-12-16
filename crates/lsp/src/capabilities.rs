use lsp_types::{
    ClientCapabilities, CodeActionKind, CodeActionOptions, CodeActionProviderCapability,
    CodeLensOptions, CompletionOptions as LspCompletionOptions, DeclarationCapability,
    DiagnosticOptions, DiagnosticServerCapabilities, FoldingRangeProviderCapability,
    HoverProviderCapability, InlayHintOptions, InlayHintServerCapabilities, OneOf,
    PositionEncodingKind, SaveOptions, SelectionRangeProviderCapability, SemanticTokensFullOptions,
    SemanticTokensOptions, SemanticTokensServerCapabilities, ServerCapabilities,
    SignatureHelpOptions, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextDocumentSyncSaveOptions, TypeDefinitionProviderCapability,
    WorkDoneProgressOptions, WorkspaceFoldersServerCapabilities, WorkspaceServerCapabilities,
};
use seal_vfs::PositionEncoding;
use serde_json::value::RawValue;

/// Chooses the position encoding for the session.
///
/// UTF-8 is preferred because it makes a position a byte offset and removes a
/// conversion from the hot path. The protocol default is UTF-16, which every
/// client supports.
pub(crate) fn negotiate(client: &ClientCapabilities) -> PositionEncoding {
    let offered = client
        .general
        .as_ref()
        .and_then(|general| general.position_encodings.as_ref());
    match offered {
        Some(encodings) if encodings.iter().any(|kind| kind.as_str() == "utf-8") => {
            PositionEncoding::Utf8
        }
        Some(encodings) if encodings.iter().any(|kind| kind.as_str() == "utf-32") => {
            PositionEncoding::Utf32
        }
        _ => PositionEncoding::Utf16,
    }
}

/// Reads `workspace.diagnostics.refreshSupport` from the raw initialize params.
///
/// The protocol spells the section `diagnostics`, while the typed
/// `WorkspaceClientCapabilities` in `lsp-types` 0.97 names the field
/// `diagnostic` and would drop the flag a real client sends. Reading the raw
/// object accepts both spellings.
pub(crate) fn workspace_refresh_support(params: Option<&RawValue>) -> bool {
    let Some(params) = params else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(params.get()) else {
        return false;
    };
    ["diagnostics", "diagnostic"].iter().any(|section| {
        value
            .pointer(&format!("/capabilities/workspace/{section}/refreshSupport"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    })
}

/// Reads whether hover may render command links.
///
/// The protocol has no capability for Markdown command links. A client opts in
/// by supporting `window/showDocument`, which is what the link ultimately does,
/// or by setting `seal.hoverActions` in its initialization options, as the
/// bundled VS Code client does.
pub(crate) fn hover_command_links(params: Option<&RawValue>) -> bool {
    let Some(params) = params else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(params.get()) else {
        return false;
    };
    value
        .pointer("/capabilities/window/showDocument/support")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
        || value
            .pointer("/initializationOptions/seal/hoverActions")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

/// Reads the inlay-hint client support flags from the raw initialize params.
///
/// The typed capabilities in `lsp-types` 0.97 do not expose the refresh flag
/// for this namespace, so the raw object is the source of truth for both
/// `textDocument.inlayHint` and `workspace.inlayHint.refreshSupport`.
pub(crate) fn inlay_hint_support(params: Option<&RawValue>) -> (bool, bool) {
    let Some(params) = params else {
        return (false, false);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(params.get()) else {
        return (false, false);
    };
    let hints = value
        .pointer("/capabilities/textDocument/inlayHint")
        .is_some_and(|hint| !hint.is_null());
    let refresh = value
        .pointer("/capabilities/workspace/inlayHint/refreshSupport")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    (hints, refresh)
}

/// Returns the protocol value for an encoding.
pub(crate) fn position_encoding(encoding: PositionEncoding) -> PositionEncodingKind {
    match encoding {
        PositionEncoding::Utf8 => PositionEncodingKind::UTF8,
        PositionEncoding::Utf16 => PositionEncodingKind::UTF16,
        PositionEncoding::Utf32 => PositionEncodingKind::UTF32,
    }
}

/// Builds the capabilities this milestone implements.
///
/// A capability is advertised only when its feature exists: the server does not
/// list hover, completion, or pull diagnostics until those handlers answer real
/// results.
pub(crate) fn server_capabilities(
    encoding: PositionEncoding,
    inlay_hints: bool,
) -> ServerCapabilities {
    ServerCapabilities {
        position_encoding: Some(position_encoding(encoding)),
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::INCREMENTAL),
                save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                    include_text: Some(true),
                })),
                ..TextDocumentSyncOptions::default()
            },
        )),
        document_symbol_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(LspCompletionOptions {
            resolve_provider: Some(true),
            trigger_characters: Some(vec![".".to_owned(), ":".to_owned(), "@".to_owned()]),
            all_commit_characters: None,
            work_done_progress_options: WorkDoneProgressOptions::default(),
            completion_item: None,
        }),
        inlay_hint_provider: inlay_hints.then_some(OneOf::Right(
            InlayHintServerCapabilities::Options(InlayHintOptions {
                work_done_progress_options: WorkDoneProgressOptions::default(),
                resolve_provider: Some(false),
            }),
        )),
        signature_help_provider: Some(SignatureHelpOptions {
            // `(` is a retrigger too: an editor that closes the bracket for
            // the user inserts the pair on the same keystroke, and a client
            // that does not re-ask on `(` never shows the tooltip.
            trigger_characters: Some(vec!["(".to_owned(), ",".to_owned()]),
            retrigger_characters: Some(vec!["(".to_owned(), ",".to_owned()]),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        definition_provider: Some(OneOf::Left(true)),
        declaration_provider: Some(DeclarationCapability::Simple(true)),
        type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
        code_lens_provider: Some(CodeLensOptions {
            resolve_provider: Some(false),
        }),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
            work_done_progress_options: WorkDoneProgressOptions::default(),
            resolve_provider: Some(false),
        })),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                work_done_progress_options: WorkDoneProgressOptions::default(),
                legend: crate::semantic::legend(),
                range: None,
                full: Some(SemanticTokensFullOptions::Delta { delta: Some(true) }),
            },
        )),
        diagnostic_provider: Some(DiagnosticServerCapabilities::Options(DiagnosticOptions {
            identifier: None,
            inter_file_dependencies: true,
            workspace_diagnostics: false,
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        workspace: Some(WorkspaceServerCapabilities {
            workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                supported: Some(true),
                change_notifications: Some(OneOf::Left(true)),
            }),
            file_operations: None,
        }),
        ..ServerCapabilities::default()
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::{
        ClientCapabilities, DiagnosticServerCapabilities, FoldingRangeProviderCapability,
        GeneralClientCapabilities, InlayHintServerCapabilities, PositionEncodingKind,
        SelectionRangeProviderCapability, SemanticTokensFullOptions,
        SemanticTokensServerCapabilities,
    };
    use seal_vfs::PositionEncoding;

    use super::{
        hover_command_links, inlay_hint_support, negotiate, position_encoding, server_capabilities,
        workspace_refresh_support,
    };

    fn client(encodings: Vec<PositionEncodingKind>) -> ClientCapabilities {
        ClientCapabilities {
            general: Some(GeneralClientCapabilities {
                position_encodings: Some(encodings),
                ..GeneralClientCapabilities::default()
            }),
            ..ClientCapabilities::default()
        }
    }

    #[test]
    fn prefers_utf8_when_the_client_offers_it() {
        let capabilities = client(vec![
            PositionEncodingKind::UTF16,
            PositionEncodingKind::UTF8,
        ]);
        assert_eq!(negotiate(&capabilities), PositionEncoding::Utf8);
    }

    #[test]
    fn defaults_to_utf16() {
        assert_eq!(
            negotiate(&ClientCapabilities::default()),
            PositionEncoding::Utf16
        );
        assert_eq!(
            negotiate(&client(vec![PositionEncodingKind::UTF16])),
            PositionEncoding::Utf16
        );
    }

    #[test]
    fn hover_command_links_need_an_explicit_client_signal() {
        let params = |body: &str| {
            serde_json::value::RawValue::from_string(body.to_owned()).expect("valid raw params")
        };
        assert!(!hover_command_links(None));
        assert!(!hover_command_links(Some(&params(
            r#"{"capabilities":{}}"#
        ))));
        assert!(hover_command_links(Some(&params(
            r#"{"capabilities":{"window":{"showDocument":{"support":true}}}}"#
        ))));
        assert!(hover_command_links(Some(&params(
            r#"{"initializationOptions":{"seal":{"hoverActions":true}}}"#
        ))));
    }

    #[test]
    fn inlay_hint_support_reads_both_capabilities() {
        let params = |body: &str| {
            serde_json::value::RawValue::from_string(body.to_owned()).expect("valid raw params")
        };
        assert_eq!(inlay_hint_support(None), (false, false));
        assert_eq!(
            inlay_hint_support(Some(&params(r#"{"capabilities":{}}"#))),
            (false, false)
        );
        assert_eq!(
            inlay_hint_support(Some(&params(
                r#"{"capabilities":{"textDocument":{"inlayHint":{}}}}"#
            ))),
            (true, false)
        );
        assert_eq!(
            inlay_hint_support(Some(&params(
                r#"{"capabilities":{"textDocument":{"inlayHint":{}},"workspace":{"inlayHint":{"refreshSupport":true}}}}"#
            ))),
            (true, true)
        );
    }

    #[test]
    fn signature_help_is_advertised_with_trigger_and_retrigger_characters() {
        let capabilities = server_capabilities(PositionEncoding::Utf8, false);
        let options = capabilities
            .signature_help_provider
            .expect("signature help is advertised");
        assert_eq!(
            options.trigger_characters,
            Some(vec!["(".to_owned(), ",".to_owned()])
        );
        assert_eq!(
            options.retrigger_characters,
            Some(vec!["(".to_owned(), ",".to_owned()])
        );
    }

    #[test]
    fn refresh_support_accepts_both_section_spellings() {
        let params = |body: String| {
            serde_json::value::RawValue::from_string(body).expect("valid raw params")
        };
        assert!(workspace_refresh_support(Some(&params(
            r#"{"capabilities":{"workspace":{"diagnostics":{"refreshSupport":true}}}}"#.to_owned()
        ))));
        assert!(workspace_refresh_support(Some(&params(
            r#"{"capabilities":{"workspace":{"diagnostic":{"refreshSupport":true}}}}"#.to_owned()
        ))));
        assert!(!workspace_refresh_support(Some(&params(
            r#"{"capabilities":{"workspace":{"diagnostics":{"refreshSupport":false}}}}"#.to_owned()
        ))));
        assert!(!workspace_refresh_support(Some(&params(
            r#"{"capabilities":{}}"#.to_owned()
        ))));
        assert!(!workspace_refresh_support(None));
    }

    #[test]
    fn the_result_reports_the_negotiated_encoding_and_incremental_sync() {
        let capabilities = server_capabilities(PositionEncoding::Utf8, false);
        assert_eq!(
            capabilities.position_encoding,
            Some(position_encoding(PositionEncoding::Utf8))
        );
        assert!(capabilities.document_symbol_provider.is_some());
        assert!(capabilities.text_document_sync.is_some());
        assert!(capabilities.code_action_provider.is_some());
        assert_eq!(
            capabilities.code_lens_provider,
            Some(lsp_types::CodeLensOptions {
                resolve_provider: Some(false),
            }),
            "the expansion lens is advertised and needs no resolve step"
        );
        let completion = capabilities
            .completion_provider
            .as_ref()
            .expect("completion is advertised");
        assert_eq!(completion.resolve_provider, Some(true));
        let Some(SemanticTokensServerCapabilities::SemanticTokensOptions(tokens)) =
            capabilities.semantic_tokens_provider
        else {
            panic!("semantic tokens are advertised");
        };
        assert_eq!(tokens.legend.token_types.len(), 18);
        assert_eq!(
            tokens.legend.token_types[17],
            lsp_types::SemanticTokenType::new("constParameter")
        );
        assert_eq!(
            tokens.legend.token_types[0],
            lsp_types::SemanticTokenType::new("namespace")
        );
        assert_eq!(
            tokens.legend.token_modifiers[0],
            lsp_types::SemanticTokenModifier::new("declaration")
        );
        assert_eq!(tokens.range, None);
        assert!(matches!(
            tokens.full,
            Some(SemanticTokensFullOptions::Delta { delta: Some(true) })
        ));
        assert!(matches!(
            capabilities.folding_range_provider,
            Some(FoldingRangeProviderCapability::Simple(true))
        ));
        assert!(matches!(
            capabilities.selection_range_provider,
            Some(SelectionRangeProviderCapability::Simple(true))
        ));
        assert!(capabilities.inlay_hint_provider.is_none());
        let with_hints = server_capabilities(PositionEncoding::Utf8, true);
        let Some(lsp_types::OneOf::Right(InlayHintServerCapabilities::Options(options))) =
            with_hints.inlay_hint_provider
        else {
            panic!("inlay hints are advertised when the client supports them");
        };
        assert_eq!(options.resolve_provider, Some(false));
        let Some(DiagnosticServerCapabilities::Options(options)) = capabilities.diagnostic_provider
        else {
            panic!("pull diagnostics are advertised");
        };
        assert!(options.inter_file_dependencies);
        assert!(!options.workspace_diagnostics);
    }
}
