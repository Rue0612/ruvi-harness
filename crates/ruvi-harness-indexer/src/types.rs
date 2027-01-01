//! Types as the code writes them, for finding whose method a call is
//! (`docs/cartography-design.md` §4, Whose method).

use collective::cartography::refs::{MAX_PATH_SEGMENTS, MAX_SEGMENT_BYTES};
use collective::cartography::written::{
    MAX_TYPE_ARGS, MAX_TYPE_DEPTH, SLICE, TUPLE, Written, WrittenType,
};

/// The name of the type an `impl` or a trait is about.
const SELF_TYPE: &str = "Self";
/// Between a variant and its field in [`Written::field`].
const VARIANT_SEPARATOR: &str = ".";

/// The names that stand for another type here.
#[derive(Clone, Default)]
pub struct Names {
    /// What `Self` is.
    pub this: Option<WrittenType>,
    /// The type parameters in sight, by their bound; the innermost last.
    params: Vec<(String, WrittenType)>,
}

impl Names {
    /// Adds the parameters of `generics`. Each goes by its first trait.
    pub fn add_generics(&mut self, generics: &syn::Generics) {
        for param in generics.type_params() {
            let bound = self.first_trait(&param.bounds);
            self.params.push((param.ident.to_string(), bound));
        }
        for predicate in generics.where_clause.iter().flat_map(|w| &w.predicates) {
            let syn::WherePredicate::Type(predicate) = predicate else {
                continue;
            };
            let syn::Type::Path(bounded) = &predicate.bounded_ty else {
                continue;
            };
            let bound = self.first_trait(&predicate.bounds);
            let named = bounded.path.get_ident().map(ToString::to_string);
            let param = self
                .params
                .iter_mut()
                .rfind(|(name, _)| Some(name) == named.as_ref());
            if let Some((_, known)) = param
                && known.path.is_empty()
            {
                *known = bound;
            }
        }
    }

    /// Adds the parameters of `generics` as unknown: whoever uses the item
    /// chooses them.
    fn hide_params(&mut self, generics: &syn::Generics) {
        let params = generics.type_params();
        let unknown = params.map(|param| (param.ident.to_string(), WrittenType::default()));
        self.params.extend(unknown);
    }

    /// What stands for what in `item`.
    pub fn of_impl(item: &syn::ItemImpl) -> Self {
        let mut names = Self::default();
        names.add_generics(&item.generics);
        names.this = Some(names.written(&item.self_ty));
        names
    }

    /// What stands for what in `item`, whose `Self` goes by the trait.
    pub fn of_trait(item: &syn::ItemTrait) -> Self {
        let mut names = Self {
            this: Some(WrittenType {
                path: vec![item.ident.to_string()],
                args: Vec::new(),
            }),
            params: Vec::new(),
        };
        names.add_generics(&item.generics);
        names
    }

    /// Whether `ty` is only a type parameter, as in `impl<T> Trait for T`.
    pub fn is_param(&self, ty: &syn::Type) -> bool {
        let syn::Type::Path(ty) = ty else {
            return false;
        };
        let name = ty.path.get_ident();
        name.is_some_and(|name| self.params.iter().any(|(param, _)| name == param))
    }

    /// How many parameters are in sight, for [`Self::forget_after`].
    pub fn params(&self) -> usize {
        self.params.len()
    }

    /// Drops the parameters added after there were `count`.
    pub fn forget_after(&mut self, count: usize) {
        self.params.truncate(count);
    }

    /// `ty` as written, or an empty one when that says nothing.
    pub fn written(&self, ty: &syn::Type) -> WrittenType {
        self.within(ty, MAX_TYPE_DEPTH)
    }

    /// The type that `path` names.
    pub fn of_path(&self, path: &syn::Path) -> WrittenType {
        self.start_within(path, path.segments.len(), MAX_TYPE_DEPTH)
    }

    /// The type that `path` goes through, as `Disk` in `Disk::open`.
    pub fn of_owner(&self, path: &syn::Path) -> WrittenType {
        let owner = path.segments.len().saturating_sub(1);
        self.start_within(path, owner, MAX_TYPE_DEPTH)
    }

