//! The records of a JSON document, one at a time: the memory holds one record,
//! never the document (large-volume.md requirement 4.6.12).

use std::io::BufRead;

use pnex_core::import_read::{Held, Holder};
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{fail, Failure, READ_MAX_BYTES};

/// Takes a record and the keys of the `*` it was reached through.
pub(crate) type Each<'a> = dyn FnMut(&[String], Value) -> Result<(), Failure> + 'a;

fn segments(pointer: &str) -> Vec<String> {
    let of = |s: &str| s.replace("~1", "/").replace("~0", "~");
    pointer.split('/').skip(1).map(of).collect()
}

struct Walk<'a, 'e> {
    /// A pointer that ends with `*` gives each value as it is; another one gives
    /// the elements of the array it names.
    whole: bool,
    /// The pointer has a `*`: what it reaches may be a record by itself.
    star: bool,
    keys: Vec<String>,
    each: &'a mut Each<'e>,
    failed: Option<Failure>,
    reached: bool,
    holder: Holder,
}

impl Walk<'_, '_> {
    fn give<E: Error>(&mut self, v: Value) -> Result<(), E> {
        (self.each)(&self.keys, v).map_err(|f| {
            self.failed = Some(f);
            E::custom("record")
        })
    }
}

/// What is left of the pointer where the reader is.
struct Step<'s, 'w, 'a, 'e> {
    rest: &'s [String],
    walk: &'w mut Walk<'a, 'e>,
}

impl<'de> DeserializeSeed<'de> for Step<'_, '_, '_, '_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        if !self.rest.is_empty() {
            return d.deserialize_any(self);
        }
        self.walk.reached = true;
        if !self.walk.whole {
            return d.deserialize_any(self);
        }
        self.walk.holder.hold(READ_MAX_BYTES as u64);
        let v = Value::deserialize(d)?;
        self.walk.holder.free();
        self.walk.give(v)
    }
}

impl Step<'_, '_, '_, '_> {
    /// A single value where the records are: a record when a `*` led to it.
    fn single<E: Error>(self, v: impl FnOnce() -> Result<Value, E>) -> Result<(), E> {
        match (self.rest.is_empty(), self.walk.star) {
            (false, _) => Ok(()),
            (true, true) => self.walk.give(v()?),
            (true, false) => Err(E::custom("not records")),
        }
    }
}

