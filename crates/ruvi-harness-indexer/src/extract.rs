//! Symbols of one parsed, doc-stripped file (design §4, Identity).
//!
//! Symbols are the items at module level (inline `mod` blocks included) and
//! the members of `impl` and `trait` blocks. Items nested in function bodies
//! are part of their function's hash, not symbols of their own. `use`,
//! `extern crate`, `extern` blocks and macro invocations other than
//! `macro_rules!` define nothing to anchor and are left out.

use collective::cartography::ast1::Ast1Error;
use collective::cartography::refs::SymbolRef;
use collective::cartography::symbol::{LineSpan, QUALNAME_SEPARATOR, SymbolKind, SymbolRecord};
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;

use crate::hash::hash_item;
use crate::normalize::MACRO_RULES;
use crate::qualname::impl_segment;
use crate::refs::{Collector, collect, walk_impl, walk_trait};

/// Every symbol of `file`, in source order, and what each one names
/// ([`crate::refs`]). The tree is walked mutably only because `syn`'s
/// visitor enabled here is `visit-mut`; nothing is changed.
///
/// # Errors
///
/// [`Ast1Error`] from hashing (see [`hash_item`]).
pub fn file_symbols(
    file: &mut syn::File,
) -> Result<(Vec<SymbolRecord>, Vec<SymbolRef>), Ast1Error> {
    let mut extractor = Extractor::default();
    extractor.items(&mut file.items)?;
    Ok((extractor.records, extractor.refs))
}

#[derive(Default)]
struct Extractor {
    records: Vec<SymbolRecord>,
    refs: Vec<SymbolRef>,
    scope: Vec<String>,
}

impl Extractor {
    fn items(&mut self, items: &mut [syn::Item]) -> Result<(), Ast1Error> {
        items.iter_mut().try_for_each(|item| self.item(item))
    }

    fn item(&mut self, item: &mut syn::Item) -> Result<(), Ast1Error> {
        use syn::Item;
        let (name, kind) = match &*item {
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
            Item::Mod(m) => (m.ident.to_string(), SymbolKind::Mod),
            Item::Trait(t) => (t.ident.to_string(), SymbolKind::Trait),
            Item::Impl(i) => (impl_segment(i), SymbolKind::Impl),
            _ => return Ok(()),
        };
        self.push(&name, kind, &*item)?;
        match item {
            // A matcher definition is not code, and a module names nothing
            // itself; its items are symbols of their own.
            Item::Macro(_) => Ok(()),
            Item::Mod(m) => {
                if let Some((_, items)) = &mut m.content {
                    self.scope.push(name);
                    self.items(items)?;
                    self.scope.pop();
                }
                Ok(())
            }
            Item::Trait(t) => {
                self.add_refs(|c| walk_trait(c, t));
                self.nested(name, &mut t.items, Self::trait_item)
            }
            Item::Impl(i) => {
                self.add_refs(|c| walk_impl(c, i));
                self.nested(name, &mut i.items, Self::impl_item)
            }
            other => {
                self.add_refs(|c| c.visit_item_mut(other));
                Ok(())
            }
        }
    }

    fn nested<T>(
        &mut self,
        name: String,
        members: &mut [T],
        member: fn(&mut Self, &mut T) -> Result<(), Ast1Error>,
    ) -> Result<(), Ast1Error> {
        self.scope.push(name);
        let result = members.iter_mut().try_for_each(|m| member(self, m));
        self.scope.pop();
        result
    }

    fn impl_item(&mut self, member: &mut syn::ImplItem) -> Result<(), Ast1Error> {
        use syn::ImplItem;
        let (name, kind) = match &*member {
            ImplItem::Fn(f) => (f.sig.ident.to_string(), SymbolKind::Method),
            ImplItem::Const(c) => (c.ident.to_string(), SymbolKind::Const),
            ImplItem::Type(t) => (t.ident.to_string(), SymbolKind::Type),
            _ => return Ok(()),
        };
        self.push(&name, kind, &*member)?;
        self.add_refs(|c| c.visit_impl_item_mut(member));
        Ok(())
    }

    fn trait_item(&mut self, member: &mut syn::TraitItem) -> Result<(), Ast1Error> {
        use syn::TraitItem;
        let (name, kind) = match &*member {
            TraitItem::Fn(f) => (f.sig.ident.to_string(), SymbolKind::Method),
            TraitItem::Const(c) => (c.ident.to_string(), SymbolKind::Const),
            TraitItem::Type(t) => (t.ident.to_string(), SymbolKind::Type),
            _ => return Ok(()),
        };
        self.push(&name, kind, &*member)?;
        self.add_refs(|c| c.visit_trait_item_mut(member));
        Ok(())
    }

    /// Adds what `walk` finds, as references from the symbol pushed last.
    fn add_refs(&mut self, walk: impl FnOnce(&mut Collector)) {
        // Past `u32::MAX` symbols the file breaks the symbol cap and is
        // refused anyway; saturating keeps this total.
        let from = u32::try_from(self.records.len() - 1).unwrap_or(u32::MAX);
        self.refs.extend(collect(from, walk));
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
