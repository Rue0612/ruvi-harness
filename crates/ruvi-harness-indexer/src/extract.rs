//! Symbols of one parsed, doc-stripped file (design §4, Identity).
//!
//! Symbols are the items at module level (inline `mod` blocks included) and
//! the members of `impl` and `trait` blocks. Items nested in function bodies
//! are part of their function's hash, not symbols of their own. `use`,
//! `extern crate`, `extern` blocks and macro invocations other than
//! `macro_rules!` define nothing to anchor and are left out.

use collective::cartography::ast1::Ast1Error;
use collective::cartography::symbol::{LineSpan, QUALNAME_SEPARATOR, SymbolKind, SymbolRecord};
use quote::ToTokens;
use syn::spanned::Spanned;

use crate::hash::hash_item;
use crate::normalize::MACRO_RULES;
use crate::qualname::impl_segment;

/// Every symbol of `file`, in source order.
///
/// # Errors
///
/// [`Ast1Error`] from hashing (see [`hash_item`]).
pub fn file_symbols(file: &syn::File) -> Result<Vec<SymbolRecord>, Ast1Error> {
    let mut extractor = Extractor::default();
    extractor.items(&file.items)?;
    Ok(extractor.records)
}

#[derive(Default)]
struct Extractor {
    records: Vec<SymbolRecord>,
    scope: Vec<String>,
}

impl Extractor {
    fn items(&mut self, items: &[syn::Item]) -> Result<(), Ast1Error> {
        items.iter().try_for_each(|item| self.item(item))
    }

    fn item(&mut self, item: &syn::Item) -> Result<(), Ast1Error> {
        use syn::Item;
        let (name, kind) = match item {
            Item::Fn(f) => (f.sig.ident.to_string(), SymbolKind::Fn),
            Item::Struct(s) => (s.ident.to_string(), SymbolKind::Struct),
            Item::Enum(e) => (e.ident.to_string(), SymbolKind::Enum),
            Item::Union(u) => (u.ident.to_string(), SymbolKind::Union),
            Item::Const(c) => (c.ident.to_string(), SymbolKind::Const),
            Item::Static(s) => (s.ident.to_string(), SymbolKind::Static),
            Item::Type(t) => (t.ident.to_string(), SymbolKind::Type),
            Item::TraitAlias(t) => (t.ident.to_string(), SymbolKind::Trait),
            Item::Macro(m) => match &m.ident {
                Some(ident) if m.mac.path.is_ident(MACRO_RULES) => {
                    (ident.to_string(), SymbolKind::Macro)
                }
                _ => return Ok(()),
            },
            Item::Mod(m) => {
                let name = m.ident.to_string();
                self.push(&name, SymbolKind::Mod, item)?;
                if let Some((_, items)) = &m.content {
                    self.scope.push(name);
                    self.items(items)?;
                    self.scope.pop();
                }
                return Ok(());
            }
            Item::Trait(t) => {
                let name = t.ident.to_string();
                self.push(&name, SymbolKind::Trait, item)?;
                return self.nested(name, &t.items, Self::trait_item);
            }
            Item::Impl(i) => {
                let name = impl_segment(i);
                self.push(&name, SymbolKind::Impl, item)?;
                return self.nested(name, &i.items, Self::impl_item);
            }
            _ => return Ok(()),
        };
        self.push(&name, kind, item)
    }

    fn nested<T>(
        &mut self,
        name: String,
        members: &[T],
        member: fn(&mut Self, &T) -> Result<(), Ast1Error>,
    ) -> Result<(), Ast1Error> {
        self.scope.push(name);
        let result = members.iter().try_for_each(|m| member(self, m));
        self.scope.pop();
        result
    }

    fn impl_item(&mut self, member: &syn::ImplItem) -> Result<(), Ast1Error> {
        use syn::ImplItem;
        match member {
            ImplItem::Fn(f) => self.push(&f.sig.ident.to_string(), SymbolKind::Method, member),
            ImplItem::Const(c) => self.push(&c.ident.to_string(), SymbolKind::Const, member),
            ImplItem::Type(t) => self.push(&t.ident.to_string(), SymbolKind::Type, member),
            _ => Ok(()),
        }
    }

    fn trait_item(&mut self, member: &syn::TraitItem) -> Result<(), Ast1Error> {
        use syn::TraitItem;
        match member {
            TraitItem::Fn(f) => self.push(&f.sig.ident.to_string(), SymbolKind::Method, member),
            TraitItem::Const(c) => self.push(&c.ident.to_string(), SymbolKind::Const, member),
            TraitItem::Type(t) => self.push(&t.ident.to_string(), SymbolKind::Type, member),
            _ => Ok(()),
        }
    }

    fn push<T: ToTokens>(
        &mut self,
        name: &str,
        kind: SymbolKind,
        node: &T,
    ) -> Result<(), Ast1Error> {
        let mut qualname = self.scope.join(QUALNAME_SEPARATOR);
        if !qualname.is_empty() {
            qualname.push_str(QUALNAME_SEPARATOR);
        }
        qualname.push_str(name);
        let span = node.span();
        self.records.push(SymbolRecord {
            qualname,
            kind,
            hash: hash_item(node)?,
            lines: LineSpan {
                start: line(span.start().line),
                end: line(span.end().line),
            },
        });
        Ok(())
    }
}

/// `proc-macro2` lines are 1-based `usize`; the record keeps `u32`. A line
/// past `u32::MAX` cannot occur under the input cap; saturating keeps the
/// span valid if it ever did.
fn line(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}
