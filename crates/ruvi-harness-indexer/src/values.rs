//! What the code says of the values in a function: enough to tell what each
//! method is called on (`docs/cartography-design.md` §4, Whose method).
//!
//! Only what is written counts: the type of a parameter, a `let` or a field,
//! what a function says it gives, and the name in `Store::open()`. A value
//! that none of these tells is unknown, and hides an outer one of its name.

use collective::cartography::refs::MAX_SEGMENT_BYTES;
use collective::cartography::written::{
    MAX_STEPS, Receiver, SLICE, Start, Step, TUPLE, WrittenType,
};

use crate::types::{Names, path_fits, path_segments, variant_field};

/// Most expressions between a value and where it starts.
const MAX_EXPR_DEPTH: usize = 16;
/// Variants whose only field is what the value holds.
const HOLDING_VARIANTS: &[&str] = &["Some", "Ok"];

/// The values in sight.
pub struct Values {
    /// The names that stand for a type.
    pub names: Names,
    /// Each name and its value, the innermost last; none is unknown.
    locals: Vec<(String, Option<Receiver>)>,
}

/// What was in sight, for [`Values::leave`].
#[derive(Clone, Copy)]
pub struct Seen {
    locals: usize,
    params: usize,
}

impl Values {
    /// No values yet, inside an item where `names` hold.
    pub fn within(names: Names) -> Self {
        Self {
            names,
            locals: Vec::new(),
        }
    }

    /// Starts a scope.
    pub fn enter(&self) -> Seen {
        Seen {
            locals: self.locals.len(),
            params: self.names.params(),
        }
    }

    /// Ends the scope that started at `seen`.
    pub fn leave(&mut self, seen: Seen) {
        self.locals.truncate(seen.locals);
        self.names.forget_after(seen.params);
    }

    /// Brings the parameters of a function in sight.
    pub fn bind_signature(&mut self, signature: &syn::Signature) {
        self.names.add_generics(&signature.generics);
        for input in &signature.inputs {
            match input {
                syn::FnArg::Receiver(this) => {
                    let ty = match &this.kind {
                        syn::ReceiverKind::Typed(_, ty) => self.names.written(ty),
                        _ => self.names.this.clone().unwrap_or_default(),
                    };
                    self.locals.push((SELF_VALUE.to_owned(), typed(ty)));
                }
                syn::FnArg::Typed(input) => {
                    let value = typed(self.names.written(&input.ty));
                    self.bind(&input.pat, value);
                }
            }
        }
    }

    /// Brings the names of `pat` in sight, for a value of `value`.
    pub fn bind(&mut self, pat: &syn::Pat, value: Option<Receiver>) {
        match pat {
            syn::Pat::Ident(pat) => {
                if let Some((_, inner)) = &pat.subpat {
                    self.bind(inner, value.clone());
                }
                // `None` in a pattern names a variant, and binds nothing.
                let name = pat.ident.to_string();
                if !name.starts_with(char::is_uppercase) {
                    self.locals.push((name, value));
                }
            }
            syn::Pat::Type(pat) => {
                let written = typed(self.names.written(&pat.ty));
                self.bind(&pat.pat, written.or(value));
            }
            syn::Pat::Paren(pat) => self.bind(&pat.pat, value),
            syn::Pat::Reference(pat) => self.bind(&pat.pat, value),
            syn::Pat::Guard(pat) => self.bind(&pat.pat, value),
            syn::Pat::Or(pat) => {
                for case in &pat.cases {
                    self.bind(case, value.clone());
                }
            }
            syn::Pat::Tuple(pat) => {
                for (at, elem) in before_rest(&pat.elems) {
                    self.bind(elem, step(value.clone(), Step::Field(at.to_string())));
                }
            }
            syn::Pat::Slice(pat) => {
                for elem in &pat.elems {
                    // `rest @ ..` is a slice, not one of what it holds.
                    let rest = matches!(elem, syn::Pat::Ident(name) if name.subpat.is_some());
                    let held = (!rest).then(|| value.clone()).flatten();
                    self.bind(elem, step(held, Step::Inner));
                }
            }
            syn::Pat::TupleStruct(pat) => self.bind_tuple(pat, value),
            syn::Pat::Struct(pat) => {
                for field in &pat.fields {
                    let name = match &field.member {
                        syn::Member::Named(name) => name.to_string(),
                        syn::Member::Unnamed(index) => index.index.to_string(),
                    };
                    let value = self.field_of(&pat.path, &name);
                    self.bind(&field.pat, value);
                }
            }
            _ => {}
        }
    }

