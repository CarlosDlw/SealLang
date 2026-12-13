//! The cursor over a rope against the cursor over a vector.
//!
//! A cursor used to own the stream's top-level handles, and every operation was
//! arithmetic on that vector: a position, a length, a slice for `rest`. The cursor
//! now names a stream and a position, and the kernel resolves one position
//! through the stream's tree. The observable behaviour has to be the same, so this
//! module keeps a reference cursor — the vector version, written out in full — and
//! drives both through the same script, comparing every answer.

use crate::tests::support::{Fixture, integer, lex, word};
use crate::value::HostValue;

/// The cursor a stream's vector of handles would give, written out in full.
///
/// This is the pre-rope implementation: the handles and a position. It is here so
/// the tests compare against a second implementation instead of against the
/// answers of the one under test.
struct Reference {
    /// The stream's top-level handles, in order.
    handles: Vec<u64>,
    /// How many of them the cursor passed.
    position: usize,
}

impl Reference {
    /// Opens a cursor at the start of the stream.
    fn new(handles: Vec<u64>) -> Self {
        Self {
            handles,
            position: 0,
        }
    }

    /// Returns the token at the cursor.
    fn peek(&self) -> Option<u64> {
        self.handles.get(self.position).copied()
    }

    /// Moves past one token.
    fn bump(&mut self) -> Option<u64> {
        let handle = self.peek()?;
        self.position += 1;
        Some(handle)
    }

    /// Moves to `mark`, when it is within the stream.
    fn reset(&mut self, mark: usize) -> bool {
        if mark > self.handles.len() {
            return false;
        }
        self.position = mark;
        true
    }

    /// Moves `count` tokens forward, when it stays within the stream.
    fn advance(&mut self, count: usize) -> Option<usize> {
        let position = self.position.checked_add(count)?;
        if position > self.handles.len() {
            return None;
        }
        self.position = position;
        Some(position)
    }

    /// Returns the tokens the cursor has not passed.
    fn rest(&self) -> Vec<u64> {
        self.handles[self.position..].to_vec()
    }

    /// Returns whether the cursor passed every token.
    fn is_eof(&self) -> bool {
        self.position >= self.handles.len()
    }
}

/// Returns the token at the cursor, when the cursor is not at the end.
fn peek_of(kernel: &mut crate::kernel::Kernel<'_>, cursor: u64) -> Option<u64> {
    match crate::tests::support::call(kernel, "cursor.peek", &[HostValue::Usize(cursor)]) {
        Ok(HostValue::Usize(handle)) => Some(handle),
        Ok(other) => panic!("`cursor.peek` did not return a handle: {other:?}"),
        Err(_) => None,
    }
}

/// Moves the cursor one token, when it is not at the end.
fn bump_of(kernel: &mut crate::kernel::Kernel<'_>, cursor: u64) -> Option<u64> {
    match crate::tests::support::call(kernel, "cursor.bump", &[HostValue::Usize(cursor)]) {
        Ok(HostValue::Usize(handle)) => Some(handle),
        Ok(other) => panic!("`cursor.bump` did not return a handle: {other:?}"),
        Err(_) => None,
    }
}

/// Returns the handles a stream holds, one by one.
fn handles_of(kernel: &mut crate::kernel::Kernel<'_>, stream: u64) -> Vec<u64> {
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
fn the_rope_cursor_answers_what_the_vector_cursor_answers() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // A group in the middle makes the stream more than a flat list of leaves, and
    // a nested group inside it makes `rest` have to slice through the tree.
    let inner = lex(&mut kernel, "x y");
    let group = word(&mut kernel, "token.group", &[HostValue::Usize(inner)]);
    let head = lex(&mut kernel, "a b c");
    let with_group = word(
        &mut kernel,
        "token.concat",
        &[HostValue::Usize(head), HostValue::Usize(group)],
    );
    let tail = lex(&mut kernel, "d e");
    let stream = word(
        &mut kernel,
        "token.concat",
        &[HostValue::Usize(with_group), HostValue::Usize(tail)],
    );
    let cursor = word(&mut kernel, "cursor.new", &[HostValue::Usize(stream)]);
    let mut reference = Reference::new(handles_of(&mut kernel, stream));

    // The script walks forward, rewinds, jumps past the end, and asks for the rest
    // at several positions. Every step is applied to both cursors.
    let mut seed = 0x1234_5678_u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        seed >> 33
    };
    for _ in 0..300 {
        match next() % 6 {
            0 => {
                let ours = peek_of(&mut kernel, cursor);
                assert_eq!(ours, reference.peek(), "peek agrees");
            }
            1 => {
                let ours = bump_of(&mut kernel, cursor);
                assert_eq!(ours, reference.bump(), "bump agrees");
            }
            2 => {
                let mark = word(&mut kernel, "cursor.mark", &[HostValue::Usize(cursor)]);
                assert_eq!(
                    mark, reference.position as u64,
                    "a mark is the position the cursor passed"
                );
                // Rewind to the mark: both must accept it, and neither may move.
                let ours = word(
                    &mut kernel,
                    "cursor.reset",
                    &[HostValue::Usize(cursor), HostValue::Usize(mark)],
                );
                assert_eq!(ours, mark);
                assert!(reference.reset(mark as usize));
            }
            3 => {
                let count = next() % 4;
                let ours = crate::tests::support::call(
                    &mut kernel,
                    "cursor.advance",
                    &[HostValue::Usize(cursor), HostValue::Usize(count)],
                );
                match reference.advance(count as usize) {
                    Some(position) => assert_eq!(
                        ours.expect("an advance within the stream is accepted"),
                        HostValue::Usize(position as u64)
                    ),
                    None => assert!(ours.is_err(), "an advance past the end is refused"),
                }
            }
            4 => {
                let ours = crate::tests::support::boolean(
                    &mut kernel,
                    "cursor.is_eof",
                    &[HostValue::Usize(cursor)],
                );
                assert_eq!(
                    ours,
                    reference.is_eof(),
                    "the end of the stream is the same end"
                );
            }
            _ => {
                let rest = word(&mut kernel, "cursor.rest", &[HostValue::Usize(cursor)]);
                assert_eq!(
                    handles_of(&mut kernel, rest),
                    reference.rest(),
                    "`rest` returns what the cursor has not passed"
                );
            }
        }
        // The cursor's own position is the reference's, whatever the step was.
        let position = word(&mut kernel, "cursor.mark", &[HostValue::Usize(cursor)]);
        assert_eq!(
            position, reference.position as u64,
            "the two cursors are at the same position"
        );
    }
}

#[test]
fn a_fork_leaves_the_parent_where_it_was() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a b c");
    let cursor = word(&mut kernel, "cursor.new", &[HostValue::Usize(stream)]);
    let fork = word(&mut kernel, "cursor.fork", &[HostValue::Usize(cursor)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(fork)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(fork)]);
    assert_eq!(
        word(&mut kernel, "cursor.mark", &[HostValue::Usize(fork)]),
        2,
        "the fork walked two tokens"
    );
    assert_eq!(
        word(&mut kernel, "cursor.mark", &[HostValue::Usize(cursor)]),
        0,
        "the cursor did not move with its fork"
    );
    let first = word(&mut kernel, "cursor.peek", &[HostValue::Usize(fork)]);
    let source = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(2)],
    );
    assert_eq!(first, source, "the fork is over the same tokens");
}
