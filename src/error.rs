use serde::Serialize;
use std::io;

#[derive(Debug, Serialize)]
pub struct Problem {
    pub verdict: &'static str,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Problem>;

impl Problem {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            verdict: "invalid",
            message: message.into(),
        }
    }

    pub fn inconclusive(message: impl Into<String>) -> Self {
        Self {
            verdict: "inconclusive",
            message: message.into(),
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self {
            verdict: "unsupported",
            message: message.into(),
        }
    }
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self {
            verdict: "error",
            message: error.to_string(),
        }
    }
}
