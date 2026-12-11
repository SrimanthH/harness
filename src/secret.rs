use std::fmt;

use anyhow::{anyhow, Result};

/// A value that must never appear in prompts, logs or error output.
/// There is deliberately no `Display` and no `Serialize`.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Secret {
        Secret(value)
    }

    /// Reads a required, non-empty environment variable. The error names the
    /// variable, never its value.
    pub fn from_env(var: &str) -> Result<Secret> {
        match std::env::var(var) {
            Ok(v) if !v.is_empty() => Ok(Secret(v)),
            _ => Err(anyhow!("environment variable {var} is not set or empty")),
        }
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret(****)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_value() {
        let s = Secret::new("hunter2".into());
        assert_eq!(format!("{:?}", s), "Secret(****)");
    }

    #[test]
    fn from_env_reads_a_set_variable() {
        std::env::set_var("HARNESS_TEST_SECRET_SET", "abc123");
        let s = Secret::from_env("HARNESS_TEST_SECRET_SET").unwrap();
        assert_eq!(s.expose(), "abc123");
    }

    #[test]
    fn from_env_missing_variable_is_an_error() {
        assert!(Secret::from_env("HARNESS_TEST_SECRET_UNSET").is_err());
    }

    #[test]
    fn from_env_empty_variable_is_an_error() {
        std::env::set_var("HARNESS_TEST_SECRET_EMPTY", "");
        assert!(Secret::from_env("HARNESS_TEST_SECRET_EMPTY").is_err());
    }
}
