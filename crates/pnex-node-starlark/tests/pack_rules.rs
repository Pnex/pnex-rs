//! The Starlark rules shipped by the `quali_watch` pack (partners.md
//! D314, D316) and the target score of `prospecting_b2b`
//! (crm.md D336) run as the flow runtime runs them.

use pnex_node_starlark::executor::ExecOutcome;
use serde_json::{json, Value};

/// The shipped pack function whose code (or name) matches.
fn pack_function(
    found: impl Fn(&pnex_core::ontology::api::PackFunction) -> bool,
) -> pnex_core::FunctionSignature {
    [
        PACK,
        PROSPECTING,
        PRESENCE,
        PROSPECTING_FR,
        CRM,
        CONTRACTS,
        MAINTENANCE,
    ]
    .iter()
    .flat_map(|y| {
        serde_saphyr::from_str::<pnex_core::ontology::api::Pack>(y)
            .expect("shipped pack")
            .functions
    })
    .find(|f| found(f))
    .map(|f| pnex_core::FunctionSignature {
        inputs: f.inputs,
        outputs: f.outputs,
    })
    .expect("a shipped pack function")
}

/// Interface the pack declares for function `name` (D497: not in the code).
fn sig_of(name: &str) -> pnex_core::FunctionSignature {
    pack_function(|f| f.name == name)
}

/// Runs a shipped pack function with the interface its pack declares,
/// found by its code.
fn execute(code: &str, msg: &serde_json::Value, timeout_ms: u64) -> anyhow::Result<ExecOutcome> {
    let sig = pack_function(|f| f.code.trim_end() == code.trim_end());
    pnex_node_starlark::executor::execute(code, &sig, msg, timeout_ms)
}

const PACK: &str = include_str!("../../pnex-backend/packs/quali_watch.yaml");
const PROSPECTING: &str = include_str!("../../pnex-backend/packs/prospecting_b2b.yaml");
const PRESENCE: &str = include_str!("../../pnex-backend/packs/web_presence.yaml");
const PROSPECTING_FR: &str = include_str!("../../pnex-backend/packs/prospecting_b2b_fr.yaml");
const CRM: &str = include_str!("../../pnex-backend/packs/crm.yaml");
const CONTRACTS: &str = include_str!("../../pnex-backend/packs/contracts.yaml");
const MAINTENANCE: &str = include_str!("../../pnex-backend/packs/maintenance.yaml");

/// The `code: |` block of the `quali_watch` function `name`.
fn code_of(name: &str) -> String {
    code_in(PACK, name)
}

/// The `code: |` block of the pack function `name` (6-space indent).
fn code_in(pack: &str, name: &str) -> String {
    let start = pack
        .find(&format!("- name: {name}\n"))
        .unwrap_or_else(|| panic!("function {name}"));
    let rest = &pack[start..];
    let body = &rest[rest.find("code: |\n").expect("code block") + 8..];
    body.lines()
        .take_while(|l| l.is_empty() || l.starts_with("      "))
        .map(|l| l.get(6..).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every Starlark function of every shipped pack evaluates as a module
/// (names resolve at compile time: a dangling one refuses the whole flow).
#[test]
fn every_pack_starlark_function_compiles() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../pnex-backend/packs");
    let mut checked = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "yaml") {
            continue;
        }
        let pack = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = pack.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let Some(name) = l.strip_prefix("  - name: ") else {
                continue;
            };
            if lines.get(i + 1) != Some(&"    language: starlark") {
                continue;
            }
            pnex_node_starlark::executor::compile_check(&code_in(&pack, name))
                .unwrap_or_else(|e| panic!("{}: {name}: {e}", path.display()));
            checked += 1;
        }
    }
    assert!(checked > 10, "only {checked} functions found");
}

#[test]
fn next_reminder_moves_the_procedure_and_waits_for_a_human_at_r3() {
    let msg = json!({
        "payload": {"level": "r2", "next_due": "2026-12-20", "contact_email": "conformite@of.fr"},
        "object": {"id": "p1", "title": "OF Formation", "version": 3},
        "today": "2026-12-25", "now": "2026-12-25T06:00:00+00:00"
    });
    let out = execute(&code_of("qw_next_reminder"), &msg, 2000).unwrap();
    let r = out.return_json.expect("two messages");
    assert_eq!(r[0]["payload"]["level"], "r3");
    assert_eq!(r[0]["payload"]["next_due"], "2027-01-09");
    assert_eq!(r[0]["payload"]["state"], "awaiting_validation");
    assert_eq!(
        (r[0]["object_id"].clone(), r[0]["expected_version"].clone()),
        (json!("p1"), json!(3))
    );
    assert_eq!(r[1]["payload"]["ref"], "p1:r3");
    assert_eq!(r[1]["payload"]["state"], "to_validate");
    assert_eq!(r[1]["payload"]["recipient"], "conformite@of.fr");
    // r1 → r2 is automatic; r4 is the last reminder.
    let first = json!({"payload": {"level": "r1"}, "object": {"id": "p", "title": "T", "version": 1}, "today": "2028-02-20", "now": "x"});
    let r = execute(&code_of("qw_next_reminder"), &first, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (
            r[0]["payload"]["next_due"].clone(),
            r[1]["payload"]["state"].clone()
        ),
        (json!("2028-03-06"), json!("sent"))
    );
    let last =
        json!({"payload": {"level": "r4"}, "object": {"id": "p", "title": "T", "version": 1}});
    assert!(execute(&code_of("qw_next_reminder"), &last, 2000)
        .unwrap()
        .return_json
        .is_none());
}

