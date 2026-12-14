//! The diagnostics of one entry.
//!
//! A run reports diagnostics as a side effect, and a hit has to report the same
//! ones: a cached build whose diagnostics differ from a fresh build is not a
//! cache, it is a different compiler. Every field the emitter reads is written
//! here — level, code, lint, message, labels, notes, helps, suggestions and the
//! expansion note — so replaying the stored diagnostics through the session
//! produces the same output, warnings included.
//!
//! A code or a lint is written as its name and read back through the registry
//! that defines it. A name this compiler does not know is [`super::Error`], never
//! a diagnostic with a missing code: an entry written by another build is a miss.

use seal_diagnostics::{Applicability, Diagnostic, ExpansionInfo, LabelStyle, Level, Suggestion};
use seal_span::SourceMap;

use super::Error;
use super::files::{FileTable, Files, read_span, write_span};
use super::wire::{Reader, Writer};

/// Writes the diagnostic block.
pub(super) fn write_diagnostics(
    writer: &mut Writer,
    diagnostics: &[Diagnostic],
    files: &mut Files,
    source_map: &SourceMap,
) -> Result<(), Error> {
    writer.length(diagnostics.len());
    for diagnostic in diagnostics {
        writer.u8(level_tag(diagnostic.level()));
        match diagnostic.code() {
            Some(code) => {
                writer.u8(1);
                writer.str(code.as_str());
            }
            None => writer.u8(0),
        }
        match diagnostic.lint() {
            Some(lint) => {
                writer.u8(1);
                writer.str(lint);
            }
            None => writer.u8(0),
        }
        writer.str(diagnostic.message());
        writer.length(diagnostic.labels().len());
        for label in diagnostic.labels() {
            write_span(writer, label.span, files, source_map)?;
            writer.str(&label.message);
            writer.u8(style_tag(label.style));
        }
        write_texts(writer, diagnostic.notes());
        write_texts(writer, diagnostic.helps());
        writer.length(diagnostic.suggestions().len());
        for suggestion in diagnostic.suggestions() {
            writer.str(&suggestion.message);
            writer.u8(applicability_tag(suggestion.applicability));
            writer.length(suggestion.replacements.len());
            for (span, text) in &suggestion.replacements {
                write_span(writer, *span, files, source_map)?;
                writer.str(text);
            }
        }
        match diagnostic.expansion() {
            Some(info) => {
                writer.u8(1);
                writer.u64(info.rule as u64);
                writer.u32(info.mark);
                match info.parent {
                    Some(parent) => {
                        writer.u8(1);
                        writer.u32(parent);
                    }
                    None => writer.u8(0),
                }
                write_span(writer, info.call_site, files, source_map)?;
            }
            None => writer.u8(0),
        }
    }
    Ok(())
}

/// Reads the diagnostic block.
pub(super) fn read_diagnostics(
    bytes: &[u8],
    files: &FileTable,
    source_map: &SourceMap,
) -> Result<Vec<Diagnostic>, Error> {
    let mut reader = Reader::new(bytes);
    let count = reader.length()?;
    // A diagnostic is at least a level, two presence bytes, a message length and
    // the expansion flag.
    super::check_count(&reader, count, 14)?;
    let mut diagnostics = Vec::with_capacity(count);
    for _ in 0..count {
        let level = read_level(reader.u8()?)?;
        let code = read_code(&mut reader)?;
        let lint = read_lint(&mut reader)?;
        let mut diagnostic = Diagnostic::new(level, reader.str()?);
        if let Some(code) = code {
            diagnostic = diagnostic.with_code(code);
        }
        if let Some(lint) = lint {
            diagnostic = diagnostic.with_lint(lint);
        }
        let labels = reader.length()?;
        super::check_count(&reader, labels, 10)?;
        for _ in 0..labels {
            let span = read_span(&mut reader, files, source_map)?;
            let message = reader.str()?.to_owned();
            let style = read_style(reader.u8()?)?;
            diagnostic = diagnostic.with_label(span, message, style);
        }
        for note in read_texts(&mut reader)? {
            diagnostic = diagnostic.with_note(note);
        }
        for help in read_texts(&mut reader)? {
            diagnostic = diagnostic.with_help(help);
        }
        let suggestions = reader.length()?;
        super::check_count(&reader, suggestions, 10)?;
        for _ in 0..suggestions {
            let message = reader.str()?.to_owned();
            let applicability = read_applicability(reader.u8()?)?;
            let count = reader.length()?;
            super::check_count(&reader, count, 12)?;
            let mut replacements = Vec::with_capacity(count);
            for _ in 0..count {
                let span = read_span(&mut reader, files, source_map)?;
                replacements.push((span, reader.str()?.to_owned()));
            }
            diagnostic = diagnostic.with_suggestion(Suggestion {
                message,
                applicability,
                replacements,
            });
        }
        if reader.u8()? == 1 {
            let rule = reader.u64()? as usize;
            let mark = reader.u32()?;
            let parent = match reader.u8()? {
                0 => None,
                1 => Some(reader.u32()?),
                _ => return Err(Error::Corrupt("an expansion parent is not a flag")),
            };
            let call_site = read_span(&mut reader, files, source_map)?;
            diagnostic = diagnostic.with_expansion(ExpansionInfo {
                rule,
                mark,
                parent,
                call_site,
            });
        }
        diagnostics.push(diagnostic);
    }
    if !reader.at_end() {
        return Err(Error::Corrupt("the diagnostic block has trailing bytes"));
    }
    Ok(diagnostics)
}

