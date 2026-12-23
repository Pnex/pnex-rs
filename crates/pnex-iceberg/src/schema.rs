//! Columns on both sides: what a step or a file gives (Arrow), and what the
//! table declares (Iceberg). A file written here carries the field id of each
//! column, which is how an Iceberg reader finds it.

use std::collections::HashMap;
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::{Array, RecordBatch};
use arrow_cast::{cast_with_options, CastOptions};
use arrow_schema::{ArrowError, DataType, Field, Fields, Schema as Arrow, SchemaRef, TimeUnit};
use iceberg::spec::{ListType, NestedField, PrimitiveType, Schema, StructType, Type};

const FIELD_ID: &str = "PARQUET:field_id";

/// A column no Iceberg type holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    pub column: String,
    pub data_type: String,
}

fn type_of(t: &DataType, next: &mut impl FnMut() -> i32) -> Option<Type> {
    use PrimitiveType as P;
    Some(Type::Primitive(match t {
        DataType::Boolean => P::Boolean,
        DataType::Int8 | DataType::Int16 | DataType::Int32 => P::Int,
        DataType::UInt8 | DataType::UInt16 => P::Int,
        DataType::Int64 | DataType::UInt32 => P::Long,
        DataType::UInt64 => P::Decimal {
            precision: 20,
            scale: 0,
        },
        DataType::Float16 | DataType::Float32 => P::Float,
        DataType::Float64 => P::Double,
        DataType::Decimal32(p, s) | DataType::Decimal64(p, s) | DataType::Decimal128(p, s) => {
            P::Decimal {
                precision: u32::from(*p),
                scale: u32::try_from(*s).ok()?,
            }
        }
        DataType::Date32 | DataType::Date64 => P::Date,
        DataType::Time32(_) | DataType::Time64(_) => P::Time,
        DataType::Timestamp(_, None) => P::Timestamp,
        DataType::Timestamp(_, Some(_)) => P::Timestamptz,
        // A column with no value at all (`SELECT NULL AS x`) reads as text.
        DataType::Null | DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => P::String,
        DataType::Binary | DataType::LargeBinary | DataType::BinaryView => P::Binary,
        DataType::FixedSizeBinary(n) => P::Fixed(u64::try_from(*n).ok()?),
        DataType::Dictionary(_, values) => return type_of(values, next),
        DataType::List(f) | DataType::LargeList(f) => {
            let id = next();
            return Some(Type::List(ListType::new(Arc::new(
                NestedField::list_element(id, type_of(f.data_type(), next)?, false),
            ))));
        }
        DataType::Struct(fields) => {
            let mut out = Vec::new();
            for f in fields {
                let id = next();
                out.push(Arc::new(NestedField::optional(
                    id,
                    f.name(),
                    type_of(f.data_type(), next)?,
                )));
            }
            return Some(Type::Struct(StructType::new(out)));
        }
        _ => return None,
    }))
}

fn arrow_type(t: &Type) -> DataType {
    use PrimitiveType as P;
    match t {
        Type::Primitive(p) => match p {
            P::Boolean => DataType::Boolean,
            P::Int => DataType::Int32,
            P::Long => DataType::Int64,
            P::Float => DataType::Float32,
            P::Double => DataType::Float64,
            P::Decimal { precision, scale } => DataType::Decimal128(*precision as u8, *scale as i8),
            P::Date => DataType::Date32,
            P::Time => DataType::Time64(TimeUnit::Microsecond),
            P::Timestamp => DataType::Timestamp(TimeUnit::Microsecond, None),
            P::Timestamptz => DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            P::Binary => DataType::Binary,
            P::Fixed(n) => DataType::FixedSizeBinary(*n as i32),
            _ => DataType::Utf8,
        },
        Type::List(l) => DataType::List(Arc::new(arrow_field(&l.element_field))),
        Type::Struct(s) => DataType::Struct(s.fields().iter().map(|f| arrow_field(f)).collect()),
        // Never written by `type_of`.
        _ => DataType::Utf8,
    }
}

fn arrow_field(f: &NestedField) -> Field {
    Field::new(&f.name, arrow_type(&f.field_type), !f.required)
        .with_metadata(HashMap::from([(FIELD_ID.to_string(), f.id.to_string())]))
}

/// The Arrow columns of a table's files, each with its field id.
pub fn arrow_of(schema: &Schema) -> SchemaRef {
    let fields: Fields = schema
        .as_struct()
        .fields()
        .iter()
        .map(|f| arrow_field(f))
        .collect();
    Arc::new(Arrow::new(fields))
}

