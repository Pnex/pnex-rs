use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use arrow_array::{ArrayRef, RecordBatch, StringArray, UInt64Array};
use arrow_schema::{DataType, Field, Schema as Arrow, TimeUnit};
use bytes::Bytes;

use super::*;

#[derive(Debug, Default)]
struct Memory(Mutex<HashMap<String, Bytes>>);

#[async_trait::async_trait]
impl Objects for Memory {
    async fn get(&self, key: &str) -> Result<Bytes, String> {
        let found = self.0.lock().unwrap().get(key).cloned();
        found.ok_or_else(|| format!("no {key}"))
    }
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.to_string(), bytes);
        Ok(())
    }
}

const PREFIX: &str = "org_1/datasets/t/";

fn file(name: &str, rows: u64) -> File {
    File {
        key: format!("{PREFIX}{name}"),
        bytes: rows * 10,
        rows,
    }
}

fn arrow(fields: &[(&str, DataType)]) -> Arrow {
    Arrow::new(
        fields
            .iter()
            .map(|(n, t)| Field::new(*n, t.clone(), true))
            .collect::<Vec<_>>(),
    )
}

fn change(change: Change, add: Vec<File>) -> Commit {
    Commit {
        schema: None,
        change,
        add,
        forget: false,
    }
}

async fn names(c: &Catalog, t: &Table, snapshot: i64) -> Option<Vec<String>> {
    let files = c.files(t, snapshot).await.unwrap()?;
    Some(
        files
            .into_iter()
            .map(|f| f.key.trim_start_matches(PREFIX).to_string())
            .collect(),
    )
}

