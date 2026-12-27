//! Errors that map to specific exit codes.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// Lint findings or blocked writes.
    Findings = 1,
    Usage = 2,
    Conflict = 3,
    Remote = 4,
}

#[derive(Debug)]
pub struct CodedError {
    pub code: Code,
    pub message: String,
}

impl fmt::Display for CodedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodedError {}

pub fn coded(code: Code, message: impl Into<String>) -> anyhow::Error {
    CodedError {
        code,
        message: message.into(),
    }
    .into()
}

pub fn conflict(message: impl Into<String>) -> anyhow::Error {
    coded(Code::Conflict, message)
}

pub fn usage(message: impl Into<String>) -> anyhow::Error {
    coded(Code::Usage, message)
}

pub fn remote(message: impl Into<String>) -> anyhow::Error {
    coded(Code::Remote, message)
}

pub fn exit_code(e: &anyhow::Error) -> i32 {
    e.chain()
        .find_map(|c| c.downcast_ref::<CodedError>())
        .map(|c| c.code as i32)
        .unwrap_or(1)
}
