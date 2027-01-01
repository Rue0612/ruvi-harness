//! Symbols of one parsed, doc-stripped file (design §4, Identity).
//!
//! Symbols are the items at module level (inline `mod` blocks included) and
//! the members of `impl` and `trait` blocks. Items nested in function bodies
//! are part of their function's hash, not symbols of their own. `use`,
//! `extern crate`, `extern` blocks and macro invocations other than
//! `macro_rules!` define nothing to anchor and are left out.
//!
//! Every token is rendered and encoded once: a braced item's encoding is
//! built from its header and its members' encodings ([`crate::hash`]).

use collective::cartography::ast1::{Ast1Error, hash_encoded};
use collective::cartography::refs::SymbolRef;
use collective::cartography::symbol::{LineSpan, QUALNAME_SEPARATOR, SymbolKind, SymbolRecord};
use collective::cartography::written::Written;
use collective::memory::anchor::TaggedHash;
use proc_macro2::TokenStream;
use quote::ToTokens;

use crate::hash::{close, encode, encode_header};
use crate::normalize::MACRO_RULES;
use crate::qualname::impl_segment;
use crate::refs::{
    Collector, collect, walk_impl, walk_impl_item, walk_item, walk_trait, walk_trait_item,
};
use crate::types::Names;

/// What [`file_symbols`] finds.
pub struct Extracted {
    /// Every symbol, in source order.
    pub records: Vec<SymbolRecord>,
    /// What each symbol names ([`crate::refs`]).
    pub refs: Vec<SymbolRef>,
    /// The types written for them ([`crate::types`]).
    pub written: Vec<Written>,
    /// The last braced item at the top level, kept for joining a file
    /// indexed in parts ([`crate::split`]).
    pub last_braced: Option<Braced>,
}

/// A braced item's encoding and where its members start.
pub struct Braced {
    /// The whole encoding: header, members, closing byte.
    pub encoding: Vec<u8>,
    /// Bytes before the members.
    pub header_len: usize,
}

impl Braced {
    /// The bytes before the members.
    #[must_use]
    pub fn header(&self) -> &[u8] {
        &self.encoding[..self.header_len]
    }

    /// The members' encodings, concatenated.
    #[must_use]
    pub fn members(&self) -> &[u8] {
        let end = self.encoding.len().saturating_sub(1).max(self.header_len);
        &self.encoding[self.header_len..end]
    }
}

/// Why a file's symbols could not be extracted.
#[derive(Debug)]
pub enum ExtractError {
    /// A token did not encode (see [`encode`]).
    Encode,
    /// A braced item rendered without its closing brace (never expected).
    Unbraced,
}

impl From<Ast1Error> for ExtractError {
    fn from(_: Ast1Error) -> Self {
        Self::Encode
    }
}

/// Every symbol of `file` and what each one names. The tree is walked
/// mutably only because `syn`'s visitor enabled here is `visit-mut`, and
/// because a braced item's members are taken out while its header renders
/// and then put back; nothing else changes.
///
/// # Errors
///
/// An [`ExtractError`] skips the file.
pub fn file_symbols(file: &mut syn::File) -> Result<Extracted, ExtractError> {
    let mut extractor = Extractor::default();
    for item in &mut file.items {
        extractor.item(item)?;
    }
    Ok(Extracted {
        records: extractor.records,
        refs: extractor.refs,
        written: extractor.written,
        last_braced: extractor.last_braced,
    })
}

#[derive(Default)]
struct Extractor {
    records: Vec<SymbolRecord>,
    refs: Vec<SymbolRef>,
    written: Vec<Written>,
    scope: Vec<String>,
    /// What `Self` and the type parameters of the `impl` or trait are.
    names: Names,
    last_braced: Option<Braced>,
}

/// An item's or member's encoding, as the enclosing braced item needs it.
type Encoded = Result<Vec<u8>, ExtractError>;

/// The name and kind of an item that is a symbol.
fn item_symbol(item: &syn::Item) -> Option<(String, SymbolKind)> {
    use syn::Item;
    Some(match item {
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
            _ => return None,
        },
        Item::Mod(m) => (m.ident.to_string(), SymbolKind::Mod),
        Item::Trait(t) => (t.ident.to_string(), SymbolKind::Trait),
        Item::Impl(i) => (impl_segment(i), SymbolKind::Impl),
        _ => return None,
    })
}

impl Extractor {
    /// Records `item`'s symbols and returns its encoding, which only an
    /// enclosing `mod` needs: at the top level it comes back empty.
    fn item(&mut self, item: &mut syn::Item) -> Encoded {
        use syn::Item;
        let Some((name, kind)) = item_symbol(item) else {
            return self.not_symbol(&*item);
        };
        match item {
            Item::Mod(m) if m.content.is_some() => {
                self.braced(name, kind, m, |_, _| {}, mod_items, Self::item)
            }
            Item::Trait(t) => {
                self.names = Names::of_trait(t);
                let encoded = self.braced(
                    name,
                    kind,
                    t,
                    walk_trait,
                    |t| &mut t.items,
                    Self::trait_item,
                );
                self.names = Names::default();
                encoded
            }
            Item::Impl(i) => {
                self.names = Names::of_impl(i);
                let encoded =
                    self.braced(name, kind, i, walk_impl, |i| &mut i.items, Self::impl_item);
                self.names = Names::default();
                encoded
            }
            // A matcher definition is not code, and an outline `mod`
            // names nothing itself.
            Item::Macro(_) | Item::Mod(_) => self.leaf(&name, kind, item.to_token_stream(), |_| {}),
            other => self.leaf(&name, kind, other.to_token_stream(), |c| {
                walk_item(c, other);
            }),
        }
    }

