//! The raw names each symbol uses, and the file's `use` imports
//! (`docs/cartography-design.md` §4, Graph and blast radius).
//!
//! Collected from the normalized tree with a walk that changes nothing
//! (`syn`'s `visit-mut`, the visitor already enabled) over each symbol's own
//! part: a function's signature and body, a type's
//! fields, an `impl` block's self type and trait (not its members, which are
//! symbols of their own). Paths are kept as written, generics dropped;
//! resolution happens in the daemon over a whole tree. Macro arguments are
//! walked when they parse as a comma list of expressions (`assert_eq!`,
//! `format!`); other macro bodies are opaque tokens and add nothing.
//!
//! A path past the record caps of [`collective::cartography::refs`] could
//! never resolve, so it is dropped here instead of refusing the file.

use std::collections::BTreeSet;

use collective::cartography::refs::{
    Import, MAX_PATH_SEGMENTS, MAX_SEGMENT_BYTES, PRIMITIVE_TYPES, RefKind, SymbolRef,
};
use collective::cartography::symbol::QUALNAME_SEPARATOR;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit_mut::{self, VisitMut};

/// The names `walk` finds, as references from symbol `from`.
pub fn collect(from: u32, walk: impl FnOnce(&mut Collector)) -> Vec<SymbolRef> {
    let mut collector = Collector::default();
    walk(&mut collector);
    collector
        .found
        .into_iter()
        .map(|(kind, path)| SymbolRef { from, kind, path })
        .collect()
}

/// Walks the parts of an `impl` block that belong to the block itself.
pub fn walk_impl(collector: &mut Collector, item: &mut syn::ItemImpl) {
    collector.visit_generics_mut(&mut item.generics);
    collector.visit_type_mut(&mut item.self_ty);
    if let Some((path, _)) = &mut item.trait_ {
        collector.add(RefKind::Implements, path);
        visit_mut::visit_path_mut(collector, path);
    }
}

/// Walks the parts of a `trait` that belong to the trait itself.
pub fn walk_trait(collector: &mut Collector, item: &mut syn::ItemTrait) {
    collector.visit_generics_mut(&mut item.generics);
    for bound in &mut item.supertraits {
        collector.visit_type_param_bound_mut(bound);
    }
}

/// Collects references while walking a node.
#[derive(Default)]
pub struct Collector {
    found: BTreeSet<(RefKind, Vec<String>)>,
}

impl Collector {
    fn add(&mut self, kind: RefKind, path: &syn::Path) {
        let segments: Vec<String> = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        let fits = !segments.is_empty()
            && segments.len() <= MAX_PATH_SEGMENTS
            && segments.iter().all(|s| s.len() <= MAX_SEGMENT_BYTES);
        let primitive = kind == RefKind::ReferencesType
            && segments.len() == 1
            && PRIMITIVE_TYPES.contains(&segments[0].as_str());
        if fits && !primitive {
            self.found.insert((kind, segments));
        }
    }
}

impl VisitMut for Collector {
    fn visit_expr_call_mut(&mut self, call: &mut syn::ExprCall) {
        let syn::Expr::Path(callee) = &mut *call.func else {
            return visit_mut::visit_expr_call_mut(self, call);
        };
        self.add(RefKind::Calls, &callee.path);
        visit_mut::visit_expr_path_mut(self, callee);
        for arg in &mut call.args {
            self.visit_expr_mut(arg);
        }
    }

    /// A path that isn't called, as `MAX_FILES` or `Shape::Empty`. A single
    /// lower-case name is almost always a local variable, so it is left out.
    fn visit_expr_path_mut(&mut self, value: &mut syn::ExprPath) {
        let name = value.path.get_ident().map(ToString::to_string);
        if name.is_none_or(|name| name.starts_with(char::is_uppercase)) {
            self.add(RefKind::ReferencesType, &value.path);
        }
        visit_mut::visit_expr_path_mut(self, value);
    }

