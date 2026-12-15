use std::collections::BTreeMap;
use std::str::FromStr;

use lsp_types::{
    CodeAction, CodeActionKind, Diagnostic as LspDiagnostic, DiagnosticRelatedInformation,
    DiagnosticSeverity, DiagnosticTag as LspDiagnosticTag, DocumentChanges,
    DocumentSymbol as LspDocumentSymbol, Location, MarkupKind, NumberOrString, OneOf,
    OptionalVersionedTextDocumentIdentifier, Position, Range, SymbolKind as LspSymbolKind,
    TextDocumentEdit, TextEdit, Uri, WorkspaceEdit,
};
use seal_ide::{
    Applicability, Diagnostic, DiagnosticTag, DocumentSymbol, FoldingKind, FoldingRange, Hover,
    HoverDeprecation, HoverFact, HoverSection, SemanticToken, Severity, SymbolKind,
};
use seal_vfs::{FileId, LineIndex, PositionEncoding, TextRange, Vfs};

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

/// Converts semantic tokens into the protocol's relative encoding.
///
/// A token that crosses a line is split at every line boundary with the same
/// type and modifiers, because the protocol cannot express a multi-line token.
/// Lengths are measured in the negotiated encoding, so a client using UTF-16
/// receives code-unit columns even when the text contains astral characters.
pub(crate) fn semantic_tokens(
    index: &LineIndex,
    encoding: PositionEncoding,
    tokens: &[SemanticToken],
) -> Vec<lsp_types::SemanticToken> {
    let mut data = Vec::with_capacity(tokens.len());
    let mut previous_line = 0u32;
    let mut previous_start = 0u32;
    for token in tokens {
        for (line, start, length) in line_segments(index, encoding, token.range) {
            if length == 0 {
                continue;
            }
            let delta_line = line.saturating_sub(previous_line);
            let delta_start = if delta_line == 0 {
                start.saturating_sub(previous_start)
            } else {
                start
            };
            data.push(lsp_types::SemanticToken {
                delta_line,
                delta_start,
                length,
                token_type: crate::semantic::token_type(token.kind),
                token_modifiers_bitset: token.modifiers.bits(),
            });
            previous_line = line;
            previous_start = start;
        }
    }
    data
}

/// Converts semantic tokens into the flat `Vec<u32>` the protocol sends.
///
/// The delta cache stores this form, because an edit is an index into the
/// array the client already holds.
pub(crate) fn semantic_token_data(
    index: &LineIndex,
    encoding: PositionEncoding,
    tokens: &[SemanticToken],
) -> Vec<u32> {
    let tokens = semantic_tokens(index, encoding, tokens);
    let mut data = Vec::with_capacity(tokens.len() * 5);
    for token in tokens {
        data.push(token.delta_line);
        data.push(token.delta_start);
        data.push(token.length);
        data.push(token.token_type);
        data.push(token.token_modifiers_bitset);
    }
    data
}

/// Converts one line-based folding range.
pub(crate) fn folding_range(
    index: &LineIndex,
    encoding: PositionEncoding,
    folding: &FoldingRange,
) -> lsp_types::FoldingRange {
    let start_line = index.position(folding.range.start, encoding).0;
    let end_line = index
        .position(folding.range.end.saturating_sub(1), encoding)
        .0;
    lsp_types::FoldingRange {
        start_line,
        start_character: None,
        end_line,
        end_character: None,
        kind: Some(match folding.kind {
            FoldingKind::Comment => lsp_types::FoldingRangeKind::Comment,
            FoldingKind::Imports => lsp_types::FoldingRangeKind::Imports,
            FoldingKind::Region => lsp_types::FoldingRangeKind::Region,
        }),
        collapsed_text: None,
    }
}

/// Builds the protocol parent chain from an innermost-first list.
pub(crate) fn selection_range(
    index: &LineIndex,
    encoding: PositionEncoding,
    chain: &[TextRange],
) -> Option<lsp_types::SelectionRange> {
    let mut parent = None;
    for span in chain.iter().rev() {
        parent = Some(Box::new(lsp_types::SelectionRange {
            range: range(index, *span, encoding),
            parent,
        }));
    }
    parent.map(|selection| *selection)
}

/// Rebuilds protocol tokens from the flat encoding.
pub(crate) fn protocol_tokens(data: &[u32]) -> Vec<lsp_types::SemanticToken> {
    debug_assert_eq!(data.len() % 5, 0, "a token is five fields");
    data.chunks_exact(5)
        .map(|fields| lsp_types::SemanticToken {
            delta_line: fields[0],
            delta_start: fields[1],
            length: fields[2],
            token_type: fields[3],
            token_modifiers_bitset: fields[4],
        })
        .collect()
}

/// Splits a byte range into one `(line, start, length)` per line.
fn line_segments(
    index: &LineIndex,
    encoding: PositionEncoding,
    range: TextRange,
) -> Vec<(u32, u32, u32)> {
    let (start_line, start_column) = index.position(range.start, encoding);
    let (end_line, end_column) = index.position(range.end, encoding);
    if start_line == end_line {
        return vec![(
            start_line,
            start_column,
            end_column.saturating_sub(start_column),
        )];
    }
    let mut segments = Vec::new();
    let first_width = index.position(index.line_end(start_line), encoding).1;
    if first_width > start_column {
        segments.push((start_line, start_column, first_width - start_column));
    }
    for line in start_line.saturating_add(1)..end_line {
        let width = index.position(index.line_end(line), encoding).1;
        if width > 0 {
            segments.push((line, 0, width));
        }
    }
    if end_column > 0 {
        segments.push((end_line, 0, end_column));
    }
    segments
}

