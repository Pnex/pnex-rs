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
            .help("Folder of the kit: kit.yaml, objects/ and fixtures/")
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
            Command::new("new")
                .about("Write the skeleton of a kit: kit.yaml, a README, objects/ and fixtures/; reads no server")
                .arg(dir())
                .arg(Arg::new("name").long("name").required(true).help("metadata.name of the kit")),
        )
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
            Command::new("digest")
                .about("Check a kit, then print its digest: what the CI of a tap signs with cosign sign-blob; reads no server")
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
                .arg(
                    Arg::new("overwrite")
                        .long("overwrite")
                        .action(ArgAction::SetTrue)
                        .help("Write over the objects the organisation changed since the last install"),
                )
                .arg(crate::yes_arg()),
        )
        .subcommand(
            Command::new("test")
                .about("Install the kit in a throwaway organisation with its fixtures and spec.test, read every object back, then delete the organisation")
                .arg(dir())
                .arg(
                    Arg::new("keep")
                        .long("keep")
                        .action(ArgAction::SetTrue)
                        .help("Keep the organisation when the test passes, e.g. to take screenshots; prints `Organisation <id> kept`"),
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
    let docs = read_folder(contract, &dir.join(kit::OBJECTS))?;
    kit::check(contract, &k, &docs)?;
    kit::check_fixtures(&read_folder(contract, &dir.join(kit::FIXTURES))?)?;
    Ok((k, docs))
}

/// The manifests of a folder of the kit; none if it is not there.
fn read_folder(contract: &Contract, dir: &Path) -> Result<Vec<(String, Doc)>> {
    let mut texts = Vec::new();
    if dir.is_dir() {
        read_path(dir, &mut texts)?;
    }
    let mut docs = Vec::new();
    for (file, text) in texts {
        let found = documents(contract, &text).with_context(|| file.clone())?;
        docs.extend(found.into_iter().map(|d| (file.clone(), d)));
    }
    Ok(docs)
}

/// Refuses unless the organisation holds every pack of the kit at a version it takes.
fn check_packs(k: &kit::Kit, send: Send, org: Option<i64>) -> Result<()> {
    if k.spec.packs.is_empty() {
        return Ok(());
    }
    let mut held = BTreeMap::new();
    for offset in (0..).step_by(100) {
        let path = format!("/api/v1/ontology/packs?limit=100&offset={offset}");
        let page = send(org, Method::GET, &path, None)?;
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
    Ok(())
}

/// Refuses a server out of the range of the kit.
fn check_server(k: &kit::Kit, send: Send, org: Option<i64>) -> Result<()> {
    let v = server_version(send, org)?;
    if !k.spec.pnex.matches(&v) {
        bail!(
            "the kit installs on PNeX {}, the server runs {v}",
            k.spec.pnex
        );
    }
    Ok(())
}

/// Packs, fixtures, then the kit, in the organisation `id`. Gives the count of objects
/// of the kit the server holds as it wrote them.
fn test_in(
    contract: &Contract,
    k: &kit::Kit,
    fixtures: &[(String, Doc)],
    texts: &[(String, String)],
    id: i64,
    send: Send,
) -> Result<usize> {
    for pack in k.spec.packs.keys() {
        let path = format!("/api/v1/ontology/packs/{pack}/install");
        send(Some(id), Method::POST, &path, None).with_context(|| format!("pack {pack}"))?;
    }
    check_packs(k, &mut *send, Some(id))?;
    let mut docs = Vec::new();
    for (file, text) in texts {
        let found = documents(contract, text).with_context(|| file.clone())?;
        docs.extend(found.into_iter().map(|d| (file.clone(), d)));
    }
    let mut call = |m: Method, p: &str, b: Option<&Value>| send(Some(id), m, p, b);
    let mut org = Org::new(contract.clone(), &mut call);
    apply(&mut org, fixtures, &mut |line| println!("fixture {line}"))?;
    apply(&mut org, &docs, &mut |line| println!("{line}"))?;
    let mut drift = Vec::new();
    for (file, doc) in &docs {
        let line = diff_one(&mut org, doc).with_context(|| file.clone())?;
        if !line.ends_with(": unchanged") {
            drift.push(line);
        }
    }
    if !drift.is_empty() {
        bail!(
            "the server does not hold what the kit wrote:\n{}",
            drift.join("\n")
        );
    }
    let flow = Shape::new(contract, "Flow")?;
    let mut tries = Vec::new();
    for f in k.spec.test.iter().flat_map(|t| &t.flows) {
        let found = org.find(&flow, &f.flow)?;
        let found = found.with_context(|| format!("flow {}: not found", f.flow))?;
        tries.push((f, found["id"].clone()));
    }
    drop(org);
    if !tries.is_empty() {
        let body = serde_json::json!({ "name": format!("kit test {}", k.metadata.name) });
        let scenario = send(
            Some(id),
            Method::POST,
            "/api/v1/ontology/scenarios",
            Some(&body),
        )?;
        let path = format!(
            "/api/v1/ontology/scenarios/{}/flow-trials",
            str_of(&scenario["id"])
        );
        for (f, flow_id) in tries {
            try_flow(f, flow_id, &path, id, &mut *send)
                .with_context(|| format!("flow {}", f.flow))?;
        }
    }
    Ok(docs.len())
}

/// Tries one flow in the scenario of `path`, started by a new object, and waits for its end.
fn try_flow(f: &kit::FlowTry, flow_id: Value, path: &str, id: i64, send: Send) -> Result<()> {
    let o = &f.object;
    let title = if o.title.is_empty() {
        &o.type_key
    } else {
        &o.title
    };
    let body =
        serde_json::json!({ "type_key": o.type_key, "title": title, "properties": o.properties });
    let object = send(
        Some(id),
        Method::POST,
        "/api/v1/ontology/objects",
        Some(&body),
    )?;
    let body =
        serde_json::json!({ "flow_id": flow_id, "trigger": f.trigger, "object_id": object["id"] });
    let mut trial = send(Some(id), Method::POST, path, Some(&body))?;
    // shortcut: 60 polls of 1 s, raise it if a kit's flow needs more.
    for _ in 0..60 {
        if trial["status"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        let page = send(Some(id), Method::GET, &format!("{path}?limit=100"), None)?;
        let rows = page["results"].as_array().cloned().unwrap_or_default();
        let now = rows.into_iter().find(|r| r["id"] == trial["id"]);
        trial = now.context("the trial is gone from its scenario")?;
    }
    let blocked = trial["blocked"].as_array().map_or(0, Vec::len);
    match str_of(&trial["status"]).as_str() {
        "done" => println!("flow {}: tried, {blocked} node(s) left out", f.flow),
        "running" => bail!("still running after 60 s"),
        other => bail!("the trial ended `{other}`: read it on the scenario page"),
    }
    Ok(())
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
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
        "digest" => {
            read_kit(&contract, dir)?;
            print!("{}", kit::digest(&kit::files_of(dir)?));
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
            let pnex = kit::range_of(&server_version(&mut *send, default)?);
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
            let (k, files, local) = kit::export(&mut org, name, pnex, &wanted)?;
            std::fs::create_dir_all(dir.join(kit::OBJECTS))?;
            std::fs::write(dir.join(kit::FILE), serde_saphyr::to_string(&k)?)?;
            if !dir.join(kit::README).exists() {
                std::fs::write(dir.join(kit::README), kit::readme(name, &local))?;
            }
            for (path, text) in &files {
                std::fs::write(dir.join(path), text)?;
            }
            for s in &k.spec.slots {
                println!("slot {}: {}", s.name, s.kind);
            }
            for n in &k.spec.needs {
                println!("need: secret {}", n.secret);
            }
            for l in &local {
                println!("check: {l} may belong to this organisation, make it a param");
            }
            println!(
                "{} object(s) in {}. Name the packs it needs in {}, then run `pnex kit check`.",
                files.len(),
                dir.display(),
                kit::FILE
            );
            Ok(())
        }
        "new" => {
            if dir.join(kit::FILE).exists() {
                bail!("{} already holds a kit", dir.display());
            }
            let name = m.get_one::<String>("name").expect("required");
            let cli = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
            let k = kit::new(name, kit::range_of(&cli))?;
            for part in [kit::OBJECTS, kit::FIXTURES] {
                std::fs::create_dir_all(dir.join(part))?;
            }
            std::fs::write(dir.join(kit::FILE), serde_saphyr::to_string(&k)?)?;
            if !dir.join(kit::README).exists() {
                std::fs::write(dir.join(kit::README), kit::readme(name, &[]))?;
            }
            println!(
                "Kit {name} in {}. Put its manifests in {}/, the objects its slots name in {}/, then run `pnex kit check`.",
                dir.display(),
                kit::OBJECTS,
                kit::FIXTURES
            );
            Ok(())
        }
        "test" => {
            if key {
                bail!("an access key creates no organisation: sign in as a person (`pnex login`)");
            }
            let (k, docs) = read_kit(&contract, dir)?;
            let fixtures = read_folder(&contract, &dir.join(kit::FIXTURES))?;
            let t = k.spec.test.clone().unwrap_or_default();
            let texts = kit::render(&k, &docs, &t.binds, &t.sets)
                .with_context(|| format!("spec.test of {}", kit::FILE))?;
            for (file, doc) in fixtures.iter().chain(&docs) {
                check(&contract, "apply", m, doc)
                    .with_context(|| format!("{file}: {} {}", doc.kind, doc.metadata.name))?;
            }
            check_server(&k, &mut *send, default)?;
            let mut tag = [0u8; 4];
            getrandom::fill(&mut tag).expect("os random");
            let tag: String = tag.iter().map(|b| format!("{b:02x}")).collect();
            let name = format!("kit-test-{}-{tag}", k.metadata.name);
            let body = serde_json::json!({ "name": name });
            let made = send(None, Method::POST, "/api/v1/orgs", Some(&body))?;
            let id = made["id"]
                .as_i64()
                .context("the server gave no organisation id")?;
            let keep = m.get_flag("keep");
            eprintln!("Organisation {name} ({id}), deleted at the end.");
            let tested = test_in(&contract, &k, &fixtures, &texts, id, &mut *send);
            let gone = if keep && tested.is_ok() {
                Ok(Value::Null)
            } else {
                send(
                    Some(id),
                    Method::DELETE,
                    &format!("/api/v1/orgs/{id}"),
                    None,
                )
            };
            if let Err(e) = &gone {
                eprintln!("Organisation {name} ({id}) is still there, delete it by hand: {e:#}");
            }
            let n = tested?;
            gone?;
            println!(
                "{} {}: {n} object(s) installed and read back as written.",
                k.metadata.name, k.spec.version
            );
            if keep {
                println!("Organisation {id} kept: {name}.");
            }
            Ok(())
        }
        _ => {
            let (k, docs) = read_kit(&contract, dir)?;
            let mut sets = BTreeMap::new();
            for (n, v) in pairs(m, "set")? {
                sets.insert(n, serde_json::from_str(&v).unwrap_or(Value::String(v)));
            }
            let binds = pairs(m, "bind")?;
            if key {
                // A machine applies through a decision, unrecorded (D1355, D1599).
                check_server(&k, &mut *send, default)?;
                check_packs(&k, &mut *send, default)?;
                let texts = kit::render(&k, &docs, &binds, &sets)?;
                return write(&contract, "apply", m, key, default, send, &texts);
            }
            install_folder(&contract, m, dir, (&k, &docs), &binds, &sets, default, send)
        }
    }
}

/// A person installs a kit of a folder through the server, which records it: the next
/// install shows what the org changed since, and keeps its choices (D1599).
#[allow(clippy::too_many_arguments)]
fn install_folder(
    contract: &Contract,
    m: &ArgMatches,
    dir: &Path,
    (k, docs): (&kit::Kit, &[(String, Doc)]),
    binds: &BTreeMap<String, String>,
    sets: &BTreeMap<String, Value>,
    default: Option<i64>,
    send: Send,
) -> Result<()> {
    if default.is_none() {
        bail!(NO_ORG);
    }
    let files: Vec<Value> = kit::files_of(dir)?
        .into_iter()
        .filter(|(p, _)| kit::is_part(p))
        .filter_map(|(path, bytes)| {
            let text = String::from_utf8(bytes).ok()?;
            Some(serde_json::json!({ "path": path, "text": text }))
        })
        .collect();
    let body = serde_json::json!({ "files": files, "binds": binds, "sets": sets });
    let plan = send(
        default,
        Method::POST,
        "/api/v1/kits/folder/query",
        Some(&body),
    )?;
    // The choices of the last install fill what the command line leaves out.
    let chosen = |f: &str| plan[f].as_object().cloned().unwrap_or_default();
    let binds: BTreeMap<String, String> = chosen("binds")
        .into_iter()
        .filter_map(|(n, v)| Some((n, v.as_str()?.to_string())))
        .collect();
    let sets: BTreeMap<String, Value> = chosen("sets").into_iter().collect();
    for (file, text) in kit::render(k, docs, &binds, &sets)? {
        for doc in documents(contract, &text)? {
            check(contract, "apply", m, &doc)
                .with_context(|| format!("{file}: {} {}", doc.kind, doc.metadata.name))?;
        }
    }
    let mut changed = Vec::new();
    for o in plan["objects"].as_array().into_iter().flatten() {
        let what = format!(
            "{} {}",
            o["kind"].as_str().unwrap_or(""),
            o["name"].as_str().unwrap_or("")
        );
        println!("{what}: {}", o["action"].as_str().unwrap_or(""));
        for l in o["lines"].as_array().into_iter().flatten() {
            println!("  {}", l.as_str().unwrap_or(""));
        }
        // An object left unchanged keeps the edit of the org: nothing to stop for.
        if o["conflict"] == true && o["action"] == "update" {
            changed.push(what);
        }
    }
    // Not --yes: every kit with a rule needs --yes, so it would never stop here.
    if !changed.is_empty() && !m.get_flag("overwrite") {
        bail!(
            "the organisation changed {} since the last install: this install writes over it. \
             Set the value as a param, or run again with --overwrite",
            changed.join(", ")
        );
    }
    send(
        default,
        Method::POST,
        "/api/v1/kits/folder/install",
        Some(&body),
    )?;
    println!(
        "{} {}: installed and recorded; the next install shows what the organisation changed.",
        k.metadata.name, k.spec.version
    );
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kit_test_deletes_its_organisation_when_the_install_fails() {
        let dir = std::env::temp_dir().join(format!("pnex-kit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let new = kit_command().get_matches_from([
            "kit",
            "new",
            "--name",
            "cold-room",
            dir.to_str().unwrap(),
        ]);
        kit_run(&new, false, None, &mut |_, _, p, _| {
            bail!("new reads no server: {p}")
        })
        .unwrap();
        std::fs::write(
            dir.join(kit::FIXTURES).join("desk.yaml"),
            "apiVersion: pnex.io/v1\nkind: NotifyChannel\nmetadata: { name: Night desk }\nspec: { kind: email, config: { to: desk@example.com } }\n",
        )
        .unwrap();
        let calls = std::cell::RefCell::new(Vec::new());
        let mut fake = |org: Option<i64>, m: Method, p: &str, _: Option<&Value>| {
            calls.borrow_mut().push(format!("{org:?} {m} {p}"));
            Ok(match (m.as_str(), p) {
                ("GET", "/api/v1/meta/version") => {
                    serde_json::json!({ "version": env!("CARGO_PKG_VERSION") })
                }
                ("POST", "/api/v1/orgs") => {
                    serde_json::json!({ "id": 9, "name": "x", "role": "owner" })
                }
                ("DELETE", _) => Value::Null,
                ("GET", _) => serde_json::json!({ "results": [], "next": null }),
                _ => bail!("the fake server refuses"),
            })
        };
        let test = kit_command().get_matches_from(["kit", "test", "--yes", dir.to_str().unwrap()]);
        let e = kit_run(&test, false, None, &mut fake).unwrap_err();
        assert!(
            format!("{e:#}").contains("the fake server refuses"),
            "{e:#}"
        );
        assert_eq!(
            calls.borrow().last().unwrap(),
            "Some(9) DELETE /api/v1/orgs/9",
            "{:#?}",
            calls.borrow()
        );
        // --keep keeps only the organisation of a passing test.
        calls.borrow_mut().clear();
        let kept = kit_command().get_matches_from([
            "kit",
            "test",
            "--yes",
            "--keep",
            dir.to_str().unwrap(),
        ]);
        assert!(kit_run(&kept, false, None, &mut fake).is_err());
        assert_eq!(
            calls.borrow().last().unwrap(),
            "Some(9) DELETE /api/v1/orgs/9"
        );
        assert!(kit_run(&test, true, None, &mut fake)
            .unwrap_err()
            .to_string()
            .contains("access key"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_kit_test_waits_for_each_flow_trial_to_end() {
        let f: kit::FlowTry = serde_json::from_value(serde_json::json!({
            "flow": "Pump watch", "trigger": "t1",
            "object": { "type_key": "pump", "properties": { "code": "P1" } }
        }))
        .unwrap();
        let path = "/api/v1/ontology/scenarios/s1/flow-trials";
        for (end, ok) in [("done", true), ("failed", false)] {
            let mut fake = |_: Option<i64>, m: Method, p: &str, b: Option<&Value>| {
                Ok(match (m.as_str(), p) {
                    ("POST", "/api/v1/ontology/objects") => {
                        assert_eq!(b.unwrap()["properties"]["code"], "P1");
                        serde_json::json!({ "id": "o1" })
                    }
                    ("POST", _) => {
                        assert_eq!(b.unwrap()["object_id"], "o1");
                        serde_json::json!({ "id": "t1", "status": "running", "blocked": [] })
                    }
                    _ => serde_json::json!({ "results": [
                        { "id": "t1", "status": end, "blocked": [{ "node": "mail" }] }
                    ] }),
                })
            };
            let r = try_flow(&f, serde_json::json!(5), path, 9, &mut fake);
            assert_eq!(r.is_ok(), ok, "{r:?}");
        }
    }
}
