//! A normalized item's tokens in the `ast1` encoding
//! (`docs/cartography-design.md` §4, steps 2–4).
//!
//! The item is rendered back to tokens with [`quote::ToTokens`]; whitespace
//! is not part of a token stream, so layout cannot matter.
//! [`Ast1Encoder`] owns the byte encoding; [`hash_encoded`](collective::cartography::ast1::hash_encoded) adds the domain
//! tag. Encodings concatenate, so a braced item (`impl`, `trait`, inline
//! `mod`) is encoded as its header (rendered with its members left out)
//! with its members' encodings spliced in: every token is rendered once.

use std::fmt::{Display, Write};

use collective::cartography::ast1::{Ast1Encoder, Ast1Error, Delimiter, GROUP_CLOSE_TAG, Spacing};
use collective::cartography::symbol::LineSpan;
use proc_macro2::{Delimiter as PmDelimiter, Spacing as PmSpacing, Span, TokenStream, TokenTree};

/// The encoding of `stream` and the lines it spans (an empty stream spans
/// the call site's, as `syn`'s `Spanned` gives).
///
/// # Errors
///
/// [`Ast1Error`] only for a token longer than `u32::MAX` bytes, which the
/// input cap rules out.
pub fn encode(stream: TokenStream) -> Result<(Vec<u8>, LineSpan), Ast1Error> {
    let mut feeder = Feeder::default();
    let lines = feeder.feed_top(stream)?.unwrap_or_else(|| {
        let span = Span::call_site();
        LineSpan {
            start: line(span.start().line),
            end: line(span.end().line),
        }
    });
    Ok((feeder.encoder.finish()?, lines))
}

/// A braced item rendered with its members left out: its encoding up to
/// (not including) the brace group's closing byte, ready for the members'
/// encodings and [`close`].
pub struct OpenHeader {
    /// The encoding so far.
    pub bytes: Vec<u8>,
    /// From the first token to the item's real closing brace.
    pub lines: LineSpan,
}

/// Encodes a braced item's header. `None` when the stream does not end in
/// a brace group, which never happens for the items the caller passes.
///
/// # Errors
///
/// As [`encode`].
pub fn encode_header(stream: TokenStream) -> Result<Option<OpenHeader>, Ast1Error> {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    let braced = matches!(
        tokens.last(),
        Some(TokenTree::Group(group)) if group.delimiter() == PmDelimiter::Brace
    );
    if !braced {
        return Ok(None);
    }
    let (mut bytes, lines) = encode(tokens.into_iter().collect())?;
    // The closing brace is the last byte; members go before it.
    bytes.pop();
    Ok(Some(OpenHeader { bytes, lines }))
}

/// Completes a header with its members' encodings (concatenated, in
/// order).
#[must_use]
pub fn close(mut header: Vec<u8>, members: &[u8]) -> Vec<u8> {
    header.extend_from_slice(members);
    header.push(GROUP_CLOSE_TAG);
    header
}

/// An encoder and one reusable buffer for token text, so writing an ident
/// or a literal allocates nothing.
#[derive(Default)]
struct Feeder {
    encoder: Ast1Encoder,
    text: String,
}

impl Feeder {
    /// Feeds the top level of a stream and returns the lines from its first
    /// token's start to its last token's end (what `syn`'s `Spanned` gives,
    /// without rendering the item a second time).
    fn feed_top(&mut self, stream: TokenStream) -> Result<Option<LineSpan>, Ast1Error> {
        let mut lines: Option<LineSpan> = None;
        for token in stream {
            let span = token.span();
            let end = line(span.end().line);
            match &mut lines {
                Some(lines) => lines.end = end,
                None => {
                    lines = Some(LineSpan {
                        start: line(span.start().line),
                        end,
                    });
                }
            }
            self.token(token)?;
        }
        Ok(lines)
    }

    /// Feeds a token stream depth first, consuming it. Recursion follows
    /// group nesting, which the bracket pre-check caps.
    fn feed(&mut self, stream: TokenStream) -> Result<(), Ast1Error> {
        stream.into_iter().try_for_each(|token| self.token(token))
    }

    fn token(&mut self, token: TokenTree) -> Result<(), Ast1Error> {
        match token {
            TokenTree::Ident(ident) => {
                self.render(&ident);
                self.encoder.ident(&self.text)
            }
            TokenTree::Punct(punct) => {
                self.encoder
                    .punct(punct.as_char(), spacing(punct.spacing()));
                Ok(())
            }
            TokenTree::Literal(literal) => {
                self.render(&literal);
                self.encoder.literal(&self.text)
            }
            TokenTree::Group(group) => {
                self.encoder.open_group(delimiter(group.delimiter()));
                let inner = group.stream();
                // Dropping the group leaves `inner` the only owner of its
                // tokens, so iterating it moves them instead of cloning each.
                drop(group);
                self.feed(inner)?;
                self.encoder.close_group()
            }
        }
    }

    fn render(&mut self, token: &impl Display) {
        self.text.clear();
        // Writing to a `String` cannot fail.
        let _ = write!(self.text, "{token}");
    }
}

/// `proc-macro2` lines are 1-based `usize`; the record keeps `u32`. A line
/// past `u32::MAX` cannot occur under the input cap; saturating keeps the
/// span valid if it ever did.
fn line(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}

const fn spacing(spacing: PmSpacing) -> Spacing {
    match spacing {
        PmSpacing::Alone => Spacing::Alone,
        PmSpacing::Joint => Spacing::Joint,
    }
}

const fn delimiter(delimiter: PmDelimiter) -> Delimiter {
    match delimiter {
        PmDelimiter::Parenthesis => Delimiter::Parenthesis,
        PmDelimiter::Brace => Delimiter::Brace,
        PmDelimiter::Bracket => Delimiter::Bracket,
        PmDelimiter::None => Delimiter::None,
    }
}