/// Writes a list of strings.
fn write_texts(writer: &mut Writer, texts: &[String]) {
    writer.length(texts.len());
    for text in texts {
        writer.str(text);
    }
}

/// Reads a list of strings.
fn read_texts(reader: &mut Reader<'_>) -> Result<Vec<String>, Error> {
    let count = reader.length()?;
    super::check_count(reader, count, 4)?;
    let mut texts = Vec::with_capacity(count);
    for _ in 0..count {
        texts.push(reader.str()?.to_owned());
    }
    Ok(texts)
}

/// Reads a diagnostic code and resolves it against the registry.
fn read_code(reader: &mut Reader<'_>) -> Result<Option<seal_diagnostics::DiagCode>, Error> {
    match reader.u8()? {
        0 => Ok(None),
        1 => {
            let text = reader.str()?;
            seal_error_codes::lookup(text)
                .map(|entry| Some(entry.diag_code()))
                .ok_or_else(|| Error::UnknownCode(text.to_owned()))
        }
        _ => Err(Error::Corrupt("a diagnostic's code presence is not a flag")),
    }
}

/// Reads a lint name and resolves it against the registry.
fn read_lint(reader: &mut Reader<'_>) -> Result<Option<&'static str>, Error> {
    match reader.u8()? {
        0 => Ok(None),
        1 => {
            let text = reader.str()?;
            seal_diagnostics::known_lint(text)
                .map(Some)
                .ok_or_else(|| Error::UnknownLint(text.to_owned()))
        }
        _ => Err(Error::Corrupt("a diagnostic's lint presence is not a flag")),
    }
}

/// Returns the byte that names `level`.
fn level_tag(level: Level) -> u8 {
    match level {
        Level::Bug => 0,
        Level::Fatal => 1,
        Level::Error => 2,
        Level::Warning => 3,
        Level::Note => 4,
        Level::Help => 5,
    }
}

/// Reads a level byte.
fn read_level(tag: u8) -> Result<Level, Error> {
    match tag {
        0 => Ok(Level::Bug),
        1 => Ok(Level::Fatal),
        2 => Ok(Level::Error),
        3 => Ok(Level::Warning),
        4 => Ok(Level::Note),
        5 => Ok(Level::Help),
        _ => Err(Error::Corrupt(
            "a diagnostic's level is not one this format knows",
        )),
    }
}

/// Returns the byte that names `style`.
fn style_tag(style: LabelStyle) -> u8 {
    match style {
        LabelStyle::Primary => 0,
        LabelStyle::Secondary => 1,
    }
}

/// Reads a label style byte.
fn read_style(tag: u8) -> Result<LabelStyle, Error> {
    match tag {
        0 => Ok(LabelStyle::Primary),
        1 => Ok(LabelStyle::Secondary),
        _ => Err(Error::Corrupt(
            "a label's style is not one this format knows",
        )),
    }
}

/// Returns the byte that names `applicability`.
fn applicability_tag(applicability: Applicability) -> u8 {
    match applicability {
        Applicability::MachineApplicable => 0,
        Applicability::MaybeIncorrect => 1,
        Applicability::HasPlaceholders => 2,
    }
}

/// Reads an applicability byte.
fn read_applicability(tag: u8) -> Result<Applicability, Error> {
    match tag {
        0 => Ok(Applicability::MachineApplicable),
        1 => Ok(Applicability::MaybeIncorrect),
        2 => Ok(Applicability::HasPlaceholders),
        _ => Err(Error::Corrupt(
            "a suggestion's applicability is not one this format knows",
        )),
    }
}
