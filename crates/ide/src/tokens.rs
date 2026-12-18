//! Semantic tokens: the language surface as the editor colors it.
//!
//! The lexer supplies the tokens and the parser supplies their meaning. This
//! module joins the two: it walks the tree once to record the role of every
//! name ([`declarations`]), then classifies the lexed stream, skipping the
//! delimiters a theme already colors and keeping comments from the trivia.
//!
//! A name is only given a semantic type when the tree or the shared resolver
//! proves it. An identifier the header phase does not bind stays unclassified,
//! so the editor's TextMate grammar keeps its color instead of receiving a
//! wrong one. Tokens are ordered by start offset and never overlap.
//!
//! The types here are editor-neutral: ranges are byte offsets and the protocol
//! layer converts them to the negotiated position encoding. Comments and
//! literals that cross a line stay one token; the protocol layer splits them.

mod declarations;

use seal_ide_db::{Parse, RootDatabase};
use seal_lexer::{Token, TokenKind};
use seal_vfs::{FileId, TextRange};

use crate::{Cancellable, CancellationToken};
use declarations::Roles;

/// The semantic type of one token.
///
/// The set is the protocol legend: a consumer maps each variant to its fixed
/// index, and the index is what the editor caches for the session. Adding a
/// variant appends; reordering is a breaking change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticTokenKind {
    /// A module or a path prefix.
    Namespace,
    /// A struct, union, enum, trait, or type alias.
    Type,
    /// A generic type parameter.
    TypeParameter,
    /// A const generic parameter.
    ConstParameter,
    /// A function parameter.
    Parameter,
    /// A local binding, constant, or static.
    Variable,
    /// A struct field or named attribute argument.
    Property,
    /// An enum variant.
    EnumMember,
    /// A free function or external function.
    Function,
    /// A trait method or an inherent method.
    Method,
    /// A declarative macro.
    Macro,
    /// A reserved or contextual keyword.
    Keyword,
    /// A visibility, `test`, `bench`, `cfg`, or `export` modifier.
    Modifier,
    /// A line, block, or doc comment.
    Comment,
    /// A string or C string literal.
    String,
    /// An integer, float, or character literal.
    Number,
    /// An operator, excluding delimiters and separators.
    Operator,
    /// An attribute name.
    Decorator,
}

/// The token modifiers of one token, as a bit set.
///
/// The bit positions are the protocol legend order, so the protocol layer can
/// send [`TokenModifiers::bits`] unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TokenModifiers(u32);

impl TokenModifiers {
    /// No modifier.
    pub const NONE: Self = Self(0);
    /// A signature without a body.
    pub const DECLARATION: Self = Self(1 << 0);
    /// A name with a body or a value.
    pub const DEFINITION: Self = Self(1 << 1);
    /// A binding that cannot be reassigned.
    pub const READONLY: Self = Self(1 << 2);
    /// A `static` item or keyword.
    pub const STATIC: Self = Self(1 << 3);
    /// A deprecated declaration.
    pub const DEPRECATED: Self = Self(1 << 4);
    /// A name declared by the standard library.
    pub const DEFAULT_LIBRARY: Self = Self(1 << 5);
    /// An `unsafe` function or block.
    pub const UNSAFE: Self = Self(1 << 6);
    /// A doc comment.
    pub const DOCUMENTATION: Self = Self(1 << 7);
    /// Reserved for generated code; never emitted in this milestone.
    pub const MODIFICATION: Self = Self(1 << 8);

