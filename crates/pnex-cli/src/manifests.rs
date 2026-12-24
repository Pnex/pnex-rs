//! `pnex apply|get|describe|diff|delete|kit`: YAML manifests from files and to the
//! terminal. The work is in `pnex_manifests` (api.md §3.5).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{bail, Context, Result};
use clap::{Arg, ArgAction, ArgMatches, Command};
use pnex_manifests::kit::semver;
use pnex_manifests::manifest::{LaunchState, ManifestAction, ManifestApply, ManifestLaunch};
use pnex_manifests::{
    apply, delete_one, diff_one, documents, kit, manifest_of, Contract, Doc, Org, Shape,
};
use reqwest::Method;
use serde_json::Value;

use crate::{danger, SPEC};

pub const VERBS: [&str; 6] = ["apply", "get", "describe", "diff", "delete", "kit"];
pub fn commands() -> Vec<Command> {
    let file = || {
        Arg::new("file")
            .short('f')
            .long("file")
            .required(true)
            .action(ArgAction::Append)
            .value_name("FILE|DIR|-")
            .help("YAML manifests: a file, a folder (read recursively) or - for stdin")
    };
    let kind = || {
        Arg::new("kind")
            .required(true)
            .help("Kind of the object, e.g. Flow")
    };
    vec![
        Command::new("apply")
            .about("Create or update the objects of YAML manifests; deletes nothing, deploys nothing")
            .arg(file())
            .arg(
                Arg::new("reason")
                    .long("reason")
                    .value_name("TEXT")
                    .help("With an access key: why, shown to who decides (a commit, a ticket)"),
            )
            .arg(crate::yes_arg()),
        Command::new("diff")
            .about("Show what apply would change, and the objects of the same kinds no file holds; writes nothing")
            .arg(file()),
        Command::new("delete")
            .about("Delete the objects of YAML manifests")
            .arg(file())
            .arg(crate::yes_arg()),
        Command::new("get")
            .about("Print objects as YAML manifests, ready for apply")
            .arg(kind())
            .arg(Arg::new("name").help("metadata.name; default: every object of the kind")),
        Command::new("describe")
            .about("Print one object as the server reads it, state included")
            .arg(kind())
            .arg(Arg::new("name").required(true)),
        kit_command(),
    ]
}

fn kit_command() -> Command {
    let dir = || {
        Arg::new("dir")
            .required(true)
            .value_name("DIR")
            .help("Folder of the kit: kit.yaml and objects/")
    };
    let pair = |id: &'static str, help: &'static str| {
        Arg::new(id)
            .long(id)
            .action(ArgAction::Append)
            .value_name("NAME=VALUE")
            .help(help)
    };
    Command::new("kit")
        .about("Kits: a folder of manifests that any organisation installs (hub.md)")
        .subcommand_required(true)
        .subcommand(
            Command::new("export")
                .about("Write a kit of objects of the organisation; what they name outside the kit becomes a slot")
                .arg(dir())
                .arg(Arg::new("name").long("name").required(true).help("metadata.name of the kit"))
                .arg(
                    Arg::new("object")
                        .required(true)
                        .action(ArgAction::Append)
                        .value_name("KIND/NAME")
                        .help("An object to put in the kit, e.g. Rule/Cold room too warm"),
                ),
        )
        .subcommand(
            Command::new("check")
                .about("Check that a kit names nothing of one organisation; reads no server")
                .arg(dir()),
        )
        .subcommand(
            Command::new("publish")
                .about("Check a kit, then copy it into kits/<name> of a clone of a hub; reads no server")
                .arg(dir())
                .arg(
                    Arg::new("hub")
                        .long("hub")
                        .required(true)
                        .value_name("DIR")
                        .help("A clone of the hub, e.g. of https://github.com/Pnex/hub"),
                ),
        )
        .subcommand(
            Command::new("install")
                .about("Bind the slots of a kit, set its params, then apply its manifests; deploys nothing")
                .arg(dir())
                .arg(pair("bind", "A slot and the name of an object of the organisation"))
                .arg(pair("set", "A param and its value (JSON, else text)"))
                .arg(
                    Arg::new("reason")
                        .long("reason")
                        .value_name("TEXT")
                        .help("With an access key: why, shown to who decides"),
                )
                .arg(crate::yes_arg()),
        )
}

