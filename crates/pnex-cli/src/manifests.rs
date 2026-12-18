//! `pnex apply|get|describe|diff|delete`: YAML manifests from files and to the
//! terminal. The work is in `pnex_manifests` (api.md §3.5).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{bail, Context, Result};
use clap::{Arg, ArgAction, ArgMatches, Command};
use pnex_manifests::{
    apply, delete_one, diff_one, documents, manifest_of, Call, Contract, Doc, Org, Shape,
};
use reqwest::Method;

use crate::{danger, SPEC};

pub const VERBS: [&str; 5] = ["apply", "get", "describe", "diff", "delete"];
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
    ]
}

fn read_files(contract: &Contract, args: &ArgMatches) -> Result<Vec<(String, Doc)>> {
    let mut texts = Vec::new();
    for f in args.get_many::<String>("file").expect("required") {
        if f == "-" {
            texts.push((f.clone(), std::io::read_to_string(std::io::stdin())?));
        } else {
            read_path(Path::new(f), &mut texts)?;
        }
    }
    let mut docs = Vec::new();
    let mut seen = BTreeSet::new();
    for (file, text) in texts {
        for doc in documents(contract, &text).with_context(|| file.clone())? {
            if !seen.insert((doc.kind.clone(), doc.metadata.name.clone())) {
                bail!("{file}: {} {} is there twice", doc.kind, doc.metadata.name);
            }
            docs.push((file.clone(), doc));
        }
    }
    Ok(docs)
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

pub fn run(verb: &str, args: &ArgMatches, call: Call) -> Result<()> {
    let spec = serde_json::from_str(SPEC).expect("embedded spec parses");
    let mut org = Org::new(Contract::new(spec), call);
    match verb {
        "get" | "describe" => {
            let shape = Shape::new(
                &org.contract,
                args.get_one::<String>("kind").expect("required"),
            )?;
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
                println!("---\n{}", manifest_of(&mut org, &shape, &live)?.trim_end());
            }
            Ok(())
        }
        "diff" => {
            let docs = read_files(&org.contract, args)?;
            for (file, doc) in &docs {
                let at = || format!("{file}: {} {}", doc.kind, doc.metadata.name);
                println!("{}", diff_one(&mut org, doc).with_context(at)?);
            }
            let kinds: BTreeSet<&str> = docs.iter().map(|(_, d)| d.kind.as_str()).collect();
            for kind in kinds {
                for (_, name) in org.index(kind)? {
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
        _ => write_all(&mut org, verb, args),
    }
}

fn write_all(org: &mut Org, verb: &str, args: &ArgMatches) -> Result<()> {
    let docs = read_files(&org.contract, args)?;
    // Everything is read and checked before the first write.
    let mut shapes = Vec::new();
    for (file, doc) in &docs {
        let at = || format!("{file}: {} {}", doc.kind, doc.metadata.name);
        let shape = Shape::new(&org.contract, &doc.kind).with_context(at)?;
        shape.check(&doc.spec).with_context(at)?;
        let ops: &[(&str, &Method)] = match verb {
            "delete" => &[(shape.k.delete, &Method::DELETE)],
            _ => &[
                (shape.k.create, &shape.create.method),
                (shape.k.update, &shape.update.method),
            ],
        };
        if let Some(why) = ops.iter().find_map(|(id, m)| danger(id, m)) {
            if !args.get_flag("yes") {
                bail!("{}: refused without --yes: {why}", at());
            }
        }
        shapes.push(shape);
    }
    if verb == "delete" {
        for ((file, doc), shape) in docs.iter().zip(&shapes) {
            let head = format!("{} {}", doc.kind, doc.metadata.name);
            let gone = delete_one(org, shape, doc).with_context(|| format!("{file}: {head}"))?;
            println!("{head}: {}", if gone { "deleted" } else { "not there" });
        }
        return Ok(());
    }
    apply(org, &docs, &mut |line| println!("{line}"))
}
