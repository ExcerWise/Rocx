//! Append-only JSONL checkpointing, `--resume` loading, and block-alternated scheduling.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use super::types::{BenchEngine, BenchResultRecord};

/// One scheduled `(entry_index, block_index, engine)` benchmark work item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledItem {
    pub entry_index: usize,
    pub block_index: usize,
    pub engine: BenchEngine,
}

/// Completed checkpoint records paired with their deduplicated `(file_id, engine)` keys.
pub type LoadedCheckpoint = (Vec<BenchResultRecord>, HashSet<(String, BenchEngine)>);

/// Loads completed checkpoint records from `path`, ignoring any truncated trailing line.
pub fn load_checkpoint(path: &Path) -> Result<LoadedCheckpoint, String> {
    if !path.is_file() {
        return Ok((Vec::new(), HashSet::new()));
    }
    let file =
        File::open(path).map_err(|err| format!("open checkpoint {}: {err}", path.display()))?;
    let reader = BufReader::new(file);
    let mut records = Vec::new();
    let mut keys = HashSet::new();

    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<BenchResultRecord>(trimmed) else {
            // Tolerate a partially flushed final line after crash/interrupt.
            break;
        };
        let key = (record.file_id.clone(), record.engine);
        if keys.insert(key) {
            records.push(record);
        }
    }
    Ok((records, keys))
}

/// Flush-per-record append-only JSONL checkpoint writer.
pub struct CheckpointWriter {
    writer: BufWriter<File>,
}

impl CheckpointWriter {
    /// Opens or creates `path` in append mode, creating parent directories if needed.
    pub fn open_append(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|err| format!("create checkpoint dir {}: {err}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|err| format!("open checkpoint {} for append: {err}", path.display()))?;
        Ok(Self {
            writer: BufWriter::new(file),
        })
    }

    /// Serializes, writes, and flushes one result record.
    pub fn append(&mut self, record: &BenchResultRecord) -> Result<(), String> {
        let line = serde_json::to_string(record)
            .map_err(|err| format!("serialize result record: {err}"))?;
        writeln!(self.writer, "{line}")
            .and_then(|()| self.writer.flush())
            .map_err(|err| format!("write checkpoint record: {err}"))
    }
}

/// Builds a deterministic block-alternated schedule flipping engine order every `block_size` files.
pub fn build_alternated_schedule(
    entry_count: usize,
    block_size: usize,
    engines: &[BenchEngine],
) -> Vec<ScheduledItem> {
    let block = block_size.max(1);
    let mut schedule = Vec::with_capacity(entry_count.saturating_mul(engines.len()));
    let mut start = 0;
    let mut block_index = 0;

    while start < entry_count {
        let end = (start + block).min(entry_count);
        let reverse = engines.len() == 2 && block_index % 2 == 1;
        let ordered: Vec<BenchEngine> = if reverse {
            engines.iter().copied().rev().collect()
        } else {
            engines.to_vec()
        };
        for engine in ordered {
            for entry_index in start..end {
                schedule.push(ScheduledItem {
                    entry_index,
                    block_index,
                    engine,
                });
            }
        }
        start = end;
        block_index += 1;
    }
    schedule
}
