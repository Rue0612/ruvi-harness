//! `ast1` normalization over `syn`'s tree (`docs/cartography-design.md` §4,
//! step 1), applied once to the whole parsed file before any symbol is
//! hashed.
//!
//! - **Docs:** every `doc` attribute goes, at every depth. `///` and `//!`
//!   are lexed as `#[doc = "…"]`, so both forms go; plain comments never
//!   reach the tree. Doc comments inside macro bodies are tokens, not
//!   attributes, so they stay.
//! - **Layout punctuation:** what rustfmt adds or removes when it changes a
//!   layout, without changing meaning: a trailing `,` in a comma list, a
//!   leading `|` in an or-pattern, and the optional `,` after a block-like
//!   match arm or after the last arm. `syn`'s printer puts back every comma
//!   that is required (a one-element tuple `(x,)`, a list before `..` or
//!   `...`), and a struct literal's comma before `..base` is kept, because
//!   without it `a: 1 ..base` would read as a range. Macro and attribute
//!   arguments are raw tokens; [`crate::macro_tokens`] handles them.
//!
//! - **Layout blocks:** a closure body or match arm that is a block holding
//!   only one expression is hashed as that expression, since rustfmt adds
//!   or removes those braces by line width. (`{ x }` and `x` can differ in
//!   when temporaries drop; the hash accepts that edge.)
//!
//! Without this, reformatting a long signature or match vertically would
//! change hashes, breaking the "rustfmt keeps the hash" promise.

use quote::ToTokens;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit_mut::{self, VisitMut};

use crate::macro_tokens::drop_layout_commas;

/// Name of the attribute that `///`, `//!` and `#[doc]` produce.
const DOC_ATTRIBUTE: &str = "doc";

/// The macro whose body is a matcher definition, not arguments.
pub const MACRO_RULES: &str = "macro_rules";

/// Normalizes the whole file in place.
pub fn normalize(file: &mut syn::File) {
    Normalizer.visit_file_mut(file);
}

struct Normalizer;

/// Macro arguments read as expressions.
type ExprList = Punctuated<syn::Expr, syn::token::Comma>;

/// Overrides that drop a list's trailing separator, then walk on.
macro_rules! drop_trailing_separator {
    ($($method:ident($node:ident: $ty:ty) => $list:expr;)*) => {
        $(
            fn $method(&mut self, $node: &mut $ty) {
                $list.pop_punct();
                visit_mut::$method(self, $node);
            }
        )*
    };
}

