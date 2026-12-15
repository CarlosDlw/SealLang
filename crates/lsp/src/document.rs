//! The addresses a client uses to name a document.
//!
//! A real file has a path, so its URI is the path. A generated document has
//! neither a path nor a file on disk: it exists because a macro call printed it,
//! and the only parts of it a client can resolve are the real file that holds
//! the outermost call and the offsets of the calls. This module is that
//! address: `seal-expansion:/<path>?at=<offset>:<index>[;<offset>:<index>]...`,
//! outermost call first.
//!
//! The address is not an identity. Two revisions can produce different text at
//! the same address, and an address can name nothing after an edit. A reader
//! therefore resolves it against the revision it holds and answers nothing when
//! the calls are not there, instead of showing another document's text.

use std::str::FromStr;

use lsp_types::Uri;
use seal_ide::ExpansionStep;
use seal_vfs::VfsPath;

/// The scheme of a generated document.
pub(crate) const SCHEME: &str = "seal-expansion";

/// The most calls one address may follow.
///
/// The nesting depth of an expansion is bounded by the macro host, so a longer
/// chain is a malformed address and not a deep document.
const MAX_STEPS: usize = 64;

/// The document a URI names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Address {
    /// A file the editor opened or the project loaded.
    Real(VfsPath),
    /// A document a chain of macro calls printed.
    Expansion(ExpansionAddress),
}

/// The calls that produced one generated document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExpansionAddress {
    /// The real file that holds the outermost call.
    pub path: VfsPath,
    /// The calls to follow, outermost first. Never empty.
    pub steps: Vec<ExpansionStep>,
}

/// Parses a document URI.
///
/// Returns `None` for a URI this server cannot address: another scheme, a
/// malformed path, or a chain that is empty or too long.
pub(crate) fn parse(uri: &str) -> Option<Address> {
    if let Some(rest) = uri.strip_prefix(SCHEME) {
        let rest = rest.strip_prefix(':')?;
        return parse_expansion(rest).map(Address::Expansion);
    }
    VfsPath::from_uri(uri).ok().map(Address::Real)
}

/// Builds the URI of a generated document.
///
/// `path` is the real file that holds the outermost call and `steps` are the
/// calls to follow. An empty chain names no document, so it answers `None`.
pub(crate) fn expansion_uri(path: &VfsPath, steps: &[ExpansionStep]) -> Option<Uri> {
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return None;
    }
    let mut query = String::from("?at=");
    for (position, step) in steps.iter().enumerate() {
        if position > 0 {
            query.push(';');
        }
        query.push_str(&format!("{}:{}", step.offset, step.index));
    }
    let text = format!("{SCHEME}:{}{query}", percent_encode_path(path.as_str()));
    Uri::from_str(&text).ok()
}

/// Returns the canonical text of an expansion address.
///
/// Two clients can write the same address with different escapes, and the
/// server keys a document by one text. Parsing and rebuilding the address is
/// what makes both spellings name the same document. Anything that is not an
/// expansion address answers `None`.
pub(crate) fn canonical(uri: &str) -> Option<String> {
    let Address::Expansion(address) = parse(uri)? else {
        return None;
    };
    expansion_uri(&address.path, &address.steps).map(|uri| uri.as_str().to_owned())
}

fn parse_expansion(rest: &str) -> Option<ExpansionAddress> {
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let path = percent_decode(path)?;
    // The path is the absolute path of the real file, so it starts at the root.
    if !path.starts_with('/') {
        return None;
    }
    let path = VfsPath::parse(path).ok()?;
    let query = query?;
    let at = query.split('&').find_map(|pair| pair.strip_prefix("at="))?;
    let mut steps = Vec::new();
    for step in at.split(';') {
        if steps.len() == MAX_STEPS {
            return None;
        }
        let (offset, index) = step.split_once(':')?;
        steps.push(ExpansionStep {
            offset: offset.parse().ok()?,
            index: index.parse().ok()?,
        });
    }
    if steps.is_empty() {
        return None;
    }
    Some(ExpansionAddress { path, steps })
}

/// Encodes one value so it can sit inside a URI or a command argument.
///
/// Everything outside the unreserved set is escaped, so a value cannot end the
/// component it is in or start another one.
pub(crate) fn percent_encode(input: &str) -> String {
    encode(input, false)
}

/// Encodes a path, keeping its separators.
///
/// A path is a sequence of components, so `/` stays as it is; every other
/// character that is not unreserved is escaped.
fn percent_encode_path(input: &str) -> String {
    encode(input, true)
}

fn encode(input: &str, keep_slash: bool) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && byte == b'/')
        {
            output.push(byte as char);
        } else {
            output.push('%');
            output.push_str(&format!("{byte:02X}"));
        }
    }
    output
}

