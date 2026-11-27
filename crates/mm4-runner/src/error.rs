/// Why a method could not be prepared or why a step failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RunError {
    /// MM4's wording (check 11, 27 Nov 2026).
    #[error("Can not find a method variable called '{0}'")]
    UnknownVariable(String),
    #[error("{0}")]
    Invalid(String),
    #[error("not supported yet: {0}")]
    NotSupported(String),
    #[error("device: {0}")]
    Device(String),
    #[error("{0}")]
    Host(String),
    #[error("method structure: step {position}: {message}")]
    Structure { position: usize, message: String },
    #[error("stopped after {0} steps; the method may loop forever")]
    StepLimit(u64),
    #[error("sub-methods nested more than {0} deep")]
    SubMethodDepth(usize),
    #[error("{0}")]
    Format(String),
}

pub type RunResult<T> = Result<T, RunError>;
