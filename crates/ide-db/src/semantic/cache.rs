//! The revision-bound cache of compact semantic values.
//!
//! One cache belongs to one immutable database state. The database replaces the
//! whole cache when an edit changes its inputs, so a snapshot keeps the cache of
//! the revision it observes and a new revision never sees a stale value.
//!
//! Entries are bounded by file and package count and by an accounted byte size.
//! The byte size is an estimate of the retained strings, keys, and vectors; it
//! exists to keep a pathological package from pinning unbounded memory, not to
//! match an allocator's exact bookkeeping.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use seal_metrics::Counter;
use seal_vfs::{FileId, TextRange};

use super::{
    CallFacts, DeclKey, ExpressionFacts, FileSemantics, GenericArgumentFacts, ItemFacts,
    LocalFacts, MemberFacts, MethodFacts, PackageSemantics, ReturnFacts, SemanticSnapshot,
    SignatureFacts, SignatureParameterFacts,
};

/// The default number of cached file snapshots.
const FILE_CAPACITY: usize = 16;

/// The default number of cached package facts.
const PACKAGE_CAPACITY: usize = 8;

/// The default number of cached rendered constant values.
const VALUE_CAPACITY: usize = 8;

/// The accounted bytes all cached values may retain.
const BYTE_CAPACITY: usize = 32 * 1024 * 1024;

/// The observable size and hit count of a [`SemanticCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SemanticCacheStats {
    /// The number of file snapshots currently retained.
    pub files: usize,
    /// The number of package fact sets currently retained.
    pub packages: usize,
    /// The accounted bytes of all retained values.
    pub bytes: usize,
    /// The number of lookups that found a value.
    pub hits: u64,
}

/// A bounded cache of semantic snapshots for one revision.
#[derive(Debug, Default)]
pub struct SemanticCache {
    state: Mutex<State>,
    hits: AtomicU64,
}

#[derive(Debug, Default)]
struct State {
    files: VecDeque<FileId>,
    file_entries: HashMap<FileId, Cached<SemanticSnapshot>>,
    packages: VecDeque<usize>,
    package_entries: HashMap<usize, Cached<PackageSemantics>>,
    value_order: VecDeque<(FileId, DeclKey)>,
    values: HashMap<(FileId, DeclKey), Cached<String>>,
    bytes: usize,
}

#[derive(Debug)]
struct Cached<T> {
    value: Arc<T>,
    bytes: usize,
}

impl SemanticCache {
    /// Creates an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a cached file snapshot and records the hit.
    pub fn file(&self, file: FileId) -> Option<Arc<SemanticSnapshot>> {
        let mut state = self.state.lock().ok()?;
        let Some(entry) = state.file_entries.get(&file) else {
            seal_metrics::increment(Counter::CacheMisses);
            return None;
        };
        let value = Arc::clone(&entry.value);
        touch(&mut state.files, file);
        drop(state);
        self.hits.fetch_add(1, Ordering::Relaxed);
        seal_metrics::increment(Counter::CacheHits);
        Some(value)
    }

    /// Inserts a file snapshot, evicting the least recently used entry.
    pub fn insert_file(&self, file: FileId, value: Arc<SemanticSnapshot>) {
        let bytes = snapshot_size(&value);
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(previous) = state.file_entries.remove(&file) {
            state.bytes = state.bytes.saturating_sub(previous.bytes);
            state.files.retain(|candidate| *candidate != file);
        }
        state.bytes = state.bytes.saturating_add(bytes);
        state.files.push_back(file);
        state.file_entries.insert(file, Cached { value, bytes });
        while state.files.len() > FILE_CAPACITY {
            let Some(evicted) = state.files.pop_front() else {
                break;
            };
            if let Some(entry) = state.file_entries.remove(&evicted) {
                state.bytes = state.bytes.saturating_sub(entry.bytes);
            }
        }
        evict_to_byte_cap(&mut state);
    }

    /// Returns cached package facts and records the hit.
    pub fn package(&self, package: usize) -> Option<Arc<PackageSemantics>> {
        let mut state = self.state.lock().ok()?;
        let Some(entry) = state.package_entries.get(&package) else {
            seal_metrics::increment(Counter::CacheMisses);
            return None;
        };
        let value = Arc::clone(&entry.value);
        touch(&mut state.packages, package);
        drop(state);
        self.hits.fetch_add(1, Ordering::Relaxed);
        seal_metrics::increment(Counter::CacheHits);
        Some(value)
    }

