use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use anyhow::Context;
use serde::Serialize;

use crate::model::Backend;

/// One line of the call log (DESIGN §9).
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub ts: String,
    pub task_id: String,
    pub step_id: Option<String>,
    pub attempt: u32,
    pub model: String,
    pub backend: Backend,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub tool_calls: Vec<String>,
    pub done_when_passed: Option<bool>,
    pub escalated: bool,
    pub cost_usd: f64,
}

/// Append-only JSON-lines writer. Each write is flushed before returning.
pub struct Log {
    file: Mutex<File>,
}

impl Log {
    pub fn open(path: &Path) -> anyhow::Result<Log> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("opening log {}", path.display()))?;
        Ok(Log {
            file: Mutex::new(file),
        })
    }

    pub fn write(&self, entry: &LogEntry) -> anyhow::Result<()> {
        let mut line = serde_json::to_string(entry)?;
        line.push('\n');
        let mut file = self.file.lock().unwrap();
        file.write_all(line.as_bytes())?;
        file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(step: Option<&str>, escalated: bool) -> LogEntry {
        LogEntry {
            ts: "2026-10-17T00:00:00Z".into(),
            task_id: "t".into(),
            step_id: step.map(String::from),
            attempt: 1,
            model: "m".into(),
            backend: Backend::Local,
            input_tokens: 3,
            output_tokens: 4,
            tool_calls: vec!["read_file".into()],
            done_when_passed: Some(true),
            escalated,
            cost_usd: 0.0,
        }
    }

    #[test]
    fn writes_one_json_line_per_entry_with_spec_fields() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("log.jsonl");
        let log = Log::open(&p).unwrap();
        log.write(&entry(None, false)).unwrap();
        log.write(&entry(Some("s1"), true)).unwrap();

        let text = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let v: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(v["backend"], "local");
        assert_eq!(v["escalated"], true);
        assert_eq!(v["step_id"], "s1");
        assert_eq!(v["tool_calls"][0], "read_file");
        assert_eq!(v["cost_usd"], 0.0);
    }

    #[test]
    fn reopening_appends_rather_than_truncates() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub").join("log.jsonl");
        Log::open(&p).unwrap().write(&entry(None, false)).unwrap();
        Log::open(&p).unwrap().write(&entry(None, false)).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.lines().count(), 2);
    }
}
