use std::fs::File;

use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt},
    task,
};

use crate::DictationError;

pub async fn temporary_file() -> Result<tokio::fs::File, DictationError> {
    task::spawn_blocking(tempfile::tempfile)
        .await
        .map_err(|_| DictationError::Unavailable)?
        .map(tokio::fs::File::from_std)
        .map_err(|_| DictationError::Unavailable)
}

pub async fn finish_file(mut file: tokio::fs::File) -> Result<File, DictationError> {
    file.flush()
        .await
        .map_err(|_| DictationError::Unavailable)?;
    file.rewind()
        .await
        .map_err(|_| DictationError::Unavailable)?;
    Ok(file.into_std().await)
}
