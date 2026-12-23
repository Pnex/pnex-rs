//! The Iceberg table behind an org's Table (large-volume.md D1311–D1313): its
//! files at a version, one commit, and the end of old versions. The pointer to
//! the current metadata lives in PostgreSQL: the caller holds the Table's lock
//! from [`Catalog::load`] to the write of the key [`Catalog::commit`] returns.
//!
//! No value of a row is ever written in the metadata (no column bounds): an
//! erasure has only data files to rewrite.

mod schema;
mod store;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bytes::Bytes;
use futures::stream::{BoxStream, StreamExt, TryStreamExt};
use iceberg::io::FileIO;
pub use iceberg::spec::Schema;
use iceberg::spec::{
    DataContentType, DataFile, DataFileBuilder, DataFileFormat, Manifest, ManifestFile,
    ManifestListWriter, ManifestWriter, ManifestWriterBuilder, Operation, Snapshot,
    SnapshotSummaryCollector, Struct, Summary, TableMetadata, TableMetadataBuilder, MAIN_BRANCH,
};
use iceberg::TableCreation;
pub use schema::{arrow_of, conform, parts, Unsupported};
pub use store::{key_of, Objects};

/// Manifests of a version before a commit gathers the small ones: reading a
/// table takes one request per manifest.
const MANIFESTS_MAX: usize = 50;
/// Files named by one manifest, about 5 MB of it.
const MANIFEST_FILES: usize = 10_000;
/// Versions kept at most. The metadata file names each one and is written
/// whole at each commit: past it, the oldest can no longer be read.
pub const SNAPSHOTS_MAX: usize = 2_000;
/// Metadata files read at once.
const READS: usize = 16;

pub type Error = iceberg::Error;

fn broken(what: &str) -> Error {
    Error::new(iceberg::ErrorKind::DataInvalid, what.to_string())
}

/// A data file, by its key in the bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub key: String,
    pub bytes: u64,
    pub rows: u64,
}

/// A table at its current version.
#[derive(Debug, Clone)]
pub struct Table(TableMetadata);

impl Table {
    pub fn schema(&self) -> &Schema {
        self.0.current_schema()
    }

    pub fn snapshot(&self) -> Option<i64> {
        self.0.current_snapshot_id()
    }

    /// The versions still readable, from the oldest.
    pub fn snapshots(&self) -> Vec<i64> {
        let mut all: Vec<_> = self.0.snapshots().collect();
        all.sort_by_key(|s| s.sequence_number());
        all.into_iter().map(|s| s.snapshot_id()).collect()
    }
}

/// The columns of the next files: those of `arrow`, with the ids the table
/// already gave them.
pub fn schema_for(
    current: Option<&Table>,
    arrow: &arrow_schema::Schema,
) -> Result<Schema, Unsupported> {
    let schema = schema::iceberg_of(
        arrow,
        current.map(Table::schema),
        current.map_or(0, |t| t.0.last_column_id()),
    )?;
    if current.is_some() {
        return Ok(schema);
    }
    // A new table numbers its columns itself, nested ones last.
    match first("s3://b/t".into(), &schema) {
        Ok(m) => Ok(m.current_schema().as_ref().clone()),
        Err(e) => Err(Unsupported {
            column: String::new(),
            data_type: e.to_string(),
        }),
    }
}

/// What a commit does to the files of the current version.
#[derive(Debug, Clone)]
pub enum Change {
    /// The files join it.
    Append,
    /// The files are the whole table.
    Overwrite,
    /// The files stand for these ones, with the same rows or fewer.
    Replace(HashSet<String>),
}

#[derive(Debug, Clone)]
pub struct Commit {
    /// Of `add`, from [`schema_for`]; `None` keeps the table's.
    pub schema: Option<Schema>,
    pub change: Change,
    pub add: Vec<File>,
    /// No earlier version stays readable (an erasure, D1313).
    pub forget: bool,
}

/// The new current version.
#[derive(Debug, Clone)]
pub struct Committed {
    /// Key of its metadata: what PostgreSQL points at.
    pub metadata: String,
    pub snapshot: i64,
    pub files: Vec<File>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    io: FileIO,
    bucket: String,
}

/// A manifest being written, and the files it names.
struct Open {
    writer: ManifestWriter,
    files: usize,
}