impl VisitMut for Normalizer {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|attr| !attr.path().is_ident(DOC_ATTRIBUTE));
        for attr in attrs {
            self.visit_attribute_mut(attr);
        }
    }

    /// Arguments that parse as a comma list of expressions (`assert_eq!`,
    /// `vec![…]`, `format!`: what rustfmt formats) are normalized like any
    /// expression; other macro bodies only lose layout commas.
    fn visit_macro_mut(&mut self, node: &mut syn::Macro) {
        let tokens = std::mem::take(&mut node.tokens);
        node.tokens = match node.delimiter {
            syn::MacroDelimiter::Paren(_) | syn::MacroDelimiter::Bracket(_) => {
                match ExprList::parse_terminated.parse2(tokens.clone()) {
                    Ok(mut args) => {
                        args.pop_punct();
                        args.iter_mut().for_each(|arg| self.visit_expr_mut(arg));
                        args.into_token_stream()
                    }
                    Err(_) => drop_layout_commas(tokens),
                }
            }
            syn::MacroDelimiter::Brace(_) => drop_layout_commas(tokens),
        };
        visit_mut::visit_macro_mut(self, node);
    }

    fn visit_meta_list_mut(&mut self, node: &mut syn::MetaList) {
        node.tokens = drop_layout_commas(std::mem::take(&mut node.tokens));
        visit_mut::visit_meta_list_mut(self, node);
    }

    /// rustfmt leaves `macro_rules!` bodies alone, and their commas are
    /// matcher syntax: only the docs go.
    fn visit_item_macro_mut(&mut self, node: &mut syn::ItemMacro) {
        if node.mac.path.is_ident(MACRO_RULES) {
            self.visit_attributes_mut(&mut node.attrs);
        } else {
            visit_mut::visit_item_macro_mut(self, node);
        }
    }

    fn visit_expr_struct_mut(&mut self, node: &mut syn::ExprStruct) {
        if node.dot2_token.is_none() {
            node.fields.pop_punct();
        }
        visit_mut::visit_expr_struct_mut(self, node);
    }

    fn visit_pat_or_mut(&mut self, node: &mut syn::PatOr) {
        node.leading_vert = None;
        visit_mut::visit_pat_or_mut(self, node);
    }

    fn visit_expr_match_mut(&mut self, node: &mut syn::ExprMatch) {
        let last = node.arms.len().saturating_sub(1);
        for (index, arm) in node.arms.iter_mut().enumerate() {
            unwrap_single_expression_block(&mut arm.body);
            arm.comma = if index == last || is_block_like(&arm.body) {
                None
            } else {
                Some(syn::token::Comma::default())
            };
        }
        visit_mut::visit_expr_match_mut(self, node);
    }

    fn visit_expr_closure_mut(&mut self, node: &mut syn::ExprClosure) {
        node.inputs.pop_punct();
        // A closure with a return type needs its block.
        if matches!(node.output, syn::ReturnType::Default) {
            unwrap_single_expression_block(&mut node.body);
        }
        visit_mut::visit_expr_closure_mut(self, node);
    }

    drop_trailing_separator! {
        visit_fields_named_mut(node: syn::FieldsNamed) => node.named;
        visit_fields_unnamed_mut(node: syn::FieldsUnnamed) => node.unnamed;
        visit_item_enum_mut(node: syn::ItemEnum) => node.variants;
        visit_expr_array_mut(node: syn::ExprArray) => node.elems;
        visit_expr_call_mut(node: syn::ExprCall) => node.args;
        visit_expr_method_call_mut(node: syn::ExprMethodCall) => node.args;
        visit_expr_tuple_mut(node: syn::ExprTuple) => node.elems;
        visit_generics_mut(node: syn::Generics) => node.params;
        visit_bound_lifetimes_mut(node: syn::BoundLifetimes) => node.lifetimes;
        visit_precise_capture_mut(node: syn::PreciseCapture) => node.params;
        visit_where_clause_mut(node: syn::WhereClause) => node.predicates;
        visit_use_group_mut(node: syn::UseGroup) => node.items;
        visit_signature_mut(node: syn::Signature) => node.inputs;
        visit_pat_slice_mut(node: syn::PatSlice) => node.elems;
        visit_pat_struct_mut(node: syn::PatStruct) => node.fields;
        visit_pat_tuple_mut(node: syn::PatTuple) => node.elems;
        visit_pat_tuple_struct_mut(node: syn::PatTupleStruct) => node.elems;
        visit_angle_bracketed_generic_arguments_mut(node: syn::AngleBracketedGenericArguments) => node.args;
        visit_parenthesized_generic_arguments_mut(node: syn::ParenthesizedGenericArguments) => node.inputs;
        visit_type_fn_ptr_mut(node: syn::TypeFnPtr) => node.inputs;
        visit_type_tuple_mut(node: syn::TypeTuple) => node.elems;
    }
}

/// `{ expr }` (no statements, label, attributes or `unsafe`) becomes
/// `expr`, repeatedly: rustfmt wraps a closure body or match arm in such a
/// block when it no longer fits on one line, and unwraps it when it does.
/// `{ return x; }` (also `break`, `continue`) becomes `return x`: rustfmt
/// adds that `;` when it wraps a diverging arm, and it changes nothing.
fn unwrap_single_expression_block(expr: &mut syn::Expr) {
    while let syn::Expr::Block(block) = expr {
        let [syn::Stmt::Expr(inner, semi)] = block.block.stmts.as_slice() else {
            return;
        };
        let unwrappable = semi.is_none() || is_diverging(inner);
        if !unwrappable || block.label.is_some() || !block.attrs.is_empty() {
            return;
        }
        let Some(syn::Stmt::Expr(inner, _)) = block.block.stmts.pop() else {
            return;
        };
        *expr = inner;
    }
}

const fn is_diverging(expr: &syn::Expr) -> bool {
    matches!(
        expr,
        syn::Expr::Return(_) | syn::Expr::Break(_) | syn::Expr::Continue(_)
    )
}

/// Arm bodies after which the `,` is optional.
const fn is_block_like(expr: &syn::Expr) -> bool {
    matches!(
        expr,
        syn::Expr::Block(_)
            | syn::Expr::If(_)
            | syn::Expr::Match(_)
            | syn::Expr::Loop(_)
            | syn::Expr::While(_)
            | syn::Expr::ForLoop(_)
            | syn::Expr::Unsafe(_)
    )
}
