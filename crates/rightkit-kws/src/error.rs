use rightkit_onnx::ort;
use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Ort(ort::Error),
    Audio(String),
    Model(String),
    Config(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "IO error: {e}"),
            Error::Ort(e) => write!(f, "ONNX Runtime error: {e}"),
            Error::Audio(msg) => write!(f, "Audio processing error: {msg}"),
            Error::Model(msg) => write!(f, "Model error: {msg}"),
            Error::Config(msg) => write!(f, "Config error: {msg}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Ort(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl<R> From<ort::Error<R>> for Error
where
    ort::Error<R>: Into<ort::Error<()>>,
{
    fn from(e: ort::Error<R>) -> Self {
        Error::Ort(e.into())
    }
}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn messages_keep_the_rightkit_asr_wording() {
        assert_eq!(Error::Config("x".into()).to_string(), "Config error: x");
        assert_eq!(Error::Model("x".into()).to_string(), "Model error: x");
        assert_eq!(
            Error::Audio("x".into()).to_string(),
            "Audio processing error: x"
        );
    }
}