    /// Inserts package facts, evicting the least recently used entry.
    pub fn insert_package(&self, package: usize, value: Arc<PackageSemantics>) {
        let bytes = package_size(&value);
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(previous) = state.package_entries.remove(&package) {
            state.bytes = state.bytes.saturating_sub(previous.bytes);
            state.packages.retain(|candidate| *candidate != package);
        }
        state.bytes = state.bytes.saturating_add(bytes);
        state.packages.push_back(package);
        state
            .package_entries
            .insert(package, Cached { value, bytes });
        while state.packages.len() > PACKAGE_CAPACITY {
            let Some(evicted) = state.packages.pop_front() else {
                break;
            };
            if let Some(entry) = state.package_entries.remove(&evicted) {
                state.bytes = state.bytes.saturating_sub(entry.bytes);
            }
        }
        evict_to_byte_cap(&mut state);
    }

    /// Returns a cached rendered value and records the hit.
    pub fn value(&self, file: FileId, key: DeclKey) -> Option<String> {
        let mut state = self.state.lock().ok()?;
        let Some(entry) = state.values.get(&(file, key)) else {
            seal_metrics::increment(Counter::CacheMisses);
            return None;
        };
        let value = entry.value.as_ref().clone();
        touch(&mut state.value_order, (file, key));
        drop(state);
        self.hits.fetch_add(1, Ordering::Relaxed);
        seal_metrics::increment(Counter::CacheHits);
        Some(value)
    }

    /// Inserts a rendered value, evicting the least recently used entry.
    pub fn insert_value(&self, file: FileId, key: DeclKey, value: String) {
        let bytes = std::mem::size_of::<String>() + value.capacity();
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(previous) = state.values.remove(&(file, key)) {
            state.bytes = state.bytes.saturating_sub(previous.bytes);
            state
                .value_order
                .retain(|candidate| *candidate != (file, key));
        }
        state.bytes = state.bytes.saturating_add(bytes);
        state.value_order.push_back((file, key));
        state.values.insert(
            (file, key),
            Cached {
                value: Arc::new(value),
                bytes,
            },
        );
        while state.value_order.len() > VALUE_CAPACITY {
            let Some(evicted) = state.value_order.pop_front() else {
                break;
            };
            if let Some(entry) = state.values.remove(&evicted) {
                state.bytes = state.bytes.saturating_sub(entry.bytes);
            }
        }
        evict_to_byte_cap(&mut state);
    }

    /// Returns the current size and hit count.
    pub fn stats(&self) -> SemanticCacheStats {
        let state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        SemanticCacheStats {
            files: state.file_entries.len(),
            packages: state.package_entries.len(),
            bytes: state.bytes,
            hits: self.hits.load(Ordering::Relaxed),
        }
    }
}

fn evict_to_byte_cap(state: &mut State) {
    while state.bytes > BYTE_CAPACITY {
        if let Some(evicted) = state.files.pop_front() {
            if let Some(entry) = state.file_entries.remove(&evicted) {
                state.bytes = state.bytes.saturating_sub(entry.bytes);
            }
            continue;
        }
        if let Some(evicted) = state.packages.pop_front() {
            if let Some(entry) = state.package_entries.remove(&evicted) {
                state.bytes = state.bytes.saturating_sub(entry.bytes);
            }
            continue;
        }
        let Some(evicted) = state.value_order.pop_front() else {
            break;
        };
        if let Some(entry) = state.values.remove(&evicted) {
            state.bytes = state.bytes.saturating_sub(entry.bytes);
        }
    }
}

fn touch<T: PartialEq + Copy>(order: &mut VecDeque<T>, value: T) {
    if let Some(index) = order.iter().position(|candidate| *candidate == value) {
        order.remove(index);
    }
    order.push_back(value);
}

fn snapshot_size(snapshot: &SemanticSnapshot) -> usize {
    // The package is accounted by its own cache entry. Counting it here too
    // would multiply a large package by every cached file snapshot.
    std::mem::size_of::<SemanticSnapshot>() + file_size(&snapshot.file)
}

fn package_size(package: &PackageSemantics) -> usize {
    std::mem::size_of::<PackageSemantics>()
        + package
            .items()
            .map(|(key, facts)| {
                std::mem::size_of_val(key) + std::mem::size_of_val(facts) + item_size(facts)
            })
            .sum::<usize>()
}

