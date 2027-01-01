//! Whose method a call is, from the types written in the code (design §4,
//! Whose method): the type each value has, and the methods each type has.
//!
//! Nothing is inferred beyond what the code writes. A value it says nothing
//! of stays unknown, and its method is looked up by name as before.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::graph::{GraphFile, NodeId};
use super::index::Sort;
use super::lookup::{FileUses, Lookup, Tree};
use super::refs::{FileRefs, RefKind, SymbolRef};
use super::std_types::{self, Gives};
use super::symbol::{QUALNAME_SEPARATOR, SymbolKind};
use super::written::{Receiver, Start, Step, WrittenType};

/// Most aliases followed from one type.
const MAX_ALIASES: usize = 4;
/// Most wrappers looked behind, as in `Arc<Mutex<Box<T>>>`.
const MAX_WRAPPERS: usize = 4;
/// The trait that lends a type the methods of another.
const DEREF_TRAIT: &str = "Deref";
/// What a method calls its own type.
const SELF_TYPE: &str = "Self";
/// A holder for what a cell or a map gives: `lock()`, `get()`.
const ANY_HOLDER: &str = "Option";

/// A type, as far as the code says it.
#[derive(Clone, Debug, Default)]
pub(super) struct Known<'a> {
    pub(super) named: Named<'a>,
    args: Rc<[Self]>,
}

/// Which type it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Named<'a> {
    /// A type or a trait of the tree.
    Own(NodeId),
    /// A type of the standard library.
    Std(&'a str),
    /// A type of another program, that holds none of this one.
    Outside,
    #[default]
    Unknown,
}

