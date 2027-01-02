//! Manifests (api.md §3.5): the YAML form of every configuration object, printed,
//! compared and applied. The kinds and their operations come from
//! `pnex_api_contract::kinds`, the fields of a `spec` from the embedded spec.
//! Everything goes through the public routes: same checks, rights and 409 as the UI.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use http::Method;
use pnex_api_contract::kinds::{Kind, COMPUTED, KINDS, ORDERS, REFS, VERSIONED, WRITE_ONLY};
pub use pnex_core::manifest;
use pnex_core::manifest::{ManifestAction, ManifestChange, API_VERSION};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub mod kit;

/// The largest page a list serves.
const PAGE: usize = 100;

pub type Spec = Map<String, Value>;
pub type Call<'a> = &'a mut dyn FnMut(Method, &str, Option<&Value>) -> Result<Value>;

/// One document of a file. Only here does it say its organisation: what a chart or a
/// notebook keeps does not.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Doc {
    #[serde(rename = "apiVersion")]
    pub api_version: String,
    pub kind: String,
    pub metadata: Metadata,
    pub spec: Spec,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    /// Unique by kind in the organisation.
    pub name: String,
    /// Name of the organisation the object belongs to. It wins over the one of the caller.
    #[serde(default)]
    pub org: Option<String>,
}

// ─────────────────────────── the API contract ───────────────────────────

pub struct Operation {
    pub method: Method,
    pub path: String,
    /// Fields of its JSON body, with their schema.
    fields: BTreeMap<String, Value>,
    /// Takes `expected_revision`: the `revision` of the object as it was read (D1569).
    revised: bool,
}

#[derive(Clone)]
pub struct Contract {
    spec: std::sync::Arc<Value>,
    /// operationId → (method, path).
    ids: HashMap<String, (Method, String)>,
}

impl Contract {
    /// From the OpenAPI spec of the server.
    pub fn new(spec: Value) -> Self {
        let mut ids = HashMap::new();
        for (path, item) in spec["paths"].as_object().expect("paths") {
            for (method, op) in item.as_object().expect("path item") {
                let method = Method::from_bytes(method.to_uppercase().as_bytes()).expect("method");
                let id = op["operationId"].as_str().expect("operationId");
                ids.insert(id.to_string(), (method, path.clone()));
            }
        }
        Self {
            spec: spec.into(),
            ids,
        }
    }

    /// Whether the object of an item route has a number for id.
    fn id_is_number(&self, id: &str) -> bool {
        let (method, path) = &self.ids[id];
        let op = &self.spec["paths"][path][method.as_str().to_lowercase()];
        let mut params = op["parameters"].as_array().into_iter().flatten();
        params.any(|p| p["in"] == "path" && p["schema"]["type"] == "integer")
    }

    /// Adds the properties of a schema, through `$ref`, `allOf` and `oneOf`.
    fn fields(&self, schema: &Value, out: &mut BTreeMap<String, Value>) {
        if let Some(r) = schema["$ref"].as_str() {
            let target = self.spec.pointer(r.trim_start_matches('#'));
            return self.fields(target.expect("$ref resolves"), out);
        }
        for (k, v) in schema["properties"].as_object().into_iter().flatten() {
            out.insert(k.clone(), v.clone());
        }
        for key in ["allOf", "oneOf"] {
            for s in schema[key].as_array().into_iter().flatten() {
                self.fields(s, out);
            }
        }
    }

    /// `wrap`: the field of the body that holds the definition.
    fn op(&self, id: &str, wrap: Option<&str>) -> Operation {
        let (method, path) = self.ids.get(id).expect("kinds.rs names a known operation");
        let op = &self.spec["paths"][path][method.as_str().to_lowercase()];
        let mut fields = BTreeMap::new();
        let body = &op["requestBody"]["content"]["application/json"]["schema"];
        self.fields(body, &mut fields);
        if let Some(inner) = wrap.and_then(|w| fields.remove(w)) {
            self.fields(&inner, &mut fields);
        }
        Operation {
            method: method.clone(),
            path: path.clone(),
            fields,
            revised: op["parameters"]
                .as_array()
                .is_some_and(|p| p.iter().any(|p| p["name"] == "expected_revision")),
        }
    }
}

/// A kind with its operations resolved.
pub struct Shape {
    pub k: &'static Kind,
    pub create: Operation,
    pub update: Operation,
}

impl Shape {
    pub fn new(contract: &Contract, name: &str) -> Result<Self> {
        let Some(k) = KINDS.iter().find(|k| k.kind.eq_ignore_ascii_case(name)) else {
            let known: Vec<_> = KINDS.iter().map(|k| k.kind).collect();
            bail!("unknown kind `{name}`; known: {}", known.join(", "));
        };
        Ok(Self {
            create: contract.op(k.create, k.wrap[1]),
            update: contract.op(k.update, k.wrap[2]),
            k,
        })
    }

    /// The API takes the whole manifest as a text, name included: its `spec`
    /// is the server's to check, and its comments are kept.
    fn is_text(&self) -> bool {
        self.create.fields.contains_key("document") && !self.create.fields.contains_key(self.k.name)
    }

    /// Whether a manifest may hold this field.
    fn writable(&self, field: &str) -> bool {
        // `note` comments one save, `expected_*` is the version apply read itself.
        field != self.k.name
            && field != "note"
            && !ORDERS.contains(&(self.k.kind, field))
            && !field.starts_with("expected_")
            && (self.create.fields.contains_key(field) || self.update.fields.contains_key(field))
    }

    fn schema(&self, field: &str) -> Option<&Value> {
        let of = |op: &'_ Operation| op.fields.contains_key(field);
        let op = if of(&self.create) {
            &self.create
        } else {
            &self.update
        };
        op.fields.get(field)
    }

    fn write_only(&self, field: &str) -> bool {
        WRITE_ONLY.contains(&(self.k.kind, field))
    }

    fn definition<'a>(&self, live: &'a Value) -> &'a Value {
        self.k.wrap[0].map_or(live, |w| &live[w])
    }

    pub fn name_of(&self, live: &Value) -> Option<String> {
        self.definition(live)[self.k.name]
            .as_str()
            .map(str::to_string)
    }

    /// Path of one object. Object and link types are addressed by their key.
    fn item_path(&self, path: &str, live: &Value) -> String {
        let id = match &live["id"] {
            Value::String(s) => s.clone(),
            Value::Null => self.name_of(live).unwrap_or_default(),
            id => id.to_string(),
        };
        let start = path.find('{').expect("an item path has a parameter");
        format!("{}{}", &path[..start], encode(&id))
    }

    /// The writable part of an object as read, ids and secrets still as the API gives them.
    fn live_spec(&self, live: &Value) -> Spec {
        let mut spec: Spec = self
            .definition(live)
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(f, v)| self.writable(f) && !v.is_null())
            .map(|(f, v)| match v.as_str().filter(|_| self.is_text()) {
                Some(text) => (f.clone(), as_document(text).into()),
                None => (f.clone(), v.clone()),
            })
            .collect();
        // A channel gives its vault references beside its settings, where they go back.
        if let ("NotifyChannel", Some(Value::Object(config)), Value::Object(refs)) =
            (self.k.kind, spec.get_mut("config"), &live["secrets"])
        {
            config.extend(refs.clone());
        }
        self.drop_computed(&mut spec);
        spec
    }

    fn drop_computed(&self, spec: &mut Spec) {
        for (_, field, inner) in COMPUTED.iter().filter(|(k, ..)| *k == self.k.kind) {
            if let Some(Value::Object(o)) = spec.get_mut(*field) {
                o.remove(*inner);
            }
        }
    }

    fn is_secret(&self, field: &str) -> bool {
        self.schema(field)
            .is_some_and(|s| s.to_string().contains("/SecretFieldInput\""))
    }

    /// Refuses a field the API does not take, and a secret written in the file.
    pub fn check(&self, spec: &Spec) -> Result<()> {
        for (field, v) in spec {
            if !self.writable(field) {
                bail!("spec.{field} is not a field of {}", self.k.kind);
            }
            if self.is_secret(field) && !v.is_null() && secret_name(v).is_none() {
                bail!(
                    "spec.{field} holds a secret: name a vault entry instead, `{{secret: <name>}}`"
                );
            }
            // The server quotes a value of the wrong type in its answer.
            if self.write_only(field) && !v.is_string() {
                bail!("spec.{field} must be a text: put it between quotes");
            }
        }
        Ok(())
    }

    fn body(&self, op: &Operation, wrap: Option<&str>, name: &str, spec: &Spec) -> Spec {
        let mut body: Spec = spec
            .iter()
            .filter(|(f, _)| op.fields.contains_key(*f))
            .map(|(f, v)| (f.clone(), v.clone()))
            .collect();
        if op.fields.contains_key(self.k.name) {
            body.insert(self.k.name.into(), name.into());
        }
        match wrap {
            Some(w) => Spec::from_iter([(w.to_string(), Value::Object(body))]),
            None => body,
        }
    }

    /// The update of an object, on the version that was read. A field the file
    /// does not hold keeps its value.
    fn update_body(&self, live: &Value, spec: &Spec) -> Result<Spec> {
        let current = self.live_spec(live);
        let mut merged = current.clone();
        for (f, v) in spec {
            if !self.update.fields.contains_key(f) && merged.get(f) != Some(v) {
                bail!("spec.{f} cannot change once the object exists");
            }
            merged.insert(f.clone(), v.clone());
        }
        // Everything else is sent whole, even to a PATCH: some clear what is absent.
        // Not a secret: the server keeps it, and asks for it again when the host changes.
        merged.retain(|f, v| {
            (spec.contains_key(f) || !self.is_secret(f))
                && !VERSIONED.contains(&(self.k.kind, f.as_str()))
                || current.get(f) != Some(v)
        });
        let name = self.name_of(live).unwrap_or_default();
        let mut body = self.body(&self.update, self.k.wrap[2], &name, &merged);
        let op_fields = self.update.fields.keys();
        for field in op_fields.filter(|f| f.starts_with("expected_")) {
            let what = &field["expected_".len()..];
            let read = [
                what.to_string(),
                format!("latest_{what}"),
                format!("current_{what}"),
            ];
            let version = read.iter().map(|f| &live[f]).find(|v| v.is_number());
            let version = version.with_context(|| format!("no version read for {field}"))?;
            body.insert(field.clone(), version.clone());
        }
        Ok(body)
    }
}

