//! Qualified-name segments for `impl` blocks (design §4, Identity).
//!
//! An inherent `impl Store<T>` is named by its self type, `Store<T>`; a
//! trait impl by `<Self as Trait>`, as in `<CollectiveStore as Store>::save`.
//! Types are rendered from tokens in a compact, formatting-independent
//! spelling: a space only between two words (`dyn Trait`, `&'a str`),
//! nothing around punctuation (`Vec<Box<dyn Fn()+Send>>`). Generic
//! parameters of the `impl` itself (`impl<T>`) are not part of the name.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;

use collective::cartography::symbol::QUALNAME_SEPARATOR;

/// The name segment of an `impl` block.
pub fn impl_segment(item: &syn::ItemImpl) -> String {
    let self_ty = compact(&*item.self_ty);
    match &item.trait_ {
        None => self_ty,
        Some((path, _)) => {
            let negation = if item.modifiers.polarity.is_some() {
                "!"
            } else {
                ""
            };
            format!("<{self_ty} as {negation}{}>", compact(path))
        }
    }
}

/// Renders tokens compactly. A leading `::` (`::std::fmt::Display`) is
/// dropped, so the name never starts with an empty segment.
fn compact<T: ToTokens>(node: &T) -> String {
    let mut out = String::new();
    let mut after_word = false;
    write_tokens(node.to_token_stream(), &mut out, &mut after_word);
    match out.strip_prefix(QUALNAME_SEPARATOR) {
        Some(rest) => rest.to_owned(),
        None => out,
    }
}

fn write_tokens(stream: TokenStream, out: &mut String, after_word: &mut bool) {
    for token in stream {
        match token {
            TokenTree::Ident(ident) => write_word(&ident.to_string(), out, after_word),
            TokenTree::Literal(literal) => write_word(&literal.to_string(), out, after_word),
            TokenTree::Punct(punct) => {
                out.push(punct.as_char());
                *after_word = false;
            }
            TokenTree::Group(group) => {
                let (open, close) = delimiters(group.delimiter());
                out.push_str(open);
                *after_word = false;
                write_tokens(group.stream(), out, after_word);
                out.push_str(close);
                *after_word = close.is_empty() && *after_word;
            }
        }
    }
}

fn write_word(word: &str, out: &mut String, after_word: &mut bool) {
    if *after_word {
        out.push(' ');
    }
    out.push_str(word);
    *after_word = true;
}

const fn delimiters(delimiter: Delimiter) -> (&'static str, &'static str) {
    match delimiter {
        Delimiter::Parenthesis => ("(", ")"),
        Delimiter::Brace => ("{", "}"),
        Delimiter::Bracket => ("[", "]"),
        Delimiter::None => ("", ""),
    }
}
