//! Feeds a normalized item's tokens into the `ast1` hasher
//! (`docs/cartography-design.md` §4, steps 2–4).
//!
//! The item is rendered back to tokens with [`quote::ToTokens`]; whitespace
//! is not part of a token stream, so layout cannot matter. [`Ast1Hasher`]
//! owns the byte encoding and the domain tag.

use collective::cartography::ast1::{Ast1Error, Ast1Hasher, Delimiter, Spacing};
use collective::memory::anchor::TaggedHash;
use proc_macro2::{Delimiter as PmDelimiter, Spacing as PmSpacing, TokenStream, TokenTree};
use quote::ToTokens;

/// The `sha256-ast1` hash of one (doc-stripped) item.
///
/// # Errors
///
/// [`Ast1Error`] only for a token longer than `u32::MAX` bytes, which the
/// input cap rules out.
pub fn hash_item<T: ToTokens>(item: &T) -> Result<TaggedHash, Ast1Error> {
    let mut hasher = Ast1Hasher::new();
    feed(&mut hasher, item.to_token_stream())?;
    hasher.finish()
}

/// Feeds a token stream depth first. Recursion follows group nesting, which
/// the bracket pre-check caps.
fn feed(hasher: &mut Ast1Hasher, stream: TokenStream) -> Result<(), Ast1Error> {
    for token in stream {
        match token {
            TokenTree::Ident(ident) => hasher.ident(&ident.to_string())?,
            TokenTree::Punct(punct) => hasher.punct(punct.as_char(), spacing(punct.spacing())),
            TokenTree::Literal(literal) => hasher.literal(&literal.to_string())?,
            TokenTree::Group(group) => {
                hasher.open_group(delimiter(group.delimiter()));
                feed(hasher, group.stream())?;
                hasher.close_group()?;
            }
        }
    }
    Ok(())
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
