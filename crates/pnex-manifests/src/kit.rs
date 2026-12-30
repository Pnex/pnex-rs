//! Kits (hub.md, business-automation.md §3.7): a folder of manifests with a `kit.yaml`.
//! A kit names no object of its author's organisation: what it uses from the
//! organisation that installs it is a slot, a value it lets that organisation set is a
//! param, a secret it reads is a need.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{documents, each_ref, manifest_of, secret_name, to_yaml, Contract, Doc, Org, Shape};

pub use semver;

/// The file that makes a folder a kit.
pub const FILE: &str = "kit.yaml";
/// The folder of its manifests.
pub const OBJECTS: &str = "objects";
/// The folder of the objects `pnex kit test` creates first, for its slots.
pub const FIXTURES: &str = "fixtures";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kit {
    #[serde(rename = "apiVersion")]
    pub api_version: String,
    pub kind: String,
    pub metadata: KitMeta,
    pub spec: KitSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitMeta {
    /// Unique in a tap.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitSpec {
    pub version: semver::Version,
    /// Versions of PNeX it installs on.
    pub pnex: semver::VersionReq,
    #[serde(default)]
    pub maturity: Maturity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Ontology packs the organisation must have installed, with their versions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub packs: BTreeMap<String, semver::VersionReq>,
    /// Connectors of the catalogue the kit expects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Slot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<Param>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<KitTest>,
}

/// What `pnex kit test` binds and sets in its throwaway organisation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitTest {
    /// A slot and the name of a fixture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub binds: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sets: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<FlowTry>,
}

/// A flow that `pnex kit test` tries once in a scenario: it writes nothing real and
/// deploys nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowTry {
    /// The name of a Flow of the kit.
    pub flow: String,
    /// The id of its ontology trigger node.
    pub trigger: String,
    /// The object that starts it, created in the throwaway organisation.
    pub object: TryObject,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TryObject {
    pub type_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Maturity {
    #[default]
    Draft,
    Deployed,
    Verified,
}

/// An object of the organisation that installs the kit, of one kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    pub name: String,
    /// Absent: the param is required, every install sets it (D1597).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A secret of the vault, by its name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Need {
    pub secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `${slot:name}` or `${param:name}`, as a whole value.
fn placeholder(s: &str) -> Option<(&str, &str)> {
    let inner = s.strip_prefix("${")?.strip_suffix('}')?;
    let (what, name) = inner.split_once(':')?;
    matches!(what, "slot" | "param").then_some((what, name))
}

fn walk(v: &Value, f: &mut dyn FnMut(&Value) -> Result<()>) -> Result<()> {
    f(v)?;
    match v {
        Value::Object(o) => o.values().try_for_each(|v| walk(v, f)),
        Value::Array(a) => a.iter().try_for_each(|v| walk(v, f)),
        _ => Ok(()),
    }
}

fn walk_mut(v: &mut Value, f: &mut dyn FnMut(&mut Value) -> Result<()>) -> Result<()> {
    f(v)?;
    match v {
        Value::Object(o) => o.values_mut().try_for_each(|v| walk_mut(v, f)),
        Value::Array(a) => a.iter_mut().try_for_each(|v| walk_mut(v, f)),
        _ => Ok(()),
    }
}

/// A text that only one organisation can hold: an id or an address.
fn local(s: &str) -> bool {
    s.split(|c: char| !(c.is_ascii_hexdigit() || c == '-' || c == '.'))
        .any(|w| uuid::Uuid::parse_str(w).is_ok() || w.parse::<std::net::Ipv4Addr>().is_ok())
}

pub fn read(text: &str) -> Result<Kit> {
    let kit: Kit = serde_saphyr::from_str(text).context(FILE)?;
    if kit.kind != "Kit" || kit.api_version != pnex_core::manifest::API_VERSION {
        bail!(
            "{FILE}: write `apiVersion: {}` and `kind: Kit`",
            pnex_core::manifest::API_VERSION
        );
    }
    check_name(&kit.metadata.name)?;
    // A pack key goes into a route path: no `/` nor `..` may reach another route.
    let key = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    if let Some(p) = kit
        .spec
        .packs
        .keys()
        .find(|p| p.is_empty() || !p.chars().all(key))
    {
        bail!("{FILE}: pack `{p}` is no pack key: write lowercase letters, digits and _");
    }
    Ok(kit)
}

fn check_name(n: &str) -> Result<()> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if n.is_empty() || n.starts_with('-') || !n.chars().all(plain) {
        bail!("{FILE}: metadata.name `{n}` is a folder of the hub: write lowercase letters, digits and -");
    }
    Ok(())
}