    /// Returns whether every bit of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Returns the wire bit set.
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl std::ops::BitOr for TokenModifiers {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOrAssign for TokenModifiers {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// One classified range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemanticToken {
    /// The byte range of the token.
    pub range: TextRange,
    /// What the token denotes.
    pub kind: SemanticTokenKind,
    /// Extra facts attached to the token.
    pub modifiers: TokenModifiers,
}

/// Classifies every token of `file`.
///
/// Returns `None` when the file has no parse; an empty file returns an empty
/// list. The answer is ordered by start offset and contains no overlapping
/// ranges.
pub(crate) fn semantic_tokens(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    parse: &Parse,
    cancel: &CancellationToken,
) -> Cancellable<Option<Vec<SemanticToken>>> {
    cancel.check()?;
    let Some(lexed) = crate::lex::lex(db, file, text) else {
        return Ok(None);
    };
    let roles = Roles::collect(db, file, text, &parse.ast);

    let mut tokens = Vec::with_capacity(lexed.tokens.len() + lexed.trivia.len());
    for trivia in &lexed.trivia {
        let mut modifiers = TokenModifiers::NONE;
        if trivia.kind.is_doc() {
            modifiers |= TokenModifiers::DOCUMENTATION;
        }
        push(
            &mut tokens,
            resolve_range(trivia.span, text.len() as u32),
            SemanticTokenKind::Comment,
            modifiers,
        );
    }
    for (index, token) in lexed.tokens.iter().enumerate() {
        if index % 256 == 0 {
            cancel.check()?;
        }
        let Some(role) = classify(&lexed.tokens, index, text, &roles) else {
            continue;
        };
        push(
            &mut tokens,
            resolve_range(token.span, text.len() as u32),
            role.0,
            role.1,
        );
    }
    tokens.sort_by_key(|token| (token.range.start, token.range.end));
    verify(&tokens, text.len() as u32);
    Ok(Some(tokens))
}

/// Adds one token when its range is non-empty and inside the file.
fn push(
    tokens: &mut Vec<SemanticToken>,
    range: TextRange,
    kind: SemanticTokenKind,
    modifiers: TokenModifiers,
) {
    if range.is_empty() {
        return;
    }
    tokens.push(SemanticToken {
        range,
        kind,
        modifiers,
    });
}

/// Converts a lexer span into a clamped file range.
fn resolve_range(span: seal_span::Span, text_len: u32) -> TextRange {
    TextRange::new(span.lo().to_u32(), span.hi().to_u32()).clamp(text_len)
}

/// Checks the invariants every consumer relies on.
fn verify(tokens: &[SemanticToken], text_len: u32) {
    debug_assert!(
        tokens
            .windows(2)
            .all(|pair| pair[0].range.end <= pair[1].range.start),
        "semantic tokens overlap or are unsorted"
    );
    debug_assert!(
        tokens.iter().all(|token| token.range.end <= text_len),
        "a semantic token ends past the file"
    );
}

/// Returns the role of token `index`, when it has one.
fn classify(
    tokens: &[Token],
    index: usize,
    text: &str,
    roles: &Roles,
) -> Option<(SemanticTokenKind, TokenModifiers)> {
    let token = &tokens[index];
    let range = resolve_range(token.span, text.len() as u32);
    if let Some(role) = roles.role(range.start) {
        return Some((role.kind, role.modifiers));
    }
    let kind = match token.kind {
        TokenKind::Eof | TokenKind::Error => return None,
        TokenKind::Ident(_) => return contextual(tokens, index, text, range),
        // A region name is a generic parameter in the semantic-token model every
        // editor already knows, so a client colors `'a` like `T` without a
        // protocol extension.
        TokenKind::Lifetime(_) => SemanticTokenKind::TypeParameter,
        TokenKind::Int { .. }
        | TokenKind::Float { .. }
        | TokenKind::Char(_)
        | TokenKind::Byte(_) => SemanticTokenKind::Number,
        TokenKind::Str(_) | TokenKind::CStr(_) => SemanticTokenKind::String,
        TokenKind::True | TokenKind::False => SemanticTokenKind::Keyword,
        TokenKind::Static => {
            return Some((SemanticTokenKind::Keyword, TokenModifiers::STATIC));
        }
        TokenKind::Func
        | TokenKind::Struct
        | TokenKind::Enum
        | TokenKind::Impl
        | TokenKind::Trait
        | TokenKind::Dyn
        | TokenKind::For
        | TokenKind::In
        | TokenKind::If
        | TokenKind::Else
        | TokenKind::Let
        | TokenKind::Move
        | TokenKind::Mut
        | TokenKind::While
        | TokenKind::Match
        | TokenKind::Break
        | TokenKind::Continue
        | TokenKind::Return
        | TokenKind::Where
        | TokenKind::As
        | TokenKind::Const
        | TokenKind::Unsafe => SemanticTokenKind::Keyword,
        TokenKind::Plus
        | TokenKind::Minus
        | TokenKind::Star
        | TokenKind::Slash
        | TokenKind::Percent
        | TokenKind::PlusPlus
        | TokenKind::MinusMinus
        | TokenKind::Eq
        | TokenKind::EqEq
        | TokenKind::NotEq
        | TokenKind::LtEq
        | TokenKind::GtEq
        | TokenKind::AndAnd
        | TokenKind::OrOr
        | TokenKind::Bang
        | TokenKind::Question
        | TokenKind::Amp
        | TokenKind::Pipe
        | TokenKind::Caret
        | TokenKind::Tilde
        | TokenKind::PlusEq
        | TokenKind::MinusEq
        | TokenKind::StarEq
        | TokenKind::SlashEq
        | TokenKind::PercentEq
        | TokenKind::AmpEq
        | TokenKind::PipeEq
        | TokenKind::CaretEq
        | TokenKind::ShlEq
        | TokenKind::ShrEq
        | TokenKind::DotDot
        | TokenKind::DotDotEq
        | TokenKind::At => SemanticTokenKind::Operator,
        TokenKind::Lt | TokenKind::Gt | TokenKind::Shl | TokenKind::Shr => {
            if roles.inside_generic_list(range) {
                return None;
            }
            SemanticTokenKind::Operator
        }
        TokenKind::LParen
        | TokenKind::RParen
        | TokenKind::LBrace
        | TokenKind::RBrace
        | TokenKind::LBracket
        | TokenKind::RBracket
        | TokenKind::Comma
        | TokenKind::Semicolon
        | TokenKind::Colon
        | TokenKind::ColonColon
        | TokenKind::Dot
        | TokenKind::DotDotDot
        | TokenKind::Arrow
        | TokenKind::FatArrow
        | TokenKind::Dollar
        | TokenKind::Hash
        | TokenKind::Backtick(_) => return None,
    };
    Some((kind, TokenModifiers::NONE))
}

/// Classifies an identifier that the tree did not claim.
///
/// Contextual spellings are the reason this pass exists: `module`, `use`,
/// `public`, and `test` lex as identifiers. A spelling is only treated as a
/// keyword or a modifier in the position the grammar gives it, so a local
/// named `test` stays an identifier.
fn contextual(
    tokens: &[Token],
    index: usize,
    text: &str,
    range: TextRange,
) -> Option<(SemanticTokenKind, TokenModifiers)> {
    let spelling = text.get(range.start as usize..range.end as usize)?;
    match spelling {
        "public" | "internal" | "private" | "test" | "bench" => {
            modifier_position(tokens, index, text)
                .then_some((SemanticTokenKind::Modifier, TokenModifiers::NONE))
        }
        "export" => (prefix_position(tokens, index)
            && matches!(next_kind(tokens, index), Some(TokenKind::Str(_))))
        .then_some((SemanticTokenKind::Modifier, TokenModifiers::NONE)),
        "cfg" | "deprecated" => (prefix_position(tokens, index)
            && next_kind(tokens, index) == Some(TokenKind::LParen))
        .then_some((SemanticTokenKind::Modifier, TokenModifiers::NONE)),
        "use" | "module" => path_statement(tokens, index)
            .then_some((SemanticTokenKind::Keyword, TokenModifiers::NONE)),
        "type" | "union" => matches!(next_kind(tokens, index), Some(TokenKind::Ident(_)))
            .then_some((SemanticTokenKind::Keyword, TokenModifiers::NONE)),
        "extern" => matches!(
            next_kind(tokens, index),
            Some(TokenKind::Str(_))
                | Some(TokenKind::Func)
                | Some(TokenKind::Static)
                | Some(TokenKind::LBrace)
        )
        .then_some((SemanticTokenKind::Keyword, TokenModifiers::NONE)),
        "macro" => {
            let next = tokens.get(index + 1)?;
            if !matches!(next.kind, TokenKind::Ident(_)) {
                return None;
            }
            let after = tokens.get(index + 2)?.kind;
            matches!(
                after,
                TokenKind::Bang | TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket
            )
            .then_some((SemanticTokenKind::Keyword, TokenModifiers::NONE))
        }
        "raw" => (index
            .checked_sub(1)
            .and_then(|previous| tokens.get(previous))
            .is_some_and(|previous| previous.kind == TokenKind::Star))
        .then_some((SemanticTokenKind::Keyword, TokenModifiers::NONE)),
        "link" | "link_name" => matches!(next_kind(tokens, index), Some(TokenKind::Str(_)))
            .then_some((SemanticTokenKind::Keyword, TokenModifiers::NONE)),
        _ => None,
    }
}

/// Returns the kind of the token after `index`.
fn next_kind(tokens: &[Token], index: usize) -> Option<TokenKind> {
    tokens.get(index + 1).map(|token| token.kind)
}

/// Returns the source text of a token.
fn token_text<'a>(text: &'a str, token: &Token) -> &'a str {
    text.get(token.span.lo().to_u32() as usize..token.span.hi().to_u32() as usize)
        .unwrap_or("")
}