#[test]
fn adm_01_finding_and_link_payload() {
    let msg = json!({
        "payload": {"siren": "123456789", "ceased_on": "2026-09-30"},
        "object": {"id": "o1", "title": "OF Fermé", "version": 2},
        "now": "2026-10-19T05:00:00+00:00"
    });
    let r = execute(&code_of("qw_rule_adm_01"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"]["ref"], "ADM-01:123456789");
    assert_eq!(r["payload"]["state"], "proposed");
    assert_eq!(r["payload"]["observed"], "Legal unit ceased on 2026-09-30");
    assert_eq!(r["organization_id"], "o1");
    let linked = json!({"object": {"id": "e1"}, "organization_id": "o1"});
    let l = execute(&code_of("qw_link"), &linked, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(l["payload"], json!({"source_id": "e1", "target_id": "o1"}));
}

#[test]
fn target_score_adds_the_points_of_the_criteria_met() {
    let crit = |title: &str, prop: &str, op: &str, value: &str, points: i64| json!({"title": title, "properties": {"property": prop, "operator": op, "value": value, "points": points}});
    let criteria = json!([
        crit("Industrie visée", "activity_code", "starts_with", "25, 30.3, 21", 30),
        crit("ETI et plus", "headcount_min", "at_least", "1000", 20),
        crit("CA > 10 M€", "last_revenue", "at_least", "10000000", 15),
        crit("Déjà client", "account_status", "equals", "customer", -100),
        crit("Pays", "country", "one_of", "FR,BE", 5),
        {"title": "Inactif", "properties": {"property": "country", "operator": "filled", "points": 99, "active": false}},
    ]);
    let msg = json!({
        "payload": {"activity_code": "25.62", "headcount_min": 1000, "country": "FR",
                    "last_revenue": {"amount": 343838577.0, "currency": "EUR", "estimated": false},
                    "account_status": "target"},
        "object": {"id": "o1", "title": "MECAWORKS FRANCE", "version": 4},
        "criteria": criteria,
        "today": "2026-10-22"
    });
    let r = execute(&code_in(PROSPECTING, "pb_score"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"]["target_score"], 70);
    assert_eq!(r["payload"]["scored_on"], "2026-10-22");
    assert_eq!(r["object_id"], "o1");
    let detail = r["payload"]["score_detail"].as_str().unwrap();
    assert_eq!(detail.lines().count(), 4, "{detail}");
    assert!(detail.contains("ETI et plus: +20"), "{detail}");
    // A client loses its points; a missing property meets nothing.
    let mut client = msg.clone();
    client["payload"] = json!({"account_status": "customer", "country": "BE"});
    let r = execute(&code_in(PROSPECTING, "pb_score"), &client, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"]["target_score"], -95);
    // The criteria travel with the message.
    let keep = execute(
        &code_in(PROSPECTING, "pb_criteria"),
        &json!({"payload": [1, 2]}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(keep["criteria"], json!([1, 2]));
}

#[test]
fn website_search_prepares_a_query_and_an_email_candidate() {
    let run = |code: &str, msg: serde_json::Value| {
        execute(&code_in(PRESENCE, code), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let msg = json!({
        "payload": {"siren": "123456789", "compliance_contact_email": "Qualite@ACME-Formation.fr", "other": "x@gmail.com"},
        "object": {"id": "o1", "title": "ACME Formation", "version": 2},
        "today": "2026-10-22"
    });
    let r = run("pw_prepare", msg);
    assert_eq!(r[0]["payload"], "ACME Formation");
    assert_eq!(r[0]["org"]["siren"], "123456789");
    assert_eq!(
        (
            r[1]["object_id"].clone(),
            r[1]["payload"]["website_searched_on"].clone()
        ),
        (json!("o1"), json!("2026-10-22"))
    );
    assert_eq!(r[2]["payload"]["url"], "https://acme-formation.fr/");
    assert_eq!(r[2]["candidate"]["source"], "email");
    // A webmail names no website.
    let r = run(
        "pw_prepare",
        json!({"payload": {"mail": "jean@orange.fr"}, "object": {"id": "o", "title": "T", "version": 1}}),
    );
    assert!(r[2].is_null(), "{r}");

    let r = run(
        "pw_results",
        json!({"payload": {"query": "ACME", "provider": "serper",
        "results": [{"url": "https://acme.fr/", "rank": 1}, {"url": "https://b.fr/", "rank": 2}]}}),
    );
    assert_eq!(
        (
            r[0]["payload"]["url"].clone(),
            r[1]["candidate"]["rank"].clone()
        ),
        (json!("https://acme.fr/"), json!(2))
    );
    assert!(r[2].is_null());
}

#[test]
fn website_score_confirms_on_the_siren_and_proposes_on_the_name() {
    let score = |text: &str, source: &str| {
        let msg = json!({
            "payload": {"url": "https://www.acme.fr/", "final_url": "https://www.acme.fr/accueil",
                        "title": "Accueil", "text": "", "legal_text": text},
            "org": {"id": "o1", "title": "ACME Formation", "siren": "123456789", "nda": "84691234569"},
            "candidate": {"source": source, "query": "ACME", "rank": 2, "provider": "serper"}
        });
        execute(&code_in(PRESENCE, "pw_score"), &msg, 2000)
            .unwrap()
            .return_json
    };
    let r = score(
        "ACME Formation SAS, SIREN 123 456 789, NDA 84 69 12345 69",
        "search",
    )
    .unwrap();
    assert_eq!(
        r[0]["payload"],
        json!({"root_url": "https://www.acme.fr/", "domain": "acme.fr"})
    );
    // Port 0: accepted by the org rule (D377); port 1 (proposed) empty.
    assert!(r[1].is_null(), "{r}");
    assert_eq!(
        r[0]["accept"],
        "web_presence.confirm_threshold >= 80 (score 100)"
    );
    assert_eq!(r[0]["link"]["score"], 100);
    assert_eq!(r[0]["confidence"], 100);
    assert_eq!(
        (
            r[0]["link"]["siren_proof"].clone(),
            r[0]["link"]["rank"].clone()
        ),
        (json!(true), json!(2))
    );
    // The name and the org's own e-mail domain: for a human to check.
    let r = score("ACME Formation, organisme à Lyon", "email").unwrap();
    assert!(r[0].is_null(), "{r}");
    assert_eq!(r[1]["link"]["score"], json!(40));
    assert!(r[1].get("accept").is_none(), "a human decides: {r}");
    // The name alone: nothing written.
    assert!(score("ACME Formation", "search").is_none());
    // D368: the org lowered the confirming score to 40.
    let msg = json!({
        "payload": {"url": "https://acme.fr/", "title": "", "text": "", "legal_text": "ACME Formation, Lyon"},
        "org": {"id": "o1", "title": "ACME Formation"},
        "candidate": {"source": "email"}
    });
    let mut settings = serde_json::Map::new();
    settings.insert("web_presence.confirm_threshold".into(), json!(40));
    let r = pnex_node_starlark::executor::execute_with(
        &code_in(PRESENCE, "pw_score"),
        &sig_of("pw_score"),
        &msg,
        2000,
        &settings,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert!(r[1].is_null() && r[0]["link"]["score"] == 40, "{r}");
    assert_eq!(
        r[0]["accept"],
        "web_presence.confirm_threshold >= 40 (score 40)"
    );
}

#[test]
fn model_opinion_becomes_evidence_and_moves_the_confidence() {
    let opinion = |text: &str| {
        let msg = json!({
            "payload": {"text": text, "model": "m1"},
            "proposal": {"source_id": "o1", "target_id": "s1", "attributes": {}, "confidence": 70}
        });
        execute(&code_in(PRESENCE, "pw_opinion"), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let r = opinion("YES\nThe legal notice cites the SIREN.");
    assert_eq!(
        r["payload"]["confidence"], 79,
        "never above the proposal band"
    );
    assert_eq!(
        r["payload"]["evidence"]["llm_opinion"],
        "YES\nThe legal notice cites the SIREN."
    );
    assert_eq!(opinion("no, a directory")["payload"]["confidence"], 50);
    assert_eq!(opinion("MAYBE")["payload"]["confidence"], 70);
}

#[test]
fn signals_digest_lists_the_new_ones_newest_first() {
    let row = |title: &str, date: &str| {
        json!({"id": title, "title": title, "version": 1,
        "properties": {"date": date, "summary": "Modifications diverses"}})
    };
    let msg =
        json!({"payload": [row("ACME · Modif", "2026-10-01"), row("BETA · Vente", "2026-10-20")]});
    let r = execute(&code_in(PROSPECTING, "pb_digest"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (
            r[0]["payload"]["trigger"].clone(),
            r[0]["payload"]["count"].clone()
        ),
        (json!(true), json!(2))
    );
    let text = r[0]["payload"]["text"].as_str().unwrap();
    assert!(text.starts_with("- 2026-10-20 BETA · Vente"), "{text}");
    assert_eq!(text.lines().count(), 2);
    assert!(execute(
        &code_in(PROSPECTING, "pb_digest"),
        &json!({"payload": []}),
        2000
    )
    .unwrap()
    .return_json
    .is_none());
}

#[test]
fn a_list_contact_becomes_a_lead_unless_their_address_objected() {
    let code = code_in(CRM, "crm_list_lead");
    let run = |known: serde_json::Value, same: serde_json::Value, email: &str| {
        execute(
            &code,
            &json!({"known": known, "payload": same, "today": "2026-11-04",
                "show": {"id": "s1", "title": "Global Industrie", "start_on": ""},
                "contact": {"id": "c1", "title": "Ann Lee", "company": "Acme", "email": email}}),
            2000,
        )
        .unwrap()
        .return_json
        .unwrap()
    };
    let r = run(json!([]), json!([]), "");
    let lead = &r[0]["payload"];
    assert_eq!(lead["ref"], "list:c1");
    // No start date on the show: the day it was read.
    assert_eq!(lead["received_on"], "2026-11-04");
    assert_eq!(lead["company"], "Acme");
    assert!(lead.get("email").is_none(), "an empty value is not written");
    assert!(r[1].is_null());
    assert!(r[2].is_null());

    // A lead already at this address: no second one, it joins the show.
    let r = run(json!([]), json!([{"id": "l1"}]), "ann@acme.test");
    assert!(r[0].is_null());
    assert_eq!(r[2]["object"]["id"], "l1");
    assert!(
        r[2].get("payload").is_some(),
        "without it, the whole value becomes msg.payload"
    );
    assert_eq!(r[2]["contact"]["id"], "c1");

    let opposed = json!({"properties": {"opposed_on": "2026-01-01"}});
    let r = run(
        json!([{"links": {"uses_identifier": [{"other": opposed}]}}]),
        json!([]),
        "ann@acme.test",
    );
    assert!(r[0].is_null());
    assert!(r[2].is_null());
    assert_eq!(r[1]["payload"]["lead_state"], "objected");
    assert_eq!(r[1]["object_id"], "c1");

    // The server refused the lead: the contact is marked, never retried.
    let r = execute(
        &code_in(CRM, "crm_list_links"),
        &json!({"opposed": true, "object": null, "show": {"id": "s1"}, "contact": {"id": "c1"}}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert!(r[0].is_null(), "no link: there is no lead");
    assert_eq!(r[1]["payload"]["lead_state"], "objected");
}

#[test]
fn only_an_authenticated_stranger_makes_a_lead() {
    let code = code_in(CRM, "crm_mail_lead");
    let run = |known: serde_json::Value, trusted: bool| {
        execute(
            &code,
            &json!({"payload": known, "addr": "new@prospect.test",
                "mail": {"name": "", "subject": "Hello", "text": "body", "date": "2026-10-01T09:00:00Z", "trusted": trusted}}),
            2000,
        )
        .unwrap()
        .return_json
    };
    let lead = run(json!([]), true).unwrap();
    assert_eq!(lead["payload"]["email"], "new@prospect.test");
    assert!(
        lead["payload"].get("ref").is_none(),
        "the lead is keyed by its e-mail"
    );
    assert_eq!(lead["payload"]["message"], "Hello\n\nbody");
    assert!(
        lead["payload"].get("source_detail").is_none(),
        "conversion copies it"
    );
    assert_eq!(lead["payload"]["received_on"], "2026-10-01");
    assert_eq!(lead["title"], "new@prospect.test", "no name: the address");
    assert!(lead["payload"].get("contact_name").is_none());
    assert!(run(json!([]), false).is_none(), "a forged sender");
    assert!(run(json!([{"id": "p1"}]), true).is_none(), "a known person");
}

#[test]
fn list_contacts_ask_their_company_and_keep_the_candidates() {
    let run = |f: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING_FR, f), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let r = run(
        "pl_prepare",
        json!({
        "payload": {"company": "Mecaworks", "city": "Amboise", "postal_code": "37530"},
        "object": {"id": "c1", "title": "Jeanne Martin", "version": 1}}),
    );
    assert_eq!(
        r["payload"],
        json!({"name": "Mecaworks", "city": "Amboise", "postcode": "37530"})
    );
    assert_eq!(r["contact"]["id"], "c1");
    let found = json!({"payload": {"siren": "429853351",
        "candidates": [{"siren": "429853351", "name": "MECAWORKS FRANCE", "city": "AMBOISE", "score": 95}]},
        "contact": {"id": "c1"}});
    let r = run("pl_found", found.clone());
    assert_eq!(
        (r[0]["payload"]["siren"].clone(), r[0]["title"].clone()),
        (json!("429853351"), json!("MECAWORKS FRANCE"))
    );
    assert_eq!(
        (
            r[1]["object_id"].clone(),
            r[1]["payload"]["matching"].clone()
        ),
        (json!("c1"), json!("found"))
    );
    let r = run("pl_review", found);
    assert_eq!(r["payload"]["matching"], "to_review");
    assert_eq!(
        r["payload"]["candidates"],
        "MECAWORKS FRANCE (429853351, AMBOISE, 95)"
    );
    let r = run(
        "pl_review",
        json!({"payload": {"candidates": []}, "contact": {"id": "c2"}}),
    );
    assert_eq!(r["payload"]["matching"], "not_found");
}

/// A person of a network export asks the company of their profile, is
/// marked looked up either way, and the proposed employer link says where
/// the position came from.
#[test]
fn network_export_people_ask_their_employer() {
    let run = |f: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING_FR, f), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let r = run(
        "pip_prepare",
        json!({"payload": {"profile_company": "Mecaworks", "profile_city": "Amboise",
            "profile_position": "Plant manager"},
        "object": {"id": "p1", "title": "Jeanne Martin", "version": 1}}),
    );
    assert_eq!(
        r[0]["payload"],
        json!({"name": "Mecaworks", "city": "Amboise"})
    );
    assert_eq!(r[1]["payload"]["employer_looked_up"], true);
    assert_eq!(r[1]["object_id"], "p1");
    let found = run(
        "pcp_found",
        json!({"payload": {"siren": "429853351",
            "candidates": [{"siren": "429853351", "name": "MECAWORKS FRANCE", "score": 95}]},
            "person": "p1", "position": "Plant manager", "source": "network export"}),
    );
    let link = run(
        "pcp_link",
        json!({"object": {"id": "o1"}, "person": found["person"], "position": found["position"],
            "source": found["source"]}),
    );
    assert_eq!(link["payload"]["attributes"]["source"], "network export");
    assert_eq!(link["payload"]["attributes"]["position"], "Plant manager");
    // An objection or no company: only the mark.
    for p in [
        json!({"profile_company": "Mecaworks", "opposed_on": "2026-11-01"}),
        json!({}),
    ] {
        let r = run("pip_prepare", json!({"payload": p, "object": {"id": "p2"}}));
        assert!(r[0].is_null(), "{r}");
        assert_eq!(r[1]["payload"]["employer_looked_up"], true);
    }
}

#[test]
fn a_changed_page_becomes_a_signal_only_on_a_listed_topic() {
    let run = |f: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING, f), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let prep = run(
        "ps_prepare",
        json!({
        "payload": {"url": "https://acme.fr/actus", "text": "ACME ouvre une usine à Lyon.", "account": "org-1"},
        "object": {"id": "p1", "title": "Actualités", "version": 2}}),
    );
    assert_eq!(prep["payload"]["text"], "ACME ouvre une usine à Lyon.");
    let page = prep["page"].clone();
    let r = run(
        "ps_signal",
        json!({"payload": {"text": "new_site\n« ACME ouvre une usine à Lyon. »"},
        "page": page, "today": "2026-10-22"}),
    );
    assert_eq!(r[0]["payload"]["topic"], "new_site");
    assert_eq!(
        r[0]["payload"]["ref"],
        "page:https://acme.fr/actus:2026-10-22"
    );
    assert_eq!(r[0]["payload"]["state"], "to_validate");
    assert_eq!(
        r[0]["payload"]["excerpt"],
        "« ACME ouvre une usine à Lyon. »"
    );
    assert_eq!(
        (
            r[1]["object_id"].clone(),
            r[1]["payload"]["changed"].clone()
        ),
        (json!("p1"), json!(false))
    );
    // Nothing announced, or a topic off the list: only marked read.
    for answer in ["none", "météo", ""] {
        let r = run(
            "ps_signal",
            json!({"payload": {"text": answer}, "page": page}),
        );
        assert!(r[0].is_null(), "{answer}: {r}");
        assert_eq!(r[1]["payload"]["changed"], false);
    }
    let link = run(
        "ps_link",
        json!({"payload": {}, "object": {"id": "s1"}, "page": page}),
    );
    assert_eq!(
        link["payload"],
        json!({"source_id": "s1", "target_id": "org-1"})
    );
}

/// One ontology_query row (array output) with joined links.
fn row(
    id: &str,
    title: &str,
    props: serde_json::Value,
    links: serde_json::Value,
) -> serde_json::Value {
    json!({"id": id, "title": title, "version": 1, "properties": props, "links": links})
}

fn joined(
    other_id: &str,
    title: &str,
    props: serde_json::Value,
    attrs: serde_json::Value,
) -> serde_json::Value {
    json!({"direction": "in", "attributes": attrs, "valid_from": "2026-01-01T00:00:00Z",
           "other": {"id": other_id, "type": "x", "title": title, "properties": props}})
}

fn rules_of(out: &serde_json::Value) -> Vec<String> {
    let mut r: Vec<String> = out["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            e["props"]["ref"]
                .as_str()
                .unwrap()
                .split(':')
                .next()
                .unwrap()
                .to_string()
        })
        .collect();
    r.sort();
    r
}

#[test]
fn network_rules_read_registry_facts() {
    let cert = row(
        "c1",
        "RS0101",
        json!({"code": "RS0101"}),
        json!({
            "holds": [joined("w", "CERTIF EXEMPLE", json!({"siren": "200000008"}), json!({}))],
            "accredited_for": [
                joined("ceased", "OF CESSE", json!({"siren": "111111111", "administrative_state": "ceased", "qualiopi": true, "qualiopi_updated": "2026-04-11"}), json!({"declared_fc": true, "scope": "both"})),
                joined("eval", "OF EVAL", json!({"siren": "222222222", "qualiopi": false, "qualiopi_updated": "2026-04-11"}), json!({"declared_fc": true, "scope": "assessment"})),
                joined("old", "OF ANCIEN", json!({"siren": "333333333"}), json!({"scope": "both", "fc_state": "inactive", "ends_on": "2026-01-31", "source": "page_fc"})),
                joined("ok", "OF EXEMPLE", json!({"siren": "100000009", "qualiopi": true, "qualiopi_updated": "2026-04-11"}), json!({"declared_fc": true, "scope": "both", "fc_state": "active"})),
            // Accredited to prepare: its offers from another establishment
            // (SIRET) are matched by SIREN and are not CPF-01.
            joined("aud", "OF AUTRE SITE", json!({"siren": "520388901", "qualiopi": true, "qualiopi_updated": "2026-04-11"}), json!({"declared_fc": true, "scope": "preparation", "fc_state": "active"}))
            ],
            "offer_for": [
                joined("o1", "OF HORS RESEAU · SEO", json!({"siret": "88024436300011", "id_action": "S_SEO", "seen_on": "2026-10-23"}), json!({})),
                joined("o2", "OF EVAL · SEO", json!({"siret": "22222222200010", "id_action": "E_SEO", "seen_on": "2026-10-23"}), json!({})),
                joined("o3", "OF ANCIEN · SEO", json!({"siret": "33333333300010", "id_action": "A_SEO", "seen_on": "2026-10-23"}), json!({})),
                joined("o4", "OF EXEMPLE · SEO", json!({"siret": "10000000900024", "id_action": "P_SEO", "seen_on": "2026-10-23"}), json!({})),
                joined("o5", "CERTIF EXEMPLE · SEO", json!({"siret": "20000000800010", "id_action": "W_SEO", "seen_on": "2026-10-23"}), json!({})),
            joined("o6", "OF AUTRE SITE · SEO", json!({"siret": "52038890100065", "id_action": "AUD_SEO", "seen_on": "2026-10-23"}), json!({}))
            ]
        }),
    );
    // A certification no certifier of the org holds is not watched.
    let other = row(
        "c2",
        "RS1",
        json!({"code": "RS1"}),
        json!({"offer_for": [joined("o9", "X", json!({"siret": "99999999900010"}), json!({}))]}),
    );
    let msg = json!({"payload": [cert, other], "now": "2026-10-24T05:30:00+00:00", "today": "2026-10-24"});
    let out = execute(&code_of("qw_network_rules"), &msg, 5000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        rules_of(&out),
        vec!["ADM-01", "ADM-02", "CPF-01", "CPF-02", "CPF-03", "REG-01", "REG-02"],
        "{out}"
    );
    let e = out["findings"].as_array().unwrap();
    let cpf1 = e
        .iter()
        .find(|x| x["props"]["ref"].as_str().unwrap().starts_with("CPF-01"))
        .unwrap();
    assert_eq!(
        cpf1["props"]["ref"], "CPF-01:880244363:RS0101:S_SEO",
        "the certifier's own offer is not one"
    );
    assert_eq!(
        (
            cpf1["props"]["state"].clone(),
            cpf1["props"]["severity"].clone()
        ),
        (json!("proposed"), json!("critical"))
    );
    assert_eq!(cpf1["link_targets"]["observed_in"], "o1");
    assert!(
        e.iter()
            .all(|x| !x["props"]["ref"].as_str().unwrap().contains("100000009")),
        "OF EXEMPLE is clean: {out}"
    );
    // D431: one check run per partner of the certification, every rule
    // there; the clean partner is ok, a finding names its rule by key.
    let runs = out["passages"].as_array().unwrap();
    assert_eq!(runs.len(), 5, "{out}");
    let run = |subject: &str| runs.iter().find(|r| r["subject_id"] == subject).unwrap();
    let clean = run("ok");
    assert_eq!(clean["case"]["key"], "qw:RS0101:100000009");
    assert_eq!(clean["case"]["parent_key"], "qw:RS0101");
    assert_eq!(clean["scope_ids"], json!(["c1"]));
    assert!(clean["rules"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["result"] == "ok"));
    assert_eq!(clean["rules"].as_array().unwrap().len(), 6);
    let eval = run("eval");
    let bad: Vec<&str> = eval["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["result"] == "finding")
        .map(|r| r["code"].as_str().unwrap())
        .collect();
    assert_eq!(bad, vec!["ADM-02", "CPF-02"], "{eval}");
    assert_eq!(eval["finding_key"], "ref");
    // A finding a human rejected counts as ok in the run.
    let mut msg2 = msg.clone();
    let reviewed = joined(
        "f1",
        "ADM-01",
        json!({"ref": "ADM-01:111111111:RS0101", "state": "rejected"}),
        json!({}),
    );
    msg2["payload"][0]["links"]["finding_on"] = json!([reviewed]);
    let out2 = execute(&code_of("qw_network_rules"), &msg2, 5000)
        .unwrap()
        .return_json
        .unwrap();
    let ceased = out2["passages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["subject_id"] == "ceased")
        .unwrap();
    let adm01 = ceased["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "ADM-01")
        .unwrap();
    assert_eq!(adm01["result"], "ok", "{ceased}");
}

/// The partner message of the website check: a partner reached from a
/// certification, its site and accreditation joined.
fn partner_msg() -> serde_json::Value {
    json!({
        "payload": {"siren": "100000009", "qualiopi": true, "qualiopi_updated": "2026-04-11", "qualiopi_assessments": false},
        "object": {"id": "ls", "type": "organization", "title": "OF EXEMPLE", "version": 3},
        "links": {
            "has_website": [{"direction": "out", "attributes": {}, "other": {"id": "site1", "title": "of-exemple.example", "properties": {"root_url": "https://www.of-exemple.example/", "domain": "of-exemple.example"}}}],
            "accredited_for": [{"direction": "out", "attributes": {"fc_state": "active", "scope": "both"}, "other": {"id": "c1", "title": "RS0101", "properties": {"code": "RS0101"}}}]
        },
        "network": {
            "RS0101": {"id": "c1", "official_title": "Piloter le référencement d'un site", "status": "active", "certifiers": ["CERTIF EXEMPLE"]},
            "RS9999": {"id": "c9", "official_title": "Piloter un projet", "status": "active", "certifiers": ["CERTIF EXEMPLE"]}
        },
        "today": "2026-10-26", "now": "2026-10-26T02:00:00+00:00"
    })
}

#[test]
fn crawl_targets_carry_codes_titles_and_the_partner() {
    let out = execute(&code_of("qw_targets"), &partner_msg(), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(out["payload"]["url"], "https://www.of-exemple.example/");
    assert_eq!(out["payload"]["link_to"], "site1");
    let rules = out["payload"]["match"].to_string();
    assert!(
        rules.contains("RS\\\\s?0101")
            && rules.contains("référencement d'un site")
            && rules.contains("CERTIF EXEMPLE"),
        "{rules}"
    );
    assert_eq!(
        out["partner"]["accreditations"]["RS0101"]["fc_state"],
        "active"
    );
    assert!(out["partner"]["accreditations"].get("RS9999").is_none());
    // No website: no target.
    let mut bare = partner_msg();
    bare["links"]["has_website"] = json!([]);
    assert!(execute(&code_of("qw_targets"), &bare, 2000)
        .unwrap()
        .return_json
        .is_none());
}

#[test]
fn website_rules_quote_the_page() {
    let target = execute(&code_of("qw_targets"), &partner_msg(), 2000)
        .unwrap()
        .return_json
        .unwrap();
    let mut msg = partner_msg();
    msg["partner"] = target["partner"].clone();
    let page = |text: &str| {
        let mut m = msg.clone();
        m["payload"] = json!({"url": "https://www.of-exemple.example/seo", "title": "SEO", "text": text, "page_id": "p1", "object_id": "po1", "changed": true});
        execute(&code_of("qw_web_rules"), &m, 5000)
            .unwrap()
            .return_json
            .unwrap()
    };
    // A clean page: code, exact title, certifier, CPF while accredited.
    let clean = page(
        "Formation Piloter le référencement d'un site (RS0101), certificateur CERTIF EXEMPLE. Éligible au CPF.",
    );
    assert_eq!(rules_of(&clean), Vec::<String>::new(), "{clean}");
    // RS9999 (not accredited) offered with the CPF; a free gift; Qualiopi
    // on skills assessments not certified; RS0101 under a wrong title and
    // without its certifier.
    let bad = page(
        "Préparez le RS 9999 Piloter un projet, éligible au CPF ! Tablette offerte pour toute inscription. \
        Organisme certifié Qualiopi pour vos bilans de compétences. Formation SEO RS0101 en 2 jours.",
    );
    assert_eq!(
        rules_of(&bad),
        vec!["WEB-01", "WEB-03", "WEB-03", "WEB-04", "WEB-05", "WEB-06", "WEB-08"],
        "{bad}"
    );
    let e = bad["findings"].as_array().unwrap();
    for x in e {
        assert_eq!(x["props"]["state"], "to_validate");
        let quote = x["props"]["excerpt"].as_str().unwrap();
        assert!(
            !quote.is_empty() && msg_text_holds(&bad, quote),
            "word for word: {quote}"
        );
    }
    let web08 = e
        .iter()
        .find(|x| x["props"]["ref"].as_str().unwrap().starts_with("WEB-08"))
        .unwrap();
    assert_eq!(web08["props"]["ref"], "WEB-08:100000009:RS9999:p1");
    assert_eq!(
        (
            web08["link_targets"]["finding_on"].clone(),
            web08["link_targets"]["observed_in"].clone()
        ),
        (json!("c9"), json!("po1"))
    );
    // The title without its code (WEB-02).
    let no_code = page("Notre parcours Piloter le référencement d'un site, par CERTIF EXEMPLE.");
    assert_eq!(rules_of(&no_code), vec!["WEB-02"], "{no_code}");
    // The site summary: nothing relevant (COL-01), a finding to propose.
    let mut m = msg.clone();
    m["payload"] = json!({"url": "https://www.of-exemple.example", "pages": 40, "relevant": 0, "truncated": false, "mission_id": "m1"});
    let col = execute(&code_of("qw_web_rules"), &m, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(rules_of(&col), vec!["COL-01"]);
    assert_eq!(col["findings"][0]["props"]["state"], "proposed");
    // D431: the website's check run, COL-01 a finding named by its key.
    let run = &col["passages"];
    assert_eq!(run["check"], "quali_watch.website", "{col}");
    let c = run["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "COL-01")
        .unwrap();
    assert_eq!(
        (c["result"].clone(), c["finding_ref"].clone()),
        (json!("finding"), col["findings"][0]["props"]["ref"].clone())
    );
    // A site that could not be read is unknown, not a finding.
    m["payload"]["blocked"] = json!("crawl-unreachable");
    let blocked = execute(&code_of("qw_web_rules"), &m, 2000)
        .unwrap()
        .return_json
        .unwrap();
    let c = blocked["passages"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "COL-01")
        .unwrap()
        .clone();
    assert_eq!(
        (c["result"].clone(), c["reason"].clone()),
        (json!("unknown"), json!("site-unreachable"))
    );
}

/// WEB-06 needs an explicit Qualiopi category claim, quoted word for word,
/// and the website rules stay on pages citing the client's certifications
/// unless the whole-site setting is on.
#[test]
fn website_rules_need_an_explicit_claim_and_the_clients_certifications() {
    let target = execute(&code_of("qw_targets"), &partner_msg(), 2000)
        .unwrap()
        .return_json
        .unwrap();
    let mut msg = partner_msg();
    msg["partner"] = target["partner"].clone();
    let run = |text: &str, settings: serde_json::Value| {
        let mut m = msg.clone();
        m["payload"] = json!({"url": "https://www.of-exemple.example/seo", "title": "SEO", "text": text, "page_id": "p1", "object_id": "po1", "changed": true});
        pnex_node_starlark::executor::execute_with(
            &code_of("qw_web_rules"),
            &sig_of("qw_web_rules"),
            &m,
            5000,
            settings.as_object().unwrap(),
        )
        .unwrap()
        .return_json
        .unwrap()
    };
    let page = |text: &str| run(text, json!({}));
    // Expert review 2026-10-27, false positives: "apprentissage" in its
    // pedagogical sense (wording of the stored GOBITWIN pages).
    for text in [
        "Formation RS0101 Piloter le référencement d'un site, CERTIF EXEMPLE. \
         Formation animée par un formateur expert, certifié Qualiopi. Des évaluations formatives \
         soutiennent l'apprentissage des apprenants.",
        "RS0101 Piloter le référencement d'un site (CERTIF EXEMPLE) : \
         organisme certifié Qualiopi, une pédagogie centrée sur l’apprentissage par la pratique.",
    ] {
        assert_eq!(page(text), json!({"findings": []}), "{text}");
    }
    // An explicit claim: quoted where the claim is, not where Qualiopi is.
    let claim = format!(
        // english-guard: allow (French page text the rule reads)
        "Organisme certifié Qualiopi. RS0101 Piloter le référencement d'un site, \
         CERTIF EXEMPLE. {} Cette formation est aussi proposée en contrat d’apprentissage avec notre CFA.",
        // english-guard: allow (French page text the rule reads)
        "Programme détaillé, modalités, délais d'accès. ".repeat(10)
    );
    let out = page(&claim);
    assert_eq!(rules_of(&out), vec!["WEB-06"], "{out}");
    let quote = out["findings"][0]["props"]["excerpt"].as_str().unwrap();
    assert!(
        quote.contains("en contrat d’apprentissage")
            && !quote.contains("Qualiopi")
            && claim.contains(quote),
        "{quote}"
    );
    // A page citing none of the client's certifications: nothing by default,
    // the whole site under the setting.
    let other = "Organisme certifié Qualiopi pour vos bilans de compétences. Éligible au CPF, formation gratuite.";
    assert_eq!(page(other), json!({"findings": []}));
    assert_eq!(
        rules_of(&run(other, json!({"quali_watch.whole_site": true}))),
        vec!["WEB-05", "WEB-06"]
    );
}

/// Every excerpt is cut from the page text of the test (word for word).
fn msg_text_holds(_out: &serde_json::Value, quote: &str) -> bool {
    "Préparez le RS 9999 Piloter un projet, éligible au CPF ! Tablette offerte pour toute inscription. \
        Organisme certifié Qualiopi pour vos bilans de compétences. Formation SEO RS0101 en 2 jours."
        .contains(quote)
}

#[test]
fn a_finding_becomes_a_write_then_its_links() {
    let e = json!({"payload": {"props": {"ref": "WEB-08:1:RS1:p", "state": "to_validate"}, "title": "WEB-08 · X", "link_targets": {"concerns": "o", "finding_on": "c", "observed_in": ""}},
                   "object": {"id": "stale"}, "links": {"big": []}});
    let w = execute(&code_of("qw_finding"), &e, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (
            w["payload"]["ref"].clone(),
            w["title"].clone(),
            w["object"].clone()
        ),
        (json!("WEB-08:1:RS1:p"), json!("WEB-08 · X"), json!(null))
    );
    let written = json!({"object": {"id": "e1"}, "link_targets": w["link_targets"].clone()});
    let l = execute(&code_of("qw_links"), &written, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(l["concerns"], json!({"source_id": "e1", "target_id": "o"}));
    assert_eq!(l["finding_on"]["target_id"], "c");
    assert!(l.get("observed_in").is_none());
}

/// `crm` (crm.md D450): one activity per step of the plan, due on the
/// start day plus the step's day, across month and leap-year ends.
#[test]
fn follow_up_steps_become_activities_due_on_their_day() {
    let act = |day0: &str, day: i64| {
        let msg = json!({
            "payload": {"day": day, "kind": "mail", "instruction": "Follow up", "active": true},
            "object": {"id": "s1", "title": "D3"},
            "opp": {"id": "o1", "name": "Acme 2027", "context": "Account: Acme", "day0": day0}
        });
        execute(&code_in(CRM, "crm_cadence_activity"), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let r = act("2026-10-30", 3);
    assert_eq!(r["payload"]["due_on"], "2026-11-02");
    assert_eq!(r["payload"]["ref"], "cadence:o1:s1");
    assert_eq!(r["payload"]["state"], "to_do");
    assert_eq!(r["title"], "D3 · Acme 2027", "the step's own title");
    assert_eq!(act("2028-02-27", 2)["payload"]["due_on"], "2028-02-29");
    assert_eq!(act("2026-12-31", 14)["payload"]["due_on"], "2027-01-14");
    assert_eq!(act("2026-01-01", 0)["payload"]["due_on"], "2026-01-01");
    let off = json!({"payload": {"day": 1, "kind": "call", "active": false}, "object": {"id": "s"}, "opp": {"id": "o", "name": "T", "context": "", "day0": "2026-01-01"}});
    assert!(execute(&code_in(CRM, "crm_cadence_activity"), &off, 2000)
        .unwrap()
        .return_json
        .is_none());
}

#[test]
fn a_plan_never_starts_when_every_person_objected() {
    let msg = |opposed: bool| {
        json!({
            "payload": {"stage": "qualification"},
            "object": {"id": "o1", "title": "Acme 2027"},
            "today": "2026-10-26",
            "links": {
                "involved_in": [{"direction": "in", "attributes": {"role": "decision_maker"},
                              "other": {"id": "p1", "type": "person", "title": "A",
                                        "properties": if opposed { json!({"opposed_on": "2026-10-01"}) } else { json!({}) }}}],
                "opportunity_with": [{"direction": "out", "other": {"id": "a", "type": "organization", "title": "Acme", "properties": {}}}]
            }
        })
    };
    let r = execute(&code_in(CRM, "crm_cadence_start"), &msg(false), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r[0]["payload"]["follow_up_started_on"], "2026-10-26");
    assert_eq!(
        r[1]["opp"]["context"],
        "Account: Acme · contacts: decision_maker"
    );
    assert_eq!(r[1]["opp"]["day0"], "2026-10-26");
    let r = execute(&code_in(CRM, "crm_cadence_start"), &msg(true), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r[0]["object_id"], "o1");
    assert!(r[1].is_null(), "marked, no activity");
}

#[test]
fn missing_criteria_follow_the_stage_and_valid_links() {
    let crit = |id: &str, title: &str, stage: &str, order: i64| json!({"id": id, "title": title, "properties": {"stage": stage, "order": order, "active": true}});
    let msg = |stage: &str, current: Value| {
        json!({
            "payload": {"stage": stage, "missing_criteria": current},
            "object": {"id": "o1", "title": "Acme"},
            "criteria": [crit("c2", "Budget", "qualification", 2), crit("c1", "Pain", "discovery", 1), crit("c3", "Decision maker", "proposal", 3)],
            "links": {"qualified_on": [{"direction": "out", "attributes": {"status": "valid"}, "other": {"id": "c1"}},
                                   {"direction": "out", "attributes": {"status": "partial"}, "other": {"id": "c2"}}]}
        })
    };
    let r = execute(
        &code_in(CRM, "crm_missing"),
        &msg("qualification", json!([])),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(r["payload"]["missing_criteria"], json!(["Budget"]));
    let r = execute(
        &code_in(CRM, "crm_missing"),
        &msg("negotiation", json!([])),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(
        r["payload"]["missing_criteria"],
        json!(["Budget", "Decision maker"])
    );
    assert!(
        execute(
            &code_in(CRM, "crm_missing"),
            &msg("qualification", json!(["Budget"])),
            2000
        )
        .unwrap()
        .return_json
        .is_none(),
        "unchanged: no write"
    );
}

#[test]
fn an_opportunity_without_activity_counts_from_its_stage() {
    let run = |props: serde_json::Value| {
        let msg = json!({"now": "2026-11-01T08:00:00Z", "object": {"id": "o1"}, "payload": props});
        let r = execute(&code_in(CRM, "crm_init"), &msg, 2000).unwrap();
        r.return_json.unwrap()["payload"]["last_activity"].clone()
    };
    assert_eq!(
        run(json!({"stage": "proposal", "stage_entered_on": "2026-03-02"})),
        "2026-03-02T00:00:00Z"
    );
    assert_eq!(run(json!({"stage": "proposal"})), "2026-11-01T08:00:00Z");
}

#[test]
fn a_done_activity_only_moves_the_last_activity_forward() {
    let msg = |last: &str| {
        json!({
            "payload": {"state": "done", "done_at": "2026-10-20T09:00:00Z"},
            "object": {"id": "a1", "title": "Appel"},
            "now": "2026-10-26T08:00:00Z",
            "links": {"activity_on": [{"direction": "out", "other": {"id": "o1", "type": "opportunity", "title": "Acme", "properties": {"last_activity": last}}}]}
        })
    };
    let r = execute(
        &code_in(CRM, "crm_report"),
        &msg("2026-10-01T00:00:00Z"),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(r[0]["payload"]["last_activity"], "2026-10-20T09:00:00Z");
    assert_eq!(r[0]["object_id"], "o1");
    assert_eq!(r[1]["payload"]["reported"], true);
    let r = execute(
        &code_in(CRM, "crm_report"),
        &msg("2026-10-25T00:00:00Z"),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert!(r[0].is_null(), "an older activity never moves it back");
}

#[test]
fn my_day_lists_due_activities_and_dormant_opportunities() {
    let msg = json!({
        "dues": [{"title": "mail D3 · Acme", "properties": {"due_on": "2026-10-26"}}],
        "dormant": [{"title": "Beta 2027", "properties": {"last_activity": "2026-09-30T10:00:00Z"}}],
        "payload": [{"title": "Gamma · Lee", "properties": {"received_on": "2026-10-25", "source_detail": "Global Industrie"}}]
    });
    let r = execute(&code_in(CRM, "crm_day"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["digest"]["count"], 3);
    let text = r["digest"]["text"].as_str().unwrap();
    assert!(
        text.contains("2026-10-26 mail D3 · Acme")
            && text.contains("Beta 2027 (last activity 2026-09-30)")
            && text.contains("New leads:\n- Gamma · Lee (2026-10-25 · Global Industrie)"),
        "{text}"
    );
    let empty = json!({"dues": [], "dormant": [], "payload": []});
    assert!(execute(&code_in(CRM, "crm_day"), &empty, 2000)
        .unwrap()
        .return_json
        .is_none());
}

/// `crm` « mails received » (mail.md D462–D463): the correspondent of a
/// trusted forward, authentication deciding between a link and a proposal.
#[test]
fn a_mail_is_filed_under_its_correspondent() {
    let mail = |forward_trusted: bool, dmarc: &str| {
        json!({"payload": {
            "message_id": "<m1@x>", "subject": "Fwd: Quote", "text": "Hello", "date": "2026-10-26T09:00:00+00:00",
            "from": {"address": "Bob@Example.com"}, "auth": {"spf": "pass", "dkim": "none", "dmarc": dmarc},
            "automatic": false, "from_pnex": false,
            "forwarded": {"from": {"address": "Elodie@Acme.fr"}, "subject": "Quote line 3", "trusted": forward_trusted}
        }})
    };
    let r = execute(&code_in(CRM, "crm_mail_prep"), &mail(true, "pass"), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["addr"], "elodie@acme.fr");
    assert_eq!(r["mail"]["subject"], "Quote line 3");
    assert_eq!(r["mail"]["trusted"], true);
    let r = execute(&code_in(CRM, "crm_mail_prep"), &mail(false, "fail"), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        r["addr"], "bob@example.com",
        "an untrusted forward stays with its sender"
    );
    assert_eq!(r["mail"]["trusted"], false);
    let auto = json!({"payload": {"automatic": true, "from": {"address": "a@b.fr"}}});
    assert!(execute(&code_in(CRM, "crm_mail_prep"), &auto, 2000)
        .unwrap()
        .return_json
        .is_none());

    let linked = |trusted: bool| json!({"object": {"id": "act"}, "person": {"id": "p1"}, "opportunities": ["o1"], "mail": {"trusted": trusted, "subject": "Quote"}});
    let r = execute(&code_in(CRM, "crm_mail_link"), &linked(true), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        r[0]["payload"],
        json!([{"source_id": "act", "target_id": "p1"}, {"source_id": "act", "target_id": "o1"}])
    );
    assert!(r[1].is_null());
    let r = execute(&code_in(CRM, "crm_mail_link"), &linked(false), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert!(r[0].is_null());
    assert_eq!(r[1]["payload"][1]["confidence"], 40);

    let opp = |id: &str, stage: &str| json!({"direction": "out", "other": {"id": id, "type": "opportunity", "properties": {"stage": stage}}});
    let act = json!({"object": {"id": "p1"}, "links": {"involved_in": [opp("o1", "proposal"), opp("o2", "lost")]},
        "mail": {"message_id": "<m1@x>", "subject": "Quote", "text": "Hello", "date": "2026-10-26T13:35:00+00:00"}});
    let r = execute(&code_in(CRM, "crm_mail_activity"), &act, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (
            r["payload"]["ref"].clone(),
            r["payload"]["direction"].clone(),
            r["person"]["id"].clone()
        ),
        (json!("mail:<m1@x>"), json!("inbound"), json!("p1"))
    );
    // Only the open opportunity; the mail date moves its last activity.
    assert_eq!(r["opportunities"], json!(["o1"]));
    assert_eq!(r["payload"]["done_at"], "2026-10-26T13:35:00+00:00");
    assert!(r["payload"].get("reported").is_none());
}

/// An unknown sender from an own domain is proposed under the account
/// whose website has that domain; a webmail never is.
#[test]
fn an_unknown_sender_is_proposed_under_the_account_of_its_domain() {
    let mail =
        json!({"message_id": "<m2@x>", "subject": "Quote", "text": "Hello", "trusted": true});
    let q = |found: serde_json::Value, addr: &str| json!({"payload": found, "addr": addr, "mail": mail});
    let r = execute(
        &code_in(CRM, "crm_mail_domain"),
        &q(json!([]), "new@acme.fr"),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(r["domain"], "acme.fr");
    for (found, addr) in [
        (json!([{"id": "p1"}]), "known@acme.fr"),
        (json!([]), "someone@gmail.com"),
    ] {
        assert!(
            execute(&code_in(CRM, "crm_mail_domain"), &q(found, addr), 2000)
                .unwrap()
                .return_json
                .is_none()
        );
    }
    let opp = |id: &str, stage: &str| json!({"direction": "in", "other": {"id": id, "type": "opportunity", "properties": {"stage": stage}}});
    let acc = json!({"object": {"id": "org1"}, "links": {"opportunity_with": [opp("o1", "proposal"), opp("o2", "won")]},
        "mail": mail, "domain": "acme.fr"});
    let r = execute(&code_in(CRM, "crm_mail_account"), &acc, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (r["person"]["id"].clone(), r["opportunities"].clone()),
        (json!("org1"), json!(["o1"]))
    );
    let mut linked = r.clone();
    linked["object"] = json!({"id": "act"});
    let r = execute(&code_in(CRM, "crm_mail_link"), &linked, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert!(
        r[0].is_null(),
        "a domain match is never linked on its own, even trusted"
    );
    assert_eq!(r[1]["payload"][0]["evidence"]["domain"], "acme.fr");
}

/// `crm` « meetings received » (D484): an invitation becomes a meeting
/// keyed by its UID, each address once, a reply is ignored, and
/// authentication decides between a participation and a proposal.
#[test]
fn an_invitation_becomes_a_meeting_with_its_people() {
    let mail = |method: &str, dmarc: &str| {
        json!({"payload": {
            "subject": "Invitation: Review", "auth": {"spf": "pass", "dkim": "pass", "dmarc": dmarc},
            "invitation": {"uid": "m1@acme.fr", "method": method, "summary": "Quote review",
                "start": "2026-10-27T20:00:00+01:00", "location": "Teams",
                "organizer": {"address": "Elodie@Acme.fr"},
                "attendees": [{"address": "alice@example.com"}, {"address": "elodie@acme.fr"}]}
        }})
    };
    let prep = code_in(CRM, "crm_meeting_prep");
    let r = execute(&prep, &mail("REQUEST", "pass"), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        r["payload"],
        json!({"invitation_uid": "m1@acme.fr", "purpose": "Quote review", "status": "planned",
            "date": "2026-10-27T20:00:00+01:00", "place": "Teams"})
    );
    assert_eq!(
        r["addresses"],
        json!(["elodie@acme.fr", "alice@example.com"])
    );
    assert_eq!(r["trusted"], true);
    let r = execute(&prep, &mail("CANCEL", "fail"), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (r["payload"]["status"].clone(), r["trusted"].clone()),
        (json!("cancelled"), json!(false))
    );
    for m in [
        mail("REPLY", "pass"),
        json!({"payload": {"subject": "Hello"}}),
    ] {
        assert!(execute(&prep, &m, 2000).unwrap().return_json.is_none());
    }

    let r = execute(
        &code_in(CRM, "crm_meeting_participants"),
        &json!({"object": {"id": "m1", "title": "meeting · Review"}, "addresses": ["a@x.fr", "b@y.fr"]}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(
        r["payload"],
        json!([{"address": "a@x.fr"}, {"address": "b@y.fr"}])
    );
    assert_eq!(r["meeting"]["id"], "m1");

    let found = |trusted: bool| json!({"object": {"id": "p1"}, "meeting": {"id": "m1"}, "trusted": trusted});
    let link = code_in(CRM, "crm_meeting_link");
    let r = execute(&link, &found(true), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        r[0]["payload"],
        json!({"source_id": "p1", "target_id": "m1"})
    );
    assert!(r[1].is_null());
    let r = execute(&link, &found(false), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert!(r[0].is_null());
    assert_eq!(r[1]["payload"]["confidence"], 40);
    assert_eq!(
        r[1]["payload"]["evidence"],
        json!({"reason": "sender not authenticated"}),
        "a proposal outlives an erasure: no purpose in it"
    );
}

/// A reference programme and a partner's (fictitious, partners.md
/// D419), as their documents read.
const REFERENCE_TEXT: &str = "Programme de référence\n\
Cadrer le projet de référencement naturel (C1) (2h)\n\
- Fixer la cible et les objectifs du site.\n\
- Choisir une stratégie de référencement.\n\
- Lister les ressources à mobiliser : outils, intervenants internes et externes.\n\
- Estimer le budget.\n\
- Relier le référencement à la stratégie globale de communication.\n\
Réaliser un audit des intentions de recherches de sa cible (C2) (4h)\n\
- Repérer les intentions de recherches pertinentes au regard de la stratégie.\n\
- Outils et méthodes pour conduire un audit d'intentions de recherches.\n\
Optimiser les différents contenus web de son site (C3) (6h)\n\
- Balises title et meta.\n\
- Contenus, images, vidéos et fichiers joints.\n\
- Adresses URL, navigation et maillage interne.\n\
- Usage mobile et temps de chargement.\n\
- Sobriété et sécurité numérique.\n\
- Suivi de l'indexation du site.\n\
- Mettre en place une veille.\n\
Elaborer une stratégie éditoriale orientée référencement (C4) (4h)\n\
- Rédiger une charte éditoriale.\n\
- Planifier un calendrier de publication des contenus.\n\
- Structurer un contenu performant pour le référencement.\n\
- Cohérence sémantique des contenus.\n\
- Réduire l'impact environnemental des contenus.\n\
- Accessibilité des contenus.\n\
Mettre en place une stratégie de netlinking (C5) (3h)\n\
- Les indicateurs de popularité.\n\
- Identifier les sites partenaires utiles au référencement.\n\
- Mettre en place et suivre les partenariats.\n\
Auditer les résultats de sa stratégie de référencement naturel (C6) (2h)\n\
- Auditer les performances du référencement : indicateurs et outils de contrôle.\n\
- Identifier les points bloquants et proposer des axes d'amélioration.\n\
- Suivre les retombées et mesurer le ROI dans un tableau de bord.\n";

const PARTNER_TEXT: &str = "OF EXEMPLE — programme\n\
Chapitre 01 : Cadrer le projet et auditer les intentions de recherche (2 h)\n\
Parties répondant à C1 :\n\
- Votre cible, vos objectifs et votre stratégie.\n\
- Les ressources : outils, intervenants internes et externes.\n\
- Votre budget.\n\
Atelier : la note de cadrage du projet.\n\
Chapitre 02 : Cadrer le projet et auditer les intentions de recherche (2 h)\n\
- Repérer les intentions de recherche pertinentes pour la stratégie.\n\
- Outils et méthodes pour mener l'audit.\n\
Atelier : audit des intentions de recherche de la cible, avec des outils adaptés au budget.\n\
Chapitre 03 : Optimiser les différents contenus web de son site (5 h)\n\
- Title, meta, contenus, images et vidéos.\n\
- URL, navigation et maillage interne.\n\
- Mobile, temps de chargement, indexation.\n\
- Sobriété et sécurité numérique.\n\
- Mettre en place une veille.\n\
Chapitre 04 : Élaborer une stratégie éditoriale orientée référencement (3 h)\n\
- Une charte éditoriale.\n\
- Un calendrier de publication.\n\
- Structurer un contenu performant et sémantiquement cohérent.\n\
- Impact environnemental et accessibilité des contenus.\n\
Chapitre 5 complémentaire : Robots d'indexation et réponses générées (2 h)\n\
- Lire son fichier robots.txt agent par agent.\n\
- Écrire des passages courts, réponse en tête.\n\
- Intertitres en questions, chiffres datés et sourcés.\n\
Chapitre 06 : Netlinking et présence hors site (5 h)\n\
- Lire les indicateurs de popularité et identifier les sites.\n\
- Être cité dans les comparatifs, forums, annuaires et avis.\n\
- Relations presse et netlinking classique.\n\
Chapitre 07 : Auditer les résultats de sa stratégie de référencement naturel (2 h)\n\
- Auditer les performances avec les bons indicateurs et outils.\n\
- Identifier les points bloquants et les axes d'amélioration.\n\
- Suivre les retombées et le ROI.\n";

fn cross_table_msg(role: &str, text: &str, programmes: serde_json::Value) -> serde_json::Value {
    let skills: Vec<serde_json::Value> = (1..=6)
        .map(|i| json!({"id": format!("k{i}"), "ref": format!("RS0101-C{i}"), "label": format!("Competency {i}")}))
        .collect();
    json!({
        "syllabus": {"id": format!("s-{role}"), "ref": format!("RS0101:{role}"), "role": role, "title": role,
                     "props": {"role": role},
                     "cert": {"id": "c1", "code": "RS0101", "title": "Piloter le référencement d'un site"},
                     "org": {"id": "org-1", "siren": "100000009", "title": "OF EXEMPLE"}},
        "text": text, "skills": skills, "payload": programmes,
        "now": "2026-10-28T09:00:00+00:00"
    })
}

#[test]
fn cross_table_reads_the_pilot_like_a_human() {
    let code = code_of("qw_cross_table");
    // The reference first: its modules quote their competency.
    let reference = execute(
        &code,
        &cross_table_msg("reference", REFERENCE_TEXT, json!([])),
        5000,
    )
    .unwrap()
    .return_json
    .unwrap();
    let mods = reference["modules"].as_array().unwrap();
    assert_eq!(mods.len(), 6, "{reference}");
    assert_eq!(mods[1]["payload"]["hours"], json!(4.0));
    assert_eq!(mods[1]["covers"][0]["skill_id"], "k2");
    assert_eq!(
        mods[1]["covers"][0]["attributes"]["matched_by"],
        "code_cited"
    );
    assert!(reference.get("workbook").is_none());
    // The partner, against the reference modules as stored.
    let module_of: Vec<serde_json::Value> = mods
        .iter()
        .map(|m| json!({"direction": "in", "other": {"id": "m", "title": "", "properties": m["payload"]}}))
        .collect();
    let programmes = json!([{"id": "s-reference", "title": "ref", "properties": {"role": "reference"},
                             "links": {"module_of": module_of}}]);
    let out = execute(
        &code,
        &cross_table_msg("partner", PARTNER_TEXT, programmes),
        5000,
    )
    .unwrap()
    .return_json
    .unwrap();
    let covers = |rank: usize| -> Vec<String> {
        out["modules"][rank]["covers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["skill_id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(covers(0), vec!["k1"], "chapter 1 quotes C1");
    assert_eq!(
        covers(1),
        vec!["k2"],
        "chapter 2 by its words: {}",
        out["modules"][1]
    );
    assert_eq!(
        covers(4),
        Vec::<String>::new(),
        "chapter 5 is outside the framework"
    );
    assert_eq!(
        covers(5),
        vec!["k5"],
        "chapter 6 by its words: {}",
        out["modules"][5]
    );
    let mut found: Vec<String> = out["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["props"]["ref"].as_str().unwrap().to_string())
        .collect();
    found.sort();
    assert_eq!(
        found,
        vec![
            "PROG-02:100000009:RS0101:C2",
            "PROG-02:100000009:RS0101:C3",
            "PROG-02:100000009:RS0101:C4",
            "PROG-03:100000009:RS0101:5",
        ],
        "{out}"
    );
    // C3 is matched by its words only: its PROG-02 waits for a human.
    let c3 = out["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["props"]["ref"] == "PROG-02:100000009:RS0101:C3")
        .unwrap();
    assert_eq!(c3["props"]["state"], "to_validate");
    assert_eq!(c3["link_targets"]["observed_in"], "s-partner");
    // The workbook: one row per competency, then the extra chapter.
    let cells = out["workbook"]["sheets"][0]["cells"].as_array().unwrap();
    let at = |r: &str| {
        cells
            .iter()
            .find(|c| c["ref"] == r)
            .map(|c| c["value"].as_str().unwrap().to_string())
            .unwrap_or_default()
    };
    assert!(at("B9").starts_with("C1."), "{}", at("B9"));
    assert!(at("D10").starts_with("Chapitre 02"), "{}", at("D10"));
    assert!(at("E10").contains("2 h in the programme"), "{}", at("E10"));
    assert!(at("D15").starts_with("Chapitre 5"), "{}", at("D15"));
    assert_eq!(out["workbook"]["sheets"][0]["merges"], json!(["B1:E1"]));
}

/// `prospecting_b2b` « cities of profiles » (D1247): the position is kept with the city it
/// was asked for, an unknown city is marked too, and a changed city forgets both.
#[test]
fn a_profile_city_is_located_once_and_forgotten_when_it_changes() {
    let run = |name: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING, name), &msg, 1000)
            .expect(name)
            .return_json
            .expect("a message")
    };
    let asked = run(
        "pl_ask",
        json!({"payload": {"profile_city": "Paris"}, "object": {"id": "p1", "title": "Ana Roy"}}),
    );
    assert_eq!(asked["payload"], "Paris");
    let located = |place: serde_json::Value| {
        let mut msg = asked.clone();
        msg["payload"] = json!({"query": "Paris", "place": place});
        run("pl_located", msg)
    };
    let found = located(json!({"label": "Paris, France", "lat": 48.85, "lon": 2.35}));
    assert_eq!(found["object_id"], "p1");
    assert_eq!(
        found["payload"],
        json!({"profile_city_located": "Paris", "profile_location": {"lat": 48.85, "lon": 2.35}})
    );
    assert_eq!(
        located(json!(null))["payload"],
        json!({"profile_city_located": "Paris", "profile_location": null})
    );
    assert_eq!(
        run("pl_forget", json!({"payload": {"object_id": "p1"}})),
        json!({"object_id": "p1", "payload": {"profile_city_located": null, "profile_location": null}})
    );
}

/// `prospecting_b2b_fr` « new establishments »: a recent site of a followed
/// account is one signal keyed by its SIRET; anyone else's site is none.
#[test]
fn a_new_site_of_a_followed_account_is_a_signal() {
    let site = |status: &str| {
        json!({
            "payload": {"siret": "10000000900011", "created_on": "2026-10-20"},
            "object": {"id": "pin"},
            "links": {"establishment_of": [{"direction": "out", "other": {
                "id": "acme", "title": "ACME", "properties": {"account_status": status}}}]}
        })
    };
    let code = code_in(PROSPECTING_FR, "pe_signal");
    let r = execute(&code, &site("customer"), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"]["ref"], "siret:10000000900011");
    assert_eq!(r["payload"]["kind"], "new_establishment");
    assert_eq!(r["payload"]["date"], "2026-10-20");
    assert_eq!(r["account"], "acme");
    assert_eq!(r["title"], "New site · ACME");
    let ignored = execute(&code, &site("excluded"), 2000).unwrap().return_json;
    assert!(
        ignored.is_none_or(|v| v.is_null()),
        "not a followed account"
    );
}

/// `crm` « target progress » (crm.md D725): in the currency of
/// the target, the others counted apart, never converted.
#[test]
fn a_target_gets_its_progress_without_converting_currencies() {
    let code = code_in(CRM, "crm_target_figures");
    let msg = json!({
        "payload": {"groups": [{"values": {"total": {"by_currency": {"EUR": 2500.0, "USD": 900.0}}}}]},
        "object": {"id": "t1"},
        "target": {"amount": {"amount": 10000.0, "currency": "EUR"}},
    });
    let r = execute(&code, &msg, 2000).unwrap().return_json.unwrap();
    assert_eq!(r["object_id"], "t1");
    let p = &r["payload"];
    assert_eq!(
        p["won_amount"],
        json!({"amount": 2500.0, "currency": "EUR"})
    );
    assert_eq!(p["reached"].as_f64(), Some(25.0), "{r}");
    assert_eq!(p["other_currency_wins"].as_i64(), Some(1), "{r}");

    // No new version when nothing moved.
    let mut same = msg.clone();
    for (k, v) in p.as_object().unwrap() {
        same["target"][k] = v.clone();
    }
    assert!(execute(&code, &same, 2000)
        .unwrap()
        .return_json
        .is_none_or(|v| v.is_null()));

    // No win at all, and no division by zero.
    let none = json!({"payload": {"groups": []}, "object": {"id": "t2"}, "target": {"amount": {"amount": 0, "currency": "EUR"}}});
    let r = execute(&code, &none, 2000).unwrap().return_json.unwrap();
    assert_eq!(r["payload"]["reached"].as_f64(), Some(0.0), "{r}");

    // What the server answers when nothing matches: one group, no value.
    let mut empty = msg.clone();
    empty["payload"] = json!({"groups": [{"values": {}}]});
    let r = execute(&code, &empty, 2000).unwrap().return_json.unwrap();
    assert_eq!(r["payload"]["reached"].as_f64(), Some(0.0), "{r}");
}

/// `crm` « replies to follow-ups »: only an incoming activity from the moment
/// the follow-up was done counts.
#[test]
fn only_a_later_incoming_activity_is_a_reply() {
    let follow_up = json!({
        "payload": {"done_at": "2026-03-10T10:00:00Z"},
        "object": {"id": "a1"},
        "links": {
            "activity_on": [{"direction": "out", "other": {"id": "o1", "type": "opportunity"}}],
            "from_step": [{"direction": "out", "other": {"id": "st"}}]
        }
    });
    let prep = code_in(CRM, "crm_reply_prep");
    let r = execute(&prep, &follow_up, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        r["act"],
        json!({"id": "a1", "opp": "o1", "since": "2026-03-10T10:00:00Z"})
    );
    let mut no_step = follow_up.clone();
    no_step["links"]["from_step"] = json!([]);
    assert!(
        execute(&prep, &no_step, 2000)
            .unwrap()
            .return_json
            .is_none_or(|v| v.is_null()),
        "not of the plan"
    );

    let found = code_in(CRM, "crm_reply_found");
    let rows = |direction: &str, at: &str| json!({"act": r["act"], "payload": [{"properties": {"direction": direction, "done_at": at}}]});
    let hit = execute(&found, &rows("inbound", "2026-03-11T08:00:00Z"), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(
        (&hit["payload"]["replied"], &hit["object_id"]),
        (&json!(true), &json!("a1"))
    );
    for miss in [
        rows("inbound", "2026-03-09T08:00:00Z"),
        rows("outbound", "2026-03-11T08:00:00Z"),
    ] {
        assert!(
            execute(&found, &miss, 2000)
                .unwrap()
                .return_json
                .is_none_or(|v| v.is_null()),
            "{miss}"
        );
    }
}

/// `crm` « convert a lead » (crm.md D515): the opportunity keyed by its
/// lead, titled by the company, and every link of the conversion.
#[test]
fn a_converted_lead_becomes_an_opportunity_of_its_account() {
    let msg = json!({
        "payload": {"status": "qualified", "source": "trade_show", "source_detail": "Global Industrie", "company": "Gamma", "email": "lee@gamma.test"},
        "object": {"id": "l1", "title": "Gamma · Lee"},
        "convert": {"organization": "g1", "person": "p1"}
    });
    let r = execute(&code_in(CRM, "crm_lead_convert"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"]["ref"], "lead:l1");
    assert_eq!(r["payload"]["stage"], "discovery");
    assert_eq!(r["payload"]["source_detail"], "Global Industrie");
    assert!(
        r["payload"].get("email").is_none(),
        "no personal data copied"
    );
    assert_eq!(r["title"], "Gamma", "the company, not the contact's name");

    let written = json!({"object": {"id": "o1"}, "lead": r["lead"]});
    let l = execute(&code_in(CRM, "crm_lead_links"), &written, 2000)
        .unwrap()
        .return_json
        .unwrap();
    let pair = |i: usize| {
        (
            l[i]["payload"]["source_id"].clone(),
            l[i]["payload"]["target_id"].clone(),
        )
    };
    assert_eq!(pair(0), (json!("o1"), json!("g1")));
    assert_eq!(pair(1), (json!("o1"), json!("l1")));
    assert_eq!(pair(2), (json!("l1"), json!("g1")));
    assert_eq!(pair(3), (json!("l1"), json!("p1")));
    assert_eq!(pair(4), (json!("p1"), json!("o1")));
    assert_eq!(l[5]["payload"]["status"], "converted");
    assert_eq!(l[5]["object_id"], "l1");
    // The message still holds "title": "Gamma" from the opportunity.
    assert_eq!(l[5]["title"], "Gamma · Lee", "the lead keeps its own title");

    // Without a contact: no contact links, the rest unchanged.
    let alone = json!({"object": {"id": "o1"}, "lead": {"id": "l1", "title": "Lee", "account": "g1", "person": ""}});
    let l = execute(&code_in(CRM, "crm_lead_links"), &alone, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert!(l[3].is_null() && l[4].is_null());
    assert_eq!(l[5]["payload"]["status"], "converted");
}

/// `crm` « quotes and invoices due » (crm.md D517): an overdue invoice is
/// marked and gets one reminder on what it invoices.
#[test]
fn an_overdue_invoice_is_marked_and_reminded() {
    let msg = json!({
        "payload": {"ref": "F-2026-031", "state": "issued", "due_on": "2026-10-20",
                    "amount": {"amount": 1200, "currency": "EUR"}, "paid_amount": {"amount": 400.5, "currency": "EUR"}},
        "object": {"id": "i1", "title": "F-2026-031"},
        "today": "2026-10-29",
        "links": {"invoice_for": [{"direction": "out", "other": {"id": "o1"}}, {"direction": "out", "other": {"id": "g1"}}]}
    });
    let r = execute(&code_in(CRM, "crm_invoice_overdue"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r[0]["payload"]["state"], "overdue");
    assert_eq!(r[0]["object_id"], "i1");
    let p = &r[1]["payload"];
    assert_eq!(p["ref"], "invoice:i1:overdue");
    assert_eq!(
        (p["state"].as_str(), p["due_on"].as_str()),
        (Some("to_do"), Some("2026-10-29"))
    );
    assert_eq!(
        p["content"],
        "Invoice F-2026-031 was due on 2026-10-20: amount 1200 EUR, paid 400.5 EUR."
    );
    assert_eq!(r[1]["about"], json!(["o1", "g1"]));

    let links = execute(
        &code_in(CRM, "crm_about"),
        &json!({"object": {"id": "a1"}, "about": ["o1", "g1"]}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(
        links["payload"][1],
        json!({"source_id": "a1", "target_id": "g1"})
    );
    assert!(execute(
        &code_in(CRM, "crm_about"),
        &json!({"object": {"id": "a1"}, "about": []}),
        2000
    )
    .unwrap()
    .return_json
    .is_none());
}

/// `crm` « drafts to the outbox » (crm.md D522): the draft goes to the
/// people of the opportunity who did not object, keyed by the activity.
#[test]
fn a_mail_draft_goes_to_the_people_who_did_not_object() {
    let email = |v: &str| json!({"direction": "out", "other": {"properties": {"kind": "email", "value": v}}});
    let msg = json!({
        "act": {"id": "a1", "ref": "cadence:o1:s1", "title": "Relance J+3 · Acme 2027", "draft": "Bonjour"},
        "payload": [
            {"properties": {}, "links": {"uses_identifier": [email("Ann@Acme.test"), {"direction": "out", "other": {"properties": {"kind": "phone", "value": "+33"}}}]}},
            {"properties": {"opposed_on": "2026-10-01"}, "links": {"uses_identifier": [email("bob@acme.test")]}},
            {"properties": {}, "links": {"uses_identifier": [email("ann@acme.test")]}}
        ]
    });
    let r = execute(&code_in(CRM, "crm_outbox_mail"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r[0]["payload"]["to"], json!(["ann@acme.test"]));
    assert_eq!(r[0]["payload"]["subject"], "Acme 2027");
    assert_eq!(r[0]["payload"]["key"], "crm:cadence:o1:s1");
    assert!(r[1].is_null());

    let nobody = json!({"act": msg["act"], "payload": [msg["payload"][1]]});
    let r = execute(&code_in(CRM, "crm_outbox_mail"), &nobody, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert!(r[0].is_null());
    assert_eq!(r[1]["payload"]["outbox_mail"], "none");
    assert_eq!(r[1]["object_id"], "a1");
}

/// Press news items (crm.md D539): a model's answer gives a topic,
/// an explicit none dismisses, anything else stays for a human.
#[test]
fn a_press_signal_is_triaged_without_losing_news() {
    let run = |name: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING, name), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap_or(serde_json::Value::Null)
    };
    let p = run(
        "pn_prepare",
        json!({"payload": {"summary": "ACME ouvre une usine", "excerpt": ""},
        "object": {"id": "s1"}, "links": {"item_about": [{"other": {"title": "ACME"}}]}}),
    );
    assert!(
        p["payload"]["text"]
            .as_str()
            .unwrap()
            .contains("Account: ACME"),
        "{p}"
    );
    let kept = run(
        "pn_topic",
        json!({"signal": "s1", "payload": {"text": "new_site"}}),
    );
    assert_eq!(
        (
            kept["payload"]["topic"].as_str(),
            kept["object_id"].as_str()
        ),
        (Some("new_site"), Some("s1"))
    );
    assert!(
        kept["payload"].get("state").is_none(),
        "a human decides: {kept}"
    );
    let off = run(
        "pn_topic",
        json!({"signal": "s1", "payload": {"text": "none"}}),
    );
    assert_eq!(off["payload"]["state"], "dismissed");
    // Off the list (a weak model's "transformation"): kept for a human.
    let odd = run(
        "pn_topic",
        json!({"signal": "s1", "payload": {"text": "transformation"}}),
    );
    assert_eq!(odd["payload"]["topic"], "other");
    assert!(odd["payload"].get("state").is_none(), "{odd}");
}

/// A captured profile (crm.md D538): read once, an objection
/// stops it, what the profile leaves out stays empty, and the company is
/// only proposed, never a person created.
#[test]
fn a_captured_profile_proposes_its_employer() {
    let run = |name: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING_FR, name), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap_or(serde_json::Value::Null)
    };
    let ask = run(
        "pcp_ask",
        json!({"payload": {"profile_to_read": "m1"}, "object": {"id": "p1"}}),
    );
    assert_eq!(
        (ask["payload"]["media_id"].as_str(), ask["person"].as_str()),
        (Some("m1"), Some("p1"))
    );
    assert!(run("pcp_ask", json!({"payload": {"profile_to_read": "m1", "opposed_on": "2026-01-01"}, "object": {"id": "p1"}})).is_null());

    let r = run(
        "pcp_read",
        json!({"person": "p1", "today": "2026-11-02", "payload": {"text":
        "position: Directrice des achats\ncompany: ACME Industrie\ncity: Lyon"}}),
    );
    assert_eq!(
        (
            r[0]["payload"]["name"].as_str(),
            r[0]["payload"]["city"].as_str()
        ),
        (Some("ACME Industrie"), Some("Lyon"))
    );
    assert_eq!(r[0]["position"], "Directrice des achats");
    assert_eq!(r[1]["payload"]["profile_to_read"], "", "read once");
    assert_eq!(r[1]["payload"]["profile_company"], "ACME Industrie");
    assert_eq!(r[1]["object_id"], "p1");
    // The model says nothing, or wraps its answer: still marked read.
    for text in ["company: none\nposition: none", "I cannot read this page."] {
        let r = run(
            "pcp_read",
            json!({"person": "p1", "payload": {"text": text}}),
        );
        assert!(r[0].is_null(), "{text}: {r}");
        assert_eq!(r[1]["payload"]["profile_company"], "");
    }

    // Ambiguous: only the candidates tied at the top go and look for a known one.
    let t = run(
        "pcp_candidates",
        json!({"person": "p1", "company": "GLOBEX", "payload": {"candidates": [
        {"siren": "1", "score": 95}, {"siren": "2", "score": 95}, {"siren": "3", "score": 80}]}}),
    );
    assert_eq!(t["payload"], json!([{"siren": "1"}, {"siren": "2"}]));
    assert_eq!(t["person"], "p1");
    assert!(run(
        "pcp_candidates",
        json!({"person": "p1", "payload": {"candidates": []}})
    )
    .is_null());
    assert!(run(
        "pcp_candidates",
        json!({"person": "p1", "payload": {"candidates": [{"siren": "1", "score": 30}]}})
    )
    .is_null());

    let f = run(
        "pcp_found",
        json!({"person": "p1", "position": "CFO", "today": "2026-11-02",
        "payload": {"siren": "123456789", "query": "ACME", "candidates": [{"name": "ACME SAS"}]}}),
    );
    assert_eq!(
        (f["payload"]["siren"].as_str(), f["title"].as_str()),
        (Some("123456789"), Some("ACME SAS"))
    );
    let l = run(
        "pcp_link",
        json!({"person": "p1", "position": "CFO", "company": "ACME", "object": {"id": "o1"}}),
    );
    assert_eq!(
        (
            l["payload"]["source_id"].as_str(),
            l["payload"]["target_id"].as_str()
        ),
        (Some("o1"), Some("p1"))
    );
    assert_eq!(l["payload"]["attributes"]["position"], "CFO");
    assert_eq!(l["payload"]["evidence"]["on the profile"], "ACME");
}

/// D779: an employee list read by the model gives one list contact per
/// person, about its company (an objection there stops it), and the
/// organization is marked read even when the model names nobody.
#[test]
fn a_captured_employee_list_gives_list_contacts_about_the_company() {
    let run = |name: &str, msg: serde_json::Value| {
        execute(&code_in(PROSPECTING, name), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap_or(serde_json::Value::Null)
    };
    let ask = run(
        "ppl_ask",
        json!({"object": {"id": "o1", "title": "ACME", "properties": {"people_to_read": "m1"}}}),
    );
    assert_eq!(
        (ask["payload"]["media_id"].as_str(), ask["org"].as_str()),
        (Some("m1"), Some("o1"))
    );
    let r = run(
        "ppl_read",
        json!({"org": "o1", "org_title": "ACME", "payload": {"text":
        "Jane Doe | Head of purchasing\n**John Roe** | none\njane doe | Buyer\nnone"}}),
    );
    let people = r[0]["payload"].as_array().unwrap();
    assert_eq!(people.len(), 2, "{r}");
    assert_eq!(people[0]["name"], "Jane Doe");
    assert_eq!(people[0]["properties"]["job_title"], "Head of purchasing");
    assert_eq!(people[0]["properties"]["ref"], "linkedin|o1|jane doe");
    assert_eq!(people[1]["name"], "John Roe");
    assert_eq!(people[1]["properties"]["job_title"], "");
    assert_eq!(r[1]["payload"]["people_to_read"], "", "read once");
    assert_eq!(r[1]["object_id"], "o1");
    let r = run(
        "ppl_read",
        json!({"org": "o1", "payload": {"text": "none"}}),
    );
    assert!(r[0].is_null());
    assert_eq!(r[1]["object_id"], "o1");

    let one = run(
        "ppl_one",
        json!({"org": "o1", "payload": people[0].clone()}),
    );
    assert_eq!(one["title"], "Jane Doe");
    assert_eq!(one["about"], "o1", "an objection at the company stops it");
    // An opposed contact (no object) is not proposed.
    assert!(run("ppl_link", json!({"org": "o1", "object": null})).is_null());
    let l = run("ppl_link", json!({"org": "o1", "object": {"id": "c1"}}));
    assert_eq!(
        (
            l["payload"]["source_id"].as_str(),
            l["payload"]["target_id"].as_str()
        ),
        (Some("c1"), Some("o1"))
    );
}

#[test]
fn a_done_work_order_issues_the_parts_it_used() {
    let msg = |loc: &str, parts: serde_json::Value| {
        json!({
            "payload": {"state": "done", "done_on": "2026-11-10", "stock_location": loc},
            "object": {"id": "w1", "title": "WO-1"},
            "today": "2026-11-12",
            "links": {"uses_part": parts}
        })
    };
    let code = code_in(MAINTENANCE, "maint_issue_parts");
    let parts = json!([
        {"direction": "out", "attributes": {"quantity": 2}, "other": {"id": "p1", "title": "Seal"}},
        {"direction": "out", "attributes": {"quantity": 0}, "other": {"id": "p2", "title": "Bolt"}}
    ]);
    let r = execute(&code, &msg("l1", parts.clone()), 2000)
        .unwrap()
        .return_json
        .unwrap();
    let moves = r[0]["payload"].as_array().expect("moves");
    assert_eq!(moves.len(), 1, "a zero quantity issues nothing: {r}");
    let m = &moves[0]["props"];
    assert_eq!(m["ref"], "wo:w1:p1");
    assert_eq!(m["quantity"].as_f64(), Some(-2.0));
    assert_eq!(
        (&m["location"], &m["moved_on"]),
        (&json!("l1"), &json!("2026-11-10"))
    );
    assert!(r[1].is_null(), "marked only once a movement is written");

    // Parts but no location: the work order waits, unmarked.
    let r = execute(&code, &msg("", parts), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert!(r[0].is_null() && r[1].is_null(), "{r}");

    // No part: marked at once.
    let r = execute(&code, &msg("", json!([])), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r[1]["object_id"], "w1");
    assert_eq!(r[1]["payload"]["stock_issued_on"], "2026-11-12");

    // The mark after a write targets the work order of the movement.
    let r = execute(
        &code_in(MAINTENANCE, "maint_issued_mark"),
        &json!({"payload": {}, "mark": {"work_order": "w1", "today": "2026-11-12"}}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(r["object_id"], "w1");
}

#[test]
fn stock_levels_sum_movements_and_flag_the_reorder_point() {
    let level = |on_hand: f64, min: f64, below: bool| json!({"properties": {"ref": "p1:l1", "on_hand": on_hand, "min_quantity": min, "below_min": below}});
    let msg = |levels: serde_json::Value| {
        json!({
            "levels": levels,
            "payload": {"groups": [
                {"key": ["p1", "l1"], "labels": ["Seal", "Van 3"], "values": {"on_hand": {"value": 1.0}}},
                {"key": ["p2", "l1"], "labels": ["Bolt", "Van 3"], "values": {"on_hand": {"value": 5.0}}},
                {"key": [null, "l1"], "labels": ["", "Van 3"], "values": {"on_hand": {"value": 9.0}}}
            ]}
        })
    };
    let code = code_in(MAINTENANCE, "maint_levels");
    let r = execute(&code, &msg(json!([level(4.0, 2.0, false)])), 2000)
        .unwrap()
        .return_json
        .unwrap();
    let out = r["payload"].as_array().expect("levels");
    assert_eq!(out.len(), 2, "a group without part is skipped: {r}");
    assert_eq!(out[0]["title"], "Seal · Van 3");
    assert_eq!(out[0]["props"]["below_min"], true);
    assert_eq!(out[1]["props"]["ref"], "p2:l1");
    assert_eq!(
        out[1]["props"]["below_min"], false,
        "no reorder point, no flag"
    );

    // Nothing changed for p1: only the new p2 line is written.
    let r = execute(&code, &msg(json!([level(1.0, 2.0, true)])), 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"].as_array().map(Vec::len), Some(1), "{r}");
}

/// crm.md D1147: the labels of a communication reading come from its scores,
/// never from a model; a grid with a missing score gets no label.
#[test]
fn communication_labels_follow_the_scores() {
    let labels = |payload: serde_json::Value| {
        let msg = json!({"payload": payload, "object": {"id": "r1", "title": "Reading"}});
        execute(&code_in(PROSPECTING, "cr_labels"), &msg, 2000)
            .unwrap()
            .return_json
            .unwrap()
    };
    let r = labels(json!({
        "harmonizer": 10, "thinker": 35, "persister": 15, "imaginer": 5, "promoter": 20, "rebel": 15,
        "jung_e": 70, "jung_s": 30, "jung_t": 50, "jung_j": 49.5,
        "disc_d": 20, "disc_i": 60, "disc_s": 10, "disc_c": 10,
        "assertiveness": 80, "responsiveness": 20
    }));
    assert_eq!(r["object_id"], "r1");
    assert_eq!(
        r["payload"],
        json!({"base": "thinker", "jung_type": "entp", "disc_style": "influence", "social_style": "driver"})
    );
    // A tie keeps the first type; a grid with a score missing gets no label.
    let r = labels(json!({
        "harmonizer": 30, "thinker": 30, "persister": 10, "imaginer": 10, "promoter": 10, "rebel": 10,
        "jung_e": 70, "disc_d": 50, "disc_i": 50, "disc_s": 0, "disc_c": 0, "assertiveness": 10
    }));
    assert_eq!(
        r["payload"],
        json!({"base": "harmonizer", "disc_style": "dominance"})
    );
}

/// `contracts` « renewals and notices due » (crm.md D1251): one reminder per
/// pair of ends, the license expired only once its access is over.
#[test]
fn a_license_close_to_its_end_is_reminded_and_expires_after_it() {
    let code = code_in(CONTRACTS, "ct_license_due");
    let run = |payload: serde_json::Value| {
        let msg = json!({
            "payload": payload, "object": {"id": "l1", "title": "Acme · Lyon"}, "today": "2026-12-14",
            "links": {"license_to": [{"direction": "out", "other": {"id": "g1"}}]}
        });
        execute(&code, &msg, 2000).unwrap().return_json
    };

    let r = run(
        json!({"access_end_on": "2026-12-31", "contract_end_on": "2027-05-31", "users_max": 50}),
    )
    .unwrap();
    assert_eq!(r[0]["payload"]["ref"], "license:l1:2026-12-31:2027-05-31");
    assert_eq!(
        r[0]["payload"]["content"],
        "License Acme · Lyon: access ends on 2026-12-31, contract ends on 2027-05-31, 50 users at most. Renew it or close it."
    );
    assert_eq!(r[0]["about"], json!(["g1"]));
    assert!(r[1].is_null(), "still open: {r}");

    // The last day itself still gives access.
    let r = run(json!({"access_end_on": "2026-12-14", "users_unlimited": true, "users_max": 10}))
        .unwrap();
    assert!(r[1].is_null(), "{r}");
    assert!(
        r[0]["payload"]["content"]
            .as_str()
            .unwrap()
            .contains("unlimited users"),
        "{r}"
    );

    let r = run(json!({"access_end_on": "2026-12-13"})).unwrap();
    assert_eq!(
        r[1],
        json!({"payload": {"state": "expired"}, "object_id": "l1"})
    );

    // A contract that is over does not cut an access that goes on.
    let r = run(json!({"contract_end_on": "2026-03-31", "access_end_on": "2026-12-31"})).unwrap();
    assert!(r[1].is_null(), "{r}");
    assert!(run(json!({})).is_none_or(|r| r.is_null()));
}

#[test]
fn a_notice_is_reminded_and_different_ends_are_said_once() {
    let msg = json!({
        "payload": {"notice_by": "2026-12-20", "end_on": "2027-03-31", "renewal": "tacit"},
        "object": {"id": "c1", "title": "Acme framework"}, "today": "2026-12-14",
        "links": {"contract_with": [{"direction": "out", "other": {"id": "g1"}}]}
    });
    let r = execute(&code_in(CONTRACTS, "ct_notice_due"), &msg, 2000)
        .unwrap()
        .return_json
        .unwrap();
    assert_eq!(r["payload"]["ref"], "contract:c1:notice:2026-12-20");
    assert_eq!(r["payload"]["due_on"], "2026-12-20");
    assert_eq!(r["about"], json!(["g1"]));

    let dates = |payload: serde_json::Value| {
        let msg = json!({"payload": payload, "object": {"id": "l1", "title": "L"}});
        execute(&code_in(CONTRACTS, "ct_dates"), &msg, 2000)
            .unwrap()
            .return_json
            .filter(|r| !r.is_null())
    };
    let differ = json!({"access_end_on": "2026-09-30", "contract_end_on": "2027-05-31"});
    assert_eq!(dates(differ).unwrap()["payload"]["dates_differ"], true);
    assert!(dates(json!({"access_end_on": "2026-09-30", "contract_end_on": "2027-05-31", "dates_differ": true})).is_none());
    assert_eq!(
        dates(json!({"access_end_on": "2026-09-30", "contract_end_on": "2026-09-30", "dates_differ": true})).unwrap()["payload"]["dates_differ"],
        false
    );
    assert!(
        dates(json!({"access_end_on": "2026-09-30"})).is_none(),
        "one end unknown: they do not differ"
    );
}

/// `contracts` « clauses of a document » (crm.md D1250): only words that are
/// in the document become a clause.
#[test]
fn a_clause_is_kept_only_with_the_words_of_the_document() {
    let long = "x".repeat(120_000);
    let text = format!("Article 1\n\n{long}\n\nArticle 2");
    let parts = execute(
        &code_in(CONTRACTS, "ct_parts"),
        &json!({"payload": {"text": text}, "contract": {"id": "c1", "title": "Acme framework"}}),
        5000,
    )
    .unwrap()
    .return_json
    .unwrap();
    let parts: Vec<&str> = parts["payload"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap())
        .collect();
    assert!(
        parts.iter().all(|p| p.len() <= 50_000),
        "{:?}",
        parts.iter().map(|p| p.len()).collect::<Vec<_>>()
    );
    assert_eq!(
        parts.concat().matches('x').count(),
        120_000,
        "nothing is lost"
    );
    assert!(parts[0].starts_with("Article 1") && parts[parts.len() - 1].ends_with("Article 2"));

    let source = "Either party may terminate this agreement\nwith a notice of three (3) months.\nThe number of users is unlimited the first year.";
    let answer = "notice | 3 months | Either party may terminate this agreement with a notice of three (3) months.\n\
                  users | unlimited | The number of users is unlimited for ever.\n\
                  - users | none | \"The number of users is unlimited the first year.\"\n\
                  gift | free | The number of users is unlimited the first year.\n\
                  none";
    let r = execute(
        &code_in(CONTRACTS, "ct_clauses"),
        &json!({"payload": {"text": answer}, "source": source, "contract": {"id": "c1", "title": "Acme framework"}, "ai": {"model": "m"}}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    let got = r["payload"].as_array().unwrap();
    assert_eq!(
        got.len(),
        2,
        "made-up words and unknown kinds are dropped: {r}"
    );
    assert_eq!(got[0]["properties"]["value"], "3 months");
    assert_eq!(got[1]["properties"]["kind"], "users");
    assert!(got[1]["properties"].get("value").is_none());

    let one = execute(
        &code_in(CONTRACTS, "ct_clause"),
        &json!({"payload": got[0], "contract": r["contract"], "ai": r["ai"]}),
        2000,
    )
    .unwrap()
    .return_json
    .unwrap();
    assert_eq!(
        one["links"],
        json!([{"link_type": "clause_of", "target_id": "c1"}])
    );
    assert_eq!(one["ai"]["model"], "m");
}