/// The versions of PNeX that share the minor version of `v`: a kit written on it
/// installs on them.
pub fn range_of(v: &semver::Version) -> semver::VersionReq {
    let next = match v.major {
        0 => format!("<0.{}.0", v.minor + 1),
        n => format!("<{}.0.0", n + 1),
    };
    semver::VersionReq::parse(&format!(">={}.{}.0, {next}", v.major, v.minor))
        .expect("a range of two versions parses")
}

/// The `kit.yaml` of a new kit: version 0.1.0, a draft, nothing in it yet.
pub fn new(name: &str, pnex: semver::VersionReq) -> Result<Kit> {
    check_name(name)?;
    Ok(Kit {
        api_version: pnex_core::manifest::API_VERSION.to_string(),
        kind: "Kit".to_string(),
        metadata: KitMeta {
            name: name.to_string(),
        },
        spec: KitSpec {
            version: semver::Version::new(0, 1, 0),
            pnex,
            maturity: Maturity::Draft,
            sector: None,
            process: None,
            license: None,
            packs: BTreeMap::new(),
            connectors: Vec::new(),
            slots: Vec::new(),
            params: Vec::new(),
            needs: Vec::new(),
            test: None,
        },
    })
}

/// The README a hub asks of each kit.
pub const README: &str = "README.md";

/// The README of a new kit; `local` lists the values an export left as they were.
pub fn readme(name: &str, local: &[String]) -> String {
    let mut out = format!(
        "# {name}\n\nWhat the kit does, and for whom.\n\n## Install\n\n\
         ```\npnex kit install kits/{name} --bind <slot>=<object of your organisation>\n```\n"
    );
    if !local.is_empty() {
        out.push_str(
            "\n## Before you share\n\nThese values may belong to the organisation the kit \
             comes from. Make each one a param, then remove this section.\n\n",
        );
        for l in local {
            out.push_str(&format!("- {l}\n"));
        }
    }
    out
}