// ─────────────────────────── names and ids ───────────────────────────

/// `{secret: <name>}`.
fn secret_name(v: &Value) -> Option<&str> {
    let o = v.as_object()?;
    (o.len() == 1).then(|| o.get("secret")?.as_str()).flatten()
}

/// Applies `f` to each value of a [`REFS`] field, at any depth.
fn each_ref(
    v: &mut Value,
    f: &mut dyn FnMut(&'static str, &mut Value) -> Result<()>,
) -> Result<()> {
    each_ref_of("", v, f)
}

fn each_ref_of(
    parent: &str,
    v: &mut Value,
    f: &mut dyn FnMut(&'static str, &mut Value) -> Result<()>,
) -> Result<()> {
    match v {
        Value::Object(o) => {
            for (field, v) in o.iter_mut() {
                let named = |r: &str| r == field || r.split_once('.') == Some((parent, field));
                match (REFS.iter().find(|(r, _)| named(r)), &mut *v) {
                    // A path in the message of a flow: the parameter only bears the name of a field.
                    (Some(_), Value::String(s)) if s.starts_with("$msg.") => {}
                    (Some((_, kind)), Value::Array(items)) => {
                        items.iter_mut().try_for_each(|v| f(kind, v))?;
                    }
                    (Some((_, kind)), Value::String(_) | Value::Number(_)) => f(kind, v)?,
                    _ => each_ref_of(field, v, f)?,
                }
            }
            Ok(())
        }
        Value::Array(items) => items.iter_mut().try_for_each(|v| each_ref_of(parent, v, f)),
        _ => Ok(()),
    }
}

/// Secret references, at any depth: `{secret_id, name}` ⇄ `{secret: name}`.
fn each_secret(
    v: &mut Value,
    f: &dyn Fn(&Map<String, Value>) -> Result<Option<Value>>,
) -> Result<()> {
    if let Value::Object(o) = v {
        if let Some(new) = f(o)? {
            *v = new;
            return Ok(());
        }
    }
    match v {
        Value::Object(o) => o.values_mut().try_for_each(|v| each_secret(v, f)),
        Value::Array(items) => items.iter_mut().try_for_each(|v| each_secret(v, f)),
        _ => Ok(()),
    }
}

/// Ids and names of the objects of one kind; the first object listed wins.
#[derive(Default)]
struct Index {
    /// Id as JSON text → name.
    names: HashMap<String, String>,
    ids: HashMap<String, Value>,
    /// Ids as JSON text, those of what a pack ships included.
    known: HashSet<String>,
}

pub struct Org<'a> {
    pub contract: Contract,
    /// Its name, when known: written in the manifests it gives.
    pub name: Option<String>,
    call: Call<'a>,
    /// Objects of each kind, as listed, read once.
    lists: HashMap<&'static str, Vec<Value>>,
    /// Ids and names of each kind, built once: an object may hold very many references.
    indexes: HashMap<&'static str, Rc<Index>>,
    /// Vault entries as (name, id), read once; emptied when one is written.
    secrets: OnceCell<Vec<(String, Value)>>,
    /// Kind and name of the objects the files being compared may create, with the id made
    /// up for each once a document names it.
    expected: HashMap<(String, String), Option<Value>>,
    /// Made-up id of an expected object, as JSON text → its name.
    pending: HashMap<String, String>,
}

impl<'a> Org<'a> {
    /// `call` plays one route and gives its JSON answer back.
    pub fn new(contract: Contract, call: Call<'a>) -> Self {
        Self {
            contract,
            name: None,
            call,
            lists: HashMap::new(),
            indexes: HashMap::new(),
            secrets: OnceCell::new(),
            expected: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    /// Compares these documents together: one may name another that does not exist yet.
    pub fn expect<'d>(&mut self, docs: impl Iterator<Item = &'d Doc>) {
        self.expected = docs
            .map(|d| ((d.kind.clone(), d.metadata.name.clone()), None))
            .collect();
    }

    /// An id of the right type for an object the files create, to read the rest of the
    /// document with its types. Never sent: [`apply`] expects nothing.
    fn coming(&mut self, kind: &str, name: &str) -> Result<Option<Value>> {
        let of = (kind.to_string(), name.to_string());
        match self.expected.get(&of) {
            None => return Ok(None),
            Some(Some(id)) => return Ok(Some(id.clone())),
            Some(None) => {}
        }
        let update = Shape::new(&self.contract, kind)?.k.update;
        let n = self.pending.len() + 1;
        let id: Value = match self.contract.id_is_number(update) {
            true => (-(n as i64)).into(),
            false => format!("00000000-0000-4000-8000-{n:012x}").into(),
        };
        self.pending.insert(id.to_string(), name.into());
        self.expected.insert(of, Some(id.clone()));
        Ok(Some(id))
    }

    /// Plays one route that writes.
    pub fn send(&mut self, method: Method, path: &str, body: &Value) -> Result<Value> {
        (self.call)(method, path, Some(body))
    }

    fn read_list(&mut self, path: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        loop {
            let at = format!("{path}?limit={PAGE}&offset={}", out.len());
            let mut page = (self.call)(Method::GET, &at, None)?;
            let rows = page["results"].as_array_mut().map(std::mem::take);
            let rows = rows.unwrap_or_default();
            if rows.is_empty() {
                return Ok(out);
            }
            out.extend(rows);
            if page["count"]
                .as_u64()
                .is_some_and(|n| out.len() as u64 >= n)
            {
                return Ok(out);
            }
        }
    }

    /// What was read of a kind is stale once one of its objects is written.
    fn forget(&mut self, shape: &Shape) {
        self.lists.remove(shape.k.kind);
        self.indexes.remove(shape.k.kind);
        if shape.k.kind == "Secret" {
            self.secrets.take();
        }
    }

    /// Every object of a kind, those of the packs included.
    fn rows(&mut self, shape: &Shape) -> Result<Vec<Value>> {
        if let Some(rows) = self.lists.get(shape.k.kind) {
            return Ok(rows.clone());
        }
        let path = self.contract.ids[shape.k.list].1.clone();
        let rows = self.read_list(&path)?;
        self.lists.insert(shape.k.kind, rows.clone());
        Ok(rows)
    }

    /// The org's own objects of a kind; those of a pack belong to the pack,
    /// the managed roles to PNeX. One without a name cannot be in a file.
    pub fn list(&mut self, shape: &Shape) -> Result<Vec<Value>> {
        let mut rows = self.rows(shape)?;
        rows.retain(|r| r["pack"].is_null() && r["pack_key"].is_null() && r["managed"] != true);
        rows.retain(|r| shape.name_of(r).is_some());
        Ok(rows)
    }

    /// The object of this name, read whole.
    pub fn find(&mut self, shape: &Shape, name: &str) -> Result<Option<Value>> {
        let rows = self.list(shape)?;
        let Some(row) = rows
            .into_iter()
            .find(|r| shape.name_of(r).as_deref() == Some(name))
        else {
            return Ok(None);
        };
        self.whole(shape, row).map(Some)
    }

    /// One object, by its id or by the name a manifest gives it.
    pub fn find_any(&mut self, shape: &Shape, id: &str) -> Result<Option<Value>> {
        let named = |r: &Value| match &r["id"] {
            Value::String(s) => s == id,
            Value::Number(n) => n.to_string() == id,
            _ => false,
        };
        let rows = self.list(shape)?;
        let by_id = rows.iter().find(|r| named(r));
        let row = by_id.or_else(|| {
            rows.iter()
                .find(|r| shape.name_of(r).as_deref() == Some(id))
        });
        match row.cloned() {
            Some(row) => self.whole(shape, row).map(Some),
            None => Ok(None),
        }
    }

    pub fn whole(&mut self, shape: &Shape, row: Value) -> Result<Value> {
        let Some(get) = shape.k.get else {
            return Ok(row);
        };
        let path = shape.item_path(&self.contract.ids[get].1, &row);
        (self.call)(Method::GET, &path, None)
    }

    /// Names of the org's own objects of a kind.
    pub fn names(&mut self, kind: &str) -> Result<Vec<String>> {
        let shape = Shape::new(&self.contract, kind)?;
        let rows = self.list(&shape)?;
        Ok(rows.iter().filter_map(|r| shape.name_of(r)).collect())
    }

    fn index(&mut self, kind: &'static str) -> Result<Rc<Index>> {
        if let Some(index) = self.indexes.get(kind) {
            return Ok(index.clone());
        }
        let shape = Shape::new(&self.contract, kind)?;
        let mut index = Index {
            known: self
                .rows(&shape)?
                .iter()
                .map(|r| r["id"].to_string())
                .collect(),
            ..Index::default()
        };
        for r in self.list(&shape)? {
            if let Some(name) = shape.name_of(&r) {
                let id = r["id"].clone();
                index.names.entry(id.to_string()).or_insert(name.clone());
                index.ids.entry(name).or_insert(id);
            }
        }
        let index = Rc::new(index);
        self.indexes.insert(kind, index.clone());
        Ok(index)
    }

    fn vault(&mut self) -> Result<&[(String, Value)]> {
        if self.secrets.get().is_none() {
            let path = self.contract.ids["secrets_list"].1.clone();
            let rows = self.read_list(&path)?;
            let names = rows
                .iter()
                .filter_map(|r| Some((r["name"].as_str()?.to_string(), r["id"].clone())))
                .collect();
            let _ = self.secrets.set(names);
        }
        Ok(self.secrets.get().expect("just set"))
    }

    /// What two forms of a `spec` have in common once the server has read them:
    /// the settings a file leaves out get their default, ids become names.
    fn comparable(&mut self, shape: &Shape, mut spec: Spec) -> Result<Spec> {
        for (field, v) in &mut spec {
            if let Some(schema) = shape.schema(field) {
                normalise(schema, v);
            }
            whole_numbers(v);
        }
        shape.drop_computed(&mut spec);
        self.export(spec)
    }

    /// API form → manifest form.
    fn export(&mut self, spec: Spec) -> Result<Spec> {
        let mut v = Value::Object(spec);
        let vault = match v.to_string().contains("\"secret_id\":") {
            true => self.vault()?.to_vec(),
            false => Vec::new(),
        };
        let vault: HashMap<String, String> = vault
            .into_iter()
            .map(|(n, id)| (id.to_string(), n))
            .collect();
        let pending = &self.pending;
        each_secret(&mut v, &|o| {
            let is_ref = o.keys().all(|k| k == "secret_id" || k == "name");
            let Some(id) = o.get("secret_id").filter(|_| is_ref) else {
                return Ok(None);
            };
            let id = id.to_string();
            let known = vault.get(&id).or(pending.get(&id)).map(String::as_str);
            let name = known.or_else(|| o.get("name")?.as_str());
            Ok(name.map(|n| json!({ "secret": n })))
        })?;
        each_ref(&mut v, &mut |kind, id| {
            // An id of no listed object (deleted, or of a pack) stays as it is.
            let key = id.to_string();
            let index = self.index(kind)?;
            if let Some(name) = index.names.get(&key).or(self.pending.get(&key)) {
                *id = name.clone().into();
            }
            Ok(())
        })?;
        match v {
            Value::Object(o) => Ok(o),
            _ => unreachable!("an object stays an object"),
        }
    }

    /// Manifest form → API form.
    fn resolve(&mut self, spec: Spec) -> Result<Spec> {
        let mut v = Value::Object(spec);
        if !self.pending.is_empty() {
            // A made-up id typed in a file would show the name of another object.
            each_ref(
                &mut v,
                &mut |kind, r| match self.pending.contains_key(&r.to_string()) {
                    true => bail!("no {kind} has the id {r}"),
                    false => Ok(()),
                },
            )?;
        }
        if v.to_string().contains("\"secret\":") {
            let mut vault: HashMap<_, _> = self.vault()?.iter().cloned().rev().collect();
            let expected = self.expected.keys().filter(|(kind, _)| kind == "Secret");
            for name in expected.map(|(_, n)| n.clone()).collect::<Vec<_>>() {
                if let std::collections::hash_map::Entry::Vacant(e) = vault.entry(name) {
                    let id = self.coming("Secret", e.key())?.expect("expected");
                    e.insert(id);
                }
            }
            each_secret(&mut v, &|o| {
                let Some(name) = o.get("secret").and_then(Value::as_str) else {
                    return Ok(None);
                };
                if o.len() != 1 {
                    return Ok(None);
                }
                let id = vault
                    .get(name)
                    .with_context(|| format!("no vault entry named `{name}`"))?;
                Ok(Some(json!({ "secret_id": id })))
            })?;
        }
        each_ref(&mut v, &mut |kind, r| {
            let Some(name) = r.as_str().map(str::to_string) else {
                return Ok(());
            };
            let index = self.index(kind)?;
            if let Some(id) = index.ids.get(&name) {
                *r = id.clone();
                return Ok(());
            }
            // Already an id; that of what a pack ships is a name too.
            if name.is_empty() || is_uuid(&name) || index.known.contains(&r.to_string()) {
                return Ok(());
            }
            if let Some(id) = self.coming(kind, &name)? {
                *r = id;
                return Ok(());
            }
            bail!("no {kind} named `{name}`")
        })?;
        match v {
            Value::Object(o) => Ok(o),
            _ => unreachable!("an object stays an object"),
        }
    }
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.matches('-').count() == 4
}

// ─────────────────────────── files ───────────────────────────

/// One document of a file, without what separates it from the others.
fn as_document(text: &str) -> String {
    format!("{}\n", text.trim())
}

/// The documents of a file as written. A `---` at the start of a line always
/// separates two documents in YAML, even inside a block of text.
fn texts(file: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for line in file.lines() {
        match line.strip_prefix("---") {
            Some(rest) if rest.is_empty() || rest.starts_with([' ', '\t']) => {
                out.push(rest.to_string());
            }
            _ => out.last_mut().expect("never empty").push_str(line),
        }
        out.last_mut().expect("never empty").push('\n');
    }
    out.retain(|t| {
        t.lines()
            .map(str::trim)
            .any(|l| !l.is_empty() && l != "..." && !l.starts_with(['#', '%']))
    });
    out.iter().map(|t| as_document(t)).collect()
}

fn parse(text: &str) -> Result<Vec<Doc>> {
    // An error names the line and never quotes it: the file may hold a secret.
    let options = serde_saphyr::options! { with_snippet: false };
    let docs: Vec<Doc> = serde_saphyr::from_multiple_with_options(text, options)?;
    for d in &docs {
        if d.api_version != API_VERSION {
            bail!(
                "apiVersion is `{}`, expected `{API_VERSION}`",
                d.api_version
            );
        }
    }
    Ok(docs)
}

/// The documents of a file, ready to compare and send.
pub fn documents(contract: &Contract, text: &str) -> Result<Vec<Doc>> {
    let mut docs = parse(text)?;
    let texts = texts(text);
    if texts.len() != docs.len() {
        bail!("cannot tell the documents of the file apart");
    }
    for (doc, text) in docs.iter_mut().zip(texts) {
        let shape = Shape::new(contract, &doc.kind)?;
        doc.kind = shape.k.kind.to_string();
        if shape.is_text() {
            let text = match doc.metadata.org {
                None => text,
                Some(_) => with_org(&text, None).with_context(|| {
                    format!(
                        "{} {}: write `org` on its own line under `metadata`",
                        doc.kind, doc.metadata.name
                    )
                })?,
            };
            doc.spec = Spec::from_iter([("document".to_string(), text.into())]);
        }
    }
    Ok(docs)
}

/// The text of one document with this `metadata.org`, or without any: the rest is kept as
/// written, comments included. None when `metadata` has a form that is not followed here.
fn with_org(text: &str, org: Option<&str>) -> Option<String> {
    let one = |t: &str| parse(t).ok().filter(|d| d.len() == 1)?.pop();
    let mut wanted = one(text)?;
    wanted.metadata.org = org.map(Into::into);
    // Each edit is read again: a word of a comment or of the `spec` never passes for `org`.
    org_edits(text, org)
        .into_iter()
        .find(|t| one(t).is_some_and(|d| d == wanted))
}

/// The first edits worth trying, few: each one is a copy of the text.
fn org_edits(text: &str, org: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let without = |from: usize, to: usize| format!("{}{}", &text[..from], &text[to..]);
    // Where a key may be between braces; a word of a comment mostly is not.
    let in_braces = |at: usize| {
        let before = text[..at].trim_end_matches('"').trim_end();
        before.ends_with(['{', ','])
    };
    for (at, word) in text.match_indices("metadata") {
        if out.len() >= 20 {
            break;
        }
        if !(at == 0 || text[..at].ends_with('\n') || in_braces(at)) {
            continue;
        }
        let after = &text[at + word.len()..];
        let json = after.starts_with('"');
        let Some(value) = after.trim_start_matches('"').strip_prefix(':') else {
            continue;
        };
        let start = text.len() - value.trim_start_matches([' ', '\t']).len();
        let line = org.map(|o| {
            let key = if json { "\"org\"" } else { "org" };
            format!("{key}: {}", json!(o))
        });
        if text[start..].starts_with('{') {
            let open = start + 1;
            if let Some(line) = line {
                out.push(format!("{} {line},{}", &text[..open], &text[open..]));
                continue;
            }
            for (i, _) in text[open..].match_indices("org") {
                if out.len() >= 20 {
                    break;
                }
                if !in_braces(open + i) {
                    continue;
                }
                let key = text[..open + i].trim_end_matches('"').trim_end().len();
                let ends = text[open + i..].match_indices([',', '}']).take(20);
                for (j, end) in ends {
                    let end_at = open + i + j;
                    out.push(match end {
                        "," => without(key, end_at + 1),
                        _ => without(
                            text[..key].trim_end_matches(',').len(),
                            text[..end_at].trim_end().len(),
                        ),
                    });
                }
            }
            continue;
        }
        let mut from = start + text[start..].find('\n').map_or(0, |i| i + 1);
        for l in text[from..].split_inclusive('\n') {
            let body = l.trim_start();
            let indent = &l[..l.len() - body.len()];
            if body.is_empty() {
                from += l.len();
                continue;
            }
            if indent.is_empty() {
                break;
            }
            if let Some(line) = &line {
                out.push(format!(
                    "{}{indent}{line}\n{}",
                    &text[..from],
                    &text[from..]
                ));
                break;
            }
            if body.trim_start_matches('"').starts_with("org") {
                out.push(without(from, from + l.len()));
            }
            from += l.len();
        }
    }
    out
}

/// The YAML text of one manifest, as `pnex get` writes it.
pub fn to_yaml(kind: &str, name: &str, org: Option<&str>, spec: &Spec) -> Result<String> {
    let mut metadata = json!({ "name": name });
    if let Some(org) = org {
        metadata["org"] = org.into();
    }
    Ok(serde_saphyr::to_string(&Plain(&json!({
        "apiVersion": API_VERSION,
        "kind": kind,
        "metadata": metadata,
        "spec": spec,
    })))?)
}

/// A JSON value whose numbers are plain numbers in any format. In the server, a
/// dependency turns on `arbitrary_precision`, and serde_json then writes them as a map.
struct Plain<'a>(&'a Value);

impl Serialize for Plain<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self.0 {
            Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
                (Some(n), ..) => s.serialize_i64(n),
                (_, Some(n), _) => s.serialize_u64(n),
                (.., Some(n)) => s.serialize_f64(n),
                _ => s.serialize_str(&n.to_string()),
            },
            Value::Array(items) => s.collect_seq(items.iter().map(Plain)),
            Value::Object(o) => s.collect_map(o.iter().map(|(k, v)| (k, Plain(v)))),
            other => other.serialize(s),
        }
    }
}