/// The manifests of a version that still name a file.
async fn manifests(
    table: iceberg::table::Table,
    s: Arc<Snapshot>,
) -> Result<Vec<ManifestFile>, Error> {
    let list = table.manifest_list_reader(&s).load().await?;
    Ok(list
        .entries()
        .iter()
        .filter(|f| f.has_added_files() || f.has_existing_files())
        .cloned()
        .collect())
}

/// These manifests, read a few at a time, in order. Owned and boxed: callers
/// run in tasks that must be `Send`.
fn entries_of(
    table: iceberg::table::Table,
    files: Vec<ManifestFile>,
) -> BoxStream<'static, Result<(ManifestFile, Manifest), Error>> {
    futures::stream::iter(files)
        .map(move |f| {
            let table = table.clone();
            async move {
                let manifest = table.manifest_reader().read(&f).await?;
                Ok((f, manifest))
            }
        })
        .buffered(READS)
        .boxed()
}

impl Catalog {
    pub fn new(objects: Arc<dyn Objects>, bucket: &str) -> Self {
        Catalog {
            io: store::file_io(objects),
            bucket: bucket.to_string(),
        }
    }

    fn path(&self, key: &str) -> String {
        format!("s3://{}/{key}", self.bucket)
    }

    pub async fn load(&self, metadata: &str) -> Result<Table, Error> {
        TableMetadata::read_from(&self.io, self.path(metadata))
            .await
            .map(Table)
    }

    /// The files of a version, in commit order. `None`: it was expired.
    pub async fn files(&self, t: &Table, snapshot: i64) -> Result<Option<Vec<File>>, Error> {
        let Some(s) = t.0.snapshot_by_id(snapshot) else {
            return Ok(None);
        };
        let mut found = Vec::new();
        let table = self.table(&t.0)?;
        let mut read = entries_of(table.clone(), manifests(table, s.clone()).await?);
        while let Some((_, manifest)) = read.try_next().await? {
            for e in manifest.entries().iter().filter(|e| e.is_alive()) {
                found.push((
                    e.sequence_number().unwrap_or_default(),
                    file_of(e.data_file()),
                ));
            }
        }
        found.sort_by(|a, b| (a.0, &a.1.key).cmp(&(b.0, &b.1.key)));
        Ok(Some(found.into_iter().map(|(_, f)| f).collect()))
    }

    /// The files of the current version, and those only earlier ones name.
    pub async fn every_file(&self, t: &Table) -> Result<(Vec<File>, Vec<File>), Error> {
        let mut current = Vec::new();
        if let Some(now) = t.snapshot() {
            current = self.files(t, now).await?.unwrap_or_default();
        }
        let now: HashSet<&str> = current.iter().map(|f| f.key.as_str()).collect();
        let old = self.data(&t.0, &self.every_manifest(&t.0).await?).await?;
        let old = old
            .into_values()
            .filter(|f| !now.contains(f.key.as_str()))
            .collect();
        Ok((current, old))
    }

    /// Every object a version still readable names, its metadata included:
    /// what is not there can be deleted.
    pub async fn named(&self, t: &Table, metadata: &str) -> Result<BTreeSet<String>, Error> {
        let mut out = BTreeSet::from([metadata.to_string()]);
        out.extend(
            t.0.snapshots()
                .map(|s| key_of(s.manifest_list()).to_string()),
        );
        let manifests = self.every_manifest(&t.0).await?;
        out.extend(self.data(&t.0, &manifests).await?.into_keys());
        out.extend(manifests.keys().map(|p| key_of(p).to_string()));
        Ok(out)
    }

    /// The manifests of every version, by path.
    async fn every_manifest(
        &self,
        m: &TableMetadata,
    ) -> Result<HashMap<String, ManifestFile>, Error> {
        let table = self.table(m)?;
        let versions: Vec<_> = m.snapshots().cloned().collect();
        let mut read = futures::stream::iter(versions)
            .map(move |s| manifests(table.clone(), s))
            .buffered(READS);
        let mut out = HashMap::new();
        while let Some(of) = read.try_next().await? {
            out.extend(of.into_iter().map(|f| (f.manifest_path.clone(), f)));
        }
        Ok(out)
    }

    /// The files these manifests name, by key.
    async fn data(
        &self,
        m: &TableMetadata,
        manifests: &HashMap<String, ManifestFile>,
    ) -> Result<BTreeMap<String, File>, Error> {
        let mut read = entries_of(self.table(m)?, manifests.values().cloned().collect());
        let mut out = BTreeMap::new();
        while let Some((_, manifest)) = read.try_next().await? {
            for e in manifest.entries().iter().filter(|e| e.is_alive()) {
                let f = file_of(e.data_file());
                out.insert(f.key.clone(), f);
            }
        }
        Ok(out)
    }