#[tokio::test]
async fn versions_keep_their_files_until_they_expire() {
    let memory = Arc::new(Memory::default());
    let c = Catalog::new(memory.clone(), "bucket");
    let columns = arrow(&[("id", DataType::Int64), ("name", DataType::Utf8)]);
    let first = Commit {
        schema: Some(schema_for(None, &columns).unwrap()),
        ..change(Change::Append, vec![file("a", 1), file("b", 2)])
    };
    let one = c.commit(PREFIX, None, first).await.unwrap();
    let t = c.load(&one.metadata).await.unwrap();
    let append = change(Change::Append, vec![file("c", 3)]);
    let two = c.commit(PREFIX, Some(&t), append).await.unwrap();
    let t = c.load(&two.metadata).await.unwrap();
    let gone = HashSet::from([file("a", 1).key, file("b", 2).key]);
    let replace = change(Change::Replace(gone), vec![file("ab", 3)]);
    // The same files twice: the second time they are no longer there.
    let three = c.commit(PREFIX, Some(&t), replace.clone()).await.unwrap();
    let t = c.load(&three.metadata).await.unwrap();
    assert!(c.commit(PREFIX, Some(&t), replace).await.is_err());

    let list = |names: &[&str]| Some(names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
    assert_eq!(names(&c, &t, one.snapshot).await, list(&["a", "b"]));
    assert_eq!(names(&c, &t, two.snapshot).await, list(&["a", "b", "c"]));
    assert_eq!(names(&c, &t, three.snapshot).await, list(&["c", "ab"]));
    assert_eq!(three.files, [file("c", 3), file("ab", 3)]);
    assert!(c
        .named(&t, &three.metadata)
        .await
        .unwrap()
        .contains(&file("a", 1).key));

    let key = c
        .expire(PREFIX, &t, &[one.snapshot, two.snapshot, three.snapshot])
        .await
        .unwrap();
    let t = c.load(&key).await.unwrap();
    assert_eq!(names(&c, &t, one.snapshot).await, None);
    assert_eq!(
        names(&c, &t, three.snapshot).await,
        list(&["c", "ab"]),
        "never the current one"
    );
    let named = c.named(&t, &key).await.unwrap();
    assert!(!named.contains(&file("a", 1).key));
    for key in named.iter().filter(|k| k.contains("/metadata/")) {
        assert!(memory.0.lock().unwrap().contains_key(key), "{key}");
    }

    let whole = Commit {
        forget: true,
        ..change(Change::Overwrite, vec![file("z", 1)])
    };
    let four = c.commit(PREFIX, Some(&t), whole).await.unwrap();
    let t = c.load(&four.metadata).await.unwrap();
    assert_eq!(t.snapshots(), [four.snapshot]);
    assert_eq!(names(&c, &t, four.snapshot).await, list(&["z"]));
}

/// One file per commit: manifests are gathered, old versions leave, and no
/// file is lost or named twice.
#[tokio::test]
async fn many_small_commits_stay_cheap_to_read() {
    let c = Catalog::new(Arc::new(Memory::default()), "bucket");
    let mut table: Option<Table> = None;
    let commits = MANIFESTS_MAX * 3;
    for i in 0..commits {
        let schema = table
            .is_none()
            .then(|| schema_for(None, &arrow(&[("id", DataType::Int64)])).unwrap());
        let add = Commit {
            schema,
            ..change(Change::Append, vec![file(&format!("{i:04}"), 1)])
        };
        let done = c.commit(PREFIX, table.as_ref(), add).await.unwrap();
        table = Some(c.load(&done.metadata).await.unwrap());
    }
    let t = table.unwrap();
    let s = t.0.current_snapshot().unwrap();
    assert!(
        manifests(c.table(&t.0).unwrap(), s.clone())
            .await
            .unwrap()
            .len()
            <= MANIFESTS_MAX
    );
    let want: Vec<String> = (0..commits).map(|i| format!("{i:04}")).collect();
    assert_eq!(
        names(&c, &t, s.snapshot_id()).await,
        Some(want),
        "in commit order"
    );
    assert_eq!(t.snapshots().len(), commits);
}

#[tokio::test]
async fn columns_keep_their_ids_and_values_are_cast() {
    let c = Catalog::new(Arc::new(Memory::default()), "bucket");
    let item = Arc::new(Field::new("item", DataType::Utf8View, true));
    let first = arrow(&[
        ("tags", DataType::List(item)),
        ("n", DataType::UInt64),
        ("at", DataType::Timestamp(TimeUnit::Nanosecond, None)),
    ]);
    let schema = schema_for(None, &first).unwrap();
    let add = Commit {
        schema: Some(schema.clone()),
        ..change(Change::Append, vec![file("a", 1)])
    };
    let done = c.commit(PREFIX, None, add).await.unwrap();
    let t = c.load(&done.metadata).await.unwrap();
    assert_eq!(arrow_of(t.schema()), arrow_of(&schema));
    // Another order, a new type, a new column: ids are never given twice.
    let second = arrow(&[
        ("new", DataType::Utf8),
        ("n", DataType::UInt64),
        ("at", DataType::Utf8),
    ]);
    let next = schema_for(Some(&t), &second).unwrap();
    let id = |s: &Schema, name: &str| s.field_by_name(name).unwrap().id;
    assert_eq!(id(&next, "n"), id(&schema, "n"));
    let used: Vec<i32> = ["tags", "n", "at"].map(|n| id(&schema, n)).to_vec();
    assert!(!used.contains(&id(&next, "new")) && !used.contains(&id(&next, "at")));
    let whole = Commit {
        schema: Some(next.clone()),
        ..change(Change::Overwrite, vec![file("b", 1)])
    };
    let done = c.commit(PREFIX, Some(&t), whole).await.unwrap();
    let t = c.load(&done.metadata).await.unwrap();
    assert_eq!(arrow_of(t.schema()), arrow_of(&next));

    let batch = RecordBatch::try_new(
        Arc::new(arrow(&[("n", DataType::UInt64), ("s", DataType::Utf8)])),
        vec![
            Arc::new(UInt64Array::from(vec![u64::MAX])) as ArrayRef,
            Arc::new(StringArray::from(vec!["x"])),
        ],
    )
    .unwrap();
    let to = arrow_of(&schema_for(None, &batch.schema()).unwrap());
    let got = conform(&batch, &to).unwrap();
    assert_eq!(got.schema(), to);
    assert_eq!(
        arrow_cast::display::array_value_to_string(got.column(0), 0).unwrap(),
        u64::MAX.to_string()
    );
    let odd = arrow(&[("x", DataType::Duration(TimeUnit::Second))]);
    assert_eq!(schema_for(None, &odd).unwrap_err().column, "x");
}