    fn bind_tuple(&mut self, pat: &syn::PatTupleStruct, value: Option<Receiver>) {
        let name = pat.path.segments.last().map(|last| last.ident.to_string());
        let holds = name.is_some_and(|name| HOLDING_VARIANTS.contains(&name.as_str()));
        if holds && let Some(held) = pat.elems.first() {
            return self.bind(held, step(value, Step::Inner));
        }
        for (at, elem) in before_rest(&pat.elems) {
            let value = self.field_of(&pat.path, &at.to_string());
            self.bind(elem, value);
        }
    }

    /// The field `name` of the struct or the variant that `path` names.
    fn field_of(&self, path: &syn::Path, name: &str) -> Option<Receiver> {
        let (owner, variant) = self.owner(path);
        let field = match variant {
            Some(variant) => variant_field(&variant, name),
            None => name.to_owned(),
        };
        step(typed(owner), Step::Field(field))
    }

    /// The type that `path` names, or goes through: `Shape` and `Circle` for
    /// `Shape::Circle`.
    fn owner(&self, path: &syn::Path) -> (WrittenType, Option<String>) {
        match through_type(path) {
            Some(last) => (self.names.of_owner(path), Some(last)),
            None => (self.names.of_path(path), None),
        }
    }

    /// The local value that `path` names, as a closure that is called.
    pub fn local(&self, path: &syn::Path) -> Option<&Option<Receiver>> {
        let name = path.get_ident()?;
        let found = self.locals.iter().rfind(|(local, _)| name == local);
        found.map(|(_, value)| value)
    }

    /// The type that the function at `path` belongs to, as `Disk` in
    /// `Disk::open`.
    pub fn owner_of_call(&self, path: &syn::Path) -> Option<Receiver> {
        through_type(path)?;
        typed(self.names.of_owner(path))
    }

    /// What the code says of `expr`.
    pub fn of(&self, expr: &syn::Expr) -> Option<Receiver> {
        self.traced(expr, MAX_EXPR_DEPTH)
    }

    fn traced(&self, expr: &syn::Expr, depth: usize) -> Option<Receiver> {
        let depth = depth.checked_sub(1)?;
        match expr {
            syn::Expr::Path(path) if path.qself.is_none() => self.of_path(&path.path),
            syn::Expr::Paren(inner) => self.traced(&inner.expr, depth),
            syn::Expr::Group(inner) => self.traced(&inner.expr, depth),
            syn::Expr::Reference(inner) => self.traced(&inner.expr, depth),
            syn::Expr::Await(inner) => self.traced(&inner.base, depth),
            syn::Expr::Unary(inner) if matches!(inner.op, syn::UnOp::Deref(_)) => {
                self.traced(&inner.expr, depth)
            }
            syn::Expr::Field(field) => {
                let name = match &field.member {
                    syn::Member::Named(name) => name.to_string(),
                    syn::Member::Unnamed(index) => index.index.to_string(),
                };
                step(self.traced(&field.base, depth), Step::Field(name))
            }
            syn::Expr::MethodCall(call) => step(
                self.traced(&call.receiver, depth),
                Step::Method(call.method.to_string()),
            ),
            syn::Expr::Try(inner) => step(self.traced(&inner.expr, depth), Step::Inner),
            syn::Expr::Index(index) => {
                let whole = self.traced(&index.expr, depth);
                if matches!(&*index.index, syn::Expr::Range(_)) {
                    return whole;
                }
                step(whole, Step::Inner)
            }
            syn::Expr::Call(call) => match &*call.func {
                syn::Expr::Path(callee) if callee.qself.is_none() => self.of_call(&callee.path),
                _ => None,
            },
            syn::Expr::Struct(literal) => typed(self.owner(&literal.path).0),
            syn::Expr::Cast(cast) => typed(self.names.written(&cast.ty)),
            syn::Expr::Lit(literal) => typed(of_literal(&literal.lit)?),
            syn::Expr::Array(_) | syn::Expr::Repeat(_) => typed(named(SLICE)),
            syn::Expr::Tuple(_) => typed(named(TUPLE)),
            syn::Expr::Macro(call) => typed(of_macro(&call.mac)?),
            _ => None,
        }
    }