    fn table(&self, m: &TableMetadata) -> Result<iceberg::table::Table, Error> {
        iceberg::table::Table::builder()
            .file_io(self.io.clone())
            .metadata(m.clone())
            .identifier(iceberg::TableIdent::from_strs(["pnex", "table"])?)
            .runtime(iceberg::Runtime::try_current()?)
            .build()
    }

    /// One new version of the table whose files are under `prefix` (its first
    /// when `current` is `None`). Writes metadata only: the files of `add` are
    /// there, and nothing is visible before the caller keeps the key returned.
    pub async fn commit(
        &self,
        prefix: &str,
        current: Option<&Table>,
        c: Commit,
    ) -> Result<Committed, Error> {
        let m = match (current, &c.schema) {
            (Some(t), None) => t.0.clone(),
            (Some(t), Some(s)) => with_schema(t.0.clone(), s)?,
            (None, Some(s)) => {
                let m = first(self.path(prefix.trim_end_matches('/')), s)?;
                if arrow_of(m.current_schema()) != arrow_of(s) {
                    return Err(broken("the columns of a new table took other ids"));
                }
                m
            }
            (None, None) => return Err(broken("a new table without columns")),
        };
        let id = (uuid::Uuid::new_v4().as_u128() as i64) & i64::MAX;
        let base = self.path(&format!("{prefix}metadata/{}", uuid::Uuid::new_v4()));
        let (schema, spec) = (
            m.current_schema().clone(),
            m.default_partition_spec().clone(),
        );
        let mut n = 0;
        let mut open = || -> Result<Open, Error> {
            n += 1;
            let to = self.io.new_output(format!("{base}-m{n}.avro"))?;
            Ok(Open {
                writer: ManifestWriterBuilder::new(
                    to,
                    Some(id),
                    schema.clone(),
                    spec.as_ref().clone(),
                )
                .build_v2_data(),
                files: 0,
            })
        };
        let mut summary = SnapshotSummaryCollector::default();
        let (mut kept, mut alive) = (Vec::new(), Vec::new());

        let before = match m.current_snapshot() {
            Some(s) => manifests(self.table(&m)?, s.clone()).await?,
            None => Vec::new(),
        };
        let gather = before.len() >= MANIFESTS_MAX;
        let gone = |path: &str| match &c.change {
            Change::Append => false,
            Change::Overwrite => true,
            Change::Replace(keys) => keys.contains(key_of(path)),
        };
        let mut removed = 0;
        let mut out: Option<Open> = None;
        let mut read = entries_of(self.table(&m)?, before);
        while let Some((file, manifest)) = read.try_next().await? {
            let entries: Vec<_> = manifest.entries().iter().filter(|e| e.is_alive()).collect();
            let touched = entries.iter().any(|e| gone(e.file_path()));
            let small = gather && entries.len() < MANIFEST_FILES / 2;
            for e in &entries {
                let seq = e.sequence_number().ok_or_else(|| broken("no sequence"))?;
                let leaves = touched && gone(e.file_path());
                if !leaves {
                    alive.push((seq, file_of(e.data_file())));
                }
                if !touched && !small {
                    continue;
                }
                let w = match &mut out {
                    Some(w) => w,
                    none => none.insert(open()?),
                };
                w.files += 1;
                let data = e.data_file().clone();
                if leaves {
                    removed += 1;
                    summary.remove_file(&data, schema.clone(), spec.clone());
                    w.writer
                        .add_delete_file(data, seq, e.file_sequence_number)?;
                } else {
                    let by = e.snapshot_id().ok_or_else(|| broken("no snapshot"))?;
                    w.writer
                        .add_existing_file(data, by, seq, e.file_sequence_number)?;
                }
                if w.files >= MANIFEST_FILES {
                    if let Some(w) = out.take() {
                        kept.push(w.writer.write_manifest_file().await?);
                    }
                }
            }
            if !touched && !small {
                kept.push(file.clone());
            }
        }
        if let Change::Replace(keys) = &c.change {
            if removed != keys.len() {
                return Err(broken("a file to replace is not in the table"));
            }
        }
        if let Some(w) = out.take() {
            kept.push(w.writer.write_manifest_file().await?);
        }
        let seq = m.next_sequence_number();
        for part in c.add.chunks(MANIFEST_FILES) {
            let mut w = open()?;
            for f in part {
                let data = self.data_file(f)?;
                summary.add_file(&data, schema.clone(), spec.clone());
                w.writer.add_file(data, -1)?;
                alive.push((seq, f.clone()));
            }
            kept.push(w.writer.write_manifest_file().await?);
        }

        let list = format!("{base}-list.avro");
        let parent = m.current_snapshot_id();
        let to = self.io.new_output(&list)?.writer().await?;
        let mut w = ManifestListWriter::v2(to, id, parent, seq);
        w.add_manifests(kept.into_iter())?;
        w.close().await?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
            // A clock that went back would make the version invalid.
            .max(m.last_updated_ms());
        let snapshot = Snapshot::builder()
            .with_snapshot_id(id)
            .with_parent_snapshot_id(parent)
            .with_sequence_number(seq)
            .with_timestamp_ms(now)
            .with_manifest_list(list)
            .with_schema_id(m.current_schema_id())
            .with_summary(Summary {
                operation: match c.change {
                    Change::Append => Operation::Append,
                    Change::Overwrite => Operation::Overwrite,
                    Change::Replace(_) => Operation::Replace,
                },
                additional_properties: summary.build(),
            })
            .build();
        let m = m
            .into_builder(None)
            .set_branch_snapshot(snapshot, MAIN_BRANCH)?
            .build()?
            .metadata;
        let keep = if c.forget { 1 } else { SNAPSHOTS_MAX };
        let versions = Table(m.clone()).snapshots();
        let table = expired(m, &versions[..versions.len().saturating_sub(keep)])?;
        let metadata = self.write(prefix, &table).await?;
        alive.sort_by(|a: &(i64, File), b| (a.0, &a.1.key).cmp(&(b.0, &b.1.key)));
        Ok(Committed {
            metadata,
            snapshot: id,
            files: alive.into_iter().map(|(_, f)| f).collect(),
        })
    }