/// `kit.yaml` and the manifests of `objects/`.
fn read_kit(contract: &Contract, dir: &Path) -> Result<(kit::Kit, Vec<(String, Doc)>)> {
    let file = dir.join(kit::FILE);
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("cannot read {}", file.display()))?;
    let k = kit::read(&text)?;
    let mut texts = Vec::new();
    let objects = dir.join(kit::OBJECTS);
    if objects.is_dir() {
        read_path(&objects, &mut texts)?;
    }
    let mut docs = Vec::new();
    for (file, text) in texts {
        let found = documents(contract, &text).with_context(|| file.clone())?;
        docs.extend(found.into_iter().map(|d| (file.clone(), d)));
    }
    kit::check(contract, &k, &docs)?;
    Ok((k, docs))
}

fn pairs(args: &ArgMatches, id: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for p in args.get_many::<String>(id).into_iter().flatten() {
        let (k, v) = p
            .split_once('=')
            .with_context(|| format!("--{id} {p}: write NAME=VALUE"))?;
        out.insert(k.to_string(), v.to_string());
    }
    Ok(out)
}

fn server_version(send: Send, org: Option<i64>) -> Result<semver::Version> {
    let info = send(org, Method::GET, "/api/v1/meta/version", None)?;
    kit::server_version(info["version"].as_str().unwrap_or_default())
}

fn kit_run(args: &ArgMatches, key: bool, default: Option<i64>, send: Send) -> Result<()> {
    let spec = serde_json::from_str(SPEC).expect("embedded spec parses");
    let contract = Contract::new(spec);
    let (verb, m) = args.subcommand().expect("subcommand required");
    let dir = Path::new(m.get_one::<String>("dir").expect("required"));
    match verb {
        "check" => {
            let (k, docs) = read_kit(&contract, dir)?;
            println!(
                "{} {}: {} object(s), ready to share.",
                k.metadata.name,
                k.spec.version,
                docs.len()
            );
            Ok(())
        }
        "publish" => {
            let (k, _) = read_kit(&contract, dir)?;
            let hub = Path::new(m.get_one::<String>("hub").expect("required"));
            let to = kit::publish(&k, dir, hub)?;
            let (name, v) = (&k.metadata.name, &k.spec.version);
            println!(
                "{name} {v} copied to {}. Then, in {}:",
                to.display(),
                hub.display()
            );
            println!("  git switch -c kit/{name}-{v}");
            println!("  git add kits/{name} && git commit -s -m \"feat(kits): {name} {v}\"");
            println!("  git push -u origin kit/{name}-{v}");
            println!("and open a pull request.");
            Ok(())
        }
        "export" => {
            if dir.join(kit::FILE).exists() {
                bail!("{} already holds a kit", dir.display());
            }
            if default.is_none() && !key {
                bail!("{NO_ORG}");
            }
            let v = server_version(&mut *send, default)?;
            let next = match v.major {
                0 => format!("<0.{}.0", v.minor + 1),
                n => format!("<{}.0.0", n + 1),
            };
            let pnex = semver::VersionReq::parse(&format!(">={}.{}.0, {next}", v.major, v.minor))?;
            let mut wanted = Vec::new();
            for o in m.get_many::<String>("object").into_iter().flatten() {
                let (k, n) = o
                    .split_once('/')
                    .with_context(|| format!("{o}: write KIND/NAME"))?;
                wanted.push((k.to_string(), n.to_string()));
            }
            let mut call = |me: Method, p: &str, b: Option<&Value>| send(default, me, p, b);
            let mut org = Org::new(contract.clone(), &mut call);
            let name = m.get_one::<String>("name").expect("required");
            let (k, files) = kit::export(&mut org, name, pnex, &wanted)?;
            std::fs::create_dir_all(dir.join(kit::OBJECTS))?;
            std::fs::write(dir.join(kit::FILE), serde_saphyr::to_string(&k)?)?;
            for (path, text) in &files {
                std::fs::write(dir.join(path), text)?;
            }
            for s in &k.spec.slots {
                println!("slot {}: {}", s.name, s.kind);
            }
            for n in &k.spec.needs {
                println!("need: secret {}", n.secret);
            }
            println!(
                "{} object(s) in {}. Name the packs it needs in {}, then run `pnex kit check`.",
                files.len(),
                dir.display(),
                kit::FILE
            );
            Ok(())
        }
        _ => {
            let (k, docs) = read_kit(&contract, dir)?;
            let v = server_version(&mut *send, default)?;
            if !k.spec.pnex.matches(&v) {
                bail!(
                    "the kit installs on PNeX {}, the server runs {v}",
                    k.spec.pnex
                );
            }
            if !k.spec.packs.is_empty() {
                let mut held = BTreeMap::new();
                for offset in (0..).step_by(100) {
                    let path = format!("/api/v1/ontology/packs?limit=100&offset={offset}");
                    let page = send(default, Method::GET, &path, None)?;
                    let rows = page["results"].as_array().cloned().unwrap_or_default();
                    for p in &rows {
                        let version = p["installed_version"].as_str().map(semver::Version::parse);
                        if let (Some(key), Some(Ok(v))) = (p["key"].as_str(), version) {
                            held.insert(key.to_string(), v);
                        }
                    }
                    if page["next"].is_null() || rows.is_empty() {
                        break;
                    }
                }
                for (pack, req) in &k.spec.packs {
                    match held.get(pack) {
                        Some(v) if req.matches(v) => {}
                        Some(v) => bail!("pack {pack} is at {v}, the kit needs {req}"),
                        None => bail!("install the pack {pack} ({req}) first"),
                    }
                }
            }
            let mut sets = BTreeMap::new();
            for (n, v) in pairs(m, "set")? {
                sets.insert(n, serde_json::from_str(&v).unwrap_or(Value::String(v)));
            }
            let texts = kit::render(&k, &docs, &pairs(m, "bind")?, &sets)?;
            write(&contract, "apply", m, key, default, send, &texts)
        }
    }
}

