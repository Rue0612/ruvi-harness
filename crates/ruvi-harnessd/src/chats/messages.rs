//! What a chat's tab showed, one JSON object on each line, only added to.
//!
//! A block that changed is written again. `(writer, block)` names it, since
//! two Ruvis may show the same chat and number their blocks alike.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use collective::private_fs::private_options;
use serde::{Deserialize, Serialize};

use super::{ChatError, ChatKey, Chats, lock};

/// The file, inside the chat's directory.
const MESSAGES_FILE: &str = "messages.jsonl";
/// Most blocks read back, the newest: as many as Ruvi keeps in a chat.
const MAX_BLOCKS: usize = 2000;
/// Most bytes of blocks in one page, far under the limit of a message.
const PAGE_BYTES: usize = 1024 * 1024;

/// One block of the chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    /// The tab that showed it first.
    pub writer: String,
    /// Its number in that tab.
    pub block: u64,
    /// Ruvi's name for what it is. The daemon only keeps it.
    pub kind: String,
    /// What it says.
    pub text: String,
    /// The words of a tool call that may name a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<String>,
}

/// Some blocks of a chat, in order.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Page {
    /// The blocks.
    pub blocks: Vec<Block>,
    /// Where the next page starts, when there is one.
    pub next: Option<usize>,
}

impl Chats {
    /// Adds `blocks` to the chat, or changes them. `false` when the chat is
    /// gone.
    pub fn save(&self, key: &ChatKey, blocks: &[Block]) -> Result<bool, ChatError> {
        let chat_lock = self.chat_lock(key);
        let _files = lock(&chat_lock);
        match self.load(key) {
            Err(ChatError::NotFound(_)) => return Ok(false),
            chat => chat?,
        };
        let mut lines = Vec::new();
        for block in blocks {
            serde_json::to_writer(&mut lines, block)?;
            lines.push(b'\n');
        }
        let path = self.dir(key).join(MESSAGES_FILE);
        let mut file = private_options()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        if !ends_a_line(&mut file)? {
            lines.insert(0, b'\n');
        }
        file.write_all(&lines)?;
        Ok(true)
    }

    /// The chat's blocks from number `from` on, as many as fit in a page.
    pub fn read(&self, key: &ChatKey, from: usize) -> Result<Page, ChatError> {
        self.load(key)?;
        let blocks = blocks(&self.dir(key).join(MESSAGES_FILE))?;
        let mut page = Page {
            blocks: Vec::new(),
            next: None,
        };
        let mut bytes = 0;
        for (number, block) in blocks.range(from..) {
            bytes += serde_json::to_vec(block)?.len();
            if bytes > PAGE_BYTES && !page.blocks.is_empty() {
                page.next = Some(*number);
                break;
            }
            page.blocks.push(block.clone());
        }
        Ok(page)
    }
}

/// Whether `file` is empty or ends a line: a daemon that stopped while
/// writing leaves half of one.
fn ends_a_line(file: &mut File) -> std::io::Result<bool> {
    if file.seek(SeekFrom::End(0))? == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(&last == b"\n")
}

/// The newest blocks of the file at `path`, by their number in it. A line
/// that is not one is left out.
fn blocks(path: &Path) -> std::io::Result<BTreeMap<usize, Block>> {
    let mut blocks = BTreeMap::new();
    let file = match File::open(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(blocks),
        file => file?,
    };
    let mut numbers = HashMap::new();
    for line in BufReader::new(file).split(b'\n') {
        let Ok(block) = serde_json::from_slice::<Block>(&line?) else {
            continue;
        };
        let next = numbers.len();
        let number = *numbers
            .entry((block.writer.clone(), block.block))
            .or_insert(next);
        if number == next {
            blocks.insert(number, block);
        } else if let Some(shown) = blocks.get_mut(&number) {
            *shown = block;
        }
        if blocks.len() > MAX_BLOCKS {
            blocks.pop_first();
        }
    }
    Ok(blocks)
}
