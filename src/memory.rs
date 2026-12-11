use std::collections::BTreeSet;
use std::path::PathBuf;

/// Facts the harness keeps outside the model's history. They are rendered
/// into the system prompt, so compaction can never summarise them away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskMemory {
    task: String,
    files_changed: BTreeSet<PathBuf>,
    current_step: Option<String>,
}

impl TaskMemory {
    pub fn new(task: &str) -> TaskMemory {
        TaskMemory {
            task: task.to_string(),
            files_changed: BTreeSet::new(),
            current_step: None,
        }
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn files_changed(&self) -> &BTreeSet<PathBuf> {
        &self.files_changed
    }

    pub fn current_step(&self) -> Option<&str> {
        self.current_step.as_deref()
    }

    /// Called by the harness from tool results, never from a model's summary.
    pub fn record_file_changed(&mut self, path: impl Into<PathBuf>) {
        self.files_changed.insert(path.into());
    }

    pub fn set_current_step(&mut self, step: Option<String>) {
        self.current_step = step;
    }

    pub fn render(&self) -> String {
        let files = if self.files_changed.is_empty() {
            "none".to_string()
        } else {
            self.files_changed
                .iter()
                .map(|p| format!("- {}", p.display()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        format!(
            "Task (verbatim):\n{}\n\nFiles changed:\n{}\n\nCurrent step: {}",
            self.task,
            files,
            self.current_step.as_deref().unwrap_or("none"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_contains_task_files_and_step() {
        let mut m = TaskMemory::new("rename foo to bar");
        m.record_file_changed("src/lib.rs");
        m.set_current_step(Some("update call sites".into()));
        let r = m.render();
        assert!(r.contains("rename foo to bar"));
        assert!(r.contains("- src/lib.rs"));
        assert!(r.contains("Current step: update call sites"));
    }

    #[test]
    fn files_are_deduplicated_and_sorted() {
        let mut m = TaskMemory::new("t");
        m.record_file_changed("b.rs");
        m.record_file_changed("a.rs");
        m.record_file_changed("b.rs");
        let names: Vec<_> = m.files_changed().iter().map(|p| p.display().to_string()).collect();
        assert_eq!(names, vec!["a.rs", "b.rs"]);
    }

    #[test]
    fn empty_memory_renders_none() {
        let r = TaskMemory::new("t").render();
        assert!(r.contains("Files changed:\nnone"));
        assert!(r.ends_with("Current step: none"));
    }
}
