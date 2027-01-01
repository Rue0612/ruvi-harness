//! The harness tools' side of the disk and of programs, with no sandbox.

use std::path::PathBuf;
use std::process::Command;

use collective::cartography::graph::SymbolGraph;
use collective::cartography::symbol::{FileSymbols, SymbolRecord};
use ruvi_harnessd::agent_file_create::FileCreator;
use ruvi_harnessd::agent_find_uses::{ProjectUses, UsesSource};
use ruvi_harnessd::agent_surgical::{FileReader, SymbolSource};
use ruvi_harnessd::agent_surgical_edit::FileWriter;
use ruvi_harnessd::agent_surgical_map::{MapFiles, MapQuery, MapSource};
use ruvi_harnessd::agent_zone_c::{CommandConsole, ConsoleRun};
use ruvi_harnessd::cartography::{BlobIndex, DEFAULT_BLOB_TIMEOUT, index_blobs};

/// Runs one program in the throwaway clone.
#[derive(Debug)]
pub struct Program(pub &'static str, pub PathBuf);

impl CommandConsole for Program {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let out = Command::new(self.0)
            .args(args)
            .current_dir(&self.1)
            .output()
            .map_err(|err| err.to_string())?;
        Ok(ConsoleRun {
            exit_code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into(),
            stderr: String::from_utf8_lossy(&out.stderr).into(),
            ..ConsoleRun::default()
        })
    }
}

/// The throwaway clone and the parser helper.
#[derive(Debug, Clone)]
pub struct Host {
    pub root: PathBuf,
    pub indexer: PathBuf,
}

impl Host {
    fn index(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String> {
        index_blobs(&|| Command::new(&self.indexer), blobs, DEFAULT_BLOB_TIMEOUT)
            .map_err(|err| format!("{err:?}"))
    }
}

impl FileReader for Host {
    fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
        let mut bytes =
            std::fs::read(self.root.join(path)).map_err(|_| format!("cannot read `{path}`"))?;
        bytes.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        Ok(bytes)
    }
}

impl FileWriter for Host {
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        std::fs::write(self.root.join(path), bytes).map_err(|err| err.to_string())
    }
}

impl FileCreator for Host {
    fn create(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.root.join(path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
        }
        std::fs::write(path, bytes).map_err(|err| err.to_string())
    }
}

impl SymbolSource for Host {
    fn symbols(&self, bytes: &[u8]) -> Result<Vec<SymbolRecord>, String> {
        match self.index(&[bytes])?.pop() {
            Some(BlobIndex::Symbols { symbols, .. }) => Ok(symbols),
            other => Err(format!("{other:?}")),
        }
    }
}

impl Host {
    /// Each tracked Rust file that matches `query`, indexed as it is now.
    fn indexed(&self, query: MapQuery<'_>) -> Result<Vec<(String, BlobIndex)>, String> {
        let list = ["ls-files".into(), "*.rs".into()];
        let list = Program("git", self.root.clone()).run(&list)?.stdout;
        let paths: Vec<&str> = list.lines().filter(|path| query.matches(path)).collect();
        let texts = paths
            .iter()
            .map(|path| std::fs::read(self.root.join(path)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?;
        let blobs: Vec<&[u8]> = texts.iter().map(Vec::as_slice).collect();
        let answers = self.index(&blobs)?;
        Ok(paths.into_iter().map(str::to_owned).zip(answers).collect())
    }
}

impl MapSource for Host {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        let mut found = MapFiles::default();
        for (path, indexed) in self.indexed(query)? {
            match indexed {
                BlobIndex::Symbols { symbols, .. } => found
                    .files
                    .push(FileSymbols::new(path, symbols).map_err(|err| format!("{err:?}"))?),
                BlobIndex::Skipped(_) => found.unindexed += 1,
            }
        }
        Ok(found)
    }
}

impl UsesSource for Host {
    fn uses(&self) -> Result<ProjectUses, String> {
        let mut unindexed = 0;
        let mut files = Vec::new();
        for (path, indexed) in self.indexed(MapQuery::default())? {
            match indexed {
                BlobIndex::Symbols { symbols, refs } => files.push((
                    FileSymbols::new(path, symbols).map_err(|err| format!("{err:?}"))?,
                    refs,
                )),
                BlobIndex::Skipped(_) => unindexed += 1,
            }
        }
        let inputs: Vec<_> = files
            .iter()
            .map(|(symbols, refs)| (symbols, refs))
            .collect();
        Ok(ProjectUses {
            graph: std::sync::Arc::new(SymbolGraph::build(&inputs)),
            unindexed,
        })
    }
}
