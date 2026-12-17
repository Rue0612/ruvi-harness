//! Layout commas inside unparsed token lists: macro arguments and attribute
//! arguments (`assert_eq!(a, b,)`, `#[derive(Debug, Clone,)]`).
//!
//! `syn` keeps these as raw tokens, yet rustfmt adds or removes a trailing
//! comma there too when it switches between one line and one item per line.
//! Without a tree, a trailing `,` before a closing delimiter is dropped only
//! where it cannot carry meaning:
//!
//! - at the top level of the macro or attribute arguments;
//! - in `[…]` and `{…}`;
//! - in `(…)` right after an identifier, `>` or `!` (a call such as
//!   `f(x,)`, `f::<T>(x,)` or `m!(x,)`), keywords excluded (`match (x,)`);
//! - in any `(…)` with at least two commas (`(a, b,)`).
//!
//! So `(x,)`, a one-element tuple, keeps its comma: it differs from `(x)`.

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};

/// The separator rustfmt adds or drops.
const COMMA: char = ',';

/// Commas a parenthesized list needs before its trailing one is surely a
/// separator and not the comma of a one-element tuple.
const MIN_COMMAS_FOR_LIST: usize = 2;

/// Rust keywords: a `(` after one starts an expression, not a call.
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "yield",
];

/// Drops layout commas from macro or attribute arguments.
pub fn drop_layout_commas(stream: TokenStream) -> TokenStream {
    rebuild(stream, true)
}

fn rebuild(stream: TokenStream, list: bool) -> TokenStream {
    let mut out: Vec<TokenTree> = Vec::new();
    let mut commas = 0;
    let mut after_callee = false;
    for token in stream {
        let callee = is_callee(&token);
        if is_comma(&token) {
            commas += 1;
        }
        out.push(match token {
            TokenTree::Group(group) => {
                let inner_list = group.delimiter() != Delimiter::Parenthesis || after_callee;
                let mut rebuilt =
                    Group::new(group.delimiter(), rebuild(group.stream(), inner_list));
                rebuilt.set_span(group.span());
                TokenTree::Group(rebuilt)
            }
            other => other,
        });
        after_callee = callee;
    }
    if (list || commas >= MIN_COMMAS_FOR_LIST) && out.last().is_some_and(is_comma) {
        out.pop();
    }
    out.into_iter().collect()
}

fn is_comma(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Punct(punct) if punct.as_char() == COMMA)
}

fn is_callee(token: &TokenTree) -> bool {
    match token {
        TokenTree::Ident(ident) => !KEYWORDS.contains(&ident.to_string().as_str()),
        TokenTree::Punct(punct) => matches!(punct.as_char(), '>' | '!'),
        _ => false,
    }
}