fn callable_size(callable: &SignatureFacts) -> usize {
    std::mem::size_of::<SignatureFacts>()
        + callable.header.capacity()
        + callable
            .parameters
            .iter()
            .map(|parameter| {
                std::mem::size_of::<SignatureParameterFacts>()
                    + parameter.name.as_ref().map_or(0, String::capacity)
                    + parameter.ty.capacity()
            })
            .sum::<usize>()
        + callable.return_ty.as_ref().map_or(0, String::capacity)
}

fn item_size(facts: &ItemFacts) -> usize {
    facts.name.capacity()
        + facts.signature.as_ref().map_or(0, String::capacity)
        + facts.callable.as_ref().map_or(0, callable_size)
        + facts.return_ty.as_ref().map_or(0, String::capacity)
        + facts.ty.as_ref().map_or(0, String::capacity)
        + facts
            .generics
            .iter()
            .map(|value| value.capacity())
            .sum::<usize>()
        + facts.members.iter().map(member_size).sum::<usize>()
        + facts.cfg.as_ref().map_or(0, String::capacity)
        + facts.deprecation.as_ref().map_or(0, deprecation_size)
        + facts
            .traits
            .iter()
            .map(|value| value.capacity())
            .sum::<usize>()
        + facts
            .supertraits
            .iter()
            .map(|value| value.capacity())
            .sum::<usize>()
        + facts.deref_target.as_ref().map_or(0, String::capacity)
}

fn member_size(member: &MemberFacts) -> usize {
    std::mem::size_of::<MemberFacts>()
        + member.name.capacity()
        + member.ty.as_ref().map_or(0, String::capacity)
        + member.signature.as_ref().map_or(0, String::capacity)
        + member.callable.as_ref().map_or(0, callable_size)
        + member.cfg.as_ref().map_or(0, String::capacity)
        + member.deprecation.as_ref().map_or(0, deprecation_size)
        + member.return_ty.as_ref().map_or(0, String::capacity)
        + member
            .params
            .iter()
            .map(|param| param.name.capacity() + param.ty.capacity())
            .sum::<usize>()
        + member.generics.iter().map(String::capacity).sum::<usize>()
        + member.fields.iter().map(member_size).sum::<usize>()
}

fn deprecation_size(deprecation: &super::DeprecationFacts) -> usize {
    std::mem::size_of::<super::DeprecationFacts>()
        + deprecation.since.capacity()
        + deprecation.note.as_ref().map_or(0, String::capacity)
        + deprecation.replacement.as_ref().map_or(0, String::capacity)
}

fn file_size(file: &FileSemantics) -> usize {
    std::mem::size_of::<FileSemantics>()
        + file.methods().iter().map(method_size).sum::<usize>()
        + file
            .fields()
            .iter()
            .map(|field| field.name.capacity() + field.owner.capacity() + field.ty.capacity())
            .sum::<usize>()
        + file
            .variants()
            .iter()
            .map(|variant| variant.name.capacity())
            .sum::<usize>()
        + file.calls().iter().map(call_size).sum::<usize>()
        + file.locals().iter().map(local_size).sum::<usize>()
        + file.returns().iter().map(return_size).sum::<usize>()
        + file
            .expressions()
            .iter()
            .map(expression_size)
            .sum::<usize>()
}

fn method_size(method: &MethodFacts) -> usize {
    std::mem::size_of::<MethodFacts>()
        + method.name.capacity()
        + method.receiver.as_ref().map_or(0, String::capacity)
        + method.arguments.iter().map(String::capacity).sum::<usize>()
        + method.return_ty.as_ref().map_or(0, String::capacity)
        + method
            .substitutions
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + method
            .parameter_names
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + method.argument_ranges.capacity() * std::mem::size_of::<TextRange>()
        + method
            .generic_arguments
            .iter()
            .map(generic_argument_size)
            .sum::<usize>()
}

fn call_size(call: &CallFacts) -> usize {
    std::mem::size_of::<CallFacts>()
        + call.name.capacity()
        + call.arguments.iter().map(String::capacity).sum::<usize>()
        + call.return_ty.as_ref().map_or(0, String::capacity)
        + call
            .substitutions
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + call
            .parameter_names
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + call.argument_ranges.capacity() * std::mem::size_of::<TextRange>()
        + call
            .generic_arguments
            .iter()
            .map(generic_argument_size)
            .sum::<usize>()
}

fn generic_argument_size(argument: &GenericArgumentFacts) -> usize {
    std::mem::size_of::<GenericArgumentFacts>()
        + argument.parameter.capacity()
        + argument.ty.capacity()
}

fn return_size(fact: &ReturnFacts) -> usize {
    std::mem::size_of::<ReturnFacts>() + fact.ty.as_ref().map_or(0, String::capacity)
}

