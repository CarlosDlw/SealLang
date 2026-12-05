//! The values that cross the host boundary.
//!
//! Text, integers, and booleans. Nothing else crosses: no Rust type, no address,
//! no borrow. A handle travels as an integer word, which is why the kernel
//! validates the kind of every handle before reading a table.

/// One argument or result of a host operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostValue {
    /// An unsigned integer, including a packed handle.
    Usize(u64),
    /// A signed integer wider than the handle word.
    ///
    /// A handle never crosses as one of these: it travels as a `Usize`, which is
    /// why the kernel checks each operation's declared kind before reading a
    /// table.
    Int(i128),
    /// An unsigned integer wider than the handle word.
    UInt(u128),
    /// A boolean.
    Bool(bool),
    /// A Unicode scalar value.
    Char(char),
    /// Text the operation produced.
    Text(String),
}

impl HostValue {
    /// Returns the kind name a diagnostic uses for this value.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Usize(_) => "usize",
            Self::Int(_) => "i128",
            Self::UInt(_) => "u128",
            Self::Bool(_) => "bool",
            Self::Char(_) => "char",
            Self::Text(_) => "text",
        }
    }

    /// Returns the integer, when this is one.
    pub fn as_usize(&self) -> Option<u64> {
        match self {
            Self::Usize(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the signed integer, when this is one.
    pub fn as_int(&self) -> Option<i128> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the unsigned integer, when this is one.
    pub fn as_uint(&self) -> Option<u128> {
        match self {
            Self::UInt(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the character, when this is one.
    pub fn as_char(&self) -> Option<char> {
        match self {
            Self::Char(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the boolean, when this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the text, when this is text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::HostValue;

    #[test]
    fn accessors_accept_only_their_own_kind() {
        assert_eq!(HostValue::Usize(7).as_usize(), Some(7));
        assert_eq!(HostValue::Bool(true).as_bool(), Some(true));
        assert_eq!(HostValue::Text("a".to_owned()).as_text(), Some("a"));
        assert_eq!(HostValue::Int(-7).as_int(), Some(-7));
        assert_eq!(HostValue::UInt(7).as_uint(), Some(7));
        assert_eq!(HostValue::Char('x').as_char(), Some('x'));
        assert_eq!(HostValue::Usize(7).as_bool(), None);
        assert_eq!(HostValue::Bool(true).as_usize(), None);
        assert_eq!(HostValue::Usize(7).as_text(), None);
        assert_eq!(HostValue::Int(-7).as_uint(), None);
        assert_eq!(HostValue::Char('x').as_int(), None);
    }

    #[test]
    fn kinds_are_named() {
        assert_eq!(HostValue::Usize(0).kind_name(), "usize");
        assert_eq!(HostValue::Bool(false).kind_name(), "bool");
        assert_eq!(HostValue::Int(0).kind_name(), "i128");
        assert_eq!(HostValue::UInt(0).kind_name(), "u128");
        assert_eq!(HostValue::Char('x').kind_name(), "char");
        assert_eq!(HostValue::Text(String::new()).kind_name(), "text");
    }
}