    fn visit_expr_method_call_mut(&mut self, call: &mut syn::ExprMethodCall) {
        self.add(RefKind::Calls, &call.method.clone().into());
        visit_mut::visit_expr_method_call_mut(self, call);
    }

    fn visit_type_path_mut(&mut self, ty: &mut syn::TypePath) {
        self.add(RefKind::ReferencesType, &ty.path);
        visit_mut::visit_type_path_mut(self, ty);
    }

    fn visit_trait_bound_mut(&mut self, bound: &mut syn::TraitBound) {
        self.add(RefKind::ReferencesType, &bound.path);
        visit_mut::visit_trait_bound_mut(self, bound);
    }

    fn visit_expr_struct_mut(&mut self, literal: &mut syn::ExprStruct) {
        self.add(RefKind::ReferencesType, &literal.path);
        visit_mut::visit_expr_struct_mut(self, literal);
    }

    fn visit_pat_struct_mut(&mut self, pattern: &mut syn::PatStruct) {
        self.add(RefKind::ReferencesType, &pattern.path);
        visit_mut::visit_pat_struct_mut(self, pattern);
    }

    fn visit_pat_tuple_struct_mut(&mut self, pattern: &mut syn::PatTupleStruct) {
        self.add(RefKind::ReferencesType, &pattern.path);
        visit_mut::visit_pat_tuple_struct_mut(self, pattern);
    }

    fn visit_macro_mut(&mut self, mac: &mut syn::Macro) {
        let parser = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(mut args) = parser.parse2(mac.tokens.clone()) {
            for arg in &mut args {
                self.visit_expr_mut(arg);
            }
        }
        visit_mut::visit_macro_mut(self, mac);
    }
}

/// Every `use` import at module level, top level and inline `mod` blocks.
pub fn file_imports(file: &syn::File) -> Vec<Import> {
    let mut imports = Vec::new();
    module_imports(&file.items, &mut Vec::new(), &mut imports);
    imports
}

fn module_imports(items: &[syn::Item], scope: &mut Vec<String>, out: &mut Vec<Import>) {
    for item in items {
        match item {
            syn::Item::Use(item) => {
                let scope = scope.join(QUALNAME_SEPARATOR);
                use_tree(&item.tree, &mut Vec::new(), &scope, out);
            }
            syn::Item::Mod(module) => {
                if let Some((_, items)) = &module.content {
                    scope.push(module.ident.to_string());
                    module_imports(items, scope, out);
                    scope.pop();
                }
            }
            _ => {}
        }
    }
}

/// The name `self` takes in a `use` group (`use a::{self, b}`).
const SELF_SEGMENT: &str = "self";

fn use_tree(tree: &syn::UseTree, prefix: &mut Vec<String>, scope: &str, out: &mut Vec<Import>) {
    let mut push = |alias: String, path: Vec<String>| {
        let fits = !path.is_empty()
            && path.len() <= MAX_PATH_SEGMENTS
            && alias.len() <= MAX_SEGMENT_BYTES
            && path
                .iter()
                .all(|s| !s.is_empty() && s.len() <= MAX_SEGMENT_BYTES);
        if fits {
            out.push(Import {
                scope: scope.to_owned(),
                alias,
                path,
            });
        }
    };
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            use_tree(&path.tree, prefix, scope, out);
            prefix.pop();
        }
        syn::UseTree::Name(name) => {
            let ident = name.ident.to_string();
            if ident == SELF_SEGMENT {
                if let Some(last) = prefix.last() {
                    push(last.clone(), prefix.clone());
                }
            } else {
                let mut path = prefix.clone();
                path.push(ident.clone());
                push(ident, path);
            }
        }
        syn::UseTree::Rename(rename) => {
            let mut path = prefix.clone();
            if rename.ident != SELF_SEGMENT {
                path.push(rename.ident.to_string());
            }
            push(rename.rename.to_string(), path);
        }
        syn::UseTree::Glob(_) => push(String::new(), prefix.clone()),
        syn::UseTree::Group(group) => {
            for tree in &group.items {
                use_tree(tree, prefix, scope, out);
            }
        }
    }
}