/// Converts a diagnostic and every location it carries.
///
/// The protocol carries one message per diagnostic, so the primary label is
/// folded in on its own line before the notes and the helps. An editor then
/// shows the detail that the command line prints under the headline.
///
/// Returns `None` when the primary file has no line index, because no protocol
/// range can be produced without the current text.
pub(crate) fn diagnostic(
    vfs: &Vfs,
    file: FileId,
    encoding: PositionEncoding,
    diagnostic: &Diagnostic,
) -> Option<LspDiagnostic> {
    let index = vfs.line_index(file)?;
    let mut message = diagnostic.message.clone();
    let label = diagnostic.label.trim();
    if !label.is_empty() {
        message.push('\n');
        message.push_str(label);
    }
    for note in &diagnostic.notes {
        message.push_str("\n\n");
        message.push_str(note);
    }
    for help in &diagnostic.helps {
        message.push_str("\n\n");
        message.push_str(help);
    }
    let mut related_information = Vec::new();
    for related in &diagnostic.related {
        if let Some(information) = related_information_of(vfs, encoding, related) {
            related_information.push(information);
        }
    }
    if let Some(expansion) = &diagnostic.expansion
        && let Some(information) = related_information_of(vfs, encoding, &expansion.call_site)
    {
        related_information.push(information);
    }
    let tags: Vec<LspDiagnosticTag> = diagnostic
        .tags
        .iter()
        .map(|tag| match tag {
            DiagnosticTag::Deprecated => LspDiagnosticTag::DEPRECATED,
            DiagnosticTag::Unnecessary => LspDiagnosticTag::UNNECESSARY,
        })
        .collect();
    Some(LspDiagnostic {
        range: range(&index, diagnostic.range, encoding),
        severity: Some(severity(diagnostic.severity)),
        code: diagnostic.code.clone().map(NumberOrString::String),
        code_description: None,
        source: Some("seal".to_owned()),
        message,
        related_information: (!related_information.is_empty()).then_some(related_information),
        tags: (!tags.is_empty()).then_some(tags),
        data: diagnostic
            .code
            .as_ref()
            .map(|code| serde_json::json!({ "code": code })),
    })
}

fn related_information_of(
    vfs: &Vfs,
    encoding: PositionEncoding,
    related: &seal_ide::RelatedDiagnostic,
) -> Option<DiagnosticRelatedInformation> {
    let path = vfs.path(related.file)?;
    let uri = Uri::from_str(&path.to_uri()?).ok()?;
    let index = vfs.line_index(related.file)?;
    Some(DiagnosticRelatedInformation {
        location: Location::new(uri, range(&index, related.range, encoding)),
        message: related.message.clone(),
    })
}

/// Builds the quick fixes that intersect a request range.
///
/// A suggestion is kept only when every file edit can be mapped; a partial fix
/// would silently change only part of what the compiler proposed.
pub(crate) fn code_actions(
    vfs: &Vfs,
    file: FileId,
    request: TextRange,
    encoding: PositionEncoding,
    diagnostics: &[Diagnostic],
) -> Vec<CodeAction> {
    let mut actions = Vec::new();
    for entry in diagnostics {
        if entry.range.start > request.end || request.start > entry.range.end {
            continue;
        }
        let Some(converted) = diagnostic(vfs, file, encoding, entry) else {
            continue;
        };
        for suggestion in &entry.suggestions {
            let Some(edit) = workspace_edit(vfs, encoding, suggestion) else {
                continue;
            };
            let title = if suggestion.message.is_empty() {
                format!("Fix: {}", entry.message)
            } else {
                suggestion.message.clone()
            };
            actions.push(CodeAction {
                title,
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![converted.clone()]),
                edit: Some(edit),
                command: None,
                is_preferred: Some(suggestion.applicability == Applicability::MachineApplicable),
                disabled: None,
                data: None,
            });
        }
    }
    actions
}

fn workspace_edit(
    vfs: &Vfs,
    encoding: PositionEncoding,
    suggestion: &seal_ide::Suggestion,
) -> Option<WorkspaceEdit> {
    let mut by_file: BTreeMap<FileId, Vec<TextEdit>> = BTreeMap::new();
    for edit in &suggestion.edits {
        let index = vfs.line_index(edit.file)?;
        by_file.entry(edit.file).or_default().push(TextEdit {
            range: range(&index, edit.range, encoding),
            new_text: edit.text.clone(),
        });
    }
    if by_file.is_empty() {
        return None;
    }
    let mut edits = Vec::with_capacity(by_file.len());
    for (file, file_edits) in by_file {
        let path = vfs.path(file)?;
        let uri = Uri::from_str(&path.to_uri()?).ok()?;
        edits.push(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier {
                uri,
                version: vfs.overlay_version(file),
            },
            edits: file_edits.into_iter().map(OneOf::Left).collect(),
        });
    }
    Some(WorkspaceEdit {
        changes: None,
        document_changes: Some(DocumentChanges::Edits(edits)),
        change_annotations: None,
    })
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

/// The protocol cap for one hover value.
pub(crate) const MAX_HOVER_BYTES: usize = 100 * 1024;

/// A rendered hover and whether the cap truncated it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenderedHover {
    /// The value sent to the client.
    pub(crate) value: String,
    /// Whether the value was truncated.
    pub(crate) truncated: bool,
    /// How many action links were rendered.
    pub(crate) actions: usize,
}

