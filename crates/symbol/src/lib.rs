//! Interned strings.
//!
//! Comparing identifiers by text is common in a compiler and expensive for long
//! names. [`Interner`] stores each distinct string once and returns a
//! [`Symbol`], a `Copy` `u32` handle whose equality is integer equality.
//!
//! # Lifetime and stability
//!
//! Interned strings are intentionally leaked for the lifetime of the process.
//! This is the same trade-off rustc makes: compilers are short-lived processes,
//! and leaking removes every lifetime from the hot path. Consequently a
//! [`Symbol`] is only meaningful inside the process that created it and must
//! never be serialized directly; persist `resolve(symbol)` instead.
//!
//! The predefined symbols are interned first, in the order of
//! [`PredefinedSymbol::ALL`], so their numeric values are stable for a given
//! symbol-table layout. Removing or reordering an entry is an ABI change: append
//! only.

#![warn(missing_docs)]

use std::cell::RefCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;
use std::sync::{Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use seal_hash::{FxHashMap, FxHasher};

/// A compact, interned string handle.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(NonZeroU32);

impl Symbol {
    /// The symbol for the empty string.
    ///
    /// This is always index `0`, because [`PredefinedSymbol::Empty`] is the first
    /// predefined symbol.
    pub const EMPTY: Self = Self(match NonZeroU32::new(1) {
        Some(raw) => raw,
        None => unreachable!(),
    });

    /// Returns the dense zero-based table index.
    #[inline]
    pub const fn index(self) -> usize {
        self.0.get() as usize - 1
    }

    /// Creates a symbol from a dense zero-based table index.
    ///
    /// # Panics
    ///
    /// Panics if `index` is `u32::MAX` or larger. The interner refuses to create
    /// such symbols, so reaching this panic indicates an internal invariant
    /// violation.
    #[inline]
    pub fn from_index(index: usize) -> Self {
        match u32::try_from(index)
            .ok()
            .and_then(|index| index.checked_add(1))
        {
            Some(raw) => match NonZeroU32::new(raw) {
                Some(raw) => Self(raw),
                None => panic!("symbol index {index} exceeds the symbol table capacity"),
            },
            None => panic!("symbol index {index} exceeds the symbol table capacity"),
        }
    }
}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Symbol({})", self.index())
    }
}

/// A compact handle for one hygiene context.
///
/// Every token and every name carries a syntax context. Source code uses
/// [`SyntaxContextId::ROOT`]; a macro expansion allocates one context per
/// expansion, and the tokens it emits carry that context. The handle is opaque:
/// the mapping from a context to its definition site and mark lives in the
/// expansion engine (`seal-expand`), not in this crate, because only the
/// expansion phase owns that table and this crate is used by every phase.
///
/// The numeric value is dense and process-local. It must never be serialized
/// directly; persist expansion traces instead.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SyntaxContextId(NonZeroU32);

impl SyntaxContextId {
    /// The context of source code.
    ///
    /// This is index `0`, matching [`Symbol::EMPTY`]'s convention so that the
    /// "no expansion" case survives in an `Option` without extra storage.
    pub const ROOT: Self = Self(match NonZeroU32::new(1) {
        Some(raw) => raw,
        None => unreachable!(),
    });

    /// Returns the dense zero-based table index.
    #[inline]
    pub const fn index(self) -> usize {
        self.0.get() as usize - 1
    }

    /// Creates a context from a dense zero-based table index.
    ///
    /// # Panics
    ///
    /// Panics if `index` is `u32::MAX` or larger. The hygiene table refuses to
    /// allocate such a context, so reaching this panic indicates an internal
    /// invariant violation.
    #[inline]
    pub fn from_index(index: usize) -> Self {
        match u32::try_from(index)
            .ok()
            .and_then(|index| index.checked_add(1))
        {
            Some(raw) => match NonZeroU32::new(raw) {
                Some(raw) => Self(raw),
                None => panic!("syntax context index {index} exceeds the context table capacity"),
            },
            None => panic!("syntax context index {index} exceeds the context table capacity"),
        }
    }

    /// Returns `true` for [`SyntaxContextId::ROOT`].
    #[inline]
    pub const fn is_root(self) -> bool {
        self.0.get() == 1
    }
}

impl fmt::Debug for SyntaxContextId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            f.write_str("SyntaxContextId(root)")
        } else {
            write!(f, "SyntaxContextId({})", self.index())
        }
    }
}