impl<'de> Visitor<'de> for Step<'_, '_, '_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON document")
    }

    fn visit_unit<E: Error>(self) -> Result<(), E> {
        self.single(|| Ok(Value::Null))
    }
    fn visit_bool<E: Error>(self, v: bool) -> Result<(), E> {
        self.single(|| Ok(v.into()))
    }
    fn visit_i64<E: Error>(self, v: i64) -> Result<(), E> {
        self.single(|| Ok(v.into()))
    }
    fn visit_u64<E: Error>(self, v: u64) -> Result<(), E> {
        self.single(|| Ok(v.into()))
    }
    fn visit_f64<E: Error>(self, v: f64) -> Result<(), E> {
        self.single(|| Ok(v.into()))
    }
    fn visit_str<E: Error>(self, v: &str) -> Result<(), E> {
        self.single(|| Ok(v.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        let Step { rest, walk } = self;
        let Some((seg, rest)) = rest.split_first() else {
            loop {
                walk.holder.hold(READ_MAX_BYTES as u64);
                let next = a.next_element::<Value>()?;
                walk.holder.free();
                match next {
                    Some(v) => walk.give(v)?,
                    None => return Ok(()),
                }
            }
        };
        let only = seg.parse::<usize>().ok();
        for i in 0.. {
            let more = if seg == "*" {
                walk.keys.push(i.to_string());
                let more = a.next_element_seed(Step { rest, walk })?.is_some();
                walk.keys.pop();
                more
            } else if only == Some(i) {
                a.next_element_seed(Step { rest, walk })?.is_some()
            } else {
                a.next_element::<IgnoredAny>()?.is_some()
            };
            if !more {
                break;
            }
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
        let Some((seg, rest)) = self.rest.split_first() else {
            self.walk.holder.hold(READ_MAX_BYTES as u64);
            let holder = self.walk.holder.clone();
            return self.single(|| {
                let v = Value::deserialize(MapAccessDeserializer::new(m))?;
                holder.free();
                Ok(v)
            });
        };
        let walk = self.walk;
        while let Some(k) = m.next_key::<String>()? {
            if seg == "*" {
                walk.keys.push(k);
                m.next_value_seed(Step { rest, walk })?;
                walk.keys.pop();
            } else if *seg == k {
                m.next_value_seed(Step { rest, walk })?;
            } else {
                m.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// Runs `seed` over the document, and says why it stopped.
fn run<'de, R: BufRead, S: DeserializeSeed<'de>>(
    from: R,
    seed: impl FnOnce(Holder) -> S,
) -> Result<S::Value, Failure> {
    let held = Held::new(from);
    let holder = held.holder();
    let mut d = serde_json::Deserializer::from_reader(held);
    let out = seed(holder.clone()).deserialize(&mut d);
    out.and_then(|v| d.end().map(|()| v))
        .map_err(|_| match holder.over() {
            true => fail("too_large", json!({ "max": READ_MAX_BYTES })),
            false => fail("unreadable", json!({ "what": "json" })),
        })
}

/// Gives each record `pointer` reaches, in the order of the document.
pub(crate) fn records<R: BufRead>(from: R, pointer: &str, each: &mut Each) -> Result<(), Failure> {
    let path = segments(pointer);
    let star = pointer.contains('*');
    let mut walk = None;
    let out = {
        let walk = &mut walk;
        run(from, |holder| Step {
            rest: &path,
            walk: walk.insert(Walk {
                whole: pointer.ends_with('*'),
                star,
                keys: Vec::new(),
                each,
                failed: None,
                reached: false,
                holder,
            }),
        })
    };
    let walk = walk.expect("the walk was started");
    match walk.failed {
        // The reader said only that a record was refused: here is why.
        Some(f) => Err(f),
        None if out.is_ok() && !walk.reached && !star => {
            Err(fail("unreadable", json!({ "what": "json" })))
        }
        None => out,
    }
}

/// The fields `wanted` names, each where a pointer finds it.
struct Pick<'p> {
    wanted: Vec<&'p [String]>,
    holder: Holder,
}

impl<'p> Pick<'p> {
    fn under(&self, key: &str) -> Pick<'p> {
        let rest = |p: &&'p [String]| {
            let (first, rest) = p.split_first()?;
            (first == key).then_some(rest)
        };
        Pick {
            wanted: self.wanted.iter().filter_map(rest).collect(),
            holder: self.holder.clone(),
        }
    }
}

impl<'de> DeserializeSeed<'de> for Pick<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        if self.wanted.is_empty() {
            return IgnoredAny::deserialize(d).map(|_| Value::Null);
        }
        if self.wanted.iter().any(|w| w.is_empty()) {
            self.holder.hold(READ_MAX_BYTES as u64);
            let v = Value::deserialize(d)?;
            self.holder.free();
            return Ok(v);
        }
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Pick<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON document")
    }

    // Nothing is under a single value.
    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: Error>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_i64<E: Error>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_u64<E: Error>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_f64<E: Error>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_str<E: Error>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        // By position: a pointer reads `/0` in an object as in an array.
        let mut out = Map::new();
        for i in 0.. {
            let pick = self.under(&i.to_string());
            let wanted = !pick.wanted.is_empty();
            match a.next_element_seed(pick)? {
                None => break,
                Some(v) if wanted => _ = out.insert(i.to_string(), v),
                Some(_) => {}
            }
        }
        Ok(Value::Object(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(k) = m.next_key::<String>()? {
            let pick = self.under(&k);
            let wanted = !pick.wanted.is_empty();
            let v = m.next_value_seed(pick)?;
            if wanted {
                out.insert(k, v);
            }
        }
        Ok(Value::Object(out))
    }
}

/// The document cut to what `pointers` name.
pub(crate) fn fields<R: BufRead>(from: R, pointers: &[String]) -> Result<Value, Failure> {
    let paths: Vec<Vec<String>> = pointers.iter().map(|p| segments(p)).collect();
    run(from, |holder| Pick {
        wanted: paths.iter().map(Vec::as_slice).collect(),
        holder,
    })
}