/// Renders a hover model for the negotiated content format.
pub(crate) fn render_hover(
    model: &Hover,
    format: &MarkupKind,
    vfs: &Vfs,
    encoding: PositionEncoding,
    command_links: bool,
) -> RenderedHover {
    let (body, actions) = match format {
        MarkupKind::Markdown => render_markdown(model, vfs, encoding, command_links),
        MarkupKind::PlainText => render_plaintext(model, vfs, encoding, command_links),
    };
    if actions.is_empty() {
        return cap_hover(body, MAX_HOVER_BYTES);
    }
    let block = action_block(format, &actions);
    let budget = MAX_HOVER_BYTES.saturating_sub(block.len() + 2);
    let mut rendered = cap_hover(body, budget);
    rendered.value.push_str(&block);
    rendered.actions = actions.len();
    rendered
}

fn action_block(format: &MarkupKind, actions: &[String]) -> String {
    let mut block = String::from("\n\n");
    block.push_str(match format {
        MarkupKind::Markdown => "**Actions:**\n",
        MarkupKind::PlainText => "Actions:\n",
    });
    for action in actions {
        block.push_str(action);
        block.push('\n');
    }
    block
}

fn render_markdown(
    model: &Hover,
    vfs: &Vfs,
    encoding: PositionEncoding,
    command_links: bool,
) -> (String, Vec<String>) {
    let mut output = format!("{}\n\n", inline_code(&model.headline));
    if let Some(signature) = &model.signature {
        let fence = fence_for(&signature.text);
        output.push_str(&fence);
        output.push_str(signature.language);
        output.push('\n');
        output.push_str(signature.text.trim());
        output.push('\n');
        output.push_str(&fence);
        output.push_str("\n\n");
    }
    if let Some(docs) = &model.docs {
        let docs = sanitize_markdown(&docs.markdown);
        if !docs.is_empty() {
            output.push_str(&docs);
            output.push_str("\n\n");
        }
    }
    for fact in &model.facts {
        if let Some(line) = markdown_fact(fact) {
            output.push_str(&line);
            output.push('\n');
        }
    }
    for section in &model.sections {
        if let Some(lines) = markdown_section(section) {
            if !output.ends_with("\n\n") {
                output.push('\n');
            }
            output.push_str(&lines);
            output.push('\n');
        }
    }
    let actions = if command_links {
        markdown_actions(model, vfs, encoding)
    } else {
        Vec::new()
    };
    (output.trim_end().to_owned(), actions)
}