    fn first_trait<'a>(
        &self,
        bounds: impl IntoIterator<Item = &'a syn::TypeParamBound>,
    ) -> WrittenType {
        let first = bounds.into_iter().find_map(|bound| match bound {
            // `?Sized`, `Send` and the like have no methods.
            syn::TypeParamBound::Trait(bound) => {
                let ty = self.path_within(&bound.path, 0);
                let marker = ty.path.last().is_some_and(|n| MARKERS.contains(&&**n));
                (!marker).then_some(ty)
            }
            _ => None,
        });
        first.unwrap_or_default()
    }

    fn within(&self, ty: &syn::Type, levels: usize) -> WrittenType {
        let named = |name: &str, args: Vec<WrittenType>| WrittenType {
            path: vec![name.to_owned()],
            args,
        };
        match ty {
            syn::Type::Reference(ty) => self.within(&ty.elem, levels),
            syn::Type::Paren(ty) => self.within(&ty.elem, levels),
            syn::Type::Group(ty) => self.within(&ty.elem, levels),
            syn::Type::Path(ty) if ty.qself.is_none() => self.path_within(&ty.path, levels),
            syn::Type::ImplTrait(ty) => self.first_trait(&ty.bounds),
            syn::Type::TraitObject(ty) => self.first_trait(&ty.bounds),
            syn::Type::Slice(ty) => named(SLICE, self.args([&*ty.elem], levels)),
            syn::Type::Array(ty) => named(SLICE, self.args([&*ty.elem], levels)),
            syn::Type::Tuple(ty) => named(TUPLE, self.args(&ty.elems, levels)),
            _ => WrittenType::default(),
        }
    }

    fn path_within(&self, path: &syn::Path, levels: usize) -> WrittenType {
        self.start_within(path, path.segments.len(), levels)
    }

    /// The type that the first `count` names of `path` are.
    fn start_within(&self, path: &syn::Path, count: usize, levels: usize) -> WrittenType {
        let mut segments = path_segments(path);
        segments.truncate(count);
        if let [name] = segments.as_slice() {
            if name == SELF_TYPE {
                return self.this.clone().unwrap_or_default();
            }
            if let Some((_, bound)) = self.params.iter().rfind(|(param, _)| name == param) {
                return bound.clone();
            }
        }
        // `Self::Item` and `T::Item` name a type written elsewhere.
        let first = segments.first().map(String::as_str);
        let associated = first == Some(SELF_TYPE)
            || segments.len() > 1 && self.params.iter().any(|(p, _)| first == Some(p));
        if associated || !path_fits(&segments) {
            return WrittenType::default();
        }
        let args = match path
            .segments
            .iter()
            .nth(count.saturating_sub(1))
            .map(|last| &last.arguments)
        {
            Some(syn::PathArguments::AngleBracketed(list)) => self.args(
                list.args.iter().filter_map(|arg| match arg {
                    syn::GenericArgument::Type(ty) => Some(ty),
                    _ => None,
                }),
                levels,
            ),
            _ => Vec::new(),
        };
        WrittenType {
            path: segments,
            args,
        }
    }

    fn args<'a>(
        &self,
        types: impl IntoIterator<Item = &'a syn::Type>,
        levels: usize,
    ) -> Vec<WrittenType> {
        let Some(levels) = levels.checked_sub(1) else {
            return Vec::new();
        };
        let args = types.into_iter().take(MAX_TYPE_ARGS);
        args.map(|ty| self.within(ty, levels)).collect()
    }
}

/// Traits that say little of a value: most have no methods.
const MARKERS: &[&str] = &["Sized", "Send", "Sync", "Unpin", "Copy", "Clone"];

/// The names of `path`.
pub fn path_segments(path: &syn::Path) -> Vec<String> {
    let segments = path.segments.iter();
    segments.map(|s| s.ident.to_string()).collect()
}

/// Whether a path keeps to the limits of the records.
pub fn path_fits(path: &[String]) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_SEGMENTS
        && path.iter().all(|s| s.len() <= MAX_SEGMENT_BYTES)
}

/// How the field `name` of `variant` is written.
pub fn variant_field(variant: &str, name: &str) -> String {
    format!("{variant}{VARIANT_SEPARATOR}{name}")
}

/// The types written for a whole item, as symbol `of`.
pub fn of_item(names: &mut Names, of: u32, item: &syn::Item) -> Vec<Written> {
    let params = names.params();
    let mut out = Vec::new();
    match item {
        syn::Item::Fn(item) => out.extend(of_signature(names, of, &item.sig)),
        syn::Item::Const(item) => out.extend(one(of, "", names.written(&item.ty))),
        syn::Item::Static(item) => out.extend(one(of, "", names.written(&item.ty))),
        syn::Item::Type(item) => {
            names.hide_params(&item.generics);
            out.extend(one(of, "", names.written(&item.ty)));
        }
        syn::Item::Struct(item) => {
            names.hide_params(&item.generics);
            out.extend(fields(names, of, None, &item.fields));
        }
        syn::Item::Enum(item) => {
            names.hide_params(&item.generics);
            for variant in &item.variants {
                let name = variant.ident.to_string();
                out.extend(fields(names, of, Some(&name), &variant.fields));
            }
        }
        _ => {}
    }
    names.forget_after(params);
    out
}

/// What the function of symbol `of` gives.
pub fn of_signature(names: &mut Names, of: u32, signature: &syn::Signature) -> Option<Written> {
    let syn::ReturnType::Type(_, ty) = &signature.output else {
        return None;
    };
    let params = names.params();
    names.hide_params(&signature.generics);
    let written = one(of, "", names.written(ty));
    names.forget_after(params);
    written
}

/// The type `ty` of `field` of symbol `of`, when the code says it.
pub fn one(of: u32, field: &str, ty: WrittenType) -> Option<Written> {
    let fits = !ty.path.is_empty() && field.len() <= MAX_SEGMENT_BYTES;
    fits.then(|| Written {
        of,
        field: field.to_owned(),
        ty,
    })
}

fn fields(names: &Names, of: u32, variant: Option<&str>, fields: &syn::Fields) -> Vec<Written> {
    let written = fields.iter().enumerate().filter_map(|(at, field)| {
        let name = field
            .ident
            .as_ref()
            .map_or_else(|| at.to_string(), ToString::to_string);
        let name = match variant {
            Some(variant) => variant_field(variant, &name),
            None => name,
        };
        one(of, &name, names.written(&field.ty))
    });
    written.collect()
}