/// The value as the server stores it: read and written by the type it uses.
fn via<T: DeserializeOwned + Serialize>(v: &Value) -> Option<Value> {
    serde_json::to_value(serde_json::from_value::<T>(v.clone()).ok()?).ok()
}

/// The Rust type behind a schema of the spec whose fields may have a default.
fn reader(schema: &str) -> Option<fn(&Value) -> Option<Value>> {
    use pnex_core as c;
    Some(match schema {
        "ActionDef" => via::<c::ontology::ActionDef>,
        "AgentSpec" => via::<c::agents::AgentSpec>,
        "AppScope" => via::<c::apps::AppScope>,
        "Assignee" => via::<c::ontology::proposal::Assignee>,
        "Clue" => via::<c::ontology::clue::Clue>,
        "ControlSpec" => via::<c::ui_control::ControlSpec>,
        "DashboardLayout" => via::<c::DashboardLayout>,
        "FactTimes" => via::<c::ontology::FactTimes>,
        "FlowGraph" => via::<c::FlowGraph>,
        "FluidMixtureComposition" => via::<c::FluidMixtureComposition>,
        "FunctionInput" => via::<c::FunctionInput>,
        "FunctionOutput" => via::<c::FunctionOutput>,
        "GraphqlRequest" => via::<c::named_query::GraphqlRequest>,
        "HttpRequest" => via::<c::named_query::HttpRequest>,
        "Lifecycle" => via::<c::ontology::lifecycle::Lifecycle>,
        "DerivedDef" => via::<c::ontology::derived::DerivedDef>,
        "Hop" => via::<c::ontology::api::Hop>,
        "InterfaceDef" => via::<c::ontology::interface::InterfaceDef>,
        "LlmCallSettings" => via::<c::LlmCallSettings>,
        "LlmCapabilities" => via::<c::LlmCapabilities>,
        "MissionSpec" => via::<c::browser_agent::MissionSpec>,
        "MongoQuery" => via::<c::connectors::mongo::MongoQuery>,
        "NamedParam" => via::<c::named_query::NamedParam>,
        "ObjectSetDef" => via::<c::apps::ObjectSetDef>,
        "OntologyQuery" => via::<c::ontology::api::OntologyQuery>,
        "OutpostApproval" => via::<c::outposts::OutpostApproval>,
        "ProcessDecision" => via::<c::ontology::api::ProcessDecision>,
        "PropertyDef" => via::<c::ontology::PropertyDef>,
        "QueryPaging" => via::<c::named_query::QueryPaging>,
        "RestSettings" => via::<c::connectors::RestSettings>,
        "S3Settings" => via::<c::connectors::S3Settings>,
        "SearchQuery" => via::<c::connectors::search::SearchQuery>,
        "RuleCondition" => via::<c::rules::RuleCondition>,
        "RuleProposal" => via::<c::rules::RuleProposal>,
        "SetShare" => via::<c::ontology::object_set::SetShare>,
        "StreamDetection" => via::<c::detection::StreamDetection>,
        "TourDoc" => via::<c::TourDoc>,
        "WebhookSettings" => via::<c::connectors::WebhookSettings>,
        "WidgetTemplate" => via::<c::WidgetTemplate>,
        "WriteBack" => via::<c::ontology::write_back::WriteBack>,
        _ => return None,
    })
}

