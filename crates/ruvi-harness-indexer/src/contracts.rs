//! `--contracts`: whether a file's code keeps the contracts of a team's plan
//! (decision `0035`).
//!
//! Both sides are reduced to names and types before they are compared:
//! comments, attributes, bodies and parameter names go, and a path keeps only
//! its last name, since a plan has to write `std::io::Result` where the code
//! may import it. Two types with one name look the same here; the build with
//! the other tasks' work is what tells them apart.

use collective::cartography::contracts::{
    AskedContract, BadSignature, CodeState, ContractsAsk, ContractsResult, Finding,
};
use collective::cartography::symbol::QUALNAME_SEPARATOR;
use collective::cartography::wire;
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::visit_mut::{self, VisitMut};

use crate::normalize::normalize;
use crate::precheck::outline;
use crate::qualname::impl_segment;

const BOM: char = '\u{feff}';
/// The macro of a stub's body.
const STUB_MACRO: &str = "todo";

/// The findings for one [`ContractsAsk`]; none for a frame that is not one.
pub fn contracts_of(frame: &[u8]) -> ContractsResult {
    let findings = wire::decode_json::<ContractsAsk>(frame)
        .map(|ask| findings(&ask))
        .unwrap_or_default();
    proc_macro2::extra::invalidate_current_thread_spans();
    ContractsResult { findings }
}

fn findings(ask: &ContractsAsk) -> Vec<Finding> {
    let code = Code::parse(&ask.code);
    let find = |contract| match Wanted::parse(contract) {
        Err(why) => Finding::Bad(why),
        Ok(wanted) => Finding::Good {
            function: wanted.function,
            code: match &code {
                None => CodeState::Unreadable,
                Some(code) => code.compare(&wanted),
            },
        },
    };
    ask.contracts.iter().map(find).collect()
}

/// Everything in a file that a contract can name.
struct Code(Vec<Found>);

impl Code {
    fn parse(whole: &str) -> Option<Self> {
        outline(whole.as_bytes())?;
        let source = whole.strip_prefix(BOM).unwrap_or(whole);
        // `syn` drops a shebang line, which would shift every offset.
        if source.starts_with("#!") && !source.starts_with("#![") {
            return None;
        }
        let mut found = Vec::new();
        for item in syn::parse_file(source).ok()?.items {
            match item {
                syn::Item::Impl(block) => found.extend(methods(block)),
                item => found.extend(Found::new(None, item)),
            }
        }
        let offset = whole.len() - source.len();
        for one in &mut found {
            one.start += offset;
            one.end += offset;
        }
        Some(Self(found))
    }

    fn compare(&self, wanted: &Wanted) -> CodeState {
        let is_it = |found: &&Found| found.parent == wanted.parent && found.name == wanted.name;
        let mut all = self.0.iter().filter(is_it);
        let Some(found) = all.next() else {
            return CodeState::Missing;
        };
        if all.next().is_some() {
            return CodeState::Twice;
        }
        if found.shape == wanted.shape {
            return if found.empty {
                CodeState::Empty
            } else {
                CodeState::Same
            };
        }
        // Past `u32::MAX` the frame was too long to get here.
        let at = |offset| u32::try_from(offset).unwrap_or(u32::MAX);
        CodeState::Different {
            start: at(found.start),
            end: at(found.end),
        }
    }
}

/// The functions of an `impl` without a trait.
fn methods(block: syn::ItemImpl) -> Vec<Found> {
    if block.trait_.is_some() {
        return Vec::new();
    }
    let parent = impl_segment(&block);
    let methods = block.items.into_iter().filter_map(|member| match member {
        syn::ImplItem::Fn(f) => Found::new(
            Some(parent.clone()),
            syn::Item::Fn(syn::ItemFn {
                attrs: f.attrs,
                vis: f.vis,
                modifiers: syn::FnModifiers::default(),
                sig: f.sig,
                block: Box::new(f.block),
            }),
        ),
        _ => None,
    });
    methods.collect()
}

/// Something in the file that a contract can name.
struct Found {
    /// The type of a method.
    parent: Option<String>,
    name: String,
    shape: String,
    /// Whether its body is a stub's.
    empty: bool,
    start: usize,
    end: usize,
}

impl Found {
    fn new(parent: Option<String>, item: syn::Item) -> Option<Self> {
        let (ident, vis) = named(&item)?;
        let name = ident.to_string();
        let first = match vis {
            syn::Visibility::Inherited => None,
            vis => Some(vis.span()),
        };
        let end = item.span().byte_range().end;
        let empty = matches!(&item, syn::Item::Fn(f) if is_stub(&f.block));
        let bare = without_attributes(item);
        Some(Self {
            parent,
            name,
            empty,
            start: first.unwrap_or_else(|| bare.span()).byte_range().start,
            end,
            shape: shape(bare),
        })
    }
}

fn is_stub(block: &syn::Block) -> bool {
    match block.stmts.as_slice() {
        [syn::Stmt::Macro(only)] => only.mac.path.is_ident(STUB_MACRO),
        [syn::Stmt::Expr(syn::Expr::Macro(only), _)] => only.mac.path.is_ident(STUB_MACRO),
        _ => false,
    }
}