/// The types and the methods of a tree.
#[derive(Default)]
pub(super) struct Owners<'a> {
    written: HashMap<(NodeId, &'a str), Known<'a>>,
    /// The methods of a type's own `impl` blocks, and of a trait.
    own: HashMap<(NodeId, &'a str), Vec<NodeId>>,
    /// The methods a type has through the traits it implements.
    through: HashMap<(NodeId, &'a str), Vec<NodeId>>,
    /// The traits that each type implements.
    traits: HashMap<NodeId, Vec<NodeId>>,
    /// The methods with which types implement a trait's.
    implementing: HashMap<(NodeId, &'a str), Vec<NodeId>>,
    /// The methods that a trait has, and not one type.
    of_traits: HashSet<NodeId>,
    /// The types that lend the methods of another.
    lending: HashSet<NodeId>,
}

/// The targets of a call, and whether each is a guess.
type Targets = Vec<(NodeId, bool)>;

impl<'a> Owners<'a> {
    /// The types and methods of `files`.
    pub(super) fn of(files: &'a [(GraphFile, &'a FileRefs)], tree: Tree<'_, 'a>) -> Self {
        let mut owners = Self::default();
        for (index, (file, refs)) in files.iter().enumerate() {
            let at = u32::try_from(index).unwrap_or(u32::MAX);
            let mut uses = FileUses::new(file, refs);
            for written in &refs.written {
                if let Some(lookup) = uses.lookup(tree, at, written.of) {
                    let node = NodeId {
                        file: at,
                        symbol: written.of,
                    };
                    owners.add_written(node, &written.field, lookup.known(&written.ty));
                }
            }
            let mut implemented = HashMap::new();
            for reference in &refs.refs {
                if reference.kind == RefKind::Implements
                    && let Some(lookup) = uses.lookup(tree, at, reference.from)
                {
                    let found = match lookup.type_named(&reference.path) {
                        Named::Own(found) => Some(found),
                        _ => None,
                    };
                    let name = reference.path.last().map_or("", String::as_str);
                    implemented.insert(reference.from, (name, found));
                }
            }
            for (symbol, record) in file.symbols.iter().enumerate() {
                if matches!(record.kind, SymbolKind::Impl | SymbolKind::Trait) {
                    let symbol = u32::try_from(symbol).unwrap_or(u32::MAX);
                    let holder = NodeId { file: at, symbol };
                    owners.add_members(file, holder, implemented.get(&symbol).copied());
                }
            }
        }
        owners
    }

    /// Adds the type written for `field` of `node`.
    pub(super) fn add_written(&mut self, node: NodeId, field: &'a str, ty: Known<'a>) {
        self.written.insert((node, field), ty);
    }

    /// Adds the members of the trait or the `impl` at `at` of `file`. An
    /// `impl` needs its type first, by [`Self::add_written`]. `implemented`
    /// is its trait, as written and as found.
    pub(super) fn add_members(
        &mut self,
        file: &'a GraphFile,
        at: NodeId,
        implemented: Option<(&str, Option<NodeId>)>,
    ) {
        let Some(holder) = file.symbols.get(at.symbol as usize) else {
            return;
        };
        let is_trait = holder.kind == SymbolKind::Trait;
        let of = if is_trait {
            Some(at)
        } else {
            match self.written.get(&(at, "")).map(|ty| ty.named) {
                Some(Named::Own(ty)) => Some(ty),
                _ => None,
            }
        };
        let found = implemented.and_then(|(_, found)| found);
        if let Some(of) = of.filter(|_| !is_trait) {
            if let Some((DEREF_TRAIT, _)) = implemented {
                self.lending.insert(of);
            }
            if let Some(found) = found {
                self.traits.entry(of).or_default().push(found);
            }
        }
        let members = file.symbols.iter().enumerate().skip(at.symbol as usize + 1);
        for (index, symbol) in members {
            let rest = symbol.qualname.strip_prefix(&holder.qualname);
            let Some(name) = rest.and_then(|rest| rest.strip_prefix(QUALNAME_SEPARATOR)) else {
                break;
            };
            if symbol.kind != SymbolKind::Method {
                continue;
            }
            let method = NodeId {
                file: at.file,
                symbol: u32::try_from(index).unwrap_or(u32::MAX),
            };
            let of_trait = is_trait || of.is_none();
            if of_trait {
                self.of_traits.insert(method);
            }
            if let Some(of) = of {
                let methods = match implemented {
                    Some(_) => &mut self.through,
                    None => &mut self.own,
                };
                methods.entry((of, name)).or_default().push(method);
            }
            if let Some(found) = found {
                let methods = self.implementing.entry((found, name)).or_default();
                methods.push(method);
            }
        }
    }

    /// What the method that `reference` calls is, when the code says what it
    /// is called on. `key` is its path, for what the name alone finds.
    pub(super) fn called(
        &self,
        lookup: &Lookup<'_, '_, 'a>,
        reference: &'a SymbolRef,
        key: &[&'a str],
        expanded: &mut Vec<&'a str>,
    ) -> Option<Targets> {
        let on = reference.on.as_ref()?;
        let name = reference.path.last()?;
        let value = self.resolved(self.value(lookup, on));
        let behind = self.behind(value.clone());
        let wrapper = matches!(value.named, Named::Std(std) if std_types::is_wrapper(std));
        let of = match behind.named {
            Named::Unknown => return None,
            _ if wrapper && std_types::is_of_wrappers(name) => None,
            Named::Std(_) | Named::Outside => None,
            Named::Own(of) => Some(of),
        };
        let found = of.map_or(&[][..], |of| self.methods(of, name));
        if !found.is_empty() {
            let guess = found.len() > 1;
            let sure = found.iter().map(|&method| (method, guess));
            // Through a trait, the method of any type that implements it.
            let any = of.and_then(|of| self.implementing.get(&(of, name.as_str())));
            let any = any.into_iter().flatten().map(|&method| (method, true));
            return Some(sure.chain(any).collect());
        }
        // `Shape::Circle(1)` calls no method, and a path to a standard type
        // finds nothing here anyway.
        // A trait may have the method from one it builds on.
        let lent = of.is_some_and(|of| self.lending.contains(&of) || lookup.is_trait(of));
        if lent || !reference.is_method_call() && reference.path[0] != SELF_TYPE {
            return None;
        }
        // It is no method of another type of the tree, but it may be one
        // that a trait gives to many.
        let named = lookup.resolve(key, Sort::Method, expanded);
        let maybe = named
            .into_iter()
            .filter(|method| self.of_traits.contains(method));
        Some(maybe.map(|method| (method, true)).collect())
    }

    /// The methods called `name` of `ty`: its own, else those of a trait it
    /// implements, else the ones those traits write themselves.
    fn methods<'s>(&'s self, ty: NodeId, name: &'s str) -> &'s [NodeId] {
        let key = (ty, name);
        let own = self.own.get(&key).or_else(|| self.through.get(&key));
        let given = || {
            let traits = self.traits.get(&ty).into_iter().flatten();
            traits.copied().find_map(|of| self.own.get(&(of, name)))
        };
        own.or_else(given).map_or(&[], Vec::as_slice)
    }

    /// The type of the value that `on` leads to.
    fn value(&self, lookup: &Lookup<'_, '_, 'a>, on: &'a Receiver) -> Known<'a> {
        let start = match &on.start {
            None => return Known::default(),
            Some(Start::Type(ty)) => lookup.known(ty),
            Some(Start::Item(path)) => match lookup.item(path) {
                Some(item) => self.written(item, ""),
                None => return Known::default(),
            },
        };
        on.steps.iter().fold(start, |value, step| {
            let value = self.behind(self.resolved(value));
            match step {
                Step::Field(name) => self.field(&value, name),
                Step::Inner => value.inner(),
                Step::Method(name) => self.given(&value, name),
            }
        })
    }

    fn field(&self, value: &Known<'a>, name: &str) -> Known<'a> {
        match value.named {
            Named::Own(ty) => self.written(ty, name),
            // Only a tuple has fields here.
            Named::Std(_) => name.parse().map(|at| value.arg(at)).unwrap_or_default(),
            Named::Outside | Named::Unknown => Known::default(),
        }
    }

    fn given(&self, value: &Known<'a>, name: &str) -> Known<'a> {
        match value.named {
            Named::Own(ty) => match self.methods(ty, name) {
                [method] => self.written(*method, ""),
                [] if std_types::is_of_wrappers(name) => value.clone(),
                _ => Known::default(),
            },
            Named::Std(std) => value.give(std_types::given(std, name)),
            Named::Outside | Named::Unknown => Known::default(),
        }
    }

    fn written(&self, node: NodeId, field: &str) -> Known<'a> {
        self.written
            .get(&(node, field))
            .cloned()
            .unwrap_or_default()
    }

    /// `ty`, or what it stands for when it is an alias.
    fn resolved(&self, mut ty: Known<'a>) -> Known<'a> {
        for _ in 0..MAX_ALIASES {
            let Named::Own(node) = ty.named else {
                return ty;
            };
            let Some(target) = self.aliased(node) else {
                return ty;
            };
            // `Result<T>` for `std::result::Result<T, Error>`.
            let args = match target.args.first() {
                Some(first) if first.named == Named::Unknown => Rc::clone(&ty.args),
                _ => Rc::clone(&target.args),
            };
            ty = Known {
                named: target.named,
                args,
            };
        }
        Known::default()
    }

    /// What an alias stands for. Only an alias and an `impl` have a type of
    /// their own among types, and no value is an `impl`.
    fn aliased(&self, node: NodeId) -> Option<&Known<'a>> {
        self.written.get(&(node, ""))
    }

    /// What `ty` holds, when a method called on it may be one of that.
    fn behind(&self, mut ty: Known<'a>) -> Known<'a> {
        for _ in 0..MAX_WRAPPERS {
            match ty.named {
                Named::Std(name) if std_types::is_wrapper(name) => {
                    ty = self.resolved(ty.arg(0));
                }
                _ => break,
            }
        }
        ty
    }
}

impl<'a> Known<'a> {
    pub(super) fn new(named: Named<'a>, args: Vec<Self>) -> Self {
        Self {
            named,
            args: args.into(),
        }
    }

    fn arg(&self, at: usize) -> Self {
        self.args.get(at).cloned().unwrap_or_default()
    }

    fn inner(&self) -> Self {
        match self.named {
            Named::Std(name) => self.give(std_types::held(name)),
            _ => Self::default(),
        }
    }

    fn give(&self, gives: Gives) -> Self {
        match gives {
            Gives::Same => self.clone(),
            Gives::Argument(at) => self.arg(at),
            Gives::HolderOf(at) => Self::new(Named::Std(ANY_HOLDER), vec![self.arg(at)]),
            Gives::Unknown => Self::default(),
        }
    }
}

impl<'a> Lookup<'_, '_, 'a> {
    /// `ty` as found from here.
    pub(super) fn known(&self, ty: &'a WrittenType) -> Known<'a> {
        let named = self.type_named(&ty.path);
        // `tokio::sync::MutexGuard<Store>` may lend the methods of `Store`.
        let lends = named == Named::Outside && !ty.args.is_empty();
        if lends || named == Named::Unknown {
            return Known::default();
        }
        Known::new(named, ty.args.iter().map(|arg| self.known(arg)).collect())
    }
}