/// A value its type refuses stays as written: the server will say why. False then.
fn normalise(schema: &Value, v: &mut Value) -> bool {
    if let Some(r) = schema["$ref"].as_str() {
        let Some(read) = reader(r.rsplit('/').next().unwrap_or(r)) else {
            return true;
        };
        let new = read(v);
        let known = new.is_some();
        *v = new.unwrap_or_else(|| v.take());
        return known;
    }
    let mut known = true;
    for key in ["allOf", "oneOf"] {
        for s in schema[key].as_array().into_iter().flatten() {
            known &= normalise(s, v);
        }
    }
    match v {
        Value::Array(items) => {
            for v in items {
                known &= normalise(&schema["items"], v);
            }
        }
        Value::Object(o) => {
            for v in o.values_mut() {
                known &= normalise(&schema["additionalProperties"], v);
            }
        }
        _ => {}
    }
    known
}

/// `60.0` and `60` are one number: YAML writes either.
fn whole_numbers(v: &mut Value) {
    match v {
        Value::Array(items) => items.iter_mut().for_each(whole_numbers),
        Value::Object(o) => o.values_mut().for_each(whole_numbers),
        Value::Number(n) if n.is_f64() => {
            let whole = n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15);
            if let Some(f) = whole {
                *v = (f as i64).into();
            }
        }
        _ => {}
    }
}