/// The Iceberg columns of these Arrow ones. A column of `current` with the same
/// name and type keeps its id; another takes the next one after `last`.
pub(crate) fn iceberg_of(
    arrow: &Arrow,
    current: Option<&Schema>,
    last: i32,
) -> Result<Schema, Unsupported> {
    let mut id = last;
    let mut next = || {
        id += 1;
        id
    };
    let mut fields = Vec::new();
    for f in arrow.fields() {
        let unsupported = || Unsupported {
            column: f.name().clone(),
            data_type: f.data_type().to_string(),
        };
        let own = next();
        let new = type_of(f.data_type(), &mut next).ok_or_else(unsupported)?;
        let same = current
            .and_then(|s| s.field_by_name(f.name()))
            .filter(|c| arrow_shape(&c.field_type) == arrow_shape(&new));
        fields.push(match same {
            Some(c) => c.clone(),
            None => Arc::new(NestedField::optional(own, f.name(), new)),
        });
    }
    Schema::builder()
        .with_fields(fields)
        .build()
        .map_err(|e| Unsupported {
            column: String::new(),
            data_type: e.to_string(),
        })
}

/// A type without its ids.
fn arrow_shape(t: &Type) -> DataType {
    fn bare(t: DataType) -> DataType {
        let field = |f: &Field| Arc::new(Field::new(f.name(), bare(f.data_type().clone()), true));
        match t {
            DataType::List(f) => DataType::List(field(&f)),
            DataType::Struct(fs) => DataType::Struct(fs.iter().map(|f| field(f)).collect()),
            t => t,
        }
    }
    bare(arrow_type(t))
}

/// Text one batch may hold once written out plain.
const TEXT_MAX: usize = 64 * 1024 * 1024;

/// The batch cut until the text of each part fits. A text read as a view is kept once
/// however often it repeats, and [`conform`] copies it for each row: a file of a few KB
/// can take GB, and a plain column holds 2 GB at most.
pub fn parts(batch: RecordBatch) -> Vec<RecordBatch> {
    let text: usize = batch
        .columns()
        .iter()
        .filter_map(|c| {
            let views = match c.data_type() {
                DataType::Utf8View => c.as_string_view().views(),
                DataType::BinaryView => c.as_binary_view().views(),
                _ => return None,
            };
            // The low half of a view is its length.
            Some(views.iter().map(|v| *v as u32 as usize).sum::<usize>())
        })
        .sum();
    let rows = batch.num_rows();
    if text <= TEXT_MAX || rows < 2 {
        return vec![batch];
    }
    let half = rows / 2;
    let mut out = parts(batch.slice(0, half));
    out.extend(parts(batch.slice(half, rows - half)));
    out
}

/// A batch with the columns of the table's files: same names in the same
/// order, its values cast. A value the type does not hold is an error.
pub fn conform(batch: &RecordBatch, to: &SchemaRef) -> Result<RecordBatch, ArrowError> {
    let options = CastOptions {
        safe: false,
        ..Default::default()
    };
    let columns = batch
        .columns()
        .iter()
        .zip(to.fields())
        .map(|(c, f)| cast_with_options(c, f.data_type(), &options))
        .collect::<Result<_, _>>()?;
    RecordBatch::try_new(to.clone(), columns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_repeated_on_each_row_is_written_in_parts() {
        let mut texts = arrow_array::builder::StringViewBuilder::new().with_deduplicate_strings();
        let long = "x".repeat(300 * 1024);
        (0..8192).for_each(|_| texts.append_value(&long));
        let source = Arrow::new(vec![Field::new("t", DataType::Utf8View, true)]);
        let batch = RecordBatch::try_new(Arc::new(source), vec![Arc::new(texts.finish())]).unwrap();
        let table: SchemaRef = Arc::new(Arrow::new(vec![Field::new("t", DataType::Utf8, true)]));
        let parts = parts(batch);
        assert_eq!(parts.iter().map(RecordBatch::num_rows).sum::<usize>(), 8192);
        for part in &parts {
            assert!(part.num_rows() * long.len() <= TEXT_MAX);
        }
        assert!(conform(&parts[0], &table).is_ok());
    }

    /// The zone of a table's instants is named: without the zones, the server could not
    /// show a cell of one (2026-12-16).
    #[test]
    fn an_instant_of_a_table_shows_as_text() {
        let of = |tz: &str| DataType::Timestamp(TimeUnit::Microsecond, Some(tz.into()));
        let source = Arrow::new(vec![Field::new("at", of("+00:00"), true)]);
        let at = arrow_array::TimestampMicrosecondArray::from(vec![0]).with_timezone("+00:00");
        let batch = RecordBatch::try_new(Arc::new(source.clone()), vec![Arc::new(at)]).unwrap();
        let table = arrow_of(&iceberg_of(&source, None, 0).unwrap());
        let batch = conform(&batch, &table).unwrap();
        let shown = arrow_cast::display::array_value_to_string(batch.column(0), 0).unwrap();
        assert_eq!(shown, "1970-01-01T00:00:00Z");
    }
}
