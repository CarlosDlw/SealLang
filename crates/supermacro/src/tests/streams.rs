//! Streams as ropes.
//!
//! A stream is a tree that shares its children, so a join is one node and a slice
//! is one node. These tests pin the properties that make that safe: whatever tree
//! a macro builds flattens to the sequence a vector of the same pieces holds, the
//! tree stays shallow however many joins it took, and a respan changes where the
//! tokens report without changing what they are.

use crate::kernel::Kernel;
use crate::stream::MAX_STREAM_DEPTH;
use crate::tests::support::{Fixture, integer, lex, word};
use crate::value::HostValue;

/// A small deterministic generator, so a failing case is reproducible.
struct Rng(u64);

impl Rng {
    /// Returns the next number in the sequence.
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// Returns a number in `0..bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// Joins two streams and returns the new handle.
fn concat(kernel: &mut Kernel<'_>, left: u64, right: u64) -> u64 {
    word(
        kernel,
        "token.concat",
        &[HostValue::Usize(left), HostValue::Usize(right)],
    )
}

/// Slices a stream and returns the new handle.
fn slice(kernel: &mut Kernel<'_>, stream: u64, start: u64, end: u64) -> u64 {
    word(
        kernel,
        "token.slice",
        &[
            HostValue::Usize(stream),
            HostValue::Usize(start),
            HostValue::Usize(end),
        ],
    )
}

/// Returns the handles a stream holds, one by one.
fn handles_of(kernel: &mut Kernel<'_>, stream: u64) -> Vec<u64> {
    let len = integer(kernel, "token.len", &[HostValue::Usize(stream)]);
    (0..len)
        .map(|index| {
            word(
                kernel,
                "token.at",
                &[HostValue::Usize(stream), HostValue::Usize(index)],
            )
        })
        .collect()
}

#[test]
fn a_random_tree_of_joins_and_slices_flattens_like_a_vector() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let pieces = ["a b", "c", "d e f", "g", "h i", "j k l m", "n", "o p q"];
    // The leaves, and the handles each one holds; the model is the list a vector
    // of the same pieces would hold.
    let mut streams: Vec<(u64, Vec<u64>)> = Vec::new();
    for piece in pieces {
        let handle = lex(&mut kernel, piece);
        let held = handles_of(&mut kernel, handle);
        streams.push((handle, held));
    }
    let mut rng = Rng(0x5ea1_2e01);
    for _ in 0..200 {
        let left = rng.below(streams.len() as u64) as usize;
        let right = rng.below(streams.len() as u64) as usize;
        let (left_handle, left_held) = streams[left].clone();
        let (right_handle, right_held) = streams[right].clone();
        if rng.below(2) == 0 {
            let joined = concat(&mut kernel, left_handle, right_handle);
            let mut held = left_held;
            held.extend(right_held);
            streams.push((joined, held));
        } else {
            let len = left_held.len() as u64;
            if len == 0 {
                continue;
            }
            let start = rng.below(len + 1);
            let end = start + rng.below(len - start + 1);
            let sliced = slice(&mut kernel, left_handle, start, end);
            streams.push((sliced, left_held[start as usize..end as usize].to_vec()));
        }
    }
    for (handle, held) in streams {
        assert_eq!(
            handles_of(&mut kernel, handle),
            held,
            "a tree flattens to the handles a vector of the same pieces holds"
        );
    }
}

#[test]
fn a_hundred_thousand_joins_stay_shallow_and_flat() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let piece = lex(&mut kernel, "x");
    let mut joined = piece;
    for _ in 0..100_000 {
        joined = concat(&mut kernel, joined, piece);
    }
    let depth = kernel.stream_depth(HostValue::Usize(joined));
    assert!(
        depth.is_some_and(|depth| depth <= MAX_STREAM_DEPTH),
        "a rope collapses before it grows past its bound, found {depth:?}"
    );
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(joined)]),
        100_001,
        "every join is in the stream"
    );
    let flat = handles_of(&mut kernel, joined);
    assert_eq!(flat.len(), 100_001);
    assert!(
        flat.iter().all(|handle| *handle == flat[0]),
        "every join repeated the one token"
    );
}

#[test]
fn a_hundred_thousand_slices_stay_shallow() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let source = lex(&mut kernel, "a b c d");
    let mut sliced = source;
    for _ in 0..100_000 {
        sliced = slice(&mut kernel, sliced, 0, 2);
    }
    let depth = kernel.stream_depth(HostValue::Usize(sliced));
    assert!(
        depth.is_some_and(|depth| depth <= MAX_STREAM_DEPTH),
        "a chain of slices collapses too, found {depth:?}"
    );
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(sliced)]),
        2,
        "the inner two tokens are what the chain names"
    );
}

/// Returns the span of the token at `index` of a stream, as a handle word.
fn span_at(kernel: &mut Kernel<'_>, stream: u64, index: u64) -> u64 {
    let handle = word(
        kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(index)],
    );
    word(kernel, "token.span", &[HostValue::Usize(handle)])
}

#[test]
fn a_respanned_stream_reports_the_chosen_span_and_keeps_its_tokens() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a (b c)");
    // The span of the second token is a real range in the source the stream was
    // lexed from, so a token that reports there is unmistakable.
    let chosen = span_at(&mut kernel, stream, 1);
    let start = integer(&mut kernel, "span.start", &[HostValue::Usize(chosen)]);
    let respanned = word(
        &mut kernel,
        "token.respan",
        &[HostValue::Usize(stream), HostValue::Usize(chosen)],
    );
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(respanned)]),
        5,
        "respanning a stream keeps its top-level tokens"
    );
    let reported = span_at(&mut kernel, respanned, 0);
    assert_eq!(
        integer(&mut kernel, "span.start", &[HostValue::Usize(reported)]),
        start,
        "the respanned token reports at the span the macro chose"
    );
    let first = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(respanned), HostValue::Usize(0)],
    );
    let again = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(respanned), HostValue::Usize(0)],
    );
    assert_eq!(first, again, "a respan copy is cached, not remade");
    let respanned_group = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(respanned), HostValue::Usize(1)],
    );
    let original_group = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(1)],
    );
    let respanned_kind = integer(
        &mut kernel,
        "token.kind",
        &[HostValue::Usize(respanned_group)],
    );
    let original_kind = integer(
        &mut kernel,
        "token.kind",
        &[HostValue::Usize(original_group)],
    );
    assert_eq!(respanned_kind, original_kind, "the token is the same kind");
}

#[test]
fn a_respanned_group_reports_and_keeps_its_content() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let arguments = lex(&mut kernel, "b c");
    let group = word(&mut kernel, "token.group", &[HostValue::Usize(arguments)]);
    let chosen = span_at(&mut kernel, arguments, 1);
    let start = integer(&mut kernel, "span.start", &[HostValue::Usize(chosen)]);
    let respanned = word(
        &mut kernel,
        "token.respan",
        &[HostValue::Usize(group), HostValue::Usize(chosen)],
    );
    // Descending into the respanned group reads its content, which is respanned
    // with it: a token inside reports where the group reports.
    let cursor = word(&mut kernel, "cursor.new", &[HostValue::Usize(respanned)]);
    let delimited = word(&mut kernel, "cursor.delimited", &[HostValue::Usize(cursor)]);
    let inside = word(&mut kernel, "cursor.peek", &[HostValue::Usize(delimited)]);
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(inside)]);
    assert_eq!(
        integer(&mut kernel, "span.start", &[HostValue::Usize(span)]),
        start,
        "a token inside a respanned group reports at the chosen span"
    );
}