/// A value to print: `{value: …}` is how a secret is typed, at any depth.
fn shown(v: &Value) -> String {
    fn hide(v: &mut Value) {
        match v {
            Value::Object(o) if o.len() == 1 && o.contains_key("value") => {
                *v = VALUE_HIDDEN.into();
            }
            Value::Object(o) => o.iter_mut().for_each(|(k, v)| match v {
                // The settings of a flow node: `value` is an ordinary field there.
                Value::Object(c) if k == "config" => c.values_mut().for_each(hide),
                v => hide(v),
            }),
            Value::Array(items) => items.iter_mut().for_each(hide),
            _ => {}
        }
    }
    let mut v = v.clone();
    hide(&mut v);
    v.to_string()
}

/// Fields of the file that differ from the object, as `path: old -> new`.
fn changes(path: &str, old: &Value, new: &Value, out: &mut Vec<String>) {
    match (old, new) {
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                changes(&format!("{path}[{i}]"), a, b, out);
            }
        }
        // `{value: …}` is a secret typed in the file: printed whole, so hidden.
        // Not so for the settings of a flow node, where `value` is an ordinary field.
        (Value::Object(a), Value::Object(b))
            if path.ends_with(".config") || !(b.len() == 1 && b.contains_key("value")) =>
        {
            let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for k in keys {
                let side = |o: &Spec| o.get(k).cloned().unwrap_or(Value::Null);
                changes(&format!("{path}.{k}"), &side(a), &side(b), out);
            }
        }
        _ if old == new => {}
        // A text: only its lines that change, between the first and the last one.
        (Value::String(a), Value::String(b)) if a.contains('\n') && b.contains('\n') => {
            let (a, b): (Vec<_>, Vec<_>) = (a.lines().collect(), b.lines().collect());
            let same =
                |x: &mut dyn Iterator<Item = (&&str, &&str)>| x.take_while(|(x, y)| x == y).count();
            let head = same(&mut a.iter().zip(&b));
            let tail = same(&mut a[head..].iter().rev().zip(b[head..].iter().rev()));
            out.push(format!("{path}, line {}:", head + 1));
            let (old, new) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
            out.extend(old.iter().map(|l| format!("  - {l}")));
            out.extend(new.iter().map(|l| format!("  + {l}")));
        }
        _ => out.push(format!("{path}: {} -> {}", shown(old), shown(new))),
    }
}

/// What the file changes: only the fields it holds count.
fn plan(shape: &Shape, live: &Spec, file: &Spec) -> Vec<String> {
    let mut out = Vec::new();
    for (f, new) in file {
        if shape.write_only(f) {
            out.push(format!("spec.{f}: {SENT_AGAIN}"));
            continue;
        }
        let old = live.get(f).unwrap_or(&Value::Null);
        changes(&format!("spec.{f}"), old, new, &mut out);
    }
    out
}

/// [`plan`], to print. A secret typed as a plain text, where only `{secret: …}` or
/// `{value: …}` belongs, is not recognised: the values around it are left out.
fn printed_plan(shape: &Shape, live: &Spec, file: &Spec, as_sent: &Spec) -> Vec<String> {
    let mut out = Vec::new();
    for (f, v) in file {
        let lines = plan(shape, live, &Spec::from_iter([(f.clone(), v.clone())]));
        let typed = shape.schema(f).zip(as_sent.get(f));
        let refused = typed.is_some_and(|(s, v)| !normalise(s, &mut v.clone()));
        if refused || (shape.k.kind, f.as_str()) == ("NotifyChannel", "config") {
            let paths = lines.iter().filter(|l| !l.starts_with(' '));
            out.extend(paths.map(|l| {
                let path = l.split(": ").next().unwrap_or_default();
                format!("{path}: {NOT_SHOWN}")
            }));
        } else {
            out.extend(lines);
        }
    }
    out.iter().map(|l| visible(l)).collect()
}

const SENT_AGAIN: &str = "sent again, the server never gives it back";
const NOT_SHOWN: &str = "changes, value not shown";
const VALUE_HIDDEN: &str = "(a value, not shown)";

/// Whether the lines of a change leave a value out: who reads them cannot judge it.
pub fn hides(change: &ManifestChange) -> bool {
    let marks = [SENT_AGAIN, NOT_SHOWN, VALUE_HIDDEN];
    change
        .lines
        .iter()
        .any(|l| marks.iter().any(|m| l.contains(m)))
}