/// Wraps `text` in an inline code span that cannot be closed by its content.
///
/// A literal's spelling and an expression headline are untrusted, so the fence
/// is one backtick longer than the longest run inside the text. Padding keeps
/// a leading or trailing backtick from joining the fence.
fn inline_code(text: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for character in text.chars() {
        if character == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn render_plaintext(
    model: &Hover,
    vfs: &Vfs,
    encoding: PositionEncoding,
    command_links: bool,
) -> (String, Vec<String>) {
    let mut lines = vec![model.headline.clone()];
    if let Some(signature) = &model.signature {
        lines.push(String::new());
        lines.push(signature.text.trim().to_owned());
    }
    if let Some(docs) = &model.docs {
        let docs = docs.markdown.trim();
        if !docs.is_empty() {
            lines.push(String::new());
            lines.push(docs.to_owned());
        }
    }
    for fact in &model.facts {
        if let Some((label, value)) = plain_fact(fact) {
            lines.push(format!("{label}: {value}"));
        }
    }
    for section in &model.sections {
        if section.entries.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(format!("{}:", section.title.label()));
        for entry in &section.entries {
            let mut value = entry.label.clone();
            if let Some(kind) = entry.kind {
                value.push_str(&format!(" ({})", kind.label()));
            }
            if let Some(visibility) = entry.visibility {
                value.push_str(&format!(", {}", visibility.as_str()));
            }
            lines.push(format!("- {value}"));
        }
    }
    let actions = if command_links {
        model
            .actions
            .iter()
            .filter(|action| action_available(action))
            .map(|action| format!("- {}", action.label))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let _ = (vfs, encoding);
    (lines.join("\n").trim_end().to_owned(), actions)
}

fn markdown_fact(fact: &HoverFact) -> Option<String> {
    // The document name is written between angle brackets, which a Markdown
    // client would read as the start of an HTML tag and hide. It is code-like
    // anyway, so the Markdown rendering puts it in an inline code span; the
    // plaintext rendering keeps the name as it is.
    if let HoverFact::GeneratedIn(value) = fact {
        let document = inline_code(&value.document);
        return Some(format!(
            "- **Generated in:** {}",
            generated_in(value, &document)
        ));
    }
    let (label, value) = plain_fact(fact)?;
    Some(format!("- **{label}:** {value}"))
}

fn plain_fact(fact: &HoverFact) -> Option<(String, String)> {
    let (label, value) = match fact {
        HoverFact::Kind(kind) => ("Kind", kind.label().to_owned()),
        HoverFact::Type(value) => ("Type", value.clone()),
        HoverFact::Value(value) => ("Value", value.clone()),
        HoverFact::Initializer(value) => ("Initializer", value.clone()),
        HoverFact::Mutability(value) => ("Mutability", value.label().to_owned()),
        HoverFact::Visibility(value) => ("Visibility", value.as_str().to_owned()),
        HoverFact::Scope(value) => ("Scope", value.clone()),
        HoverFact::ItemCount(value) => ("Items", value.to_string()),
        HoverFact::Alias(value) => ("Alias", value.clone()),
        HoverFact::DefinedIn(value) => ("Defined in", value.clone()),
        HoverFact::Source(value) => ("Source", value.clone()),
        HoverFact::Deprecated(value) => ("Deprecated", deprecation(value)),
        HoverFact::Attributes(values) => ("Attributes", values.join(", ")),
        HoverFact::Origin(value) => ("Origin", value.label().to_owned()),
        HoverFact::Generics(values) => ("Generics", values.join(", ")),
        HoverFact::InferredArguments(values) => ("Inferred arguments", values.join(", ")),
        HoverFact::Resolution(value) => ("Resolution", value.label().to_owned()),
        HoverFact::Layout(value) => (
            "Layout",
            format!("{} bytes, align {}", value.size, value.align),
        ),
        HoverFact::ExpandedFrom(value) => ("Expanded from", expansion(value)),
        HoverFact::GeneratedIn(value) => ("Generated in", generated_in(value, &value.document)),
        HoverFact::SelfType(value) => ("Self type", value.clone()),
        HoverFact::Trait(value) => ("Trait", value.clone()),
        HoverFact::Supertraits(values) => ("Supertraits", values.join(", ")),
        HoverFact::Dispatch(value) => ("Dispatch", value.label().to_owned()),
        HoverFact::Category(value) => ("Category", value.clone()),
        HoverFact::Output(value) => ("Output", value.clone()),
        HoverFact::Rules(value) => ("Rule count", value.to_string()),
        HoverFact::Matchers(values) => ("Matchers", values.join(", ")),
        HoverFact::MatchedRule(value) => ("Matched rule", value.clone()),
        HoverFact::MacroForm(value) => ("Form", value.clone()),
        HoverFact::MacroMode(value) => ("Mode", value.clone()),
        HoverFact::MacroGrants(values) => ("Grants", values.join(", ")),
        HoverFact::MacroBudget { steps, heap } => {
            ("Budget", format!("{steps} steps, {heap} bytes"))
        }
        HoverFact::MacroHelpers(values) => ("Helpers", values.join(", ")),
        HoverFact::MacroFailure(value) => ("Failure", value.clone()),
        HoverFact::MacroApi(value) => ("API", value.to_string()),
        HoverFact::MacroInvocation(value) => ("Invocation", value.clone()),
    };
    (!value.is_empty()).then(|| (label.to_owned(), value))
}

fn generated_in(value: &seal_ide::GeneratedIn, document: &str) -> String {
    let mut parts = vec![document.to_owned()];
    if let Some(call) = &value.call {
        parts.push(format!("call {call}"));
    }
    if let Some(template) = &value.template {
        parts.push(format!("template {template}"));
    }
    parts.join("; ")
}

fn expansion(value: &seal_ide::ExpansionFact) -> String {
    let mut parts = vec![value.macro_name.clone()];
    if !value.call.is_empty() {
        parts.push(format!("call {}", value.call));
    }
    if !value.chain.is_empty() {
        parts.push(format!("chain {}", value.chain.join(" -> ")));
    }
    parts.join("; ")
}

fn deprecation(value: &HoverDeprecation) -> String {
    let mut parts = Vec::new();
    if !value.since.is_empty() {
        parts.push(format!("since {}", value.since));
    }
    if let Some(note) = &value.note {
        parts.push(note.clone());
    }
    if let Some(replacement) = &value.replacement {
        parts.push(format!("use {replacement}"));
    }
    parts.join("; ")
}

fn markdown_section(section: &HoverSection) -> Option<String> {
    if section.entries.is_empty() {
        return None;
    }
    let mut output = format!("**{}:**\n", section.title.label());
    for entry in &section.entries {
        output.push_str("- ");
        output.push_str(&entry.label);
        if let Some(kind) = entry.kind {
            output.push_str(&format!(" ({})", kind.label()));
        }
        output.push('\n');
    }
    Some(output.trim_end().to_owned())
}

fn action_supported(kind: seal_ide::HoverActionKind) -> bool {
    matches!(
        kind,
        seal_ide::HoverActionKind::Definition | seal_ide::HoverActionKind::TypeDefinition
    )
}

fn action_available(action: &seal_ide::HoverAction) -> bool {
    action_supported(action.kind) && action.file.is_some()
}

fn markdown_actions(model: &Hover, vfs: &Vfs, encoding: PositionEncoding) -> Vec<String> {
    let mut lines = Vec::new();
    for action in &model.actions {
        if !action_available(action) {
            continue;
        }
        let Some(file) = action.file else {
            continue;
        };
        let Some(path) = vfs.path(file) else {
            continue;
        };
        let Some(uri) = path.to_uri().and_then(|uri| Uri::from_str(&uri).ok()) else {
            continue;
        };
        let Some(index) = vfs.line_index(file) else {
            continue;
        };
        let position = position(&index, action.range.start, encoding);
        let arguments = serde_json::json!([{
            "uri": uri.as_str(),
            "line": position.line,
            "character": position.character,
        }]);
        let encoded = percent_encode(&arguments.to_string());
        lines.push(format!(
            "- [{}](command:seal.showLocation?{encoded})",
            action.label
        ));
    }
    lines
}

fn percent_encode(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push('%');
            output.push_str(&format!("{byte:02X}"));
        }
    }
    output
}

pub(crate) fn sanitize_markdown(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut output = Vec::new();
    let mut fence = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let ticks = trimmed.bytes().take_while(|byte| *byte == b'`').count();
        if ticks >= 3 {
            if let Some(open) = fence {
                if ticks >= open {
                    fence = None;
                }
            } else {
                fence = Some(ticks);
            }
            output.push(line.to_owned());
            continue;
        }
        if fence.is_some() {
            output.push(line.to_owned());
        } else {
            output.push(sanitize_links(&strip_html(line)));
        }
    }
    if let Some(ticks) = fence {
        output.push("`".repeat(ticks));
    }
    output.join("\n").trim().to_owned()
}