fn local_size(local: &LocalFacts) -> usize {
    std::mem::size_of::<LocalFacts>()
        + local.name.capacity()
        + local.scope.capacity()
        + local.ty.as_ref().map_or(0, String::capacity)
        + local.callable.as_ref().map_or(0, callable_size)
        + local.declared_ty.as_ref().map_or(0, String::capacity)
        + local.uses.capacity() * std::mem::size_of::<TextRange>()
}

fn expression_size(expression: &ExpressionFacts) -> usize {
    std::mem::size_of::<ExpressionFacts>()
        + expression.ty.as_ref().map_or(0, String::capacity)
        + expression.callable.as_ref().map_or(0, callable_size)
        + expression.cast_from.as_ref().map_or(0, String::capacity)
        + expression.literal.as_ref().map_or(0, String::capacity)
        + expression.operation.as_ref().map_or(0, String::capacity)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_symbol::Interner;
    use seal_vfs::{Change, ChangeBatch, FileId, TextRange, Vfs, VfsPath};

    use super::{BYTE_CAPACITY, FILE_CAPACITY, PACKAGE_CAPACITY, SemanticCache};
    use crate::semantic::{
        DeclKey, FileSemantics, ItemKey, PackageSemantics, ReturnFacts, ReturnKind,
        SemanticSnapshot,
    };

    fn files(count: usize) -> Vec<FileId> {
        let vfs = Vfs::new();
        let mut batch = ChangeBatch::new();
        let mut paths = Vec::new();
        for index in 0..count {
            let path = VfsPath::parse(format!("/ws/cache{index}.sl")).expect("path parses");
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from("func main() {}"),
                version: 1,
            });
            paths.push(path);
        }
        let change = vfs.apply(&batch);
        paths
            .iter()
            .map(|path| change.vfs.file_id(path).expect("the file exists"))
            .collect()
    }

    #[test]
    fn file_and_package_counts_evict_the_oldest() {
        let cache = SemanticCache::new();
        for file in files(50) {
            cache.insert_file(file, Arc::new(SemanticSnapshot::empty()));
        }
        let stats = cache.stats();
        assert_eq!(stats.files, FILE_CAPACITY, "{stats:?}");
        assert!(stats.bytes > 0);

        for package in 0..50 {
            cache.insert_package(package, Arc::new(PackageSemantics::default()));
        }
        let stats = cache.stats();
        assert_eq!(stats.packages, PACKAGE_CAPACITY, "{stats:?}");
        assert!(stats.bytes <= BYTE_CAPACITY, "{stats:?}");
    }

    #[test]
    fn fact_bytes_cover_new_vectors_and_strings() {
        let cache = SemanticCache::new();
        let ids = files(8);
        let text = "x".repeat(5 * 1024 * 1024);
        for file in &ids {
            let fact = ReturnFacts {
                range: TextRange::new(0, 1),
                position: 0,
                ty: Some(text.clone()),
                ty_key: None,
                declared: false,
                kind: ReturnKind::Function,
                generated: false,
            };
            let snapshot = SemanticSnapshot {
                package: Arc::new(PackageSemantics::default()),
                file: Arc::new(FileSemantics::test_with_returns(vec![fact])),
            };
            cache.insert_file(*file, Arc::new(snapshot));
        }
        let stats = cache.stats();
        assert!(stats.bytes <= BYTE_CAPACITY, "{stats:?}");
        assert!(stats.files < ids.len(), "{stats:?}");
        assert!(cache.file(ids[0]).is_none());
        assert!(cache.file(*ids.last().expect("a file")).is_some());
    }

    #[test]
    fn byte_capacity_evicts_the_oldest_values() {
        let cache = SemanticCache::new();
        let file = files(1)[0];
        let interner = Interner::new();
        let keys: Vec<DeclKey> = (0..8)
            .map(|ordinal| {
                DeclKey::from_item(ItemKey {
                    file,
                    kind: seal_def::DefKind::Const,
                    name: interner.intern(&format!("VALUE_{ordinal}")),
                    ordinal,
                })
            })
            .collect();
        let value = "x".repeat(5 * 1024 * 1024);
        for key in &keys {
            cache.insert_value(file, *key, value.clone());
        }
        let stats = cache.stats();
        assert!(stats.bytes <= BYTE_CAPACITY, "{stats:?}");
        assert!(cache.value(file, keys[0]).is_none());
        assert!(cache.value(file, keys[1]).is_none());
        assert_eq!(cache.value(file, keys[7]), Some(value));
    }
}