/// Decodes a percent-encoded value.
///
/// Returns `None` for a truncated escape or one that is not hexadecimal, so a
/// malformed address is rejected instead of decoded into a different path.
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut position = 0;
    while position < bytes.len() {
        if bytes[position] == b'%' {
            let high = hex(bytes.get(position + 1)?)?;
            let low = hex(bytes.get(position + 2)?)?;
            output.push(high << 4 | low);
            position += 3;
        } else {
            output.push(bytes[position]);
            position += 1;
        }
    }
    String::from_utf8(output).ok()
}

fn hex(byte: &u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use seal_ide::ExpansionStep;
    use seal_vfs::VfsPath;

    use super::{
        Address, ExpansionAddress, canonical, expansion_uri, parse, percent_decode, percent_encode,
    };

    fn path(value: &str) -> VfsPath {
        VfsPath::parse(value).expect("the path parses")
    }

    #[test]
    fn a_real_file_uri_is_a_path() {
        assert_eq!(
            parse("file:///ws/src/main.sl"),
            Some(Address::Real(path("/ws/src/main.sl")))
        );
    }

    #[test]
    fn an_expansion_uri_round_trips() {
        let steps = [
            ExpansionStep {
                offset: 120,
                index: 0,
            },
            ExpansionStep {
                offset: 4,
                index: 1,
            },
        ];
        let uri = expansion_uri(&path("/ws/src/main.sl"), &steps).expect("the URI is built");
        assert_eq!(uri.as_str(), "seal-expansion:/ws/src/main.sl?at=120:0;4:1");
        assert_eq!(
            parse(uri.as_str()),
            Some(Address::Expansion(ExpansionAddress {
                path: path("/ws/src/main.sl"),
                steps: steps.to_vec(),
            }))
        );
    }

    #[test]
    fn a_path_with_spaces_and_queries_survives_the_round_trip() {
        let steps = [ExpansionStep {
            offset: 0,
            index: 0,
        }];
        let uri =
            expansion_uri(&path("/ws/my project/a?b#c.sl"), &steps).expect("the URI is built");
        assert!(
            !uri.as_str().contains(' '),
            "the URI holds no raw space: {}",
            uri.as_str()
        );
        assert_eq!(
            parse(uri.as_str()),
            Some(Address::Expansion(ExpansionAddress {
                path: path("/ws/my project/a?b#c.sl"),
                steps: steps.to_vec(),
            }))
        );
    }

    #[test]
    fn a_chain_that_names_nothing_is_rejected() {
        assert!(expansion_uri(&path("/ws/a.sl"), &[]).is_none());
        assert!(parse("seal-expansion:/ws/a.sl").is_none());
        assert!(parse("seal-expansion:/ws/a.sl?at=").is_none());
        assert!(parse("seal-expansion:/ws/a.sl?at=1").is_none());
        assert!(parse("seal-expansion:/ws/a.sl?at=x:0").is_none());
        assert!(parse("seal-expansion:/ws/a.sl?at=1:0;").is_none());
        assert!(parse("seal-expansion:ws/a.sl?at=1:0").is_none());
        assert!(parse("seal-expansion:/ws/%zz.sl?at=1:0").is_none());
        assert!(parse("other:/ws/a.sl").is_none());
    }

    #[test]
    fn a_chain_longer_than_the_nesting_bound_is_rejected() {
        let steps: Vec<ExpansionStep> = (0..65)
            .map(|offset| ExpansionStep { offset, index: 0 })
            .collect();
        assert!(expansion_uri(&path("/ws/a.sl"), &steps).is_none());
        let at = steps
            .iter()
            .map(|step| format!("{}:{}", step.offset, step.index))
            .collect::<Vec<_>>()
            .join(";");
        assert!(parse(&format!("seal-expansion:/ws/a.sl?at={at}")).is_none());
    }

    #[test]
    fn two_spellings_of_one_address_share_the_canonical_text() {
        let steps = [ExpansionStep {
            offset: 3,
            index: 0,
        }];
        let plain = expansion_uri(&path("/ws/a.sl"), &steps)
            .expect("the URI is built")
            .as_str()
            .to_owned();
        let spelled = "seal-expansion:/ws/%61.sl?at=3:0";
        assert_ne!(plain, spelled);
        assert_eq!(canonical(&plain).as_deref(), Some(plain.as_str()));
        assert_eq!(
            canonical(spelled).as_deref(),
            Some(plain.as_str()),
            "a different escape decodes to the same address"
        );
        assert!(canonical("file:///ws/a.sl").is_none());
        assert!(canonical("seal-expansion:/ws/a.sl").is_none());
    }

    #[test]
    fn an_encoded_value_cannot_end_its_component() {
        assert_eq!(percent_encode("a b?c#d"), "a%20b%3Fc%23d");
        assert_eq!(percent_encode("/ws/a.sl"), "%2Fws%2Fa.sl");
        assert_eq!(percent_decode("a%20b%3Fc%23d").as_deref(), Some("a b?c#d"));
        assert_eq!(percent_decode("%2Fws%2Fa.sl").as_deref(), Some("/ws/a.sl"));
        assert!(percent_decode("%2").is_none());
        assert!(percent_decode("%GG").is_none());
    }
}