/// Strings the compiler needs before it has parsed anything.
///
/// The declaration order is part of the symbol-table ABI. Append new entries at
/// the end.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum PredefinedSymbol {
    /// The empty string.
    Empty,
    /// `main`
    Main,
    /// `true`
    True,
    /// `false`
    False,
    /// `bool`
    Bool,
    /// `char`
    Char,
    /// `str`
    Str,
    /// `i8`
    I8,
    /// `i16`
    I16,
    /// `i32`
    I32,
    /// `i64`
    I64,
    /// `i128`
    I128,
    /// `isize`
    Isize,
    /// `u8`
    U8,
    /// `u16`
    U16,
    /// `u32`
    U32,
    /// `u64`
    U64,
    /// `u128`
    U128,
    /// `usize`
    Usize,
    /// `f32`
    F32,
    /// `f64`
    F64,
}

impl PredefinedSymbol {
    /// All predefined symbols, in table order.
    pub const ALL: [Self; 21] = [
        Self::Empty,
        Self::Main,
        Self::True,
        Self::False,
        Self::Bool,
        Self::Char,
        Self::Str,
        Self::I8,
        Self::I16,
        Self::I32,
        Self::I64,
        Self::I128,
        Self::Isize,
        Self::U8,
        Self::U16,
        Self::U32,
        Self::U64,
        Self::U128,
        Self::Usize,
        Self::F32,
        Self::F64,
    ];

    /// Returns the interned text of this symbol.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "",
            Self::Main => "main",
            Self::True => "true",
            Self::False => "false",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::Str => "str",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Usize => "usize",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    /// Returns the dense table index of this symbol.
    ///
    /// Because the interner interned [`PredefinedSymbol::ALL`] in order, the
    /// index is the position in that array.
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Main => 1,
            Self::True => 2,
            Self::False => 3,
            Self::Bool => 4,
            Self::Char => 5,
            Self::Str => 6,
            Self::I8 => 7,
            Self::I16 => 8,
            Self::I32 => 9,
            Self::I64 => 10,
            Self::I128 => 11,
            Self::Isize => 12,
            Self::U8 => 13,
            Self::U16 => 14,
            Self::U32 => 15,
            Self::U64 => 16,
            Self::U128 => 17,
            Self::Usize => 18,
            Self::F32 => 19,
            Self::F64 => 20,
        }
    }

    /// Returns the corresponding [`Symbol`].
    #[inline]
    pub fn symbol(self) -> Symbol {
        Symbol::from_index(self.index())
    }
}

/// How many cache shards the interner keeps.
///
/// A shard is a copy of the text-to-symbol answers of one hash bucket. Sixteen
/// buckets are enough that workers interning different names rarely meet on the
/// same lock, and few enough that the whole cache still fits in a page.
const SHARDS: usize = 16;

/// The authoritative table: text to symbol, and symbol to text.
struct Table {
    map: FxHashMap<&'static str, Symbol>,
    strings: Vec<&'static str>,
}

/// The answers one thread already saw, so a repeat costs no lock at all.
///
/// Every answer the interner gives is final: a text keeps its symbol and a
/// symbol keeps its text for as long as the interner lives. That makes the cache
/// impossible to stale, and a thread that interns the same names again — a macro
/// run over a five-hundred-field item does exactly that — answers from its own
/// memory instead of a lock every other worker is also taking.
///
/// The key carries the interner's identity, because two interners in one process
/// (a test suite has hundreds) number their symbols independently.
#[derive(Default)]
struct LocalCache {
    /// Text to the interner and symbol it belongs to.
    ///
    /// The text is the map key, so a lookup with the caller's borrow probes
    /// without a copy; the interner is the value's first half, so a text two
    /// interners both hold is answered correctly for each.
    interned: FxHashMap<&'static str, (u64, Symbol)>,
    resolved: FxHashMap<(u64, u32), &'static str>,
}

thread_local! {
    /// This thread's answers, one cache for the whole process.
    static LOCAL: RefCell<LocalCache> = RefCell::new(LocalCache::default());
}

/// The identity counter, so no two interners ever share a cache key.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A thread-safe string interner.
///
/// Interning a text the table already holds is the common case by far: a lexer
/// interns every identifier once, and every later reader only asks for the same
/// answer. A repeat is answered from the calling thread's own cache; a text the
/// thread has not seen yet is answered from one of [`SHARDS`] cache buckets, so a
/// worker takes the lock of its bucket instead of one lock for the whole table.
///
/// A text the table does not hold yet takes the table exclusively, because a
/// symbol's index is the position of its text and every worker must see the same
/// mapping. That path runs once per distinct text, not once per lookup.
///
/// Resolving copies the leaked `&'static str` out of the table under a shared
/// lock and releases it immediately, so resolved strings can be held across
/// arbitrary work.
pub struct Interner {
    id: u64,
    shards: [Mutex<FxHashMap<&'static str, Symbol>>; SHARDS],
    table: RwLock<Table>,
}

impl fmt::Debug for Interner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interner")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl Default for Interner {
    fn default() -> Self {
        Self::new()
    }
}