    /// A path that isn't called: a local, a constant, a unit struct or
    /// a variant.
    fn of_path(&self, path: &syn::Path) -> Option<Receiver> {
        if let Some(value) = self.local(path) {
            return value.clone();
        }
        let last = path.segments.last()?.ident.to_string();
        if is_constant(&last) {
            // `Self::LIMIT` has no type of its own here.
            return through_type(path).is_none().then(|| item(path)).flatten();
        }
        is_type(&last).then(|| typed(self.owner(path).0)).flatten()
    }

    /// What the function at `path` gives: a value of a tuple struct or a
    /// variant for a type's name.
    fn of_call(&self, path: &syn::Path) -> Option<Receiver> {
        if self.local(path).is_some() {
            return None;
        }
        let last = path.segments.last()?.ident.to_string();
        if is_type(&last) {
            if HOLDING_VARIANTS.contains(&last.as_str()) {
                return None;
            }
            return typed(self.owner(path).0);
        }
        match through_type(path) {
            Some(last) => step(typed(self.names.of_owner(path)), Step::Method(last)),
            None => item(path),
        }
    }
}

/// The name of the value a method is called on, in its own body.
const SELF_VALUE: &str = "self";

/// `value` and one more step, or unknown when that is too far.
pub fn step(value: Option<Receiver>, step: Step) -> Option<Receiver> {
    let mut value = value?;
    let fits = match &step {
        Step::Field(name) | Step::Method(name) => name.len() <= MAX_SEGMENT_BYTES,
        Step::Inner => true,
    };
    (fits && value.steps.len() < MAX_STEPS).then(|| {
        value.steps.push(step);
        value
    })
}

fn typed(ty: WrittenType) -> Option<Receiver> {
    (!ty.path.is_empty()).then(|| Receiver {
        start: Some(Start::Type(ty)),
        steps: Vec::new(),
    })
}

fn item(path: &syn::Path) -> Option<Receiver> {
    let segments = path_segments(path);
    path_fits(&segments).then(|| Receiver {
        start: Some(Start::Item(segments)),
        steps: Vec::new(),
    })
}

fn named(name: &str) -> WrittenType {
    WrittenType {
        path: vec![name.to_owned()],
        args: Vec::new(),
    }
}

/// The last name of `path`, when it goes through a type.
fn through_type(path: &syn::Path) -> Option<String> {
    let mut names = path.segments.iter().rev();
    let last = names.next()?.ident.to_string();
    is_type(&names.next()?.ident.to_string()).then_some(last)
}

/// Whether `name` is written as types are.
fn is_type(name: &str) -> bool {
    name.starts_with(char::is_uppercase) && !is_constant(name)
}

/// Whether `name` is written as constants are. One letter is a type.
fn is_constant(name: &str) -> bool {
    name.len() > 1 && name.starts_with(char::is_uppercase) && !name.contains(char::is_lowercase)
}

/// The patterns before a `..`, each with its place.
fn before_rest<'a>(
    elems: impl IntoIterator<Item = &'a syn::Pat>,
) -> impl Iterator<Item = (usize, &'a syn::Pat)> {
    let before = elems.into_iter();
    before
        .take_while(|elem| !matches!(elem, syn::Pat::Rest(_)))
        .enumerate()
}

fn of_literal(literal: &syn::Lit) -> Option<WrittenType> {
    Some(named(match literal {
        syn::Lit::Str(_) => "str",
        syn::Lit::ByteStr(_) => SLICE,
        syn::Lit::Char(_) => "char",
        syn::Lit::Bool(_) => "bool",
        syn::Lit::Byte(_) => "u8",
        syn::Lit::Int(_) => "i32",
        syn::Lit::Float(_) => "f64",
        _ => return None,
    }))
}

/// What the standard macros that make a value give.
fn of_macro(mac: &syn::Macro) -> Option<WrittenType> {
    let name = mac.path.get_ident()?;
    if name == "format" {
        Some(named("String"))
    } else if name == "vec" {
        Some(named("Vec"))
    } else {
        None
    }
}
