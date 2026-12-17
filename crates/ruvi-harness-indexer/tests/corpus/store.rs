use std::collections::HashMap;
use std::fmt;

pub const MAX_ITEMS: usize = 64;
static GREETING: &str = "hi";
pub type Key = (u32, u16);

#[derive(Debug, Clone, PartialEq)]
pub struct Store<T> {
    items: HashMap<Key, T>,
    name: String,
}

pub enum Event { Put(Key), Drop { key: Key, reason: &'static str } }

pub union Bits { int: u32, float: f32 }

pub trait Backend {
    const KIND: &'static str;
    type Error;
    fn save(&mut self, key: Key) -> Result<(), Self::Error>;
    fn name(&self) -> &str { "backend" }
}

impl<T: Clone> Store<T> {
    pub fn new(name: &str) -> Self { Self { items: HashMap::new(), name: name.to_owned() } }

    pub fn put(&mut self, key: Key, value: T) -> Option<T> {
        if self.items.len() >= MAX_ITEMS { return None; }
        self.items.insert(key, value)
    }

    pub fn classify(&self, event: &Event) -> u8 {
        match event { Event::Put(_) => 1, Event::Drop { reason, .. } if reason.is_empty() => 2, Event::Drop { .. } => 3 }
    }
}

impl<T> fmt::Display for Store<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{} ({} items)", self.name, self.items.len()) }
}

macro_rules! key { ($a:expr, $b:expr) => { ($a as u32, $b as u16) }; }

pub fn total(values: &[u32]) -> u32 { values.iter().copied().filter(|v| *v > 0).sum() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_and_display() {
        let mut store = Store::new("s");
        assert_eq!(store.put(key!(1, 2), 5u8), None);
        assert_eq!(store.to_string(), "s (1 items)");
    }
}
