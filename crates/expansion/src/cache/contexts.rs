//! The syntax-context table of one entry.
//!
//! A token carries the context that decides which names it can see. The context
//! is a handle into the session's table, so it cannot be stored; what can be
//! stored is what the table interned it from: the definition site the macro body
//! resolves in, and the mark this expansion allocated.
//!
//! The engine below the cache owns that table, and the IDE owns another one, so
//! the cache asks for the two facts through a trait instead of reaching into a
//! kernel. A caller that cannot name a context does not get an entry with a
//! guessed context: [`ContextSource::key`] returns `None` and the encode fails,
//! which makes the invocation uncacheable instead of wrong.

use seal_expand::DefSite;
use seal_symbol::SyntaxContextId;

use super::Error;
use super::wire::{Reader, Writer};

/// What one syntax context was interned from.
///
/// Two contexts with the same definition site and the same mark are the same
/// context, so this pair is a context's identity across a process boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextKey {
    /// The module and file the macro body resolves in.
    pub site: DefSite,
    /// The mark the expansion allocated.
    pub mark: u32,
}

/// Answers what a syntax context was interned from.
pub trait ContextSource {
    /// Returns the definition site and mark behind `ctx`.
    ///
    /// `None` means the table cannot name this context, and the invocation is
    /// left uncached rather than stored with a context it made up.
    fn key(&self, ctx: SyntaxContextId) -> Option<ContextKey>;
}

/// Interns a stored context in the current session.
pub trait ContextSink {
    /// Returns the handle of `key` in this session, interning it when it is new.
    fn intern(&mut self, key: ContextKey) -> Option<SyntaxContextId>;
}

/// The contexts one entry refers to, numbered in the order they are first used.
#[derive(Default)]
pub(super) struct Contexts {
    keys: Vec<ContextKey>,
}

impl Contexts {
    /// Returns the table index of `key`, adding it when it is new.
    fn index(&mut self, key: ContextKey) -> u32 {
        if let Some(position) = self.keys.iter().position(|known| *known == key) {
            return position as u32;
        }
        self.keys.push(key);
        (self.keys.len() - 1) as u32
    }

    /// Reads a table and interns every context in `sink`.
    pub(super) fn read(
        bytes: &[u8],
        sink: &mut dyn ContextSink,
    ) -> Result<Vec<SyntaxContextId>, Error> {
        let mut reader = Reader::new(bytes);
        let count = reader.length()?;
        // A definition site is four integers and a mark is one more.
        super::check_count(&reader, count, 20)?;
        let mut handled = Vec::with_capacity(count);
        for _ in 0..count {
            let key = ContextKey {
                site: DefSite::new(reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?),
                mark: reader.u32()?,
            };
            let ctx = sink.intern(key).ok_or(Error::UninternableContext)?;
            handled.push(ctx);
        }
        if !reader.at_end() {
            return Err(Error::Corrupt("the context table has trailing bytes"));
        }
        Ok(handled)
    }
}

/// Names every token's context and returns the table index of each.
pub(super) fn name_contexts(
    tokens: &[seal_lexer::Token],
    source: &dyn ContextSource,
    table: &mut Contexts,
) -> Result<Vec<u32>, Error> {
    let mut indices = Vec::with_capacity(tokens.len());
    for token in tokens {
        let key = source.key(token.ctx).ok_or(Error::UnnameableContext)?;
        indices.push(table.index(key));
    }
    Ok(indices)
}

/// Writes the context table.
pub(super) fn write_contexts(writer: &mut Writer, table: &Contexts) {
    writer.length(table.keys.len());
    for key in &table.keys {
        writer.u32(key.site.package);
        writer.u32(key.site.instance);
        writer.u32(key.site.module);
        writer.u32(key.site.file);
        writer.u32(key.mark);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use seal_expand::DefSite;
    use seal_symbol::SyntaxContextId;

    use super::{ContextKey, ContextSink, ContextSource, Contexts};
    use super::{name_contexts, write_contexts};
    use crate::cache::wire::Writer;

    /// A table that journals every context it was asked about.
    #[derive(Default)]
    struct Table {
        by_ctx: HashMap<SyntaxContextId, ContextKey>,
        by_key: HashMap<ContextKey, SyntaxContextId>,
        next: u32,
    }

    impl Table {
        fn add(&mut self, key: ContextKey) -> SyntaxContextId {
            let ctx = SyntaxContextId::from_index(self.next as usize);
            self.next += 1;
            self.by_ctx.insert(ctx, key);
            self.by_key.insert(key, ctx);
            ctx
        }
    }

    impl ContextSource for Table {
        fn key(&self, ctx: SyntaxContextId) -> Option<ContextKey> {
            self.by_ctx.get(&ctx).copied()
        }
    }

    impl ContextSink for Table {
        fn intern(&mut self, key: ContextKey) -> Option<SyntaxContextId> {
            if let Some(ctx) = self.by_key.get(&key) {
                return Some(*ctx);
            }
            Some(self.add(key))
        }
    }

    fn key(mark: u32) -> ContextKey {
        ContextKey {
            site: DefSite::new(1, 2, 3, 4),
            mark,
        }
    }

    fn token(ctx: SyntaxContextId) -> seal_lexer::Token {
        seal_lexer::Token {
            kind: seal_lexer::TokenKind::Ident(seal_symbol::Symbol::from_index(0)),
            span: seal_span::Span::default(),
            preceded_by_newline: false,
            ctx,
        }
    }

    #[test]
    fn a_context_is_named_once_however_often_a_token_uses_it() {
        let mut table = Table::default();
        let first = table.add(key(1));
        let second = table.add(key(2));
        let tokens = [token(first), token(second), token(first)];
        let mut contexts = Contexts::default();
        let indices = name_contexts(&tokens, &table, &mut contexts).expect("a table");
        assert_eq!(indices, vec![0, 1, 0]);
    }

    #[test]
    fn a_context_the_table_cannot_name_leaves_the_invocation_uncached() {
        let table = Table::default();
        let tokens = [token(SyntaxContextId::from_index(7))];
        let mut contexts = Contexts::default();
        let error = name_contexts(&tokens, &table, &mut contexts).expect_err("no key");
        assert_eq!(
            error.to_string(),
            "a token's syntax context is not in the table that was handed in"
        );
    }

    #[test]
    fn interned_contexts_come_back_as_the_same_pairs() {
        let mut stored = Table::default();
        let first = stored.add(key(3));
        let tokens = [token(first)];
        let mut contexts = Contexts::default();
        name_contexts(&tokens, &stored, &mut contexts).expect("a table");
        let mut writer = Writer::new();
        write_contexts(&mut writer, &contexts);
        let bytes = writer.into_bytes();

        let mut current = Table::default();
        let handled = Contexts::read(&bytes, &mut current).expect("a table");
        assert_eq!(handled.len(), 1);
        assert_eq!(current.key(handled[0]), Some(key(3)));
    }
}