/// The text values of `*_id` fields that are no slot nor param: a device, a pump, a
/// site of the organisation the kit comes from, most likely (D1598).
fn local_values(v: &Value, at: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (key, v) in o {
                let path = if at.is_empty() {
                    key.clone()
                } else {
                    format!("{at}.{key}")
                };
                match v.as_str() {
                    Some(t)
                        if key.ends_with("_id") && !t.is_empty() && placeholder(t).is_none() =>
                    {
                        out.push(format!("`{path}`: `{t}`"))
                    }
                    _ => local_values(v, &path, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| local_values(v, at, out)),
        _ => {}
    }
}

/// Copies a checked kit into `kits/<name>` of a clone of a hub. A kit already there must
/// have a lower version. Only the parts of a kit are copied, never other files of `dir`.
pub fn publish(kit: &Kit, dir: &Path, hub: &Path) -> Result<PathBuf> {
    if !hub.join("kits").is_dir() {
        bail!(
            "{} is not a clone of a hub: it has no kits/ folder",
            hub.display()
        );
    }
    if !dir.join(README).is_file() {
        bail!(
            "add a {README} to {}: what the kit does, for whom",
            dir.display()
        );
    }
    let to = hub.join("kits").join(&kit.metadata.name);
    if let Ok(text) = std::fs::read_to_string(to.join(FILE)) {
        let held = read(&text)?.spec.version;
        if kit.spec.version <= held {
            bail!(
                "the hub holds {} {held}: raise spec.version",
                kit.metadata.name
            );
        }
        std::fs::remove_dir_all(&to)?;
    }
    for (part, yaml) in [
        (FILE, false),
        (README, false),
        (OBJECTS, true),
        (FIXTURES, true),
        ("media", false),
    ] {
        copy(&dir.join(part), &to.join(part), yaml)?;
    }
    Ok(to)
}

/// The file of a kit's signature, beside its `kit.yaml` (hub.md §3.11).
pub const SIGNATURE: &str = "kit.sig";

/// Whether `path` (inside the kit's folder) is a part `publish` copies.
pub fn is_part(path: &str) -> bool {
    let yaml = path.ends_with(".yaml") || path.ends_with(".yml");
    path == FILE
        || path == README
        || path.starts_with("media/")
        || ((path.starts_with(&format!("{OBJECTS}/")) || path.starts_with(&format!("{FIXTURES}/")))
            && yaml)
}

/// What the CI of a tap signs (D1587): one line per part of the kit, sorted by path,
/// `<sha256 hex>  <path>`. Other files, `kit.sig` among them, are left out.
pub fn digest(files: &[(String, Vec<u8>)]) -> String {
    use sha2::Digest;
    let mut lines: Vec<(&str, String)> = files
        .iter()
        .filter(|(p, _)| is_part(p))
        .map(|(p, b)| (p.as_str(), hex::encode(sha2::Sha256::digest(b))))
        .collect();
    lines.sort();
    lines.iter().map(|(p, h)| format!("{h}  {p}\n")).collect()
}

/// The files of a kit's folder, by path inside it, for [`digest`].
pub fn files_of(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
        for e in std::fs::read_dir(at).with_context(|| at.display().to_string())? {
            let p = e?.path();
            if p.is_dir() {
                walk(root, &p, out)?;
            } else if p.is_file() {
                let rel = p.strip_prefix(root).expect("under root");
                let rel = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((rel, std::fs::read(&p)?));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    Ok(out)
}

/// `yaml`: only the manifests, the files `pnex kit check` has read.
fn copy(from: &Path, to: &Path, yaml: bool) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()), yaml)?;
        }
    } else if from.is_file()
        && (!yaml || from.extension().is_some_and(|e| e == "yaml" || e == "yml"))
    {
        std::fs::create_dir_all(to.parent().expect("a file has a folder"))?;
        std::fs::copy(from, to).with_context(|| from.display().to_string())?;
    }
    Ok(())
}

