use std::path::PathBuf;

/// Everything that can go wrong while reading MM4 files.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} is {size} bytes, more than the {limit}-byte limit")]
    TooLarge {
        path: PathBuf,
        size: u64,
        limit: u64,
    },
    #[error("text is not valid {encoding}")]
    Encoding { encoding: &'static str },
    #[error("invalid XML: {0}")]
    Xml(#[from] roxmltree::Error),
    #[error("unexpected structure at {at}: {message}")]
    Format { at: String, message: String },
    #[error("{path}: {source}")]
    InFile { path: PathBuf, source: Box<Error> },
}

impl Error {
    pub(crate) fn format(at: impl Into<String>, message: impl Into<String>) -> Self {
        Error::Format {
            at: at.into(),
            message: message.into(),
        }
    }

    pub(crate) fn in_file(self, path: impl Into<PathBuf>) -> Self {
        Error::InFile {
            path: path.into(),
            source: Box::new(self),
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
