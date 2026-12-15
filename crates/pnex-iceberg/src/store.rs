//! The object store as Iceberg reads it: whole metadata files by key. Data
//! files never go through here.

use std::fmt::Debug;
use std::ops::Range;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use futures::stream::{BoxStream, StreamExt};
use iceberg::io::{
    FileIO, FileIOBuilder, FileMetadata, FileRead, FileWrite, InputFile, OutputFile, Storage,
    StorageConfig, StorageFactory,
};
use iceberg::{Error, ErrorKind, Result};

/// What the server and the worker give: their own client of the bucket.
#[async_trait]
pub trait Objects: Debug + Send + Sync + 'static {
    async fn get(&self, key: &str) -> std::result::Result<Bytes, String>;
    async fn put(&self, key: &str, bytes: Bytes) -> std::result::Result<(), String>;
}

/// The key of a path written in a table. Its bucket is not read: a table
/// copied with its instance to another bucket stays readable here.
pub fn key_of(path: &str) -> &str {
    path.split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .map_or(path, |(_, key)| key)
}

/// `typetag` asks for both traits; a table is never sent anywhere.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Adapter {
    #[serde(skip)]
    objects: Option<Arc<dyn Objects>>,
}

fn failed(e: impl ToString) -> Error {
    Error::new(ErrorKind::Unexpected, e.to_string())
}

impl Adapter {
    fn objects(&self) -> Result<&Arc<dyn Objects>> {
        self.objects.as_ref().ok_or_else(|| failed("no store"))
    }
}

struct Whole(Bytes);

#[async_trait]
impl FileRead for Whole {
    async fn read(&self, range: Range<u64>) -> Result<Bytes> {
        let len = self.0.len() as u64;
        Ok(self
            .0
            .slice(range.start.min(len) as usize..range.end.min(len) as usize))
    }
}

/// Kept until it is closed: a manifest is bounded (`MANIFEST_FILES`).
struct Write {
    to: Adapter,
    key: String,
    held: BytesMut,
}

#[async_trait]
impl FileWrite for Write {
    async fn write(&mut self, bytes: Bytes) -> Result<()> {
        self.held.extend_from_slice(&bytes);
        Ok(())
    }

    async fn close(&mut self) -> Result<FileMetadata> {
        let bytes = std::mem::take(&mut self.held).freeze();
        let size = bytes.len() as u64;
        let put = self.to.objects()?.put(&self.key, bytes).await;
        put.map_err(failed)?;
        Ok(FileMetadata { size })
    }
}

#[async_trait]
#[typetag::serde(name = "PnexStorage")]
impl Storage for Adapter {
    async fn exists(&self, path: &str) -> Result<bool> {
        Ok(self.read(path).await.is_ok())
    }

    async fn metadata(&self, path: &str) -> Result<FileMetadata> {
        let size = self.read(path).await?.len() as u64;
        Ok(FileMetadata { size })
    }

    async fn read(&self, path: &str) -> Result<Bytes> {
        self.objects()?.get(key_of(path)).await.map_err(failed)
    }

    async fn reader(&self, path: &str) -> Result<Box<dyn FileRead>> {
        Ok(Box::new(Whole(self.read(path).await?)))
    }

    async fn write(&self, path: &str, bytes: Bytes) -> Result<()> {
        let put = self.objects()?.put(key_of(path), bytes).await;
        put.map_err(failed)
    }

    async fn writer(&self, path: &str) -> Result<Box<dyn FileWrite>> {
        Ok(Box::new(Write {
            to: self.clone(),
            key: key_of(path).to_string(),
            held: BytesMut::new(),
        }))
    }

    // The server deletes files itself, from the list of those still named.
    async fn delete(&self, _: &str) -> Result<()> {
        Err(failed("not deleted here"))
    }

    async fn delete_prefix(&self, _: &str) -> Result<()> {
        Err(failed("not deleted here"))
    }

    async fn delete_stream(&self, mut paths: BoxStream<'static, String>) -> Result<()> {
        match paths.next().await {
            None => Ok(()),
            Some(_) => Err(failed("not deleted here")),
        }
    }

    fn new_input(&self, path: &str) -> Result<InputFile> {
        Ok(InputFile::new(Arc::new(self.clone()), path.to_string()))
    }

    fn new_output(&self, path: &str) -> Result<OutputFile> {
        Ok(OutputFile::new(Arc::new(self.clone()), path.to_string()))
    }
}

#[typetag::serde(name = "PnexStorageFactory")]
impl StorageFactory for Adapter {
    fn build(&self, _: &StorageConfig) -> Result<Arc<dyn Storage>> {
        Ok(Arc::new(self.clone()))
    }
}

pub(crate) fn file_io(objects: Arc<dyn Objects>) -> FileIO {
    FileIOBuilder::new(Arc::new(Adapter {
        objects: Some(objects),
    }))
    .build()
}