/// Checks that the kit holds what any organisation can install: every slot, param and need
/// declared once and used, no organisation, no secret value, no id nor address.
pub fn check(contract: &Contract, kit: &Kit, docs: &[(String, Doc)]) -> Result<()> {
    let s = &kit.spec;
    let mut names = BTreeSet::new();
    for n in s
        .slots
        .iter()
        .map(|x| &x.name)
        .chain(s.params.iter().map(|x| &x.name))
    {
        if n.is_empty() || !names.insert(n.as_str()) {
            bail!("{FILE}: slot or param `{n}` is empty or there twice");
        }
    }
    for slot in &s.slots {
        Shape::new(contract, &slot.kind).with_context(|| format!("slot {}", slot.name))?;
    }
    let mut used = BTreeSet::new();
    let mut secrets = BTreeSet::new();
    for (file, doc) in docs {
        let at = || format!("{file}: {} {}", doc.kind, doc.metadata.name);
        if doc.metadata.org.is_some() {
            bail!("{}: a kit names no organisation, remove `org`", at());
        }
        if doc.kind == "Secret" {
            bail!(
                "{}: a kit holds no secret value, declare it in `needs`",
                at()
            );
        }
        walk(&Value::Object(doc.spec.clone()), &mut |v| {
            if let Some(n) = secret_name(v) {
                secrets.insert(n.to_string());
            }
            let Value::String(t) = v else { return Ok(()) };
            match placeholder(t) {
                Some((what, n)) => {
                    let declared = match what {
                        "slot" => s.slots.iter().any(|x| x.name == n),
                        _ => s.params.iter().any(|x| x.name == n),
                    };
                    if !declared {
                        bail!("`{t}` is not declared in {FILE}");
                    }
                    used.insert(n.to_string());
                }
                None if t.contains("${slot:") || t.contains("${param:") => {
                    bail!("`${{slot:…}}` and `${{param:…}}` must be the whole value")
                }
                None if local(t) => bail!("`{t}` holds an id or an address of one organisation"),
                None => {}
            }
            Ok(())
        })
        .with_context(at)?;
    }
    if let Some(n) = names.iter().find(|n| !used.contains(**n)) {
        bail!("{FILE}: `{n}` is used by no object");
    }
    let needed: BTreeSet<String> = s.needs.iter().map(|n| n.secret.clone()).collect();
    if let Some(n) = secrets.symmetric_difference(&needed).next() {
        bail!("{FILE}: secret `{n}` must be both in `needs` and used by an object");
    }
    if let Some(t) = &s.test {
        if let Some(n) = t
            .binds
            .keys()
            .find(|n| !s.slots.iter().any(|x| &x.name == *n))
        {
            bail!("{FILE}: test binds `{n}`, which is no slot");
        }
        if let Some(n) = t
            .sets
            .keys()
            .find(|n| !s.params.iter().any(|x| &x.name == *n))
        {
            bail!("{FILE}: test sets `{n}`, which is no param");
        }
        if let Some(p) = s
            .params
            .iter()
            .find(|p| p.default.is_none() && !t.sets.contains_key(&p.name))
        {
            bail!("{FILE}: param `{}` is required, test must set it", p.name);
        }
        for f in &t.flows {
            let named = |(_, d): &&(String, Doc)| d.kind == "Flow" && d.metadata.name == f.flow;
            if !docs.iter().any(|d| named(&d)) {
                bail!(
                    "{FILE}: test tries `{}`, which is no Flow of the kit",
                    f.flow
                );
            }
        }
    }
    Ok(())
}

/// Fixtures are plain objects of the throwaway organisation of `pnex kit test`: no
/// organisation, no secret value, no id nor address, no slot nor param.
pub fn check_fixtures(docs: &[(String, Doc)]) -> Result<()> {
    for (file, doc) in docs {
        let at = || format!("{file}: {} {}", doc.kind, doc.metadata.name);
        if doc.metadata.org.is_some() {
            bail!("{}: a fixture names no organisation, remove `org`", at());
        }
        if doc.kind == "Secret" {
            bail!("{}: a kit holds no secret value", at());
        }
        walk(&Value::Object(doc.spec.clone()), &mut |v| match v {
            Value::String(t) if t.contains("${slot:") || t.contains("${param:") => {
                bail!("`{t}`: a fixture takes no slot nor param, write the value")
            }
            Value::String(t) if local(t) => {
                bail!("`{t}` holds an id or an address of one organisation")
            }
            _ => Ok(()),
        })
        .with_context(at)?;
    }
    Ok(())
}