fn open_fence(text: &str) -> Option<usize> {
    let mut open = None;
    for line in text.lines() {
        let ticks = line
            .trim_start()
            .bytes()
            .take_while(|byte| *byte == b'`')
            .count();
        if ticks < 3 {
            continue;
        }
        match open {
            None => open = Some(ticks),
            Some(length) if ticks >= length => open = None,
            Some(_) => {}
        }
    }
    open
}

fn fence_for(text: &str) -> String {
    let longest = text
        .lines()
        .map(|line| line.bytes().take_while(|byte| *byte == b'`').count())
        .max()
        .unwrap_or(0);
    "`".repeat(longest.saturating_add(1).max(3))
}

fn sanitize_links(line: &str) -> String {
    let mut output = String::new();
    let mut rest = line;
    while let Some(start) = rest.find("](") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            output.push_str(&rest[start..]);
            return output;
        };
        let destination = after[..end].trim();
        let lowercase = destination.to_ascii_lowercase();
        if lowercase.starts_with("http://") || lowercase.starts_with("https://") {
            output.push_str(&rest[start..start + 2 + end + 1]);
        } else {
            output.push(']');
        }
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    output
}

fn strip_html(line: &str) -> String {
    let mut output = String::new();
    let mut rest = line;
    while let Some(start) = rest.find('<') {
        output.push_str(&rest[..start]);
        let remainder = &rest[start..];
        let Some(end) = remainder.find('>') else {
            output.push_str(remainder);
            return output;
        };
        rest = &remainder[end + 1..];
    }
    output.push_str(rest);
    output
}

