//! The agent's text on its way into a chat's blocks.

use std::sync::Arc;

use ruvi_plugin_sdk::protocol::{ChatBlockKind, ChatWriteParams, TabRef, methods};

use super::{BLOCK_CHARS, Feed, State, TurnBlocks};

/// The agent's open block.
pub(super) struct Stream {
    /// [`super::NO_BLOCK`] when the chat dropped it.
    pub(super) id: u64,
    /// The characters of the turn's text up to here.
    chars: usize,
    /// How many more the block has from an earlier Ruvi.
    ahead: usize,
    turn: Option<Arc<TurnBlocks>>,
}

impl Feed {
    /// Adds `text` to the agent's open block, or to a new one.
    pub(super) fn stream(&self, text: &str) {
        let mut state = self.lock();
        let mut rest = text;
        while !rest.is_empty() {
            let has_room = |open: &mut Stream| self.is_of(open) && open.chars < BLOCK_CHARS;
            let open = state.streaming.take_if(has_room);
            let room = BLOCK_CHARS - open.as_ref().map_or(0, |open| open.chars);
            let (part, tail) = split_chars(rest, room);
            let mut open = match open {
                Some(open) => open,
                None => self.open(&mut state, part),
            };
            // The block may have some of it already.
            let (_, new) = split_chars(part, open.ahead);
            self.write(&mut state, open.id, new);
            let added = part.chars().count();
            open.chars += added;
            open.ahead = open.ahead.saturating_sub(added);
            state.streaming = Some(open);
            rest = tail;
        }
    }

    /// The next block of the agent's text. A new one starts with `text`.
    fn open(&self, state: &mut State, text: &str) -> Stream {
        if let Some(last) = state.streaming.take() {
            self.keep(state, last.id);
        }
        let name = self.turn.as_ref().map(|turn| turn.name());
        let (id, is_new) = self.find_or_append(state, name, ChatBlockKind::Agent, text);
        if is_new {
            // Saved at once, so it stays in its place among the others.
            self.keep(state, id);
        }
        let shown = state.shown.get(&id);
        Stream {
            id,
            chars: 0,
            ahead: shown.map_or(0, |(_, text)| text.chars().count()),
            turn: self.turn.clone(),
        }
    }

    fn write(&self, state: &mut State, block: u64, text: &str) {
        if let Some((_, shown)) = state.shown.get_mut(&block)
            && !text.is_empty()
        {
            shown.push_str(text);
            let (tab, text) = (TabRef(self.tab), text.to_owned());
            self.call(methods::CHAT_WRITE, &ChatWriteParams { tab, block, text });
        }
    }

    /// The agent's open block gets no more text, so it is saved. What the
    /// chat itself says during a turn doesn't end its text.
    pub(super) fn end_stream(&self, state: &mut State) {
        if let Some(open) = state.streaming.take_if(|open| self.is_of(open)) {
            self.keep(state, open.id);
        }
    }

    fn is_of(&self, open: &Stream) -> bool {
        match (&self.turn, &open.turn) {
            (Some(turn), Some(of)) => Arc::ptr_eq(turn, of),
            (None, None) => true,
            _ => false,
        }
    }
}

/// The first `chars` characters of `text`, and the rest.
fn split_chars(text: &str, chars: usize) -> (&str, &str) {
    let end = text.char_indices().nth(chars);
    text.split_at(end.map_or(text.len(), |(at, _)| at))
}