fn read_texts(args: &ArgMatches) -> Result<Vec<(String, String)>> {
    let mut texts = Vec::new();
    for f in args.get_many::<String>("file").expect("required") {
        if f == "-" {
            texts.push((f.clone(), std::io::read_to_string(std::io::stdin())?));
        } else {
            read_path(Path::new(f), &mut texts)?;
        }
    }
    Ok(texts)
}

/// Plays one route in an organisation and gives its JSON answer back.
pub type Send<'a> = &'a mut dyn FnMut(Option<i64>, Method, &str, Option<&Value>) -> Result<Value>;

/// The documents of one organisation, each with its file.
struct Group {
    /// None with an access key: the server takes that of its service account.
    id: Option<i64>,
    /// As the files write it.
    name: Option<String>,
    docs: Vec<(String, Doc)>,
}

const NO_ORG: &str =
    "no organisation: write `org` under `metadata`, pick one with `pnex org <id>` or pass --org";

/// The organisations of the caller, as (id, name).
fn my_orgs(send: Send) -> Result<Vec<(i64, String)>> {
    let info = send(None, Method::GET, "/api/v1/user-info", None)?;
    let orgs = info["orgs"].as_array().into_iter().flatten();
    Ok(orgs
        .filter_map(|o| Some((o["id"].as_i64()?, o["name"].as_str()?.to_string())))
        .collect())
}

/// Documents by organisation, in the order of the files. The `org` of a document wins over
/// `default`, what the session or `--org` says.
fn read_docs(
    contract: &Contract,
    texts: &[(String, String)],
    key: bool,
    default: Option<i64>,
    send: Send,
) -> Result<Vec<Group>> {
    let mut groups: Vec<Group> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut mine = None;
    for (file, text) in texts {
        for doc in documents(contract, text).with_context(|| file.clone())? {
            let id = match &doc.metadata.org {
                Some(name) if !key => {
                    if mine.is_none() {
                        mine = Some(my_orgs(&mut *send)?);
                    }
                    let found = mine.iter().flatten().find(|(_, n)| n == name);
                    let (id, _) = found.with_context(|| {
                        format!("{file}: you are in no organisation named `{name}` (`pnex org` lists yours)")
                    })?;
                    Some(*id)
                }
                _ => default,
            };
            if id.is_none() && !key {
                bail!("{file}: {NO_ORG}");
            }
            if !seen.insert((id, doc.kind.clone(), doc.metadata.name.clone())) {
                bail!("{file}: {} {} is there twice", doc.kind, doc.metadata.name);
            }
            let at = groups.iter().position(|g| g.id == id).unwrap_or_else(|| {
                groups.push(Group {
                    id,
                    name: None,
                    docs: Vec::new(),
                });
                groups.len() - 1
            });
            let group = &mut groups[at];
            group.name = group.name.take().or_else(|| doc.metadata.org.clone());
            group.docs.push((file.clone(), doc));
        }
    }
    Ok(groups)
}