    /// The table without these versions: the key of its new metadata.
    pub async fn expire(&self, prefix: &str, t: &Table, gone: &[i64]) -> Result<String, Error> {
        self.write(prefix, &expired(t.0.clone(), gone)?).await
    }

    async fn write(&self, prefix: &str, m: &TableMetadata) -> Result<String, Error> {
        // Numbered, as engines that open a table by its folder expect.
        let key = format!(
            "{prefix}metadata/{:05}-{}.metadata.json",
            m.last_sequence_number(),
            uuid::Uuid::new_v4()
        );
        let json = serde_json::to_vec(m)?;
        let to = self.io.new_output(self.path(&key))?;
        to.write(Bytes::from(json)).await?;
        Ok(key)
    }

    fn data_file(&self, f: &File) -> Result<DataFile, Error> {
        DataFileBuilder::default()
            .content(DataContentType::Data)
            .file_path(self.path(&f.key))
            .file_format(DataFileFormat::Parquet)
            .partition(Struct::empty())
            .partition_spec_id(0)
            .record_count(f.rows)
            .file_size_in_bytes(f.bytes)
            .build()
            .map_err(|e| broken(&e.to_string()))
    }
}

fn file_of(f: &DataFile) -> File {
    File {
        key: key_of(f.file_path()).to_string(),
        bytes: f.file_size_in_bytes(),
        rows: f.record_count(),
    }
}

/// A table with no version yet.
fn first(location: String, schema: &Schema) -> Result<TableMetadata, Error> {
    let creation = TableCreation::builder()
        .name("table".into())
        .location(location)
        .schema(schema.clone())
        .build();
    Ok(TableMetadataBuilder::from_table_creation(creation)?
        .build()?
        .metadata)
}

fn with_schema(m: TableMetadata, s: &Schema) -> Result<TableMetadata, Error> {
    if arrow_of(m.current_schema()) == arrow_of(s) {
        return Ok(m);
    }
    Ok(m.into_builder(None)
        .add_current_schema(s.clone())?
        .build()?
        .metadata)
}

fn expired(m: TableMetadata, gone: &[i64]) -> Result<TableMetadata, Error> {
    let current = m.current_snapshot_id();
    let gone: Vec<i64> = gone
        .iter()
        .copied()
        .filter(|s| Some(*s) != current)
        .collect();
    if gone.is_empty() {
        return Ok(m);
    }
    Ok(m.into_builder(None)
        .remove_snapshots(&gone)
        .build()?
        .metadata)
}
