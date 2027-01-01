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
use collective::cartography::written::{Receiver, Step, Written};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit_mut::{self, VisitMut};

use crate::types::{self, Names};
use crate::values::{Values, step};

/// The names and the written types `walk` finds, for symbol `from`. `names`
/// is what stands for what around it.
pub fn collect(
    from: u32,
    names: &Names,
    walk: impl FnOnce(&mut Collector),
) -> (Vec<SymbolRef>, Vec<Written>) {
    let mut collector = Collector {
        of: from,
        found: BTreeSet::new(),
        written: Vec::new(),
        values: Values::within(names.clone()),
    };
    walk(&mut collector);
    let refs = collector.found.into_iter();
    let refs = refs.map(|(kind, path, on)| SymbolRef {
        from,
        kind,
        path,
        on,
    });
    (refs.collect(), collector.written)
}

/// Walks the parts of an `impl` block that belong to the block itself.
pub fn walk_impl(collector: &mut Collector, item: &mut syn::ItemImpl) {
    let names = &collector.values.names;
    if !names.is_param(&item.self_ty) {
        let this = names.this.clone().unwrap_or_default();
        collector.written.extend(types::one(collector.of, "", this));
    }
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

/// Walks a whole item that has no symbols inside.
pub fn walk_item(collector: &mut Collector, item: &mut syn::Item) {
    let names = &mut collector.values.names;
    let written = types::of_item(names, collector.of, item);
    collector.written.extend(written);
    collector.visit_item_mut(item);
}

/// Walks a member of an `impl` block.
pub fn walk_impl_item(collector: &mut Collector, member: &mut syn::ImplItem) {
    match &*member {
        syn::ImplItem::Fn(item) => collector.write_signature(&item.sig),
        syn::ImplItem::Const(item) => collector.write(&item.ty),
        syn::ImplItem::Type(item) => collector.write(&item.ty),
        _ => {}
    }
    collector.visit_impl_item_mut(member);
}

/// Walks a member of a `trait`.
pub fn walk_trait_item(collector: &mut Collector, member: &mut syn::TraitItem) {
    match &*member {
        syn::TraitItem::Fn(item) => collector.write_signature(&item.sig),
        syn::TraitItem::Const(item) => collector.write(&item.ty),
        _ => {}
    }
    collector.visit_trait_item_mut(member);
}

/// Collects references while walking a node.
pub struct Collector {
    /// The symbol it is for.
    of: u32,
    found: BTreeSet<(RefKind, Vec<String>, Option<Receiver>)>,
    written: Vec<Written>,
    values: Values,
}

impl Collector {
    fn write(&mut self, ty: &syn::Type) {
        let ty = self.values.names.written(ty);
        self.written.extend(types::one(self.of, "", ty));
    }

    fn write_signature(&mut self, signature: &syn::Signature) {
        let names = &mut self.values.names;
        let written = types::of_signature(names, self.of, signature);
        self.written.extend(written);
    }

    /// Runs `walk` in a scope of its own.
    fn scoped(&mut self, walk: impl FnOnce(&mut Self)) {
        let seen = self.values.enter();
        walk(self);
        self.values.leave(seen);
    }

    fn add(&mut self, kind: RefKind, path: &syn::Path) {
        self.add_on(kind, path, None);
    }

    fn add_on(&mut self, kind: RefKind, path: &syn::Path, on: Option<Receiver>) {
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
            self.found.insert((kind, segments, on));
        }
    }
}

impl VisitMut for Collector {
    fn visit_item_fn_mut(&mut self, item: &mut syn::ItemFn) {
        self.scoped(|this| {
            this.values.bind_signature(&item.sig);
            visit_mut::visit_item_fn_mut(this, item);
        });
    }

    fn visit_impl_item_fn_mut(&mut self, item: &mut syn::ImplItemFn) {
        self.scoped(|this| {
            this.values.bind_signature(&item.sig);
            visit_mut::visit_impl_item_fn_mut(this, item);
        });
    }

    fn visit_trait_item_fn_mut(&mut self, item: &mut syn::TraitItemFn) {
        self.scoped(|this| {
            this.values.bind_signature(&item.sig);
            visit_mut::visit_trait_item_fn_mut(this, item);
        });
    }

    /// Only an `impl` inside a function gets here.
    fn visit_item_impl_mut(&mut self, item: &mut syn::ItemImpl) {
        let inner = Names::of_impl(item);
        let outer = std::mem::replace(&mut self.values.names, inner);
        visit_mut::visit_item_impl_mut(self, item);
        self.values.names = outer;
    }

    fn visit_block_mut(&mut self, block: &mut syn::Block) {
        self.scoped(|this| visit_mut::visit_block_mut(this, block));
    }

    fn visit_local_mut(&mut self, local: &mut syn::Local) {
        visit_mut::visit_local_mut(self, local);
        let init = local.init.as_ref();
        let value = init.and_then(|init| self.values.of(&init.expr));
        self.values.bind(&local.pat, value);
    }

    fn visit_expr_let_mut(&mut self, condition: &mut syn::ExprLet) {
        visit_mut::visit_expr_let_mut(self, condition);
        let value = self.values.of(&condition.expr);
        self.values.bind(&condition.pat, value);
    }

    /// What `if let` binds is in sight until the `else`.
    fn visit_expr_if_mut(&mut self, branch: &mut syn::ExprIf) {
        self.scoped(|this| {
            this.visit_expr_mut(&mut branch.cond);
            this.visit_block_mut(&mut branch.then_branch);
        });
        if let Some((_, other)) = &mut branch.else_branch {
            self.visit_expr_mut(other);
        }
    }

    fn visit_expr_while_mut(&mut self, run: &mut syn::ExprWhile) {
        self.scoped(|this| visit_mut::visit_expr_while_mut(this, run));
    }

    fn visit_expr_for_loop_mut(&mut self, run: &mut syn::ExprForLoop) {
        self.visit_expr_mut(&mut run.expr);
        self.scoped(|this| {
            this.visit_pat_mut(&mut run.pat);
            let each = step(this.values.of(&run.expr), Step::Inner);
            this.values.bind(&run.pat, each);
            this.visit_block_mut(&mut run.body);
        });
    }

    fn visit_expr_match_mut(&mut self, choice: &mut syn::ExprMatch) {
        self.visit_expr_mut(&mut choice.expr);
        let value = self.values.of(&choice.expr);
        for arm in &mut choice.arms {
            self.scoped(|this| {
                this.values.bind(&arm.pat, value.clone());
                this.visit_arm_mut(arm);
            });
        }
    }

    fn visit_expr_closure_mut(&mut self, closure: &mut syn::ExprClosure) {
        self.scoped(|this| {
            for input in &closure.inputs {
                this.values.bind(input, None);
            }
            visit_mut::visit_expr_closure_mut(this, closure);
        });
    }

    fn visit_expr_call_mut(&mut self, call: &mut syn::ExprCall) {
        let syn::Expr::Path(callee) = &mut *call.func else {
            return visit_mut::visit_expr_call_mut(self, call);
        };
        // A closure is a value, and no function of its name.
        if self.values.local(&callee.path).is_none() {
            let owner = self.values.owner_of_call(&callee.path);
            self.add_on(RefKind::Calls, &callee.path, owner);
        }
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
        // Unknown is said too: it is still a method, never a function.
        let on = self.values.of(&call.receiver).unwrap_or_default();
        self.add_on(RefKind::Calls, &call.method.clone().into(), Some(on));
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