fn read_path(path: &Path, out: &mut Vec<(String, String)>) -> Result<()> {
    let shown = path.display().to_string();
    if !path.is_dir() {
        let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {shown}"))?;
        out.push((shown, text));
        return Ok(());
    }
    let mut entries = std::fs::read_dir(path)?
        .map(|e| Ok(e?.path()))
        .collect::<Result<Vec<_>>>()?;
    entries.sort();
    for p in entries {
        let yaml = p.extension().is_some_and(|e| e == "yaml" || e == "yml");
        if p.is_dir() || yaml {
            read_path(&p, out)?;
        }
    }
    Ok(())
}

/// `key`: the caller is a service account, whose `apply` the organisation decides on.
/// `default`: the organisation of what names none.
pub fn run(
    verb: &str,
    args: &ArgMatches,
    key: bool,
    default: Option<i64>,
    send: Send,
) -> Result<()> {
    if verb == "kit" {
        return kit_run(args, key, default, send);
    }
    if key && verb == "delete" {
        bail!("an access key applies manifests, it deletes nothing");
    }
    let spec = serde_json::from_str(SPEC).expect("embedded spec parses");
    let contract = Contract::new(spec);
    if verb == "get" || verb == "describe" {
        if default.is_none() && !key {
            bail!("{NO_ORG}");
        }
        // An access key may not read the name of its organisation: its files name none.
        let name = match default.filter(|_| !key && verb == "get") {
            Some(id) => my_orgs(&mut *send)?.into_iter().find(|(i, _)| *i == id),
            None => None,
        };
        let mut call = |m: Method, p: &str, b: Option<&Value>| send(default, m, p, b);
        let mut org = Org::new(contract, &mut call);
        org.name = name.map(|(_, n)| n);
        return print(&mut org, verb, args);
    }
    let texts = read_texts(args)?;
    write(&contract, verb, args, key, default, send, &texts)
}

/// `apply`, `diff` or `delete` of these files.
fn write(
    contract: &Contract,
    verb: &str,
    args: &ArgMatches,
    key: bool,
    default: Option<i64>,
    send: Send,
    texts: &[(String, String)],
) -> Result<()> {
    let contract = contract.clone();
    let groups = read_docs(&contract, texts, key, default, &mut *send)?;
    // Everything is read and checked before the first write.
    if verb != "diff" {
        for (file, doc) in groups.iter().flat_map(|g| &g.docs) {
            check(&contract, verb, args, doc)
                .with_context(|| format!("{file}: {} {}", doc.kind, doc.metadata.name))?;
        }
        if key {
            let mut call = |m: Method, p: &str, b: Option<&Value>| send(default, m, p, b);
            let mut org = Org::new(contract, &mut call);
            return launch(&mut org, texts, args.get_one::<String>("reason"));
        }
    }
    for Group { id, name, docs } in &groups {
        match name {
            Some(_) if key => eprintln!(
                "Compared with the organisation of the access key; `org` is checked by apply."
            ),
            Some(name) => eprintln!("Organisation {name}:"),
            // Its lines never pass for those of the organisation printed before.
            None if groups.len() > 1 => eprintln!("Files without `org`:"),
            None => {}
        }
        let mut call = |m: Method, p: &str, b: Option<&Value>| send(*id, m, p, b);
        let mut org = Org::new(contract.clone(), &mut call);
        match verb {
            "diff" => diff(&mut org, docs)?,
            "delete" => delete(&mut org, docs)?,
            _ => apply(&mut org, docs, &mut |line| println!("{line}"))?,
        }
    }
    Ok(())
}