/// Returns whether the token can start an item.
fn item_keyword(kind: TokenKind, text: &str) -> bool {
    matches!(
        kind,
        TokenKind::Func
            | TokenKind::Struct
            | TokenKind::Enum
            | TokenKind::Trait
            | TokenKind::Impl
            | TokenKind::Const
            | TokenKind::Static
            | TokenKind::Unsafe
    ) || matches!(
        text,
        "type" | "union" | "macro" | "extern" | "use" | "module"
    )
}

/// Returns whether `index` follows a boundary a declaration prefix starts at.
fn prefix_position(tokens: &[Token], index: usize) -> bool {
    index == 0
        || tokens.get(index - 1).is_some_and(|previous| {
            matches!(
                previous.kind,
                TokenKind::LBrace
                    | TokenKind::RBrace
                    | TokenKind::Semicolon
                    | TokenKind::Comma
                    | TokenKind::RParen
            )
        })
}

/// Returns whether `index` sits where a declaration prefix belongs.
fn modifier_position(tokens: &[Token], index: usize, text: &str) -> bool {
    if !prefix_position(tokens, index) {
        return false;
    }
    let Some(next) = tokens.get(index + 1) else {
        return false;
    };
    if item_keyword(next.kind, token_text(text, next)) {
        return true;
    }
    matches!(next.kind, TokenKind::Ident(_))
        && tokens
            .get(index + 2)
            .is_some_and(|after| after.kind == TokenKind::Colon)
}