    fn impl_item(&mut self, member: &mut syn::ImplItem) -> Encoded {
        use syn::ImplItem;
        let (name, kind) = match &*member {
            ImplItem::Fn(f) => (f.sig.ident.to_string(), SymbolKind::Method),
            ImplItem::Const(c) => (c.ident.to_string(), SymbolKind::Const),
            ImplItem::Type(t) => (t.ident.to_string(), SymbolKind::Type),
            _ => return self.not_symbol(&*member),
        };
        self.leaf(&name, kind, member.to_token_stream(), |c| {
            walk_impl_item(c, member);
        })
    }

    fn trait_item(&mut self, member: &mut syn::TraitItem) -> Encoded {
        use syn::TraitItem;
        let (name, kind) = match &*member {
            TraitItem::Fn(f) => (f.sig.ident.to_string(), SymbolKind::Method),
            TraitItem::Const(c) => (c.ident.to_string(), SymbolKind::Const),
            TraitItem::Type(t) => (t.ident.to_string(), SymbolKind::Type),
            _ => return self.not_symbol(&*member),
        };
        self.leaf(&name, kind, member.to_token_stream(), |c| {
            walk_trait_item(c, member);
        })
    }

    /// The encoding of something that is no symbol, needed only inside a
    /// braced item.
    fn not_symbol<T: ToTokens>(&self, node: &T) -> Encoded {
        if self.scope.is_empty() {
            return Ok(Vec::new());
        }
        Ok(encode(node.to_token_stream())?.0)
    }

    /// A symbol with no symbols inside: encoded, hashed, then walked for
    /// references.
    fn leaf(
        &mut self,
        name: &str,
        kind: SymbolKind,
        tokens: TokenStream,
        walk: impl FnOnce(&mut Collector),
    ) -> Encoded {
        let (encoding, lines) = encode(tokens)?;
        self.push(name, kind, hash_encoded(&encoding), lines);
        self.add_refs(walk);
        Ok(if self.scope.is_empty() {
            Vec::new()
        } else {
            encoding
        })
    }

    /// A braced item: its own record and references, then its members',
    /// then its hash from the header and the members' encodings.
    fn braced<N: ToTokens, M>(
        &mut self,
        name: String,
        kind: SymbolKind,
        node: &mut N,
        walk: fn(&mut Collector, &mut N),
        members: fn(&mut N) -> &mut Vec<M>,
        member: fn(&mut Self, &mut M) -> Encoded,
    ) -> Encoded {
        let taken = std::mem::take(members(node));
        let header = encode_header(node.to_token_stream());
        *members(node) = taken;
        let header = header?.ok_or(ExtractError::Unbraced)?;
        // The hash needs the members' encodings; it is filled in below.
        let at = self.push(&name, kind, hash_encoded(&[]), header.lines);
        self.add_refs(|c| walk(c, node));
        let header_len = header.bytes.len();
        let encoding = close(header.bytes, &self.members(name, members(node), member)?);
        self.records[at].hash = hash_encoded(&encoding);
        if !self.scope.is_empty() {
            return Ok(encoding);
        }
        self.last_braced = Some(Braced {
            encoding,
            header_len,
        });
        Ok(Vec::new())
    }

    /// Records each member with `name` pushed on the scope and returns their
    /// encodings, concatenated.
    fn members<M>(
        &mut self,
        name: String,
        members: &mut [M],
        member: fn(&mut Self, &mut M) -> Encoded,
    ) -> Encoded {
        self.scope.push(name);
        let mut encodings = Vec::new();
        let result = members.iter_mut().try_for_each(|m| {
            encodings.extend_from_slice(&member(self, m)?);
            Ok(())
        });
        self.scope.pop();
        result.map(|()| encodings)
    }

    /// Adds what `walk` finds, as references from the symbol pushed last.
    fn add_refs(&mut self, walk: impl FnOnce(&mut Collector)) {
        // Past `u32::MAX` symbols the file breaks the symbol cap and is
        // refused anyway; saturating keeps this total.
        let from = u32::try_from(self.records.len() - 1).unwrap_or(u32::MAX);
        let (refs, written) = collect(from, &self.names, walk);
        self.refs.extend(refs);
        self.written.extend(written);
    }

    /// Appends a record and returns its index.
    fn push(&mut self, name: &str, kind: SymbolKind, hash: TaggedHash, lines: LineSpan) -> usize {
        let mut qualname = self.scope.join(QUALNAME_SEPARATOR);
        if !qualname.is_empty() {
            qualname.push_str(QUALNAME_SEPARATOR);
        }
        qualname.push_str(name);
        self.records.push(SymbolRecord {
            qualname,
            kind,
            hash,
            lines,
        });
        self.records.len() - 1
    }
}

/// The items of an inline `mod` (only called when it has them).
fn mod_items(module: &mut syn::ItemMod) -> &mut Vec<syn::Item> {
    &mut module.content.get_or_insert_with(Default::default).1
}