/// The manifests of the kit for one organisation: each slot names one of its objects,
/// each param takes its set value or its default.
pub fn render(
    kit: &Kit,
    docs: &[(String, Doc)],
    binds: &BTreeMap<String, String>,
    sets: &BTreeMap<String, Value>,
) -> Result<Vec<(String, String)>> {
    let s = &kit.spec;
    for n in binds.keys() {
        if !s.slots.iter().any(|x| &x.name == n) {
            bail!("the kit has no slot `{n}`");
        }
    }
    for n in sets.keys() {
        if !s.params.iter().any(|x| &x.name == n) {
            bail!("the kit has no param `{n}`");
        }
    }
    let missing: Vec<&str> = s
        .slots
        .iter()
        .filter(|x| !binds.contains_key(&x.name))
        .map(|x| x.name.as_str())
        .collect();
    if !missing.is_empty() {
        bail!("bind every slot: {}", missing.join(", "));
    }
    let unset: Vec<&str> = s
        .params
        .iter()
        .filter(|x| x.default.is_none() && !sets.contains_key(&x.name))
        .map(|x| x.name.as_str())
        .collect();
    if !unset.is_empty() {
        bail!("set every required param: {}", unset.join(", "));
    }
    let mut out = Vec::new();
    for (file, doc) in docs {
        let mut spec = Value::Object(doc.spec.clone());
        walk_mut(&mut spec, &mut |v| {
            let Some((what, n)) = v.as_str().and_then(placeholder) else {
                return Ok(());
            };
            *v = match what {
                "slot" => Value::String(binds[n].clone()),
                _ => match sets.get(n) {
                    Some(v) => v.clone(),
                    None => s
                        .params
                        .iter()
                        .find(|x| x.name == n)
                        .and_then(|x| x.default.clone())
                        .expect("checked above"),
                },
            };
            Ok(())
        })?;
        let Value::Object(spec) = spec else {
            unreachable!()
        };
        let text = match spec.get("document").and_then(Value::as_str) {
            // A chart or a notebook goes as written: `check` refuses a placeholder in it.
            Some(t) if spec.len() == 1 => t.to_string(),
            _ => to_yaml(&doc.kind, &doc.metadata.name, None, &spec)?,
        };
        out.push((file.clone(), text));
    }
    Ok(out)
}

/// Lower case letters, digits and `_`: a name of a slot or of a file.
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9') => out.push(c),
            _ if !out.ends_with('_') => out.push('_'),
            _ => {}
        }
    }
    out.trim_matches('_').to_string()
}

/// A kit of these objects of the organisation: what they name outside the kit becomes a
/// slot, each secret a need. Gives the kit and its files, by path in the folder.
pub fn export(
    org: &mut Org,
    name: &str,
    pnex: semver::VersionReq,
    wanted: &[(String, String)],
) -> Result<(Kit, Vec<(String, String)>, Vec<String>)> {
    let contract = org.contract.clone();
    let mut docs = Vec::new();
    for (kind, n) in wanted {
        let shape = Shape::new(&contract, kind)?;
        let live = org
            .find(&shape, n)?
            .with_context(|| format!("no {} named `{n}`", shape.k.kind))?;
        let text = manifest_of(org, &shape, &live)?;
        docs.extend(
            documents(&contract, &text)?
                .into_iter()
                .map(|d| (shape.is_text(), d)),
        );
    }
    let inside: BTreeSet<(String, String)> = docs
        .iter()
        .map(|(_, d)| (d.kind.clone(), d.metadata.name.clone()))
        .collect();
    let mut slots: Vec<Slot> = Vec::new();
    // Each object outside the kit, by kind and name, and its slot.
    let mut slot_of: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut local = Vec::new();
    let mut needs: BTreeSet<String> = BTreeSet::new();
    let mut files = Vec::new();
    for (text, mut doc) in docs {
        let file = format!(
            "{OBJECTS}/{}.{}.yaml",
            slug(&doc.kind),
            slug(&doc.metadata.name)
        );
        doc.metadata.org = None;
        let mut spec = Value::Object(std::mem::take(&mut doc.spec));
        walk(&spec, &mut |v| {
            if let Some(n) = secret_name(v) {
                needs.insert(n.to_string());
            }
            Ok(())
        })?;
        if text {
            let Value::Object(spec) = spec else {
                unreachable!()
            };
            files.push((
                file,
                spec["document"].as_str().unwrap_or_default().to_string(),
            ));
            continue;
        }
        each_ref(&mut spec, &mut |kind, v| {
            let Some(n) = v.as_str().map(str::to_string) else {
                return Ok(());
            };
            if inside.contains(&(kind.to_string(), n.clone())) {
                return Ok(());
            }
            // Named by its kind, never by the object of the source organisation (D1598).
            let slot = slot_of
                .entry((kind.to_string(), n))
                .or_insert_with(|| {
                    let base = slug(kind);
                    let taken = slots.iter().filter(|s| s.kind == kind).count();
                    let name = match taken {
                        0 => base,
                        t => format!("{base}_{}", t + 1),
                    };
                    slots.push(Slot {
                        name: name.clone(),
                        kind: kind.into(),
                        description: None,
                    });
                    name
                })
                .clone();
            *v = Value::String(format!("${{slot:{slot}}}"));
            Ok(())
        })?;
        let mut found = Vec::new();
        local_values(&spec, "", &mut found);
        local.extend(found.into_iter().map(|l| format!("{file}: {l}")));
        let Value::Object(spec) = spec else {
            unreachable!()
        };
        files.push((file, to_yaml(&doc.kind, &doc.metadata.name, None, &spec)?));
    }
    let mut kit = new(name, pnex)?;
    kit.spec.slots = slots;
    kit.spec.needs = needs
        .into_iter()
        .map(|secret| Need {
            secret,
            description: None,
        })
        .collect();
    Ok((kit, files, local))
}