/// The name and visibility of a function, a type or a trait.
const fn named(item: &syn::Item) -> Option<(&syn::Ident, &syn::Visibility)> {
    Some(match item {
        syn::Item::Fn(i) => (&i.sig.ident, &i.vis),
        syn::Item::Struct(i) => (&i.ident, &i.vis),
        syn::Item::Enum(i) => (&i.ident, &i.vis),
        syn::Item::Union(i) => (&i.ident, &i.vis),
        syn::Item::Trait(i) => (&i.ident, &i.vis),
        syn::Item::Type(i) => (&i.ident, &i.vis),
        _ => return None,
    })
}

fn without_attributes(mut item: syn::Item) -> syn::Item {
    struct Clear;
    impl VisitMut for Clear {
        fn visit_attributes_mut(&mut self, attributes: &mut Vec<syn::Attribute>) {
            attributes.clear();
        }
    }
    Clear.visit_item_mut(&mut item);
    item
}

/// A contract's signature, ready to compare.
struct Wanted {
    /// The type of a method.
    parent: Option<String>,
    name: String,
    shape: String,
    function: bool,
}

impl Wanted {
    fn parse(contract: &AskedContract) -> Result<Self, BadSignature> {
        let (parent, name) = match contract.symbol.rsplit_once(QUALNAME_SEPARATOR) {
            None => (None, contract.symbol.as_str()),
            Some((parent, name)) => (Some(parent), name),
        };
        if parent.is_some_and(|parent| syn::parse_str::<syn::Ident>(parent).is_err()) {
            return Err(BadSignature::Parent);
        }
        let text = contract.signature.trim();
        outline(text.as_bytes()).ok_or(BadSignature::NotRust)?;
        // As the stub will be: a function gets a body.
        let item = if let Ok(mut function) = syn::parse_str::<syn::ItemFn>(&format!("{text} {{}}"))
        {
            if function.sig.receiver().is_some() && parent.is_none() {
                return Err(BadSignature::Parent);
            }
            if returns_impl(&mut function.sig.output) {
                return Err(BadSignature::ReturnsImpl);
            }
            syn::Item::Fn(function)
        } else {
            let item: syn::Item = syn::parse_str(text).map_err(|_| BadSignature::NotRust)?;
            if has_body(&item) {
                return Err(BadSignature::HasBody);
            }
            item
        };
        let function = matches!(item, syn::Item::Fn(_));
        let ident = named(&item).ok_or(BadSignature::NotRust)?.0;
        if ident != name {
            return Err(BadSignature::OtherName);
        }
        if parent.is_some() && !function {
            return Err(BadSignature::Parent);
        }
        Ok(Self {
            parent: parent.map(str::to_owned),
            name: name.to_owned(),
            function,
            shape: shape(without_attributes(item)),
        })
    }
}

/// Whether a function, or one of a trait, has code.
fn has_body(item: &syn::Item) -> bool {
    match item {
        syn::Item::Fn(_) => true,
        syn::Item::Trait(item) => item
            .items
            .iter()
            .any(|member| matches!(member, syn::TraitItem::Fn(f) if f.default.is_some())),
        _ => false,
    }
}

fn returns_impl(output: &mut syn::ReturnType) -> bool {
    struct Look(bool);
    impl VisitMut for Look {
        fn visit_type_impl_trait_mut(&mut self, _: &mut syn::TypeImplTrait) {
            self.0 = true;
        }
    }
    let mut look = Look(false);
    look.visit_return_type_mut(output);
    look.0
}

/// The tokens of an item without attributes, with only names and types.
fn shape(mut item: syn::Item) -> String {
    Bare.visit_item_mut(&mut item);
    let mut file = syn::File {
        shebang: None,
        frontmatter: None,
        attrs: Vec::new(),
        items: vec![item],
    };
    normalize(&mut file);
    file.into_token_stream().to_string()
}

/// Takes away what a caller can't see: bodies, parameter names, and where a
/// path starts.
struct Bare;

impl VisitMut for Bare {
    fn visit_block_mut(&mut self, block: &mut syn::Block) {
        block.stmts.clear();
    }

    fn visit_trait_item_fn_mut(&mut self, function: &mut syn::TraitItemFn) {
        function.default = None;
        function.semi_token = Some(syn::token::Semi::default());
        visit_mut::visit_trait_item_fn_mut(self, function);
    }

    fn visit_signature_mut(&mut self, signature: &mut syn::Signature) {
        for input in &mut signature.inputs {
            if let syn::FnArg::Typed(typed) = input {
                *typed.pat = syn::Pat::Wild(syn::PatWild {
                    attrs: Vec::new(),
                    underscore_token: syn::token::Underscore::default(),
                });
            }
        }
        visit_mut::visit_signature_mut(self, signature);
    }

    /// `<T as Trait>::Item` counts names of its path, so it stays whole.
    fn visit_type_path_mut(&mut self, path: &mut syn::TypePath) {
        if path.qself.is_none() {
            visit_mut::visit_type_path_mut(self, path);
        }
    }

    fn visit_path_mut(&mut self, path: &mut syn::Path) {
        if let Some(last) = path.segments.pop() {
            path.leading_colon = None;
            path.segments = std::iter::once(last).collect();
        }
        visit_mut::visit_path_mut(self, path);
    }
}
