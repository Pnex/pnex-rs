//! The rows of an erased person (pipelines.md §3.11), found by the fingerprint
//! of their values: the server takes them out of the files of a Table, the
//! worker out of those it writes.

use std::collections::{HashMap, HashSet};

use arrow_array::cast::AsArray;
use arrow_array::{BooleanArray, RecordBatch};
use arrow_cast::cast::{can_cast_types, cast};
use arrow_schema::DataType;
use arrow_select::filter::filter_record_batch;
use parquet::errors::{ParquetError, Result as ParquetResult};
use serde::{Deserialize, Serialize};

/// How a row is read → fingerprints of the values to remove (`pnex_core::datasets::fingerprint`).
pub type Targets = HashMap<Reader, HashSet<String>>;

/// A column read as is, or through the mapping field (JSON of a `FieldSpec`) that
/// converted it on import (`digits`, `concat`): the stored value is
/// what was fingerprinted, so the cell goes through the same conversion.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Reader {
    pub column: String,
    pub spec: Option<String>,
}

impl Reader {
    /// The columns a row needs.
    pub fn columns(&self) -> ParquetResult<Vec<String>> {
        Ok(match self.field()? {
            None => vec![self.column.clone()],
            Some(f) => f.from.into_iter().chain(f.concat).collect(),
        })
    }

    fn field(&self) -> ParquetResult<Option<pnex_core::ontology::import::FieldSpec>> {
        self.spec
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| ParquetError::General(e.to_string()))
    }
}

/// A column as text, when it has one that casts.
fn text_column(batch: &RecordBatch, column: &str) -> ParquetResult<Option<arrow_array::ArrayRef>> {
    // Absent from an older version whose columns differed.
    let Some(array) = batch.column_by_name(column) else {
        return Ok(None);
    };
    if !can_cast_types(array.data_type(), &DataType::Utf8) {
        return Ok(None);
    }
    Ok(Some(cast(array, &DataType::Utf8)?))
}

/// For each row, whether a target column holds a target value.
pub fn matches(batch: &RecordBatch, targets: &Targets) -> ParquetResult<Vec<bool>> {
    let mut hit = vec![false; batch.num_rows()];
    for (reader, values) in targets {
        let prints: Vec<Option<String>> = match reader.field()? {
            None => {
                let Some(text) = text_column(batch, &reader.column)? else {
                    continue;
                };
                text.as_string::<i32>()
                    .iter()
                    .map(|v| v.and_then(pnex_core::datasets::fingerprint))
                    .collect()
            }
            Some(f) => {
                let mut rows = vec![serde_json::Map::new(); batch.num_rows()];
                for column in reader.columns()? {
                    let Some(text) = text_column(batch, &column)? else {
                        continue;
                    };
                    for (row, v) in rows.iter_mut().zip(text.as_string::<i32>().iter()) {
                        if let Some(v) = v {
                            row.insert(column.clone(), v.into());
                        }
                    }
                }
                rows.into_iter()
                    .map(|row| {
                        pnex_core::ontology::import::field_text(&row.into(), &f)
                            .and_then(|v| pnex_core::datasets::fingerprint(&v))
                    })
                    .collect()
            }
        };
        for (i, print) in prints.into_iter().enumerate() {
            if print.is_some_and(|v| values.contains(&v)) {
                hit[i] = true;
            }
        }
    }
    Ok(hit)
}

/// A batch without its target rows.
pub fn without(batch: &RecordBatch, targets: &Targets) -> ParquetResult<RecordBatch> {
    let keep: BooleanArray = matches(batch, targets)?.iter().map(|h| Some(!h)).collect();
    Ok(filter_record_batch(batch, &keep)?)
}