/// The version of a server as `GET /api/v1/meta/version` gives it (`0.4.0-beta.2 (abc)`),
/// without its pre-release, so that a range of releases admits its betas.
pub fn server_version(text: &str) -> Result<semver::Version> {
    let first = text.split_whitespace().next().unwrap_or_default();
    let mut v =
        semver::Version::parse(first).with_context(|| format!("server version `{text}`"))?;
    v.pre = semver::Prerelease::EMPTY;
    v.build = semver::BuildMetadata::EMPTY;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_counts_the_parts_of_a_kit_only() {
        let f = |p: &str, b: &str| (p.to_string(), b.as_bytes().to_vec());
        let files = vec![
            f("objects/rule.yaml", "b"),
            f("kit.yaml", "a"),
            f(SIGNATURE, "sig"),
            f(".env", "secret"),
            f("objects/notes.txt", "n"),
            f("media/cover.png", "png"),
        ];
        let d = digest(&files);
        let paths: Vec<&str> = d.lines().map(|l| l.split_once("  ").unwrap().1).collect();
        assert_eq!(paths, ["kit.yaml", "media/cover.png", "objects/rule.yaml"]);
        // sha256("a")
        assert!(d.starts_with(
            "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb  kit.yaml\n"
        ));
        assert_eq!(
            digest(&files[..2]),
            digest(&[files[1].clone(), files[0].clone()])
        );
    }

    fn contract() -> Contract {
        let spec = include_str!("../../../docs/contracts/openapi.json");
        Contract::new(serde_json::from_str(spec).unwrap())
    }

    const KIT: &str = "apiVersion: pnex.io/v1
kind: Kit
metadata: { name: cold-room }
spec:
  version: 1.0.0
  pnex: \">=0.4.0, <0.5.0\"
  slots: [{ name: ops, kind: NotifyChannel }]
  params: [{ name: on, default: true }]
";

    fn rule(channel: &str, extra: &str) -> String {
        format!(
            "apiVersion: pnex.io/v1
kind: Rule
metadata: {{ name: Cold room too warm{extra} }}
spec:
  enabled: \"${{param:on}}\"
  channel_id: \"{channel}\"
"
        )
    }

    fn docs(text: &str) -> Vec<(String, Doc)> {
        let c = contract();
        documents(&c, text)
            .unwrap()
            .into_iter()
            .map(|d| ("rule.yaml".into(), d))
            .collect()
    }

    #[test]
    fn publish_copies_a_newer_kit_into_the_hub() {
        let root = std::env::temp_dir().join(format!("pnex-kit-publish-{}", std::process::id()));
        let (dir, hub) = (root.join("cold-room"), root.join("hub"));
        std::fs::create_dir_all(dir.join(OBJECTS)).unwrap();
        std::fs::create_dir_all(hub.join("kits")).unwrap();
        std::fs::write(dir.join(FILE), KIT).unwrap();
        std::fs::write(dir.join(OBJECTS).join("rule.yaml"), rule("${slot:ops}", "")).unwrap();
        std::fs::write(dir.join(".env"), "TOKEN=x").unwrap();
        std::fs::write(dir.join(OBJECTS).join("notes.txt"), "unchecked").unwrap();
        let kit = read(KIT).unwrap();
        let e = publish(&kit, &dir, &hub).unwrap_err();
        assert!(e.to_string().contains("add a README.md"), "{e}");
        std::fs::write(dir.join(README), "Cold room").unwrap();
        let to = publish(&kit, &dir, &hub).unwrap();
        assert!(to.join(OBJECTS).join("rule.yaml").is_file());
        assert!(!to.join(".env").exists(), "only the parts of a kit");
        assert!(
            !to.join(OBJECTS).join("notes.txt").exists(),
            "only the manifests"
        );
        let e = publish(&kit, &dir, &hub).unwrap_err();
        assert!(e.to_string().contains("raise spec.version"), "{e}");
        let next = read(&KIT.replace("version: 1.0.0", "version: 1.1.0")).unwrap();
        publish(&next, &dir, &hub).unwrap();
        assert!(read("apiVersion: pnex.io/v1\nkind: Kit\nmetadata: { name: ../x }\nspec: { version: 1.0.0, pnex: '*' }\n")
            .unwrap_err()
            .to_string()
            .contains("folder of the hub"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_kit_names_nothing_of_one_organisation() {
        let c = contract();
        let kit = read(KIT).unwrap();
        check(&c, &kit, &docs(&rule("${slot:ops}", ""))).unwrap();
        let refused = |text: &str, why: &str| {
            let e = check(&c, &kit, &docs(text)).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{why}: {e:#}");
        };
        refused(&rule("${slot:other}", ""), "not declared");
        refused(&rule("Ops ${slot:ops}", ""), "whole value");
        refused(
            &rule("6f1c2a3e-1b2c-4d5e-8f90-1234567890ab", ""),
            "an id or an address",
        );
        refused(&rule("10.0.0.12", ""), "an id or an address");
        let with_org = rule("${slot:ops}", "")
            .replace("Cold room too warm }", "Cold room too warm, org: Acme }");
        refused(&with_org, "names no organisation");
        let unused = KIT.replace(
            "default: true }]",
            "default: true }, { name: spare, default: 1 }]",
        );
        let e = check(&c, &read(&unused).unwrap(), &docs(&rule("${slot:ops}", ""))).unwrap_err();
        assert!(
            e.to_string().contains("`spare` is used by no object"),
            "{e}"
        );
    }

    #[test]
    fn install_binds_each_slot_and_sets_each_param() {
        let kit = read(KIT).unwrap();
        let d = docs(&rule("${slot:ops}", ""));
        let (none, unset) = (BTreeMap::new(), BTreeMap::new());
        assert!(render(&kit, &d, &none, &unset)
            .unwrap_err()
            .to_string()
            .contains("bind every slot: ops"));
        let binds = BTreeMap::from([("ops".to_string(), "Ops mail".to_string())]);
        let out = render(&kit, &d, &binds, &unset).unwrap();
        let back = documents(&contract(), &out[0].1).unwrap().remove(0);
        assert_eq!(back.spec["channel_id"], "Ops mail");
        assert_eq!(back.spec["enabled"], true);
        let sets = BTreeMap::from([("on".to_string(), Value::from(false))]);
        let out = render(&kit, &d, &binds, &sets).unwrap();
        assert!(out[0].1.contains("enabled: false"), "{}", out[0].1);
        let wrong = BTreeMap::from([("nope".to_string(), Value::from(1))]);
        assert!(render(&kit, &d, &binds, &wrong).is_err());
    }

    #[test]
    fn a_new_kit_installs_on_its_minor_version_and_its_test_names_slots() {
        let req = range_of(&semver::Version::parse("0.4.2").unwrap());
        assert_eq!(req.to_string(), ">=0.4.0, <0.5.0");
        assert_eq!(
            range_of(&semver::Version::new(2, 3, 0)).to_string(),
            ">=2.3.0, <3.0.0"
        );
        let k = new("cold-room", req).unwrap();
        assert_eq!(read(&serde_saphyr::to_string(&k).unwrap()).unwrap(), k);
        assert!(new("Cold room", range_of(&semver::Version::new(0, 4, 0))).is_err());
        let pack = |key: &str| read(&format!("{KIT}  packs: {{ \"{key}\": \"*\" }}\n"));
        pack("maintenance").unwrap();
        let e = pack("../../orgs/1/leave").unwrap_err();
        assert!(e.to_string().contains("no pack key"), "{e}");

        let c = contract();
        let d = docs(&rule("${slot:ops}", ""));
        let tested = |test: &str| read(&format!("{KIT}  test: {test}\n")).unwrap();
        check(
            &c,
            &tested("{ binds: { ops: Night desk }, sets: { on: false } }"),
            &d,
        )
        .unwrap();
        let e = check(&c, &tested("{ binds: { opz: Night desk } }"), &d).unwrap_err();
        assert!(e.to_string().contains("`opz`, which is no slot"), "{e}");
        let e = check(&c, &tested("{ sets: { off: 1 } }"), &d).unwrap_err();
        assert!(e.to_string().contains("`off`, which is no param"), "{e}");
        let tries = "{ flows: [{ flow: Pump silent, trigger: t1, object: { type_key: pump } }] }";
        let e = check(&c, &tested(tries), &d).unwrap_err();
        assert!(e.to_string().contains("no Flow of the kit"), "{e}");
    }

    #[test]
    fn a_param_without_default_is_required() {
        let c = contract();
        let kit = read(&KIT.replace("{ name: on, default: true }", "{ name: on }")).unwrap();
        let d = docs(&rule("${slot:ops}", ""));
        check(&c, &kit, &d).unwrap();
        let binds = BTreeMap::from([("ops".to_string(), "Night desk".to_string())]);
        let e = render(&kit, &d, &binds, &BTreeMap::new()).unwrap_err();
        assert!(
            e.to_string().contains("set every required param: on"),
            "{e}"
        );
        let sets = BTreeMap::from([("on".to_string(), Value::Bool(false))]);
        let out = render(&kit, &d, &binds, &sets).unwrap();
        assert!(out[0].1.contains("enabled: false"), "{}", out[0].1);
        let tested = |test: &str| {
            let text = KIT.replace("{ name: on, default: true }", "{ name: on }");
            read(&format!("{text}  test: {test}\n")).unwrap()
        };
        let e = check(&c, &tested("{ binds: { ops: Night desk } }"), &d).unwrap_err();
        assert!(e.to_string().contains("`on` is required"), "{e}");
        check(
            &c,
            &tested("{ binds: { ops: Night desk }, sets: { on: true } }"),
            &d,
        )
        .unwrap();
    }

    #[test]
    fn a_fixture_is_a_plain_object() {
        let channel = |value: &str| {
            docs(&format!(
                "apiVersion: pnex.io/v1\nkind: NotifyChannel\nmetadata: {{ name: Night desk }}\nspec:\n  kind: email\n  config: {{ to: \"{value}\" }}\n"
            ))
        };
        check_fixtures(&channel("desk@example.com")).unwrap();
        for (value, why) in [
            ("${slot:ops}", "no slot nor param"),
            ("10.0.0.12", "an id or an address"),
        ] {
            let e = check_fixtures(&channel(value)).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{why}: {e:#}");
        }
    }

    #[test]
    fn a_server_version_admits_its_betas() {
        let req = semver::VersionReq::parse(">=0.4.0, <0.5.0").unwrap();
        assert!(req.matches(&server_version("0.4.0-beta.2 (ca4cd7d)").unwrap()));
        assert!(!req.matches(&server_version("0.5.1").unwrap()));
        assert_eq!(slug("Cold room — too warm!"), "cold_room_too_warm");
    }
}