fn cap_hover(mut value: String, limit: usize) -> RenderedHover {
    if value.len() <= limit {
        return RenderedHover {
            value,
            truncated: false,
            actions: 0,
        };
    }
    let marker = "\n\n… (hover truncated)";
    let mut budget = limit.saturating_sub(marker.len() + 4);
    while budget > 0 && !value.is_char_boundary(budget) {
        budget -= 1;
    }
    value.truncate(budget);
    if let Some(fence) = open_fence(&value) {
        value.push('\n');
        value.push_str(&"`".repeat(fence));
    }
    value.push_str(marker);
    RenderedHover {
        value,
        truncated: true,
        actions: 0,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{
        DiagnosticSeverity, DocumentChanges, MarkupKind, OneOf, Position,
        SymbolKind as LspSymbolKind,
    };
    use seal_ide::{
        Applicability, Diagnostic, DiagnosticTag, DocumentSymbol, ExpansionFact, Hover,
        HoverAction, HoverActionKind, HoverDocs, HoverEntry, HoverFact, HoverKind, HoverSection,
        HoverSubject, RelatedDiagnostic, SectionTitle, SemanticToken, Severity, Suggestion,
        SuggestionEdit, SymbolKind,
    };
    use seal_vfs::{
        Change, ChangeBatch, FileId, LineIndex, PositionEncoding, TextRange, Vfs, VfsPath,
    };

    use super::{
        MAX_HOVER_BYTES, code_actions, diagnostic, document_symbol, fence_for, render_hover,
        semantic_tokens, symbol_kind,
    };

    fn index(text: &str) -> LineIndex {
        LineIndex::new(Arc::from(text)).expect("index")
    }

    fn file(text: &str) -> (Arc<Vfs>, FileId) {
        let vfs = Vfs::new();
        let path = VfsPath::parse("/ws/main.sl").expect("path");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version: 1,
        });
        let change = vfs.apply(&batch);
        let file = change.vfs.file_id(&path).expect("file");
        (change.vfs, file)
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
    fn semantic_tokens_measure_lengths_in_the_negotiated_encoding() {
        let text = "a\u{1f600}b\nnext";
        let index = index(text);
        let token = |start, end| SemanticToken {
            range: TextRange::new(start, end),
            kind: seal_ide::SemanticTokenKind::String,
            modifiers: seal_ide::TokenModifiers::NONE,
        };
        let utf16 = semantic_tokens(&index, PositionEncoding::Utf16, &[token(1, 6)]);
        assert_eq!(fields(&utf16), vec![(0, 1, 3, 13, 0)]);
        let utf8 = semantic_tokens(&index, PositionEncoding::Utf8, &[token(1, 6)]);
        assert_eq!(fields(&utf8), vec![(0, 1, 5, 13, 0)]);
    }

    #[test]
    fn a_multi_line_token_is_split_at_each_line() {
        let text = "/* a\nb */\n";
        let index = index(text);
        let token = SemanticToken {
            range: TextRange::new(0, 9),
            kind: seal_ide::SemanticTokenKind::Comment,
            modifiers: seal_ide::TokenModifiers::DOCUMENTATION,
        };
        let data = semantic_tokens(&index, PositionEncoding::Utf8, &[token]);
        assert_eq!(fields(&data), vec![(0, 0, 4, 12, 128), (1, 0, 4, 12, 128)]);
    }

    /// Flattens protocol tokens for readable assertions.
    fn fields(tokens: &[lsp_types::SemanticToken]) -> Vec<(u32, u32, u32, u32, u32)> {
        tokens
            .iter()
            .map(|token| {
                (
                    token.delta_line,
                    token.delta_start,
                    token.length,
                    token.token_type,
                    token.token_modifiers_bitset,
                )
            })
            .collect()
    }

    #[test]
    fn symbol_kinds_have_protocol_values() {
        assert_eq!(symbol_kind(SymbolKind::Function), LspSymbolKind::FUNCTION);
        assert_eq!(symbol_kind(SymbolKind::Enum), LspSymbolKind::ENUM);
        assert_eq!(symbol_kind(SymbolKind::Other), LspSymbolKind::OBJECT);
        assert_eq!(
            symbol_kind(SymbolKind::Constant),
            LspSymbolKind::CONSTANT,
            "a free constant and an associated one share the outline kind"
        );
    }

    #[test]
    fn a_nested_symbol_carries_its_children() {
        let index = index("trait Limit {\n  const MAX: i32;\n}\n");
        let constant = DocumentSymbol {
            name: "MAX".to_owned(),
            detail: None,
            kind: SymbolKind::Constant,
            range: TextRange::new(15, 32),
            selection_range: TextRange::new(22, 25),
            children: Vec::new(),
        };
        let owner = DocumentSymbol {
            name: "Limit".to_owned(),
            detail: None,
            kind: SymbolKind::Interface,
            range: TextRange::new(0, 34),
            selection_range: TextRange::new(6, 11),
            children: vec![constant],
        };
        let converted = document_symbol(&index, PositionEncoding::Utf8, &owner);
        let children = converted.children.expect("the owner nests its constant");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].name, "MAX");
        assert_eq!(children[0].kind, LspSymbolKind::CONSTANT);
        assert_eq!(children[0].selection_range.start, Position::new(1, 8));
        assert!(children[0].children.is_none(), "a constant nests nothing");
    }

    #[test]
    fn severity_maps_to_the_protocol_scale() {
        assert_eq!(
            super::severity(seal_ide::Severity::Error),
            DiagnosticSeverity::ERROR
        );
    }

    #[test]
    fn rich_fields_become_related_information_tags_and_data() {
        let (vfs, file) = file("use first::Thing;\nfunc main() {}\n");
        let source = Diagnostic {
            severity: Severity::Warning,
            code: Some("E2083".to_owned()),
            lint: Some("deprecated".to_owned()),
            message: "the name is deprecated".to_owned(),
            label: "expected `i32`, found `char`".to_owned(),
            range: TextRange::new(0, 15),
            related: vec![RelatedDiagnostic {
                file,
                range: TextRange::new(4, 9),
                message: "first defined here".to_owned(),
            }],
            notes: vec!["a note".to_owned()],
            helps: vec!["a help".to_owned()],
            suggestions: vec![Suggestion {
                message: "remove the import".to_owned(),
                applicability: Applicability::MachineApplicable,
                edits: vec![SuggestionEdit {
                    file,
                    range: TextRange::new(0, 16),
                    text: String::new(),
                }],
            }],
            tags: vec![DiagnosticTag::Deprecated, DiagnosticTag::Unnecessary],
            expansion: None,
        };
        let converted = diagnostic(&vfs, file, PositionEncoding::Utf8, &source)
            .expect("the file has a line index");
        assert_eq!(
            converted.message,
            "the name is deprecated\nexpected `i32`, found `char`\n\na note\n\na help"
        );
        let related = converted.related_information.expect("related information");
        assert_eq!(related.len(), 1);
        assert_eq!(related[0].message, "first defined here");
        assert_eq!(related[0].location.range.start.character, 4);
        assert_eq!(
            converted.tags,
            Some(vec![
                lsp_types::DiagnosticTag::DEPRECATED,
                lsp_types::DiagnosticTag::UNNECESSARY
            ])
        );
        assert_eq!(converted.data, Some(serde_json::json!({"code": "E2083"})));

        let actions = code_actions(
            &vfs,
            file,
            TextRange::new(4, 5),
            PositionEncoding::Utf8,
            std::slice::from_ref(&source),
        );
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "remove the import");
        assert_eq!(actions[0].kind, Some(lsp_types::CodeActionKind::QUICKFIX));
        assert_eq!(actions[0].is_preferred, Some(true));
        let Some(DocumentChanges::Edits(edits)) = actions[0]
            .edit
            .as_ref()
            .and_then(|edit| edit.document_changes.as_ref())
        else {
            panic!("the action edits the file");
        };
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].text_document.version, Some(1));
        assert!(matches!(edits[0].edits[0], OneOf::Left(_)));
    }

    fn render(model: &Hover, format: &MarkupKind) -> super::RenderedHover {
        render_hover(model, format, &Vfs::new(), PositionEncoding::Utf8, false)
    }

    fn hover_with_docs(markdown: String) -> Hover {
        Hover {
            range: TextRange::new(0, 0),
            subject: HoverSubject::Language,
            kind: HoverKind::Keyword,
            headline: "func".to_owned(),
            signature: None,
            docs: Some(HoverDocs {
                markdown,
                truncated: false,
            }),
            facts: vec![HoverFact::Kind(HoverKind::Keyword)],
            sections: Vec::new(),
            actions: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn markdown_and_plaintext_render_the_same_facts() {
        let hover = hover_with_docs("A function.".to_owned());
        let markdown = render(&hover, &MarkupKind::Markdown);
        assert!(markdown.value.contains("`func`"));
        assert!(markdown.value.contains("A function."));
        assert!(!markdown.truncated);

        let plaintext = render(&hover, &MarkupKind::PlainText);
        assert!(!plaintext.value.contains("**Kind:**"));
        assert!(plaintext.value.contains("Kind: keyword"));
        assert!(plaintext.value.contains("A function."));
    }

    #[test]
    fn the_generated_in_note_names_the_document_and_both_positions() {
        let mut hover = hover_with_docs(String::new());
        hover.facts = vec![
            HoverFact::Kind(HoverKind::Keyword),
            HoverFact::GeneratedIn(seal_ide::GeneratedIn {
                document: "<expansion of src/lib.sl:9:1>".to_owned(),
                call: Some("src/lib.sl:12:1".to_owned()),
                template: Some("src/lib.sl:4:3".to_owned()),
            }),
        ];
        let markdown = render(&hover, &MarkupKind::Markdown);
        assert_eq!(
            markdown.value,
            "`func`\n\n- **Kind:** keyword\n- **Generated in:** `<expansion of src/lib.sl:9:1>`; \
             call src/lib.sl:12:1; template src/lib.sl:4:3"
        );
        let plaintext = render(&hover, &MarkupKind::PlainText);
        assert_eq!(
            plaintext.value,
            "func\nKind: keyword\nGenerated in: <expansion of src/lib.sl:9:1>; \
             call src/lib.sl:12:1; template src/lib.sl:4:3"
        );

        // A generated name and a generated template still render: a document
        // the macro wrote from inside another document carries the template
        // position the reader can open.
        hover.facts = vec![HoverFact::GeneratedIn(seal_ide::GeneratedIn {
            document: "<expansion of src/lib.sl:20:5>".to_owned(),
            call: None,
            template: Some("src/lib.sl:4:3".to_owned()),
        })];
        let markdown = render(&hover, &MarkupKind::Markdown);
        assert_eq!(
            markdown.value,
            "`func`\n\n- **Generated in:** `<expansion of src/lib.sl:20:5>`; template src/lib.sl:4:3"
        );
    }

    #[test]
    fn a_large_hover_is_capped_on_a_utf8_boundary() {
        let hover = hover_with_docs("é".repeat(MAX_HOVER_BYTES));
        let rendered = render(&hover, &MarkupKind::Markdown);
        assert!(rendered.truncated);
        assert!(
            rendered.value.len() <= MAX_HOVER_BYTES,
            "{}",
            rendered.value.len()
        );
        assert!(rendered.value.ends_with("… (hover truncated)"));
        assert!(std::str::from_utf8(rendered.value.as_bytes()).is_ok());
    }

    #[test]
    fn unsafe_links_are_demoted_to_text() {
        let hover = hover_with_docs(
            "See [the docs](https://example.com), [bad](javascript:alert(1)), [local](file:///etc/passwd), and [run](command:seal.showLocation?x)."
                .to_owned(),
        );
        let rendered = render(&hover, &MarkupKind::Markdown);
        assert!(rendered.value.contains("[the docs](https://example.com)"));
        assert!(rendered.value.contains("[bad]"), "{}", rendered.value);
        assert!(!rendered.value.contains("javascript:"));
        assert!(!rendered.value.contains("file:///etc/passwd"));
        assert!(!rendered.value.contains("command:seal.showLocation?x"));
    }

    #[test]
    fn action_links_need_client_support_and_a_location() {
        let (vfs, file) = file("func main() {}\n");
        let mut hover = hover_with_docs(String::new());
        hover.actions = vec![
            HoverAction {
                kind: HoverActionKind::Definition,
                label: "Go to definition".to_owned(),
                target: HoverSubject::Import,
                file: Some(file),
                range: TextRange::new(0, 4),
            },
            HoverAction {
                kind: HoverActionKind::References,
                label: "Find references".to_owned(),
                target: HoverSubject::Import,
                file: Some(file),
                range: TextRange::new(0, 4),
            },
        ];

        let unsupported = render_hover(
            &hover,
            &MarkupKind::Markdown,
            &vfs,
            PositionEncoding::Utf8,
            false,
        );
        assert_eq!(unsupported.actions, 0);
        assert!(!unsupported.value.contains("command:"));

        let supported = render_hover(
            &hover,
            &MarkupKind::Markdown,
            &vfs,
            PositionEncoding::Utf8,
            true,
        );
        assert_eq!(supported.actions, 1, "{}", supported.value);
        assert!(supported.value.contains("**Actions:**"));
        assert!(
            supported
                .value
                .contains("[Go to definition](command:seal.showLocation?")
        );
        assert!(
            supported
                .value
                .contains("%22uri%22%3A%22file%3A%2F%2F%2Fws%2Fmain.sl%22"),
            "{}",
            supported.value
        );
        assert!(supported.value.contains("%22line%22%3A0"));
        assert!(supported.value.contains("%22character%22%3A0"));
        assert!(!supported.value.contains("Find references"));
    }

    #[test]
    fn an_unclosed_doc_fence_is_closed() {
        let hover = hover_with_docs("```seal\nfunc main()".to_owned());
        let rendered = render(&hover, &MarkupKind::Markdown);
        assert_eq!(
            rendered.value.matches("```").count(),
            2,
            "{}",
            rendered.value
        );
    }

    #[test]
    fn a_code_fence_grows_past_backticks_in_the_body() {
        assert_eq!(fence_for("```\n"), "````");
        assert_eq!(fence_for("`````\n"), "``````");
        assert_eq!(fence_for("func main() {}"), "```");
    }

    #[test]
    fn implementation_and_dispatch_facts_render() {
        let mut hover = hover_with_docs(String::new());
        hover.facts.extend([
            HoverFact::SelfType("Point".to_owned()),
            HoverFact::Trait("Draw".to_owned()),
            HoverFact::Supertraits(vec!["Base".to_owned()]),
            HoverFact::Dispatch(seal_ide_db::Dispatch::TraitImpl),
        ]);
        hover.sections.push(HoverSection {
            title: SectionTitle::RequiredMethods,
            entries: vec![HoverEntry {
                label: "func draw(self: *Self)".to_owned(),
                kind: Some(HoverKind::TraitMethod),
                visibility: None,
            }],
        });
        hover.sections.push(HoverSection {
            title: SectionTitle::DefaultMethods,
            entries: vec![HoverEntry {
                label: "func label(self: *Self) -> i32".to_owned(),
                kind: Some(HoverKind::TraitMethod),
                visibility: None,
            }],
        });

        let markdown = render(&hover, &MarkupKind::Markdown);
        assert!(markdown.value.contains("**Self type:** Point"));
        assert!(markdown.value.contains("**Trait:** Draw"));
        assert!(markdown.value.contains("**Supertraits:** Base"));
        assert!(
            markdown
                .value
                .contains("**Dispatch:** trait implementation")
        );
        assert!(markdown.value.contains("Required methods"));
        assert!(markdown.value.contains("Default methods"));
    }

    #[test]
    fn macro_facts_render_category_output_rules_and_expansions() {
        let mut hover = hover_with_docs(String::new());
        hover.facts.extend([
            HoverFact::Category("declarative".to_owned()),
            HoverFact::Output("expr".to_owned()),
            HoverFact::Rules(2),
            HoverFact::Matchers(vec!["($value:expr)".to_owned(), "()".to_owned()]),
            HoverFact::MatchedRule("rule 0: ($value:expr) => $value".to_owned()),
            HoverFact::ExpandedFrom(ExpansionFact {
                macro_name: "inner".to_owned(),
                call: "inner!()".to_owned(),
                chain: vec!["outer".to_owned(), "inner".to_owned()],
            }),
        ]);
        hover.sections.push(HoverSection {
            title: SectionTitle::Rules,
            entries: vec![HoverEntry {
                label: "rule 0: ($value:expr) => $value".to_owned(),
                kind: None,
                visibility: None,
            }],
        });

        let markdown = render(&hover, &MarkupKind::Markdown);
        for expected in [
            "**Category:** declarative",
            "**Output:** expr",
            "**Rule count:** 2",
            "**Matchers:** ($value:expr), ()",
            "**Matched rule:** rule 0:",
            "**Expanded from:** inner; call inner!(); chain outer -> inner",
            "**Rules:**",
        ] {
            assert!(
                markdown.value.contains(expected),
                "{expected}: {}",
                markdown.value
            );
        }
    }

    #[test]
    fn the_markdown_safety_corpus_never_emits_html_or_unsafe_links() {
        let (vfs, file) = file("func main() {}\n");
        let mut hover = hover_with_docs(
            "<script>alert(1)</script>\r\n\
             [bad](javascript:alert(1))\r\n\
             [command](command:seal.showLocation?x)\r\n\
             [ok](https://example.com)\r\n\
             astral 😀 and combining e\u{301}\r\n\
             ```\nunclosed fence\n"
                .to_owned(),
        );
        hover.actions.push(HoverAction {
            kind: HoverActionKind::Definition,
            label: "Go to definition".to_owned(),
            target: HoverSubject::Import,
            file: Some(file),
            range: TextRange::new(0, 4),
        });

        let rendered = render_hover(
            &hover,
            &MarkupKind::Markdown,
            &vfs,
            PositionEncoding::Utf8,
            true,
        );
        assert!(!rendered.value.contains('<'), "{}", rendered.value);
        assert!(!rendered.value.contains("javascript:"));
        assert!(!rendered.value.contains("command:seal.showLocation?x"));
        assert!(rendered.value.contains("[ok](https://example.com)"));
        assert!(rendered.value.contains("astral 😀"));
        assert!(!rendered.value.contains('\r'));
        assert_eq!(
            rendered.value.matches("```").count(),
            2,
            "{}",
            rendered.value
        );
        assert_eq!(rendered.actions, 1);
        assert!(
            rendered
                .value
                .contains("[Go to definition](command:seal.showLocation?")
        );
    }

    #[test]
    fn a_truncated_hover_keeps_its_action_block() {
        let (vfs, file) = file("func main() {}\n");
        let mut hover = hover_with_docs("word ".repeat(30_000));
        hover.actions.push(HoverAction {
            kind: HoverActionKind::Definition,
            label: "Go to definition".to_owned(),
            target: HoverSubject::Import,
            file: Some(file),
            range: TextRange::new(0, 4),
        });

        let rendered = render_hover(
            &hover,
            &MarkupKind::Markdown,
            &vfs,
            PositionEncoding::Utf8,
            true,
        );
        assert!(rendered.truncated);
        assert_eq!(rendered.actions, 1);
        assert!(rendered.value.len() <= MAX_HOVER_BYTES);
        assert!(
            rendered.value.contains("**Actions:**"),
            "{}",
            rendered.value
        );
        assert!(
            rendered
                .value
                .contains("[Go to definition](command:seal.showLocation?")
        );
    }

    #[test]
    fn an_inline_headline_cannot_close_its_code_span() {
        let mut hover = hover_with_docs(String::new());
        hover.headline = "literal `a`".to_owned();
        let rendered = render(&hover, &MarkupKind::Markdown);
        assert!(
            rendered.value.starts_with("`` literal `a` ``"),
            "{}",
            rendered.value
        );
    }

    #[test]
    fn inline_html_is_removed_from_docs() {
        let hover = hover_with_docs("A <b>function</b>.\n\n```seal\n<T>\n```".to_owned());
        let rendered = render(&hover, &MarkupKind::Markdown);
        assert!(rendered.value.contains("A function."));
        assert!(!rendered.value.contains("<b>"));
        assert!(rendered.value.contains("<T>"), "code fences are preserved");
    }
}
