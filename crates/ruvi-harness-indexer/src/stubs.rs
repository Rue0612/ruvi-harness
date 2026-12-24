//! `--stubs`: the broken bodies of each function of one blob
//! (`docs/reviewer-design.md` §3), suggested from its return type.

use collective::cartography::stubs::{FnStubs, Stub, StubsResult};
use collective::cartography::symbol::{QUALNAME_SEPARATOR, SymbolKind};
use collective::cartography::wire::MAX_BLOB_BYTES;
use quote::ToTokens;
use syn::{ReturnType, Type};

use crate::precheck::outline;
use crate::qualname::impl_segment;

const BOM: char = '\u{feff}';
const INTEGERS: [&str; 12] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
];
const FLOATS: [&str; 2] = ["f32", "f64"];

/// The broken bodies of `bytes`. A file that cannot be read safely yields
/// none.
pub fn stubs_of(bytes: &[u8]) -> StubsResult {
    let functions = parse(bytes).unwrap_or_default();
    proc_macro2::extra::invalidate_current_thread_spans();
    StubsResult { functions }
}

fn parse(bytes: &[u8]) -> Option<Vec<FnStubs>> {
    if bytes.len() > usize::try_from(MAX_BLOB_BYTES).ok()? {
        return None;
    }
    outline(bytes)?;
    let whole = std::str::from_utf8(bytes).ok()?;
    let source = whole.strip_prefix(BOM).unwrap_or(whole);
    // `syn` drops a shebang line, which would shift every offset.
    if source.starts_with("#!") && !source.starts_with("#![") {
        return None;
    }
    let file = syn::parse_file(source).ok()?;
    let mut walk = Walk {
        offset: whole.len() - source.len(),
        scope: Vec::new(),
        found: Vec::new(),
    };
    walk.items(&file.items);
    Some(walk.found)
}

struct Walk {
    /// Bytes of the blob before the parsed source.
    offset: usize,
    scope: Vec<String>,
    found: Vec<FnStubs>,
}

impl Walk {
    fn items(&mut self, items: &[syn::Item]) {
        for item in items {
            match item {
                syn::Item::Fn(f) => self.function(SymbolKind::Fn, &f.sig, &f.block),
                syn::Item::Mod(m) => {
                    if let Some((_, items)) = &m.content {
                        self.inside(m.ident.to_string(), |walk| walk.items(items));
                    }
                }
                syn::Item::Impl(i) => self.inside(impl_segment(i), |walk| {
                    for member in &i.items {
                        if let syn::ImplItem::Fn(f) = member {
                            walk.function(SymbolKind::Method, &f.sig, &f.block);
                        }
                    }
                }),
                syn::Item::Trait(t) => self.inside(t.ident.to_string(), |walk| {
                    for member in &t.items {
                        if let syn::TraitItem::Fn(f) = member
                            && let Some(block) = &f.default
                        {
                            walk.function(SymbolKind::Method, &f.sig, block);
                        }
                    }
                }),
                _ => {}
            }
        }
    }

    fn inside(&mut self, name: String, walk: impl FnOnce(&mut Self)) {
        self.scope.push(name);
        walk(self);
        self.scope.pop();
    }

    fn function(&mut self, kind: SymbolKind, sig: &syn::Signature, block: &syn::Block) {
        let body = block.to_token_stream().to_string();
        let stubs: Vec<Stub> = stubs_for(&sig.output)
            .iter()
            .copied()
            .filter(|&stub| !already(stub, block, &body))
            .collect();
        let range = block.brace_token.span.join().byte_range();
        let (Ok(start), Ok(end)) = (
            u32::try_from(range.start + self.offset),
            u32::try_from(range.end + self.offset),
        ) else {
            return;
        };
        if stubs.is_empty() {
            return;
        }
        let mut qualname = self.scope.clone();
        qualname.push(sig.ident.to_string());
        self.found.push(FnStubs {
            qualname: qualname.join(QUALNAME_SEPARATOR),
            kind,
            start,
            end,
            stubs,
        });
    }
}

/// Whether the body already is `stub`, so breaking it would change nothing
/// and no test could notice.
fn already(stub: Stub, block: &syn::Block, rendered: &str) -> bool {
    if block.stmts.is_empty() {
        return stub == Stub::Unit;
    }
    stub.expression()
        .parse::<proc_macro2::TokenStream>()
        .is_ok_and(|tokens| rendered == format!("{{ {tokens} }}"))
}

/// The bodies worth trying for a return type. References other than `&str`,
/// `!` and `impl Trait` have none that could build.
fn stubs_for(output: &ReturnType) -> &'static [Stub] {
    let ReturnType::Type(_, ty) = output else {
        return &[Stub::Unit];
    };
    match &**ty {
        Type::Tuple(t) if t.elems.is_empty() => &[Stub::Unit],
        Type::Reference(r) => match &*r.elem {
            Type::Path(p) if p.path.is_ident("str") => &[Stub::EmptyStr],
            _ => &[],
        },
        Type::Never(_) | Type::ImplTrait(_) | Type::Ptr(_) => &[],
        Type::Path(p) => path_stubs(&p.path),
        _ => &[Stub::Default],
    }
}

fn path_stubs(path: &syn::Path) -> &'static [Stub] {
    let Some(last) = path.segments.last() else {
        return &[];
    };
    let name = last.ident.to_string();
    match name.as_str() {
        "bool" => &[Stub::True, Stub::False],
        "Option" => &[Stub::NoneValue],
        "Result" if ok_is_unit(&last.arguments) => &[Stub::OkUnit],
        "Result" => &[Stub::OkDefault],
        n if INTEGERS.contains(&n) => &[Stub::Zero, Stub::One],
        n if FLOATS.contains(&n) => &[Stub::ZeroFloat],
        _ => &[Stub::Default],
    }
}

fn ok_is_unit(arguments: &syn::PathArguments) -> bool {
    let syn::PathArguments::AngleBracketed(generics) = arguments else {
        return false;
    };
    matches!(
        generics.args.first(),
        Some(syn::GenericArgument::Type(Type::Tuple(t))) if t.elems.is_empty()
    )
}