/// Returns whether `use` or `module` starts a path statement.
fn path_statement(tokens: &[Token], index: usize) -> bool {
    let mut depth = 0u32;
    for token in tokens.iter().skip(index + 1).take(64) {
        match token.kind {
            TokenKind::Semicolon if depth == 0 => return true,
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            TokenKind::Ident(_)
            | TokenKind::ColonColon
            | TokenKind::Comma
            | TokenKind::Star
            | TokenKind::As => {}
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
    use seal_workspace::Workspace;

    use super::{SemanticToken, SemanticTokenKind, TokenModifiers};
    use crate::{AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project};

    fn path(value: &str) -> VfsPath {
        VfsPath::parse(value).expect("path parses")
    }

    fn open(host: &mut AnalysisHost, path: &VfsPath, text: &str, version: i32) -> FileId {
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version,
        });
        let change = host.vfs().apply(&batch);
        let id = change.vfs.file_id(path).expect("path was just registered");
        host.apply_vfs_change(&change);
        id
    }

    fn host_with(text: &str) -> (AnalysisHost, FileId) {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/main.sl"), text, 1);
        (host, file)
    }

    fn package(name: &str, files: &[FileId], stdlib: bool) -> Package {
        Package {
            name: name.to_owned(),
            edition: Edition::CURRENT,
            files: files
                .iter()
                .enumerate()
                .map(|(index, file)| PackageFile {
                    file: *file,
                    primary: index == 0,
                })
                .collect(),
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib,
        }
    }

    fn semantic(host: &AnalysisHost, file: FileId) -> Vec<SemanticToken> {
        host.snapshot()
            .semantic_tokens(file, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file has text")
    }

    fn at(text: &str, tokens: &[SemanticToken], needle: &str) -> SemanticToken {
        let start = u32::try_from(text.find(needle).expect("the needle is present"))
            .expect("the text is small");
        tokens
            .iter()
            .copied()
            .find(|token| token.range.start == start)
            .unwrap_or_else(|| panic!("no token starts at `{needle}`: {tokens:?}"))
    }

    fn none_at(text: &str, tokens: &[SemanticToken], needle: &str) {
        let start = u32::try_from(text.find(needle).expect("the needle is present"))
            .expect("the text is small");
        assert!(
            tokens.iter().all(|token| token.range.start != start),
            "`{needle}` is unclassified"
        );
    }

    const SYNTAX: &str = "// plain\n/// doc\nfunc main(value: i32) -> i32 {\n    let text = \"hi\";\n    let flag = true;\n    value + 1\n}\n";

    #[test]
    fn keywords_literals_comments_and_operators_are_classified() {
        let (host, file) = host_with(SYNTAX);
        let tokens = semantic(&host, file);
        assert_eq!(
            at(SYNTAX, &tokens, "// plain").kind,
            SemanticTokenKind::Comment
        );
        assert!(
            at(SYNTAX, &tokens, "/// doc")
                .modifiers
                .contains(TokenModifiers::DOCUMENTATION)
        );
        assert_eq!(at(SYNTAX, &tokens, "func").kind, SemanticTokenKind::Keyword);
        assert_eq!(
            at(SYNTAX, &tokens, "main").kind,
            SemanticTokenKind::Function
        );
        assert!(
            at(SYNTAX, &tokens, "main")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        assert_eq!(
            at(SYNTAX, &tokens, "value").kind,
            SemanticTokenKind::Parameter
        );
        assert!(
            at(SYNTAX, &tokens, "value")
                .modifiers
                .contains(TokenModifiers::READONLY)
        );
        assert_eq!(at(SYNTAX, &tokens, "i32").kind, SemanticTokenKind::Type);
        assert_eq!(
            at(SYNTAX, &tokens, "\"hi\"").kind,
            SemanticTokenKind::String
        );
        assert_eq!(at(SYNTAX, &tokens, "true").kind, SemanticTokenKind::Keyword);
        assert_eq!(at(SYNTAX, &tokens, "+").kind, SemanticTokenKind::Operator);
        assert_eq!(at(SYNTAX, &tokens, "1").kind, SemanticTokenKind::Number);
        assert_eq!(at(SYNTAX, &tokens, "let").kind, SemanticTokenKind::Keyword);
        none_at(SYNTAX, &tokens, "{");
        assert_eq!(
            at(SYNTAX, &tokens, "text").kind,
            SemanticTokenKind::Variable
        );
        assert!(
            at(SYNTAX, &tokens, "text")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        assert!(
            at(SYNTAX, &tokens, "text")
                .modifiers
                .contains(TokenModifiers::READONLY)
        );
    }

    #[test]
    fn generic_parameters_and_their_angle_brackets() {
        const SOURCE: &str = "func identity<T>(value: T) -> T { value }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        assert_eq!(
            at(SOURCE, &tokens, "T").kind,
            SemanticTokenKind::TypeParameter
        );
        assert!(
            at(SOURCE, &tokens, "T")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        none_at(SOURCE, &tokens, "<");
        none_at(SOURCE, &tokens, ">");
    }

    #[test]
    fn type_and_union_are_keywords_in_declarations() {
        const SOURCE: &str = "type Alias = i32;\nunion Bits { value: u32 }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        assert_eq!(at(SOURCE, &tokens, "type").kind, SemanticTokenKind::Keyword);
        assert_eq!(
            at(SOURCE, &tokens, "union").kind,
            SemanticTokenKind::Keyword
        );
        assert_eq!(at(SOURCE, &tokens, "Alias").kind, SemanticTokenKind::Type);
        assert_eq!(at(SOURCE, &tokens, "Bits").kind, SemanticTokenKind::Type);
    }

    #[test]
    fn declarations_fields_variants_and_modifiers() {
        const SOURCE: &str = "struct Point { x: i32, public y: i32 }\n\
            enum Shape { Circle, Named { radius: i32 } }\n\
            trait Draw {\n\
              func draw(self: *Self) -> i32;\n\
              func label(self: *Self) -> i32 { 0 }\n\
            }\n\
            static mut COUNTER: i32 = 0;\n\
            static LIMIT: i32 = 0;\n\
            unsafe func danger() {}\n\
            deprecated(since: \"0.2.0\") func old() {}\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        assert_eq!(at(SOURCE, &tokens, "Point").kind, SemanticTokenKind::Type);
        assert!(
            at(SOURCE, &tokens, "Point")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        assert_eq!(at(SOURCE, &tokens, "x").kind, SemanticTokenKind::Property);
        assert!(
            at(SOURCE, &tokens, "x")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        assert_eq!(
            at(SOURCE, &tokens, "public").kind,
            SemanticTokenKind::Modifier
        );
        assert_eq!(
            at(SOURCE, &tokens, "Circle").kind,
            SemanticTokenKind::EnumMember
        );
        assert_eq!(
            at(SOURCE, &tokens, "radius").kind,
            SemanticTokenKind::Property
        );
        assert_eq!(at(SOURCE, &tokens, "draw").kind, SemanticTokenKind::Method);
        assert!(
            at(SOURCE, &tokens, "draw")
                .modifiers
                .contains(TokenModifiers::DECLARATION)
        );
        assert!(
            at(SOURCE, &tokens, "label")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        assert_eq!(
            at(SOURCE, &tokens, "self").kind,
            SemanticTokenKind::Parameter
        );
        assert_eq!(at(SOURCE, &tokens, "Self").kind, SemanticTokenKind::Type);
        assert!(
            at(SOURCE, &tokens, "COUNTER")
                .modifiers
                .contains(TokenModifiers::STATIC)
        );
        assert!(
            !at(SOURCE, &tokens, "COUNTER")
                .modifiers
                .contains(TokenModifiers::READONLY)
        );
        assert!(
            at(SOURCE, &tokens, "LIMIT")
                .modifiers
                .contains(TokenModifiers::READONLY)
        );
        assert!(
            at(SOURCE, &tokens, "danger")
                .modifiers
                .contains(TokenModifiers::UNSAFE)
        );
        assert!(
            at(SOURCE, &tokens, "old")
                .modifiers
                .contains(TokenModifiers::DEPRECATED)
        );
        assert_eq!(
            at(SOURCE, &tokens, "deprecated").kind,
            SemanticTokenKind::Modifier
        );
    }

    #[test]
    fn an_unsafe_block_marks_its_keyword() {
        const SOURCE: &str = "func main() { unsafe { 1 + 2; } }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        let unsafe_token = at(SOURCE, &tokens, "unsafe");
        assert_eq!(unsafe_token.kind, SemanticTokenKind::Keyword);
        assert!(unsafe_token.modifiers.contains(TokenModifiers::UNSAFE));
    }

    #[test]
    fn imports_classify_by_their_resolved_target() {
        const APP: &str = "module app;\npublic struct Thing { value: i32 }\npublic enum Kind { First }\npublic func helper() {}\n";
        const UTIL: &str = "module app::util;\npublic func inside() {}\n";
        const MAIN: &str = "module app::main;\nuse app::Thing;\nuse app::Kind::First;\nuse app::util as tools;\nuse app::helper;\nfunc main(value: Thing) {}\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/app.sl"), APP, 1);
        let util = open(&mut host, &path("/ws/util.sl"), UTIL, 1);
        let main = open(&mut host, &path("/ws/main.sl"), MAIN, 1);
        host.set_project(Project {
            packages: vec![package("app", &[app, util, main], true)],
            primary: 0,
        })
        .expect("the project is valid");

        let tokens = semantic(&host, main);
        assert_eq!(at(MAIN, &tokens, "app").kind, SemanticTokenKind::Namespace);
        let thing = at(MAIN, &tokens, "Thing");
        assert_eq!(thing.kind, SemanticTokenKind::Type);
        assert!(thing.modifiers.contains(TokenModifiers::DEFAULT_LIBRARY));
        assert_eq!(
            at(MAIN, &tokens, "First").kind,
            SemanticTokenKind::EnumMember
        );
        assert_eq!(
            at(MAIN, &tokens, "tools").kind,
            SemanticTokenKind::Namespace
        );
        assert_eq!(
            at(MAIN, &tokens, "helper").kind,
            SemanticTokenKind::Function
        );
        let parameter = MAIN.rfind("Thing").expect("the annotation uses the import");
        assert!(
            tokens
                .iter()
                .any(|token| token.range.start == parameter as u32
                    && token.kind == SemanticTokenKind::Type
                    && token.modifiers.contains(TokenModifiers::DEFAULT_LIBRARY)),
            "{tokens:?}"
        );
    }

    #[test]
    fn unresolved_body_identifiers_stay_unclassified() {
        const SOURCE: &str = "func main() { missing + other; }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        none_at(SOURCE, &tokens, "missing");
        none_at(SOURCE, &tokens, "other");
        assert_eq!(at(SOURCE, &tokens, "+").kind, SemanticTokenKind::Operator);
    }

    /// Returns the start of the `n`th occurrence of `needle`.
    fn nth(text: &str, needle: &str, n: usize) -> u32 {
        u32::try_from(
            text.match_indices(needle)
                .nth(n)
                .expect("the occurrence is present")
                .0,
        )
        .expect("the text is small")
    }

    /// Returns the token starting exactly at `start`.
    fn token_at(tokens: &[SemanticToken], start: u32) -> SemanticToken {
        tokens
            .iter()
            .copied()
            .find(|token| token.range.start == start)
            .unwrap_or_else(|| panic!("no token starts at {start}: {tokens:?}"))
    }

    #[test]
    fn a_binding_is_visible_after_its_initializer_and_shadows_outer_names() {
        const SOURCE: &str = "func main(value: i32) -> i32 {\n\
            let first = value;\n\
            let value = first;\n\
            value\n\
        }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);

        // The initializer sees the parameter, not the name being declared.
        let initializer = token_at(&tokens, nth(SOURCE, "value", 1));
        assert_eq!(initializer.kind, SemanticTokenKind::Parameter);
        assert!(initializer.modifiers.contains(TokenModifiers::READONLY));
        assert!(!initializer.modifiers.contains(TokenModifiers::DEFINITION));

        let binding = token_at(&tokens, nth(SOURCE, "value", 2));
        assert_eq!(binding.kind, SemanticTokenKind::Variable);
        assert!(binding.modifiers.contains(TokenModifiers::DEFINITION));
        assert!(binding.modifiers.contains(TokenModifiers::READONLY));

        // The tail use resolves to the binding, not to the shadowed parameter.
        let use_after = token_at(&tokens, nth(SOURCE, "value", 3));
        assert_eq!(use_after.kind, SemanticTokenKind::Variable);
        assert!(!use_after.modifiers.contains(TokenModifiers::DEFINITION));
    }

    #[test]
    fn a_mutable_binding_is_not_readonly() {
        const SOURCE: &str = "func main() {\n    let mut counter = 0;\n    counter = 1;\n}\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        let binding = at(SOURCE, &tokens, "counter");
        assert_eq!(binding.kind, SemanticTokenKind::Variable);
        assert!(binding.modifiers.contains(TokenModifiers::DEFINITION));
        assert!(!binding.modifiers.contains(TokenModifiers::READONLY));
        assert!(
            !token_at(&tokens, nth(SOURCE, "counter", 1))
                .modifiers
                .contains(TokenModifiers::READONLY)
        );
    }

    #[test]
    fn pattern_bindings_live_in_their_bodies() {
        const SOURCE: &str = "enum Kind { First(i32), Second }\n\
            func pick(kind: Kind) -> i32 {\n\
                match kind {\n\
                    Kind::First(value) => value,\n\
                    Kind::Second => 0,\n\
                }\n\
            }\n\
            func total(values: [i32; 2]) -> i32 {\n\
                let sum = 0;\n\
                for item in values {\n\
                    sum + item\n\
                }\n\
                sum\n\
            }\n\
            func apply(value: i32) -> i32 {\n\
                let callback = |number: i32| number + value;\n\
                callback(1)\n\
            }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);

        let variant = token_at(&tokens, nth(SOURCE, "Kind", 2));
        assert_eq!(variant.kind, SemanticTokenKind::Type);
        let arm = token_at(&tokens, nth(SOURCE, "First", 1));
        assert_eq!(arm.kind, SemanticTokenKind::EnumMember);
        let arm_binding = token_at(&tokens, nth(SOURCE, "value", 0));
        assert_eq!(arm_binding.kind, SemanticTokenKind::Variable);
        assert!(arm_binding.modifiers.contains(TokenModifiers::DEFINITION));
        assert_eq!(
            token_at(&tokens, nth(SOURCE, "value", 1)).kind,
            SemanticTokenKind::Variable
        );

        let item = token_at(&tokens, nth(SOURCE, "item", 0));
        assert_eq!(item.kind, SemanticTokenKind::Variable);
        assert!(item.modifiers.contains(TokenModifiers::DEFINITION));
        assert_eq!(
            token_at(&tokens, nth(SOURCE, "item", 1)).kind,
            SemanticTokenKind::Variable
        );

        let parameter = token_at(&tokens, nth(SOURCE, "number", 0));
        assert_eq!(parameter.kind, SemanticTokenKind::Parameter);
        assert!(parameter.modifiers.contains(TokenModifiers::DEFINITION));
        assert!(parameter.modifiers.contains(TokenModifiers::READONLY));
        assert_eq!(
            token_at(&tokens, nth(SOURCE, "number", 1)).kind,
            SemanticTokenKind::Parameter
        );
        let callback = token_at(&tokens, nth(SOURCE, "callback", 0));
        assert_eq!(callback.kind, SemanticTokenKind::Variable);
        assert!(callback.modifiers.contains(TokenModifiers::DEFINITION));
        assert_eq!(
            token_at(&tokens, nth(SOURCE, "callback", 1)).kind,
            SemanticTokenKind::Variable
        );
    }

    #[test]
    fn shorthand_field_initializers_stay_property_tokens() {
        const SOURCE: &str = "struct Point { x: i32, y: i32 }\n\
            enum Shape { Circle { radius: i32 } }\n\
            func main(x: i32, radius: i32) -> i32 {\n\
                let point = Point { x, y: 1 };\n\
                let shape = Shape::Circle { radius };\n\
                point.x + match shape { Shape::Circle { radius } => radius }\n\
            }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        assert_eq!(
            at(SOURCE, &tokens, "x, y: 1").kind,
            SemanticTokenKind::Property
        );
        assert_eq!(
            at(SOURCE, &tokens, "y: 1").kind,
            SemanticTokenKind::Property
        );
        assert_eq!(
            at(SOURCE, &tokens, "radius };").kind,
            SemanticTokenKind::Property
        );
        assert_eq!(
            at(SOURCE, &tokens, "radius } => radius").kind,
            SemanticTokenKind::Property
        );
        assert_eq!(
            at(SOURCE, &tokens, "radius } => radius").modifiers,
            TokenModifiers::NONE
        );
        assert!(
            tokens
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start),
            "{tokens:?}"
        );
    }

    #[test]
    fn members_and_qualified_paths_use_their_syntactic_role() {
        const SOURCE: &str = "struct Point { x: i32 }\n\
            enum Shape { Circle }\n\
            impl Point {\n\
                func get(self: *Point) -> i32 { 0 }\n\
                func assoc(self: *Point) -> i32 { 0 }\n\
            }\n\
            func main(point: Point) -> i32 {\n\
                let shape = Shape::Circle;\n\
                point.x + point.get() + Point::assoc(&point)\n\
            }\n";
        let (mut host, file) = host_with(SOURCE);
        host.set_project(Project {
            packages: vec![package("app", &[file], false)],
            primary: 0,
        })
        .expect("the project is valid");
        let tokens = semantic(&host, file);

        let field = token_at(&tokens, nth(SOURCE, "x", 1));
        assert_eq!(field.kind, SemanticTokenKind::Property);
        let method = token_at(&tokens, nth(SOURCE, "get", 1));
        assert_eq!(method.kind, SemanticTokenKind::Method);
        let shape = token_at(&tokens, nth(SOURCE, "Shape", 1));
        assert_eq!(shape.kind, SemanticTokenKind::Type);
        let variant = token_at(&tokens, nth(SOURCE, "Circle", 1));
        assert_eq!(variant.kind, SemanticTokenKind::EnumMember);

        let qualified = "Point::assoc";
        let root = token_at(&tokens, nth(SOURCE, qualified, 0));
        assert_eq!(root.kind, SemanticTokenKind::Type);
        assert_eq!(
            token_at(&tokens, nth(SOURCE, "assoc", 1)).kind,
            SemanticTokenKind::Method
        );
    }

    #[test]
    fn a_local_named_like_a_contextual_keyword_stays_a_variable() {
        const SOURCE: &str = "func main() -> i32 {\n\
            let test = 1;\n\
            let module = test;\n\
            let internal = module;\n\
            let private = internal;\n\
            private\n\
        }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        for (needle, occurrence) in [("test", 0), ("module", 0), ("internal", 0), ("private", 0)] {
            let binding = token_at(&tokens, nth(SOURCE, needle, occurrence));
            assert_eq!(binding.kind, SemanticTokenKind::Variable, "{needle}");
            assert!(
                binding.modifiers.contains(TokenModifiers::DEFINITION),
                "{needle}"
            );
        }
        for (needle, occurrence) in [("test", 1), ("module", 1), ("internal", 1)] {
            assert_eq!(
                token_at(&tokens, nth(SOURCE, needle, occurrence)).kind,
                SemanticTokenKind::Variable,
                "{needle}"
            );
        }
    }

    #[test]
    fn a_macro_token_tree_is_classified_only_by_token_kind() {
        const SOURCE: &str = "func main() { missing!(value if 1 else 2); }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        assert_eq!(
            at(SOURCE, &tokens, "missing").kind,
            SemanticTokenKind::Macro
        );
        none_at(SOURCE, &tokens, "value");
        assert_eq!(at(SOURCE, &tokens, "if").kind, SemanticTokenKind::Keyword);
    }

    #[test]
    fn a_broken_body_keeps_the_bindings_it_can_resolve() {
        const SOURCE: &str = "func main() {\n    let value = 1;\n    value + \n}\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        let use_after = token_at(&tokens, nth(SOURCE, "value", 1));
        assert_eq!(use_after.kind, SemanticTokenKind::Variable);
        assert!(use_after.range.end <= SOURCE.len() as u32);
    }

    #[test]
    fn associated_constants_are_tokens_at_their_declaration_and_their_reads() {
        const SOURCE: &str = "public trait Limit {\n    const MAX: i32;\n}\npublic struct Counter { hits: i32 }\nimpl Limit for Counter {\n    const MAX: i32 = 42;\n}\nfunc main() -> i32 {\n    Counter::MAX\n}\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        let declaration = token_at(&tokens, nth(SOURCE, "MAX", 0));
        assert_eq!(declaration.kind, SemanticTokenKind::Variable);
        let defined = token_at(&tokens, nth(SOURCE, "MAX", 1));
        assert_eq!(defined.kind, SemanticTokenKind::Variable);
        let read = token_at(&tokens, nth(SOURCE, "MAX", 2));
        assert_eq!(read.kind, SemanticTokenKind::Variable);
    }

    #[test]
    fn resolved_names_agree_with_navigation() {
        const LIB: &str = "module lib;\npublic struct Point { x: i32 }\npublic enum Shape { Circle }\npublic func origin() -> Point { Point { x: 0 } }\n";
        const MAIN: &str = "module lib::main;\nuse lib::Point;\nuse lib::origin;\nuse lib::Shape::Circle;\nfunc main(value: Point) -> Point { let made = origin(); Point { x: value.x } }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let lib = open(&mut host, &path("/ws/lib.sl"), LIB, 1);
        let main = open(&mut host, &path("/ws/main.sl"), MAIN, 1);
        host.set_project(Project {
            packages: vec![package("app", &[lib, main], false)],
            primary: 0,
        })
        .expect("the project is valid");
        let snapshot = host.snapshot();
        let tokens = semantic(&host, main);
        for token in &tokens {
            if !matches!(
                token.kind,
                SemanticTokenKind::Type
                    | SemanticTokenKind::Function
                    | SemanticTokenKind::Method
                    | SemanticTokenKind::EnumMember
            ) {
                continue;
            }
            let name = &MAIN[token.range.start as usize..token.range.end as usize];
            if matches!(name, "i32" | "Self") {
                continue;
            }
            let target = snapshot
                .definition(main, token.range.start, &CancellationToken::new())
                .expect("analysis succeeds")
                .unwrap_or_else(|| {
                    panic!(
                        "`{name}` at {} does not navigate: {tokens:?}",
                        token.range.start
                    )
                });
            assert_eq!(
                target.file,
                if name == "main" { main } else { lib },
                "`{name}` points at the wrong file"
            );
        }
    }

    #[test]
    fn shorthand_receivers_stay_parameters_and_real_self_is_a_type() {
        const SOURCE: &str = "struct Counter { hits: i32 }\n\\
            impl Counter {\n\\
              func read(self) -> i32 { self.hits }\n\\
              func bump(*mut self) -> Self { Self { hits: 0 } }\n\\
            }\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        assert_eq!(
            at(SOURCE, &tokens, "self) -> i32").kind,
            SemanticTokenKind::Parameter
        );
        assert!(
            at(SOURCE, &tokens, "self) -> i32")
                .modifiers
                .contains(TokenModifiers::DEFINITION)
        );
        assert_eq!(
            at(SOURCE, &tokens, "self) -> Self").kind,
            SemanticTokenKind::Parameter
        );
        assert_eq!(
            at(SOURCE, &tokens, "Self { Self").kind,
            SemanticTokenKind::Type
        );
        assert_eq!(
            at(SOURCE, &tokens, "Self { hits").kind,
            SemanticTokenKind::Type
        );
        assert_eq!(
            at(SOURCE, &tokens, "Self { hits").modifiers,
            TokenModifiers::NONE
        );
        assert!(
            tokens
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start),
            "{tokens:?}"
        );
    }

    #[test]
    fn a_region_name_is_a_type_parameter() {
        const SOURCE: &str = "func first<'a>(view: *'a i32) -> *'a i32 {\n    view\n}\nfunc main() -> i32 {\n    let data = 12;\n    *first(&data)\n}\n";
        let (host, file) = host_with(SOURCE);
        let tokens = semantic(&host, file);
        let regions: Vec<_> = tokens
            .iter()
            .filter(|token| &SOURCE[token.range.start as usize..token.range.end as usize] == "'a")
            .collect();
        assert_eq!(regions.len(), 3, "{tokens:?}");
        for region in regions {
            assert_eq!(region.kind, SemanticTokenKind::TypeParameter);
        }
        assert!(
            tokens
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start),
            "{tokens:?}"
        );
    }

    #[test]
    fn broken_input_produces_valid_ranges() {
        for source in ["func broken(", "struct {", "use ", "/* unterminated"] {
            let (host, file) = host_with(source);
            let tokens = semantic(&host, file);
            let len = source.len() as u32;
            assert!(
                tokens.iter().all(|token| token.range.end <= len),
                "{source}"
            );
            assert!(
                tokens
                    .windows(2)
                    .all(|pair| pair[0].range.end <= pair[1].range.start),
                "{source}"
            );
        }
    }

    #[test]
    fn an_empty_file_has_no_tokens() {
        let (host, file) = host_with("");
        assert!(semantic(&host, file).is_empty());
    }

    #[test]
    fn a_cancelled_request_is_an_answer() {
        let (host, file) = host_with(SYNTAX);
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            host.snapshot().semantic_tokens(file, &token),
            Err(crate::Cancelled::Requested)
        );
    }
}