impl Interner {
    /// Creates an interner containing every [`PredefinedSymbol`].
    pub fn new() -> Self {
        let mut table = Table {
            map: FxHashMap::default(),
            strings: Vec::with_capacity(PredefinedSymbol::ALL.len()),
        };
        for predefined in PredefinedSymbol::ALL {
            let text = predefined.as_str();
            // The table is empty apart from the symbols added in this loop, so
            // the index is exactly the predefined index.
            debug_assert_eq!(table.strings.len(), predefined.index());
            let symbol = Symbol::from_index(table.strings.len());
            table.strings.push(text);
            table.map.insert(text, symbol);
        }
        let interner = Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            shards: std::array::from_fn(|_| Mutex::new(FxHashMap::default())),
            table: RwLock::new(table),
        };
        for predefined in PredefinedSymbol::ALL {
            interner.publish(predefined.as_str(), predefined.symbol());
        }
        interner
    }

    /// Interns `text` and returns its symbol, creating it if necessary.
    ///
    /// # Panics
    ///
    /// Panics if the table would need more than `u32::MAX - 1` symbols. That is
    /// an internal capacity invariant, not user input validation.
    pub fn intern(&self, text: &str) -> Symbol {
        if let Some(symbol) = self.cached(text) {
            return symbol;
        }
        let (symbol, published) = {
            let mut table = self.write();
            match table.map.get(text) {
                Some(&symbol) => (symbol, table.strings[symbol.index()]),
                None => {
                    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
                    let symbol = Symbol::from_index(table.strings.len());
                    table.strings.push(leaked);
                    table.map.insert(leaked, symbol);
                    (symbol, leaked)
                }
            }
        };
        // The table holds the text now, so the answer belongs in the bucket
        // every later lookup of the same text reads.
        self.publish(published, symbol);
        symbol
    }

    /// Returns the text of `symbol`.
    ///
    /// # Panics
    ///
    /// Panics if `symbol` did not come from this interner's symbol space. Symbols
    /// from another [`Interner`] are a programming error; the check is exact
    /// because table indices are dense.
    pub fn resolve(&self, symbol: Symbol) -> &'static str {
        let key = (self.id, symbol.index() as u32);
        if let Some(text) = LOCAL.with(|cache| cache.borrow().resolved.get(&key).copied()) {
            return text;
        }
        let inner = self.read();
        let text = match inner.strings.get(symbol.index()) {
            Some(text) => *text,
            None => panic!(
                "symbol {:?} is not present in this interner (len {})",
                symbol,
                inner.strings.len()
            ),
        };
        drop(inner);
        LOCAL.with(|cache| cache.borrow_mut().resolved.insert(key, text));
        text
    }

    /// Returns `Some(symbol)` if `text` is already interned.
    pub fn lookup(&self, text: &str) -> Option<Symbol> {
        self.read().map.get(text).copied()
    }

    /// Returns the number of interned strings, including predefined symbols.
    pub fn len(&self) -> usize {
        self.read().strings.len()
    }

    /// Returns the bucket a text belongs to.
    fn shard(&self, text: &str) -> &Mutex<FxHashMap<&'static str, Symbol>> {
        let mut hasher = FxHasher::default();
        text.hash(&mut hasher);
        &self.shards[(hasher.finish() as usize) % SHARDS]
    }

    /// Returns the symbol of a text this thread already interned.
    fn cached(&self, text: &str) -> Option<Symbol> {
        if let Some((id, symbol)) = LOCAL.with(|cache| cache.borrow().interned.get(text).copied())
            && id == self.id
        {
            return Some(symbol);
        }
        let hit = {
            let bucket = self
                .shard(text)
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            bucket
                .get_key_value(text)
                .map(|(text, symbol)| (*text, *symbol))
        };
        if let Some((text, symbol)) = hit {
            // The text's symbol is final, so the thread may keep it.
            self.remember(text, symbol);
        }
        hit.map(|(_, symbol)| symbol)
    }

    /// Records one text-to-symbol answer in its bucket and this thread's cache.
    fn publish(&self, text: &'static str, symbol: Symbol) {
        self.shard(text)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(text, symbol);
        self.remember(text, symbol);
    }

    /// Records one text-to-symbol answer for the calling thread alone.
    fn remember(&self, text: &'static str, symbol: Symbol) {
        LOCAL.with(|cache| {
            cache.borrow_mut().interned.insert(text, (self.id, symbol));
        });
    }

    /// Returns `true` if the interner holds no strings. A fresh interner always
    /// holds the predefined symbols, so this is always `false` in practice; it
    /// exists to satisfy the collection convention.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the symbol for a predefined string.
    pub fn predefined(&self, predefined: PredefinedSymbol) -> Symbol {
        predefined.symbol()
    }

    fn read(&self) -> RwLockReadGuard<'_, Table> {
        // A panic while holding the lock cannot leave the table in an invalid
        // state: every mutation is completed before any panicking operation.
        self.table.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Table> {
        self.table.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::{Interner, PredefinedSymbol, Symbol, SyntaxContextId};

    #[test]
    fn predefined_symbols_have_stable_indices() {
        let interner = Interner::new();
        for predefined in PredefinedSymbol::ALL {
            let symbol = interner.intern(predefined.as_str());
            assert_eq!(symbol, predefined.symbol());
            assert_eq!(symbol.index(), predefined.index());
            assert_eq!(interner.resolve(symbol), predefined.as_str());
        }
        assert_eq!(PredefinedSymbol::Empty.symbol(), Symbol::EMPTY);
        assert_eq!(interner.resolve(Symbol::EMPTY), "");
    }

    #[test]
    fn interning_is_deduplicated() {
        let interner = Interner::new();
        let first = interner.intern("alpha");
        let second = interner.intern("alpha");
        let third = interner.intern("beta");
        assert_eq!(first, second);
        assert_ne!(first, third);
        assert_eq!(interner.lookup("alpha"), Some(first));
        assert_eq!(interner.lookup("gamma"), None);
    }

    #[test]
    fn distinct_strings_get_distinct_symbols() {
        let interner = Interner::new();
        let symbols: Vec<_> = (0..1000)
            .map(|index| interner.intern(&format!("name{index}")))
            .collect();
        for (index, symbol) in symbols.iter().enumerate() {
            assert_eq!(interner.resolve(*symbol), format!("name{index}"));
        }
        let mut sorted = symbols.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), symbols.len());
    }

    #[test]
    fn resolved_strings_survive_later_interning() {
        let interner = Interner::new();
        let symbol = interner.intern("stable");
        let text = interner.resolve(symbol);
        for index in 0..100 {
            interner.intern(&format!("filler{index}"));
        }
        assert_eq!(text, "stable");
        assert_eq!(interner.resolve(symbol), "stable");
    }

    #[test]
    fn empty_string_is_interned_once() {
        let interner = Interner::new();
        assert_eq!(interner.intern(""), Symbol::EMPTY);
        assert_eq!(interner.resolve(Symbol::EMPTY), "");
    }

    #[test]
    fn symbol_option_has_no_overhead() {
        assert_eq!(
            std::mem::size_of::<Option<Symbol>>(),
            std::mem::size_of::<Symbol>()
        );
        assert_eq!(std::mem::size_of::<Symbol>(), 4);
    }

    #[test]
    fn syntax_context_root_is_index_zero() {
        assert_eq!(SyntaxContextId::ROOT.index(), 0);
        assert_eq!(SyntaxContextId::from_index(0), SyntaxContextId::ROOT);
        assert!(SyntaxContextId::ROOT.is_root());
        assert!(!SyntaxContextId::from_index(1).is_root());
        assert_eq!(SyntaxContextId::from_index(1).index(), 1);
    }

    #[test]
    fn syntax_context_is_a_four_byte_handle() {
        assert_eq!(std::mem::size_of::<SyntaxContextId>(), 4);
        assert_eq!(
            std::mem::size_of::<Option<SyntaxContextId>>(),
            std::mem::size_of::<SyntaxContextId>()
        );
    }

    #[test]
    fn syntax_context_indices_are_dense_and_distinct() {
        let mut seen = std::collections::BTreeSet::new();
        for index in 0..1024 {
            let context = SyntaxContextId::from_index(index);
            assert_eq!(context.index(), index);
            assert!(seen.insert(context));
        }
    }

    #[test]
    fn syntax_context_debug_marks_the_root() {
        assert_eq!(
            format!("{:?}", SyntaxContextId::ROOT),
            "SyntaxContextId(root)"
        );
        assert_eq!(
            format!("{:?}", SyntaxContextId::from_index(7)),
            "SyntaxContextId(7)"
        );
    }

    #[test]
    fn interning_is_thread_safe_and_canonical() {
        let interner = std::sync::Arc::new(Interner::new());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let interner = std::sync::Arc::clone(&interner);
            handles.push(std::thread::spawn(move || {
                let mut symbols = Vec::new();
                for index in 0..100 {
                    symbols.push(interner.intern(&format!("shared{index}")));
                }
                symbols
            }));
        }
        let results: Vec<Vec<Symbol>> = handles
            .into_iter()
            .map(|handle| handle.join().expect("worker thread must not panic"))
            .collect();
        for window in results.windows(2) {
            assert_eq!(window[0], window[1]);
        }
        assert_eq!(interner.len(), PredefinedSymbol::ALL.len() + 100);
    }

    #[test]
    #[should_panic(expected = "not present in this interner")]
    fn resolving_a_foreign_symbol_panics() {
        let first = Interner::new();
        let second = Interner::new();
        let symbol = first.intern("only-in-first");
        let _ = second.resolve(symbol);
    }
}