fn print(org: &mut Org, verb: &str, args: &ArgMatches) -> Result<()> {
    let kind = args.get_one::<String>("kind").expect("required");
    let shape = Shape::new(&org.contract, kind)?;
    let found = match args.get_one::<String>("name") {
        Some(n) => {
            let one = org.find(&shape, n)?;
            vec![one.with_context(|| format!("no {} named `{n}`", shape.k.kind))?]
        }
        None => {
            let rows = org.list(&shape)?;
            rows.into_iter()
                .map(|r| org.whole(&shape, r))
                .collect::<Result<_>>()?
        }
    };
    for live in found {
        if verb == "describe" {
            println!("{}", serde_saphyr::to_string(&live)?);
            continue;
        }
        println!("---\n{}", manifest_of(org, &shape, &live)?.trim_end());
    }
    Ok(())
}

fn diff(org: &mut Org, docs: &[(String, Doc)]) -> Result<()> {
    org.expect(docs.iter().map(|(_, d)| d));
    for (file, doc) in docs {
        let at = || format!("{file}: {} {}", doc.kind, doc.metadata.name);
        println!("{}", diff_one(org, doc).with_context(at)?);
    }
    let kinds: BTreeSet<&str> = docs.iter().map(|(_, d)| d.kind.as_str()).collect();
    for kind in kinds {
        for name in org.names(kind)? {
            if !docs
                .iter()
                .any(|(_, d)| d.kind == kind && d.metadata.name == name)
            {
                println!("{kind} {name}: in the organisation, in no file (kept)");
            }
        }
    }
    Ok(())
}

fn check(contract: &Contract, verb: &str, args: &ArgMatches, doc: &Doc) -> Result<()> {
    let shape = Shape::new(contract, &doc.kind)?;
    shape.check(&doc.spec)?;
    let ops: &[(&str, &Method)] = match verb {
        "delete" => &[(shape.k.delete, &Method::DELETE)],
        _ => &[
            (shape.k.create, &shape.create.method),
            (shape.k.update, &shape.update.method),
        ],
    };
    if let Some(why) = ops.iter().find_map(|(id, m)| danger(id, m)) {
        if !args.get_flag("yes") {
            bail!("refused without --yes: {why}");
        }
    }
    Ok(())
}

fn delete(org: &mut Org, docs: &[(String, Doc)]) -> Result<()> {
    for (file, doc) in docs {
        let head = format!("{} {}", doc.kind, doc.metadata.name);
        let shape = Shape::new(&org.contract, &doc.kind)?;
        let gone = delete_one(org, &shape, doc).with_context(|| format!("{file}: {head}"))?;
        println!("{head}: {}", if gone { "deleted" } else { "not there" });
    }
    Ok(())
}

/// Sends the files whole: the organisation decides who accepts them (D1355).
fn launch(org: &mut Org, texts: &[(String, String)], reason: Option<&String>) -> Result<()> {
    let mut document = String::new();
    for (_, text) in texts {
        if !text.trim_start().starts_with("---") {
            document.push_str("---\n");
        }
        document.push_str(text);
        document.push('\n');
    }
    let body = ManifestApply {
        document,
        reason: reason.cloned(),
    };
    let path = "/api/v1/manifests/apply";
    let answer = org.send(Method::POST, path, &serde_json::to_value(body)?)?;
    let launch: ManifestLaunch = serde_json::from_value(answer)?;
    for c in &launch.changes {
        let what = match c.action {
            ManifestAction::Create => "to create",
            ManifestAction::Update => "to update",
            ManifestAction::None => "unchanged",
            ManifestAction::Unknown => "this account may not read it",
        };
        println!("{} {}: {what}", c.kind, c.name);
    }
    for line in &launch.result {
        println!("{line}");
    }
    let id = launch.proposal_id.unwrap_or_default();
    match launch.state {
        LaunchState::Unchanged => println!("Nothing to apply."),
        LaunchState::Applied => println!("Applied."),
        LaunchState::Waiting => println!("Nothing written yet: request {id} waits for a decision."),
        LaunchState::Failed | LaunchState::Refused | LaunchState::Expired => {
            bail!("not applied: {}", launch.error.unwrap_or_default())
        }
    }
    Ok(())
}
