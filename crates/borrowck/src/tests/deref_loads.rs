//! References loaded from and stored into memory.
//!
//! A reference read through a pointer carries only the loans that could have
//! been stored at that location. It must not keep every loan in the body alive.

use super::support::{check_clean, check_errors};

#[test]
fn a_reference_loaded_from_memory_does_not_extend_unrelated_loans() {
    check_clean(
        r#"struct Formatter { value: i32 }
struct Message { literal: *str, holes: *[usize] }
func touch(formatter: *mut Formatter, index: usize) {
  (*formatter).value += index as i32;
}
func f(message: *Message) -> i32 {
  let mut formatter = Formatter { value: 0 };
  let literal = (*message).literal;
  let mut index: usize = 0;
  while index < (*message).holes.len() {
    let _ = literal.len();
    touch(&mut formatter, index);
    index += 1;
  }
  formatter.value
}
"#,
    );
}

#[test]
fn a_reference_copied_out_of_another_reference_does_not_alias_unrelated_loans() {
    check_clean(
        r#"struct Holder { value: i32 }

func probe(self: **[i32]) {
  let items: *[i32] = *self;
  let mut holder = Holder { value: 0 };
  let pointer = &mut holder;
  let item = &items[0];
  let _ = pointer;
  let _ = item;
}
"#,
    );
}

#[test]
fn a_loaded_slice_does_not_alias_a_live_receiver_loan() {
    check_clean(
        r#"struct Formatter { value: i32 }

struct List {
  formatter: *mut Formatter,
  count: usize,
}

impl Formatter {
  func list(self: *mut Formatter) -> List {
    List { formatter: self, count: 0 }
  }
}

impl List {
  func element<T>(self: *mut List, value: *T) -> i32 {
    let _ = value;
    (*self).count += 1;
    0
  }

  func finish(self: *mut List) -> i32 {
    (*self).count as i32
  }
}

func probe(self: **[i32]) {
  let items: *[i32] = *self;
  let mut formatter = Formatter { value: 0 };
  let mut list = formatter.list();
  list.element::<i32>(&items[0]);
  list.finish();
}
"#,
    );
}

#[test]
fn a_fresh_local_can_be_initialized_after_a_nested_deref_borrow() {
    check_clean(
        r#"struct Spec { value: i32 }
impl Spec { func copy(self: *Spec) -> Spec { Spec { value: (*self).value } } }
struct Hole { spec: Spec }
struct Message { holes: *[Hole] }
func read(message: *Message, index: usize) -> i32 {
  let spec = (*message).holes[index].spec.copy();
  spec.value
}
"#,
    );
}

#[test]
fn returning_a_reference_loaded_from_a_parameter_is_allowed() {
    check_clean(
        r#"func f(pointer: **i32) -> *i32 {
  *pointer
}
"#,
    );
}

#[test]
fn a_reference_stored_through_a_pointer_cannot_escape() {
    let fixture = check_errors(
        r#"func f(pointer: *mut *i32) -> *i32 {
  let value = 1;
  *pointer = &value;
  *pointer
}
"#,
    );
    fixture.expect("E5004", "local");
}

#[test]
fn storing_a_local_reference_externally_is_rejected_at_the_store() {
    let fixture = check_errors(
        r#"func f(pointer: *mut *i32) -> i32 {
  let mut value = 1;
  *pointer = &value;
  value = 2;
  value
}
"#,
    );
    fixture.expect("E5004", "local");
    assert_eq!(fixture.diagnostics().len(), 1);
}

#[test]
fn storing_through_a_pointer_to_a_local_updates_the_local_reference() {
    check_clean(
        r#"func f() -> i32 {
  let mut value = 1;
  let mut holder: *i32 = &value;
  let pointer = &mut holder;
  *pointer = &value;
  *holder
}
"#,
    );
}