/// A line where nothing of the file can fake another line or reorder this one.
fn visible(line: &str) -> String {
    let hidden = |c: char| {
        (c.is_control() && c != '\t')
            || matches!(
                c,
                '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{3164}' | '\u{e0000}'..='\u{e007f}'
            )
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    line.chars()
        .flat_map(|c| match hidden(c) {
            true => c.escape_unicode().collect::<Vec<_>>(),
            false => vec![c],
        })
        .collect()
}

// ─────────────────────────── verbs ───────────────────────────

/// The manifest of an object as read, ready for `apply`.
pub fn manifest_of(org: &mut Org, shape: &Shape, live: &Value) -> Result<String> {
    let name = shape.name_of(live).unwrap_or_default();
    let spec = org.export(shape.live_spec(live))?;
    let text = spec.get("document").and_then(Value::as_str);
    match text.filter(|_| shape.is_text()) {
        Some(text) => Ok(org
            .name
            .as_deref()
            .and_then(|o| with_org(text, Some(o)))
            .unwrap_or_else(|| text.to_string())),
        None => to_yaml(shape.k.kind, &name, org.name.as_deref(), &spec),
    }
}

/// What `apply` would do of a document, one line per change.
pub fn diff_one(org: &mut Org, doc: &Doc) -> Result<String> {
    let change = change_of(org, doc)?;
    let head = format!("{} {}", change.kind, change.name);
    Ok(match change.action {
        ManifestAction::Create => format!("{head}: to create"),
        ManifestAction::None => format!("{head}: unchanged"),
        _ => format!("{head}: to update\n  {}", change.lines.join("\n  ")),
    })
}

/// What `apply` would do of a document. No line holds the value of a secret.
pub fn change_of(org: &mut Org, doc: &Doc) -> Result<ManifestChange> {
    let shape = Shape::new(&org.contract, &doc.kind)?;
    shape.check(&doc.spec)?;
    let found = org.find(&shape, &doc.metadata.name)?;
    let live = match &found {
        Some(live) => org.comparable(&shape, shape.live_spec(live))?,
        None => Spec::new(),
    };
    let file = org.resolve(doc.spec.clone())?;
    let as_sent = file.clone();
    let file = org.comparable(&shape, file)?;
    let lines = printed_plan(&shape, &live, &file, &as_sent);
    Ok(ManifestChange {
        kind: shape.k.kind.to_string(),
        name: doc.metadata.name.clone(),
        action: match found {
            None => ManifestAction::Create,
            Some(_) if lines.is_empty() => ManifestAction::None,
            Some(_) => ManifestAction::Update,
        },
        lines,
    })
}

/// Writes the documents, each with where it comes from, already checked by
/// [`Shape::check`]. `say` gets a line per object written or found unchanged.
pub fn apply(org: &mut Org, docs: &[(String, Doc)], say: &mut dyn FnMut(String)) -> Result<()> {
    org.expected.clear();
    org.pending.clear();
    // An object may name another one of the same files: as long as one passes
    // goes through, those that waited for it are tried again.
    let mut todo: Vec<&(String, Doc)> = docs.iter().collect();
    while !todo.is_empty() {
        let mut waiting = Vec::new();
        let before = todo.len();
        for one in todo {
            let (file, doc) = one;
            let at = || format!("{file}: {} {}", doc.kind, doc.metadata.name);
            let shape = Shape::new(&org.contract, &doc.kind).with_context(at)?;
            match org.resolve(doc.spec.clone()) {
                Ok(spec) => apply_one(org, &shape, doc, spec, say).with_context(at)?,
                Err(e) => waiting.push((one, e.context(at()))),
            }
        }
        if waiting.len() == before {
            return Err(waiting.remove(0).1);
        }
        todo = waiting.into_iter().map(|(one, _)| one).collect();
    }
    Ok(())
}

fn apply_one(
    org: &mut Org,
    shape: &Shape,
    doc: &Doc,
    spec: Spec,
    say: &mut dyn FnMut(String),
) -> Result<()> {
    let name = &doc.metadata.name;
    let head = format!("{} {name}", doc.kind);
    let (live, created) = match org.find(shape, name)? {
        Some(live) => (live, false),
        None => {
            let body = shape.body(&shape.create, shape.k.wrap[1], name, &spec);
            let op = &shape.create;
            (org.call)(op.method.clone(), &op.path, Some(&Value::Object(body)))?;
            org.forget(shape);
            say(format!("{head}: created"));
            // Fields the creation does not take go in a first update.
            if spec.keys().all(|f| op.fields.contains_key(f)) {
                return Ok(());
            }
            let live = org.find(shape, name)?;
            (live.context("created, then not found")?, true)
        }
    };
    let current = org.comparable(shape, shape.live_spec(&live))?;
    let file = org.comparable(shape, spec.clone())?;
    if plan(shape, &current, &file).is_empty() {
        if !created {
            say(format!("{head}: unchanged"));
        }
        return Ok(());
    }
    let body = shape.update_body(&live, &spec)?;
    let mut path = shape.item_path(&shape.update.path, &live);
    if shape.update.revised {
        let revision = live["revision"].as_str().context("no revision read")?;
        path = format!("{path}?expected_revision={}", encode(revision));
    }
    (org.call)(
        shape.update.method.clone(),
        &path,
        Some(&Value::Object(body)),
    )?;
    org.forget(shape);
    say(format!("{head}: updated"));
    Ok(())
}

/// Deletes the object of a document; false when it is not there.
pub fn delete_one(org: &mut Org, shape: &Shape, doc: &Doc) -> Result<bool> {
    let Some(live) = org.find(shape, &doc.metadata.name)? else {
        return Ok(false);
    };
    let path = shape.item_path(&org.contract.ids[shape.k.delete].1, &live);
    (org.call)(Method::DELETE, &path, None)?;
    org.forget(shape);
    Ok(true)
}

/// A value as one segment of a URL.
pub fn encode(v: &str) -> String {
    v.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract() -> Contract {
        let spec = include_str!("../../../docs/contracts/openapi.json");
        Contract::new(serde_json::from_str(spec).unwrap())
    }
    use pnex_api_contract::kinds::NOT_CONFIG;

    /// Every operation that creates an object with an editable item route is a
    /// kind, or says why not; the table names known operations only.
    #[test]
    fn every_editable_object_is_a_kind_or_excluded() {
        let c = contract();
        let mut known = BTreeSet::new();
        for k in KINDS {
            let shape = Shape::new(&c, k.kind).unwrap();
            assert!(c.ids.contains_key(k.list), "{}", k.list);
            assert!(c.ids.contains_key(k.delete), "{}", k.delete);
            assert!(k.get.is_none_or(|g| c.ids.contains_key(g)), "{:?}", k.get);
            assert!(
                shape.is_text() || shape.create.fields.contains_key(k.name),
                "{}: its creation does not take `{}`",
                k.kind,
                k.name
            );
            assert!(known.insert(k.create), "{} twice", k.create);
        }
        for (reason, ops) in NOT_CONFIG {
            for op in *ops {
                assert!(
                    c.ids.contains_key(*op),
                    "{op} ({reason}) is not in the spec"
                );
                assert!(known.insert(op), "{op} twice");
            }
        }
        for (_, kind) in REFS {
            assert!(Shape::new(&c, kind).is_ok(), "{kind}");
        }
        let missing: Vec<_> = c
            .ids
            .iter()
            .filter(|(id, (m, _))| *m == Method::POST && !known.contains(id.as_str()))
            .filter(|(_, (_, path))| {
                let item = format!("{path}/{{");
                c.ids.values().any(|(m, p)| {
                    matches!(*m, Method::PUT | Method::PATCH)
                        && p.strip_prefix(&item)
                            .is_some_and(|r| r.find('}') == Some(r.len() - 1))
                })
            })
            .map(|(id, _)| id)
            .collect();
        assert!(
            missing.is_empty(),
            "add to KINDS or NOT_CONFIG of pnex-api-contract/src/kinds.rs: {missing:?}"
        );
    }

    /// `apply` compares with what the server gives back: a field it takes and
    /// does not read back would be written at each run.
    #[test]
    fn every_written_field_is_read_back() {
        let c = contract();
        for k in KINDS {
            let shape = Shape::new(&c, k.kind).unwrap();
            let read = |id: &str| {
                let (method, path) = &c.ids[id];
                let op = &c.spec["paths"][path][method.as_str().to_lowercase()];
                let mut out = BTreeMap::new();
                let answer = &op["responses"]["200"]["content"]["application/json"]["schema"];
                c.fields(answer, &mut out);
                out
            };
            let mut row = BTreeMap::new();
            c.fields(&read(k.list)["results"]["items"], &mut row);
            let mut whole = k.get.map_or_else(|| row.clone(), read);
            for field in shape.update.fields.keys() {
                if let Some(what) = field.strip_prefix("expected_") {
                    let known = ["", "latest_", "current_"]
                        .iter()
                        .any(|p| whole.contains_key(&format!("{p}{what}")));
                    assert!(known, "{}: no version read for {field}", k.kind);
                }
            }
            for seen in [&mut row, &mut whole] {
                if let Some(def) = k.wrap[0].and_then(|w| seen.remove(w)) {
                    c.fields(&def, seen);
                }
                assert!(seen.contains_key(k.name), "{}: no {}", k.kind, k.name);
            }
            for f in shape.create.fields.keys().chain(shape.update.fields.keys()) {
                assert!(
                    !shape.writable(f) || shape.write_only(f) || whole.contains_key(f),
                    "{}: `{f}` is written and not read back",
                    k.kind
                );
            }
        }
    }

    /// A nested object the server completes must be read by its type, or `apply`
    /// would write it at each run.
    #[test]
    fn every_nested_schema_has_its_type() {
        fn refs(v: &Value, out: &mut BTreeSet<String>) {
            if let Some(r) = v["$ref"].as_str() {
                out.insert(r.trim_start_matches('#').to_string());
            }
            for key in ["allOf", "oneOf"] {
                let all = v[key].as_array().into_iter().flatten();
                all.for_each(|s| refs(s, out));
            }
            for key in ["items", "additionalProperties"] {
                if v[key].is_object() {
                    refs(&v[key], out);
                }
            }
        }
        // No field of these has a default.
        let plain = ["SecretFieldInput", "Statement", "TemplateVar"];
        let c = contract();
        for k in KINDS {
            let shape = Shape::new(&c, k.kind).unwrap();
            let fields = shape.create.fields.iter().chain(&shape.update.fields);
            for (field, schema) in fields.filter(|(f, _)| shape.writable(f)) {
                let mut found = BTreeSet::new();
                refs(schema, &mut found);
                for r in found {
                    let s = c.spec.pointer(&r).unwrap();
                    let name = r.rsplit('/').next().unwrap();
                    let object = s["properties"].is_object() || s["oneOf"].is_array();
                    assert!(
                        !object || plain.contains(&name) || reader(name).is_some(),
                        "{}.{field}: add {name} to `reader`",
                        k.kind
                    );
                }
            }
        }
    }

    /// An id in a file is good in its own org only: each one is turned into a name, or
    /// is listed here because what it points at has no manifest.
    #[test]
    fn every_id_field_is_a_reference_or_known_to_stay_local() {
        const LOCAL: &[&str] = &[
            // Models, devices, browsers, pages, publishers, media: not configuration.
            "agent_id",
            "asr_model_id",
            "device_id",
            "diarization_embedding_model_id",
            "diarization_model_id",
            "fallback_asr_model_id",
            "link_to",
            "media_asset_id",
            "page_id",
            "preview_id",
            "publisher_id",
            "stream_id",
            "vad_model_id",
            // An object of the ontology.
            "unit_id",
            // A scenario: it has no manifest, and only a query of the moment may read one.
            "scenario",
            // A person.
            "owner_user_id",
            // Not the id of an object.
            "floor_id",
            "widget_id",
            "with_external_ids",
        ];
        fn walk(c: &Contract, name: &str, s: &Value, seen: &mut BTreeSet<String>) {
            if !s.is_object() {
                return;
            }
            if let Some(r) = s["$ref"].as_str() {
                if r.ends_with("/SecretFieldInput") || !seen.insert(r.to_string()) {
                    return;
                }
                let s = c.spec.pointer(r.trim_start_matches('#')).unwrap();
                return walk(c, name, s, seen);
            }
            for (f, v) in s["properties"].as_object().into_iter().flatten() {
                if f.ends_with("_id") || f.ends_with("_ids") || v["format"] == "uuid" {
                    let known = REFS
                        .iter()
                        .any(|(r, _)| r == f || r.ends_with(&format!(".{f}")));
                    assert!(
                        known || LOCAL.contains(&f.as_str()),
                        "{name}: {f} holds an id: add it to `REFS`, or to `LOCAL` with a reason"
                    );
                }
                walk(c, name, v, seen);
            }
            for key in ["items", "additionalProperties"] {
                walk(c, name, &s[key], seen);
            }
            for key in ["allOf", "oneOf"] {
                let all = s[key].as_array().into_iter().flatten();
                all.for_each(|s| walk(c, name, s, seen));
            }
        }
        let c = contract();
        for k in KINDS {
            let shape = Shape::new(&c, k.kind).unwrap();
            for (f, s) in shape.create.fields.iter().chain(&shape.update.fields) {
                let one = json!({ "properties": { f.as_str(): s } });
                walk(&c, k.kind, &one, &mut BTreeSet::new());
            }
        }
    }

    #[test]
    fn a_default_the_server_fills_is_no_change_and_a_typed_secret_is_hidden() {
        let mut fake = Fake {
            rules: vec![],
            writes: vec![],
        };
        let c = contract();
        let shape = Shape::new(&c, "Flow").unwrap();
        let spec = |config: Value| {
            json!({"graph": {"nodes": [{"id": "n", "kind": "debug", "config": config}]}})
                .as_object()
                .unwrap()
                .clone()
        };
        let mut form = |v| on(&mut fake, |o| o.comparable(&shape, spec(v))).unwrap();
        let (live, file) = (form(json!({"active": true})), form(json!({})));
        assert!(plan(&shape, &live, &file).is_empty());
        let off = form(json!({"active": false}));
        assert_eq!(
            plan(&shape, &live, &off),
            ["spec.graph.nodes[0].config.active: true -> false"]
        );

        for (old, new) in [
            (
                json!([{"auth": {"secret": "a"}}]),
                json!([{"auth": {"value": "hunter2"}}]),
            ),
            (json!([]), json!([{"auth": {"value": "hunter2"}}])),
            (json!({}), json!({"auth": {"value": "hunter2"}})),
        ] {
            let mut out = Vec::new();
            changes("spec", &old, &new, &mut out);
            assert_eq!(out.len(), 1);
            assert!(!out[0].contains("hunter2"), "{out:?}");
        }
        // A secret typed as a plain text, in a graph its type refuses and in a channel.
        let bad = spec(json!({"active": "hunter2"}));
        let file = form(json!({"active": "hunter2"}));
        let lines = printed_plan(&shape, &live, &file, &bad).join(" ");
        assert!(lines.contains("config.active: changes") && !lines.contains("hunter2"));
        let channel = Shape::new(&c, "NotifyChannel").unwrap();
        let file = json!({"config": {"password": "hunter2"}});
        let file = file.as_object().unwrap();
        assert_eq!(
            printed_plan(&channel, &Spec::new(), file, file),
            ["spec.config: changes, value not shown"]
        );
        let mut n = json!([60.0, 1.5, 3]);
        whole_numbers(&mut n);
        assert_eq!(n, json!([60, 1.5, 3]));
    }

    /// A small instance: one connector-less org with a channel, a vault entry and rules.
    struct Fake {
        rules: Vec<Value>,
        writes: Vec<(Method, String, Value)>,
    }

    impl Fake {
        fn call(&mut self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
            if method != Method::GET {
                let body = body.cloned().unwrap_or_default();
                if method == Method::POST {
                    let mut row = body.clone();
                    row["id"] = "r-new".into();
                    row["version"] = 1.into();
                    self.rules.push(row);
                }
                self.writes.push((method, path.to_string(), body));
                return Ok(Value::Null);
            }
            if let Some(id) = path.strip_prefix("/api/v1/rules/") {
                return Ok(self.rules.iter().find(|r| r["id"] == id).unwrap().clone());
            }
            let rows = match path.split('?').next().unwrap() {
                "/api/v1/rules" => self.rules.clone(),
                "/api/v1/notify/channels" => vec![json!({"id": "c-1", "name": "Ops mail"})],
                "/api/v1/secrets" => vec![json!({"id": "s-1", "name": "gitlab"})],
                other => bail!("unexpected read {other}"),
            };
            Ok(json!({"count": rows.len(), "results": rows}))
        }
    }

    fn on<T>(fake: &mut Fake, f: impl FnOnce(&mut Org) -> Result<T>) -> Result<T> {
        let mut call = |m: Method, p: &str, b: Option<&Value>| fake.call(m, p, b);
        f(&mut Org::new(contract(), &mut call))
    }

    fn rule(fields: Value) -> Doc {
        let spec = serde_saphyr::to_string(&fields).unwrap();
        let spec = spec.replace('\n', "\n  ");
        let text = format!(
            "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: {{ name: Hot }}\nspec:\n  {spec}\n"
        );
        parse(&text).unwrap().remove(0)
    }

    fn apply(fake: &mut Fake, doc: &Doc) -> Result<()> {
        on(fake, |org| {
            let shape = Shape::new(&org.contract, &doc.kind)?;
            shape.check(&doc.spec)?;
            let spec = org.resolve(doc.spec.clone())?;
            apply_one(org, &shape, doc, spec, &mut |_| {})
        })
    }

    /// Arbitrary JSON of an object may hold references by the hundred thousand.
    #[test]
    fn many_references_cost_one_lookup_each() {
        let channel = |i: usize| json!({"id": format!("c-{i}"), "name": format!("Mail {i}")});
        let rows: Vec<Value> = (0..2_000).map(channel).collect();
        let mut call =
            |_: Method, _: &str, _: Option<&Value>| Ok(json!({"count": 2_000, "results": rows}));
        let spec = json!({ "channel_ids": vec!["c-1999"; 100_000] });
        let start = std::time::Instant::now();
        let out = Org::new(contract(), &mut call)
            .export(spec.as_object().unwrap().clone())
            .unwrap();
        assert_eq!(out["channel_ids"][99_999], "Mail 1999");
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());

        // The same for an object that the files create, with many documents around it.
        let doc = |name: String, spec: Value| Doc {
            api_version: API_VERSION.into(),
            kind: "NotifyChannel".into(),
            metadata: Metadata { name, org: None },
            spec: spec.as_object().unwrap().clone(),
        };
        let docs: Vec<Doc> = (0..200)
            .map(|i| doc(format!("new {i}"), json!({})))
            .collect();
        let many = json!({ "channel_ids": vec!["new 7"; 100_000] });
        let start = std::time::Instant::now();
        let mut org = Org::new(contract(), &mut call);
        org.expect(docs.iter());
        let sent = org.resolve(many.as_object().unwrap().clone()).unwrap();
        let first = sent["channel_ids"][0].clone();
        assert_eq!(org.pending.len(), 1);
        assert_eq!(org.export(sent).unwrap()["channel_ids"][99_999], "new 7");
        // A made-up id written in a file names nothing.
        let typed = json!({ "channel_ids": [first] });
        assert!(org.resolve(typed.as_object().unwrap().clone()).is_err());
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    /// `{value: …}` is a typed secret, except as the settings of a flow node.
    #[test]
    fn the_value_of_a_flow_node_is_shown() {
        let node = |v: i64| json!([{ "config": { "value": v }, "auth": { "value": "hunter2" } }]);
        for old in [json!([]), node(1)] {
            let mut out = Vec::new();
            changes("spec", &old, &node(80), &mut out);
            let out = out.join(" ");
            assert!(out.contains("80") && !out.contains("hunter2"), "{out}");
        }
    }

    #[test]
    fn apply_creates_then_changes_nothing_then_updates_on_the_version_read() {
        let mut fake = Fake {
            rules: vec![],
            writes: vec![],
        };
        let doc = rule(json!({"channel_id": "Ops mail", "enabled": true}));
        apply(&mut fake, &doc).unwrap();
        let (method, path, body) = &fake.writes[0];
        assert_eq!((method, path.as_str()), (&Method::POST, "/api/v1/rules"));
        assert_eq!(
            *body,
            json!({"name": "Hot", "channel_id": "c-1", "enabled": true})
        );

        apply(&mut fake, &doc).unwrap();
        assert_eq!(fake.writes.len(), 1, "the same file again writes nothing");

        fake.rules[0]["version"] = 7.into();
        apply(&mut fake, &rule(json!({"enabled": false}))).unwrap();
        let (method, path, body) = &fake.writes[1];
        assert_eq!(
            (method, path.as_str()),
            (&Method::PUT, "/api/v1/rules/r-new")
        );
        assert_eq!(body["expected_version"], 7);
        assert_eq!(body["enabled"], false);
        assert_eq!(body["channel_id"], "c-1", "a field not in the file is kept");
    }

    #[test]
    fn a_path_in_the_message_is_no_reference() {
        let mut seen = Vec::new();
        let mut v = json!({ "params": { "skill_id": "$msg.ask.id" }, "skill_id": "tone" });
        each_ref(&mut v, &mut |_, r| {
            seen.push(r.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [json!("tone")]);
    }

    #[test]
    fn unknown_names_and_fields_write_nothing() {
        let mut fake = Fake {
            rules: vec![],
            writes: vec![],
        };
        for bad in [
            json!({"channel_id": "Nobody"}),
            json!({"colour": "red"}),
            json!({"expected_version": 3}),
        ] {
            assert!(apply(&mut fake, &rule(bad)).is_err());
        }
        assert!(fake.writes.is_empty());
    }

    #[test]
    fn a_secret_is_a_vault_name_both_ways() {
        let mut fake = Fake {
            rules: vec![],
            writes: vec![],
        };
        let c = contract();
        let shape = Shape::new(&c, "Connector").unwrap();
        let spec = |v: Value| v.as_object().unwrap().clone();
        let typed = shape.check(&spec(json!({"password": {"value": "hunter2"}})));
        assert!(!typed.unwrap_err().to_string().contains("hunter2"));
        let named = spec(json!({"password": {"secret": "gitlab"}}));
        shape.check(&named).unwrap();
        let api = on(&mut fake, |o| o.resolve(named.clone())).unwrap();
        assert_eq!(api["password"], json!({"secret_id": "s-1"}));
        // Another host alone: the password in place is not sent along.
        let live =
            json!({"name": "erp", "version": 3, "host": "a", "password": {"secret_id": "s-1"}});
        let sent = shape
            .update_body(&live, &spec(json!({"host": "b"})))
            .unwrap();
        assert!(sent["host"] == "b" && !sent.contains_key("password"));
        assert!(shape
            .update_body(&live, &api)
            .unwrap()
            .contains_key("password"));
        let read = spec(json!({"password": {"secret_id": "s-1", "name": "gitlab"}}));
        assert_eq!(on(&mut fake, |o| o.export(read)).unwrap(), named);
    }

    #[test]
    fn a_secret_value_is_sent_and_never_shown() {
        let c = contract();
        let shape = Shape::new(&c, "Secret").unwrap();
        let spec = |v: Value| v.as_object().unwrap().clone();
        let file = spec(json!({"value": "hunter2", "description": "GitLab"}));
        shape.check(&file).unwrap();
        let number = shape.check(&spec(json!({"value": 84629173}))).unwrap_err();
        assert!(!number.to_string().contains("84629173"));
        let live = json!({"id": "s-1", "name": "gitlab", "description": "GitLab"});
        let shown = plan(&shape, &shape.live_spec(&live), &file);
        assert_eq!(shown.len(), 1);
        assert!(!shown[0].contains("hunter2"));
        let body = shape.update_body(&live, &file).unwrap();
        assert_eq!(body["value"], "hunter2");
        // The route clears an absent description: the one in place goes back with it.
        let only = spec(json!({"value": "hunter3"}));
        assert_eq!(
            shape.update_body(&live, &only).unwrap()["description"],
            "GitLab"
        );
        let prompt = Shape::new(&c, "Instruction").unwrap();
        let live = json!({"name": "p", "version": 2, "body": "Be short.", "description": "a"});
        let file = spec(json!({"body": "Be short.", "description": "b"}));
        let sent = prompt.update_body(&live, &file).unwrap();
        assert!(sent.get("body").is_none() && sent["description"] == "b");
        assert!(!shape.live_spec(&live).contains_key("value"));
        // A file sops has not decrypted keeps its `sops` block: refused whole.
        let sealed = "apiVersion: pnex.io/v1\nkind: Secret\nmetadata: {name: g}\n\
                      spec: {value: 'ENC[AES256_GCM,data:x]'}\nsops: {version: 3.9.0}\n";
        assert!(parse(sealed).is_err());
        let broken = "apiVersion: pnex.io/v1\nkind: Secret\nmetadata: {name: g}\n\
                      spec:\n  value: hunter2\n bad: [\n";
        let shown = format!("{:#} {0:?}", parse(broken).unwrap_err());
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// A chart travels as its text: comments kept, nothing written twice.
    #[test]
    fn a_text_document_is_sent_as_written() {
        let c = contract();
        let chart = "# Sales by month\napiVersion: pnex.io/v1\nkind: Chart\n\
                     metadata: {name: sales}\nspec: {mark: bar} # tall\n";
        let rule = "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: {name: Hot}\nspec: {}\n";
        let docs = documents(&c, &format!("# two\n---\n{chart}--- # next\n{rule}")).unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].spec["document"], chart);
        assert!(docs[1].spec.is_empty());

        let shape = Shape::new(&c, "Chart").unwrap();
        shape.check(&docs[0].spec).unwrap();
        let body = shape.body(&shape.create, None, "sales", &docs[0].spec);
        assert_eq!(Value::Object(body), json!({ "document": chart }));
        let live = json!({"id": "c-1", "key": "sales", "name": "Sales",
                          "document": chart.trim_end(), "current_version_number": 4});
        assert!(plan(&shape, &shape.live_spec(&live), &docs[0].spec).is_empty());

        let file = docs[0].spec["document"]
            .as_str()
            .unwrap()
            .replace("bar", "line");
        let file = Spec::from_iter([("document".to_string(), file.clone().into())]);
        let shown = plan(&shape, &shape.live_spec(&live), &file);
        assert_eq!(shown.len(), 3, "{shown:?}");
        assert!(shown[0].ends_with("line 5:") && shown[2].contains("mark: line"));
        let body = shape.update_body(&live, &file).unwrap();
        assert_eq!(body["expected_version_number"], 4);
        assert_eq!(body["document"], file["document"]);
    }

    /// The organisation goes in and out of a text without touching the rest of it.
    #[test]
    fn a_text_document_says_its_organisation_in_the_file_only() {
        let c = contract();
        let head = "# metadata: {org: no}\napiVersion: pnex.io/v1\nkind: Chart\n";
        let tail = "spec: {org: kept, note: 'metadata: {org: no}'} # tall\n";
        for metadata in [
            "metadata: {name: sales}\n",
            "metadata: { name: sales } # org\n",
            "metadata:\n  # its key\n  name: sales # org: no\n",
        ] {
            let text = format!("{head}{metadata}{tail}");
            for org in ["Atelier", "A, {b}: \"c\" # é, org"] {
                let given = with_org(&text, Some(org)).unwrap();
                let doc = documents(&c, &given).unwrap().remove(0);
                assert_eq!(doc.metadata.org.as_deref(), Some(org));
                assert_eq!(doc.spec["document"], text, "{given}");
            }
        }
        let json = r#"{"apiVersion": "pnex.io/v1", "kind": "Chart", "metadata": {"name": "a"}, "spec": {}}"#;
        let given = with_org(json, Some("Atelier")).unwrap();
        assert_eq!(with_org(&given, None).unwrap(), json);
        for written in [
            "{name: sales, org: Atelier}",
            "\n  name: sales\n  org: Atelier",
        ] {
            let text = format!("{head}metadata: {written}\n{tail}");
            let doc = documents(&c, &text).unwrap().remove(0);
            let kept = doc.spec["document"].as_str().unwrap();
            assert!(parse(kept).unwrap()[0].metadata.org.is_none(), "{kept}");
        }
        // A form that is not followed is refused, never sent with its organisation.
        let odd = format!("{head}metadata:\n  name: sales\n  ? org\n  : Atelier\n{tail}");
        assert!(documents(&c, &odd).is_err());
    }

    #[test]
    fn a_manifest_reads_back_as_written() {
        let spec = json!({
            "code": "def f(x):\n    return x\n",
            "text": "yes", "number": 1.5, "count": 3, "empty": {}, "list": [], "date": "2026-12-18",
        });
        let spec = spec.as_object().unwrap().clone();
        let text = to_yaml("Function", "f", Some("Night & day: 2"), &spec).unwrap();
        let two = format!("---\n{text}---\n{text}");
        let docs = parse(&two).unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[1].spec, spec);
        assert_eq!(docs[1].metadata.org.as_deref(), Some("Night & day: 2"));
        assert!(parse(&text.replace("pnex.io/v1", "v9")).is_err());
        assert!(parse(&format!("{text}status: {{}}\n")).is_err());
    }

    #[test]
    fn a_line_cannot_fake_another_one() {
        assert_eq!(visible("a: \"é\"\tb"), "a: \"é\"\tb");
        assert_eq!(visible("a\nb\u{202e}c"), "a\\u{a}b\\u{202e}c");
    }
}
