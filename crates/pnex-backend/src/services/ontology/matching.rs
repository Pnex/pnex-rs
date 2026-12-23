//! Which other records stand for the same real entity (ontology-identity.md D1405): the clues a type
//! declares, weighed between one object and the others, become `same_as` proposals. The engine
//! knows no trade: what a clue means is data of a pack.

use std::collections::{BTreeMap, HashMap, HashSet};

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::clue::{Clue, ClueOn, ClueWeight};
use pnex_core::ontology::flow::{IdentityMatchConfig, MatchOutcome, MatchPair, MatchReport};
use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
use pnex_core::ontology::schema::Classification;
use pnex_core::ontology::{
    roles, ObjectTypeDef, PropertyKind, CASE_LEGAL_BASIS, CASE_STATUS, IDENTITY_REASON,
    REL_INVOLVES, REL_IN_CASE, REL_SAME_AS,
};
use pnex_core::resources::KIND_MAP_PIN;
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::query::rows_timed;
use super::{
    cases, identity, invalid, links, objects, proposals, schema, Actor, OrgSchema, Result,
};

/// A clue shared by more entities than this says nothing (the phone of a switchboard).
const COMMON_MAX: usize = 10;
/// Records read per shared clue; past it the clue is a common one.
const HOLDERS_MAX: usize = 200;
/// Most proposals of one run, the best first.
const PROPOSED_MAX: usize = 20;
/// Other records weighed in one run, the best first.
const WEIGHED_MAX: usize = 200;
/// Names, then dated places, read per record, the latest first.
const NAMES_MAX: i64 = 20;
const STAYS_MAX: i64 = 200;
/// Two names this alike, word order aside, are close.
const NAME_NEAR: f64 = 0.85;
/// Two places farther apart than this are distant.
const FAR_M: f64 = 50_000.0;

/// What says that one other record is, or is not, the same entity.
#[derive(Default)]
struct Hits {
    strong: Vec<String>,
    weak: Vec<String>,
    against: Vec<String>,
    /// What both share, by clue: the same text from either end.
    why: BTreeMap<usize, Vec<String>>,
}

impl Hits {
    fn add(&mut self, i: usize, c: &Clue, why: String) {
        let key = match c.key.as_str() {
            "" => "name".to_string(),
            k => k.to_string(),
        };
        match c.weight {
            ClueWeight::Strong => self.strong.push(key),
            ClueWeight::Weak => self.weak.push(key),
            ClueWeight::Against => self.against.push(key),
        }
        self.why.entry(i).or_default().push(why);
    }

    fn enough(&self) -> bool {
        !self.strong.is_empty() || self.weak.len() >= 2
    }

    fn rank(&self) -> (usize, usize) {
        (self.strong.len(), self.weak.len())
    }

    fn confidence(&self) -> f64 {
        let more = (self.strong.len() + self.weak.len()) as f64;
        match self.strong.is_empty() {
            true => (50.0 + 10.0 * more).min(80.0),
            false => (87.0 + 3.0 * more).min(99.0),
        }
    }

    fn reason(mut self) -> String {
        self.why.values_mut().for_each(|w| w.sort());
        let all: Vec<String> = self.why.into_values().flatten().collect();
        all.join("; ").chars().take(2000).collect()
    }
}

/// An open `same_as` proposal of the object.
struct Open {
    id: Uuid,
    other: Uuid,
    reason: String,
    /// Filed by this flow: it may withdraw it.
    own: bool,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// A name ready to be compared: its words as written, then sorted.
struct Name {
    /// Absent for a sensitive one: it is never shown.
    text: Option<String>,
    plain: String,
    sorted: String,
}

impl Name {
    fn new(s: &str, class: Classification) -> Self {
        let folded = pnex_core::fold::fold(s);
        let mut w: Vec<&str> = folded
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let plain = w.join(" ");
        w.sort_unstable();
        Self {
            text: (class != Classification::Sensitive).then(|| s.to_string()),
            sorted: w.join(" "),
            plain,
        }
    }

    /// Same words in any order, up to a few letters.
    fn close(&self, o: &Name) -> bool {
        if self.plain.is_empty() || o.plain.is_empty() {
            return false;
        }
        let near = |x: &str, y: &str| strsim::normalized_damerau_levenshtein(x, y) >= NAME_NEAR;
        self.sorted == o.sorted || near(&self.plain, &o.plain) || near(&self.sorted, &o.sorted)
    }

    /// The text of two names, the same from either end.
    fn both(&self, o: &Name) -> String {
        let (Some(a), Some(b)) = (&self.text, &o.text) else {
            return "≈ name".into();
        };
        match a.cmp(b) {
            std::cmp::Ordering::Equal => format!("= {a}"),
            std::cmp::Ordering::Less => format!("{a} ≈ {b}"),
            std::cmp::Ordering::Greater => format!("{b} ≈ {a}"),
        }
    }
}

/// `reason` is classified personal: a sensitive value is named by its key only.
fn shown(c: Classification, text: &str, key: &str) -> String {
    match c {
        Classification::Sensitive => format!("= {key}"),
        _ if text.is_empty() => format!("= {key}"),
        _ => format!("= {text}"),
    }
}

/// Weighs the clues between `id` and the other objects of its type, files what they propose
/// and withdraws what no longer holds.
pub async fn run(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    config: &IdentityMatchConfig,
    id: Uuid,
) -> Result<MatchReport> {
    let s = schema(db, org_id).await?;
    let def = s
        .object_type(&config.object_type)
        .ok_or_else(|| invalid("object_type", FIELD_INVALID))?;
    let me = objects::find(db, org_id, id).await?;
    if me.type_key != def.key {
        return Err(invalid("object_id", FIELD_INVALID));
    }
    let open = open_of(db, org_id, actor, id).await?;
    let mut report = MatchReport {
        object_id: id.to_string(),
        pairs: Vec::new(),
    };
    let alive = me.valid_to.is_none() && me.erased_at.is_none();
    let shared = match alive {
        true => shared(db, &s, org_id, &me).await?,
        false => Vec::new(),
    };

    // The groups of everyone met: a clue counts entities, not records.
    let mut ids: Vec<Uuid> = shared.iter().flat_map(|h| h.2.iter().copied()).collect();
    ids.extend(open.iter().map(|o| o.other));
    ids.push(id);
    ids.sort_unstable();
    ids.dedup();
    let groups = identity::keys(db, org_id, &ids, None, None, |_| false).await?;
    let entity = |x: &Uuid| groups.get(x).cloned().unwrap_or_else(|| x.to_string());
    let mine = entity(&id);

    let mut found: HashMap<Uuid, Hits> = open
        .iter()
        .filter(|o| o.own)
        .map(|o| (o.other, Hits::default()))
        .collect();
    for (i, why, holders) in &shared {
        let others: HashSet<String> = holders.iter().map(entity).filter(|e| *e != mine).collect();
        if holders.len() > HOLDERS_MAX || others.len() > COMMON_MAX {
            continue;
        }
        for h in holders.iter().filter(|h| entity(h) != mine) {
            found
                .entry(*h)
                .or_default()
                .add(*i, &def.clues[*i], why.clone());
        }
    }
    // The other records of those entities: one of them may say the opposite.
    let met: HashSet<String> = found.keys().map(entity).collect();
    for (x, e) in groups.iter().filter(|(_, e)| met.contains(*e)) {
        if *e != mine {
            found.entry(*x).or_default();
        }
    }
    // Two people are compared only inside a case whose processing basis is declared (K38).
    if cases::has_role(&s, &def.key, roles::PERSON) {
        let together = same_case(db, org_id, id).await?;
        found.retain(|x, _| together.contains(x));
    }
    if found.len() > WEIGHED_MAX {
        let mut best: Vec<(Uuid, Hits)> = found.into_iter().collect();
        best.sort_by(|(a, x), (b, y)| y.rank().cmp(&x.rank()).then(a.cmp(b)));
        best.truncate(WEIGHED_MAX);
        found = best.into_iter().collect();
    }
    if alive {
        weigh(db, &s, org_id, &me, &mut found).await?;
    }
    // An open proposal of this flow about a record no longer compared is taken back below.
    for o in open.iter().filter(|o| o.own) {
        found.entry(o.other).or_default();
    }

    // What one record says against holds for its whole entity.
    let mut against: HashMap<String, Vec<String>> = HashMap::new();
    for (x, h) in found.iter().filter(|(_, h)| !h.against.is_empty()) {
        against
            .entry(entity(x))
            .or_default()
            .extend(h.against.clone());
    }
    let mut ranked: Vec<(Uuid, Hits)> = found.into_iter().collect();
    ranked.sort_by(|(a, x), (b, y)| y.rank().cmp(&x.rank()).then(a.cmp(b)));
    let mut seen = HashSet::new();
    let mut proposed = 0;
    for (other, hits) in ranked {
        let waiting = open.iter().find(|o| o.other == other);
        let own = waiting.filter(|o| o.own);
        let mut pair = MatchPair {
            object_id: other.to_string(),
            outcome: MatchOutcome::Withdrawn,
            proposal_id: own.map(|o| o.id.to_string()),
            strong: hits.strong.clone(),
            weak: hits.weak.clone(),
            against: hits.against.clone(),
        };
        let theirs = entity(&other);
        let contradicted = against.get(&theirs);
        if !hits.enough() || contradicted.is_some() {
            if let Some(keys) = contradicted {
                pair.outcome = MatchOutcome::Contradicted;
                pair.against = keys.clone();
            }
            if let Some(o) = own {
                let reason = match contradicted {
                    Some(keys) => format!("contradicted: {}", keys.join(", ")),
                    None => "clues-gone".to_string(),
                };
                withdraw(db, org_id, o.id, &reason).await?;
            }
            if own.is_some() || (contradicted.is_some() && hits.enough()) {
                report.pairs.push(pair);
            }
            continue;
        }
        // One pair per entity, the one with the most clues.
        if theirs == mine || !seen.insert(theirs.clone()) || proposed == PROPOSED_MAX {
            continue;
        }
        let of = |e: &String, alone: Uuid| -> Vec<Uuid> {
            let mut g: Vec<Uuid> = groups
                .iter()
                .filter(|(_, k)| *k == e)
                .map(|(x, _)| *x)
                .collect();
            if g.is_empty() {
                g.push(alone);
            }
            g
        };
        let outcome = match waiting.is_some() && own.is_none() {
            true => Some(MatchOutcome::Waiting),
            false => settled(db, org_id, id, other, of(&mine, id), of(&theirs, other)).await?,
        };
        if let Some(outcome) = outcome {
            if let Some(o) = own.filter(|_| outcome == MatchOutcome::Judged) {
                withdraw(db, org_id, o.id, "judged").await?;
            }
            pair.outcome = outcome;
            report.pairs.push(pair);
            continue;
        }
        proposed += 1;
        let (strong, confidence) = (!hits.strong.is_empty(), hits.confidence());
        let mut evidence = Map::new();
        for (k, v) in [("strong_clues", &hits.strong), ("weak_clues", &hits.weak)] {
            if !v.is_empty() {
                evidence.insert(k.into(), v.iter().map(|c| named(&s, def, c)).collect());
            }
        }
        let reason = hits.reason();
        // What both share changed: the proposal is filed again with it, even when it goes
        // back to what it was.
        if let Some(o) = own.filter(|o| o.reason != reason) {
            // Decided meanwhile: nothing to file again.
            if !withdraw(db, org_id, o.id, "").await? {
                continue;
            }
        }
        let (a, b) = (id.min(other), id.max(other));
        let input = ProposalInput {
            kind: Some(ProposalKind::LinkCreate),
            type_key: REL_SAME_AS.into(),
            source_id: Some(a.to_string()),
            link_target_id: Some(b.to_string()),
            values: Map::from_iter([(IDENTITY_REASON.to_string(), reason.into())]),
            evidence: Value::Object(evidence),
            origin: actor.source_ref.clone(),
            confidence: Some(confidence),
            routing: config.routing.clone(),
            ..Default::default()
        };
        // A link a person must write stays open for one (`links::create`). So does one about an
        // object that already has other records: what they say against was not read.
        let filed = match config.automatic && strong && !groups.contains_key(&id) {
            true => {
                proposals::propose_accepted(db, org_id, actor, &input, "identity_match.automatic")
                    .await?
            }
            false => proposals::propose(db, org_id, &input).await?,
        };
        pair.outcome = MatchOutcome::Proposed;
        pair.proposal_id = filed.or(waiting.map(|o| o.id)).map(|p| p.to_string());
        report.pairs.push(pair);
    }
    Ok(report)
}

/// A clue as the inbox shows it: `{key, name, names}`, without any value (the reason has
/// them, and is hidden with the personal data).
fn named(s: &OrgSchema, def: &ObjectTypeDef, key: &str) -> Value {
    let found = match s.link_type(key) {
        Some(l) => Some((&l.name, &l.names)),
        None => def
            .properties
            .iter()
            .find(|p| p.key == key)
            .map(|p| (&p.name, &p.names)),
    };
    match found {
        Some((name, names)) => json!({ "key": key, "name": name, "names": names }),
        None => json!({ "key": key, "name": "close name", "names": { "fr": "nom proche" } }),
    }
}

/// The open `same_as` proposals of an object, whoever filed them.
async fn open_of(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
) -> Result<Vec<Open>> {
    // `flow:<id>@`: whatever its version.
    let own = actor
        .source_ref
        .split_inclusive('@')
        .next()
        .unwrap_or_default();
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, origin, vals ->> 'reason' AS reason, \
               CASE WHEN refs[1] = $3 THEN refs[2] ELSE refs[1] END AS other \
             FROM proposals WHERE org_id = $1 AND kind = 'link_create' AND type_key = $2 \
               AND status = 'proposed' AND refs @> ARRAY[$3::uuid] AND cardinality(refs) = 2",
            vec![org_id.into(), REL_SAME_AS.into(), id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            Ok(Open {
                id: r.try_get("", "id")?,
                other: r.try_get("", "other")?,
                reason: r
                    .try_get::<Option<String>>("", "reason")?
                    .unwrap_or_default(),
                own: r.try_get::<String>("", "origin")?.starts_with(own),
            })
        })
        .collect()
}

/// Takes back an open proposal. Like an expired one, the same values may be proposed again.
/// False when somebody decided it first.
async fn withdraw(db: &DatabaseConnection, org_id: i64, id: Uuid, reason: &str) -> Result<bool> {
    let done = db
        .execute_raw(stmt(
            "UPDATE proposals SET status = 'superseded', reason = NULLIF($3, ''), \
           fingerprint = fingerprint || '|withdrawn:' || id::text \
         WHERE org_id = $1 AND id = $2 AND status = 'proposed'",
            vec![org_id.into(), id.into(), reason.into()],
        ))
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Takes an object that is erased or purged out of its proposals: their reason holds its names
/// and papers. The refused ones stay without it, they say not to propose the pair again.
pub(in crate::services::ontology) async fn forget(
    db: &impl ConnectionTrait,
    org_id: i64,
    id: Uuid,
) -> Result<()> {
    db.execute_raw(stmt(
        "UPDATE proposals SET vals = vals - 'reason', \
           status = CASE WHEN status = 'proposed' THEN 'superseded' ELSE status END \
         WHERE org_id = $1 AND type_key = $2 AND refs @> ARRAY[$3::uuid]",
        vec![org_id.into(), REL_SAME_AS.into(), id.into()],
    ))
    .await?;
    Ok(())
}

/// Whether a person already judged two entities, or another pair of their records waits.
async fn settled(
    db: &DatabaseConnection,
    org_id: i64,
    a: Uuid,
    b: Uuid,
    ours: Vec<Uuid>,
    theirs: Vec<Uuid>,
) -> Result<Option<MatchOutcome>> {
    match links::check_identity(db, org_id, REL_SAME_AS, a, b).await {
        Err(super::OntologyError::IdentityConflict) => return Ok(Some(MatchOutcome::Judged)),
        r => r?,
    }
    let row = db
        .query_one_raw(stmt(
            "SELECT EXISTS (SELECT 1 FROM proposals WHERE org_id = $1 AND kind = 'link_create' \
                 AND type_key = $2 AND status = 'rejected' AND refs && $3 AND refs && $4) \
               OR EXISTS (SELECT 1 FROM resource_edges WHERE org_id = $1 AND relation = $2 \
                 AND valid_to IS NOT NULL \
                 AND ((source_object_id = ANY($3) AND target_object_id = ANY($4)) \
                   OR (source_object_id = ANY($4) AND target_object_id = ANY($3)))) AS judged, \
               EXISTS (SELECT 1 FROM proposals WHERE org_id = $1 AND kind = 'link_create' \
                 AND type_key = $2 AND status = 'proposed' AND refs && $3 AND refs && $4 \
                 AND NOT refs @> $5) AS waiting",
            vec![
                org_id.into(),
                REL_SAME_AS.into(),
                ours.into(),
                theirs.into(),
                vec![a, b].into(),
            ],
        ))
        .await?
        .ok_or(super::OntologyError::NotFound)?;
    Ok(match row.try_get("", "judged")? {
        true => Some(MatchOutcome::Judged),
        false => row
            .try_get::<bool>("", "waiting")?
            .then_some(MatchOutcome::Waiting),
    })
}

/// The objects in one open case with `id`, as a member or through an event, when that case
/// declares its processing basis (cases.md K38).
async fn same_case(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<HashSet<Uuid>> {
    let rows = db
        .query_all_raw(stmt(
            "WITH cs AS ( \
               SELECT c.target_object_id AS id FROM resource_edges c \
                 JOIN objects o ON o.id = c.target_object_id AND o.valid_to IS NULL \
                   AND btrim(coalesce(o.properties ->> $5, '')) <> '' \
                   AND coalesce(o.properties ->> $6, 'open') = 'open' \
               WHERE c.org_id = $1 AND c.relation = $3 AND c.valid_to IS NULL \
                 AND (c.source_object_id = $2 OR c.source_object_id IN ( \
                   SELECT i.source_object_id FROM resource_edges i WHERE i.org_id = $1 \
                     AND i.relation = $4 AND i.valid_to IS NULL AND i.target_object_id = $2))), \
             ms AS (SELECT m.source_object_id AS id FROM resource_edges m \
               WHERE m.org_id = $1 AND m.relation = $3 AND m.valid_to IS NULL \
                 AND m.target_object_id IN (SELECT id FROM cs)) \
             SELECT id FROM ms UNION \
             SELECT i.target_object_id FROM resource_edges i WHERE i.org_id = $1 \
               AND i.relation = $4 AND i.valid_to IS NULL AND i.target_object_id IS NOT NULL \
               AND i.source_object_id IN (SELECT id FROM ms)",
            vec![
                org_id.into(),
                id.into(),
                REL_IN_CASE.into(),
                REL_INVOLVES.into(),
                CASE_LEGAL_BASIS.into(),
                CASE_STATUS.into(),
            ],
        ))
        .await?;
    rows.iter().map(|r| Ok(r.try_get("", "id")?)).collect()
}

/// The far end of the open links of type `$2` carrying `$3`, from each object of `$4`.
const NEAR: &str = "SELECT e.source_object_id AS me, e.target_object_id AS via, e.valid_from, \
       e.valid_to FROM resource_edges e \
     WHERE e.org_id = $1 AND e.relation = $2 AND e.attributes @> $3::jsonb \
       AND e.source_object_id = ANY($4) \
     UNION ALL \
     SELECT e.target_object_id, e.source_object_id, e.valid_from, e.valid_to \
     FROM resource_edges e \
     WHERE e.org_id = $1 AND e.relation = $2 AND e.attributes @> $3::jsonb \
       AND e.target_object_id = ANY($4)";

/// The markings of the object `v`, or of the Table it stands for.
const MARKED: &str = "SELECT 1 FROM object_markings k WHERE k.object_id = v.id \
     UNION ALL SELECT 1 FROM dataset_markings k JOIN datasets d ON d.id = k.dataset_id \
       WHERE d.object_id = v.id";

fn only(c: &Clue) -> sea_orm::Value {
    Value::Object(c.only.clone()).to_string().into()
}

/// What `me` has in common with other live objects of its type: the index of the clue, its
/// text, and who holds it too.
async fn shared(
    db: &DatabaseConnection,
    s: &OrgSchema,
    org_id: i64,
    me: &crate::models::_entities::objects::Model,
) -> Result<Vec<(usize, String, Vec<Uuid>)>> {
    let def = s
        .object_type(&me.type_key)
        .ok_or_else(|| invalid("object_type", FIELD_INVALID))?;
    let mut out = Vec::new();
    for (i, c) in def.clues.iter().enumerate() {
        match (c.on, c.weight) {
            (ClueOn::Property, ClueWeight::Strong | ClueWeight::Weak) => {
                let Some(v) = me.properties.get(&c.key).filter(|v| !v.is_null()) else {
                    continue;
                };
                let rows = rows_timed(
                    db,
                    stmt(
                        "SELECT id FROM objects WHERE org_id = $1 AND type_key = $2 \
                           AND properties @> $3::jsonb AND id <> $4 AND valid_to IS NULL \
                           AND erased_at IS NULL LIMIT $5",
                        vec![
                            org_id.into(),
                            me.type_key.clone().into(),
                            json!({ c.key.as_str(): v }).to_string().into(),
                            me.id.into(),
                            (HOLDERS_MAX as i64 + 1).into(),
                        ],
                    ),
                )
                .await?;
                let class = def
                    .properties
                    .iter()
                    .find(|p| p.key == c.key)
                    .map(|p| p.classification)
                    .unwrap_or_default();
                let text = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                let holders = rows
                    .iter()
                    .map(|r| r.try_get("", "id"))
                    .collect::<std::result::Result<_, _>>()?;
                out.push((i, shown(class, &text, &c.key), holders));
            }
            (ClueOn::Link, _) => {
                // A marked object is never named: whoever reads the reason may not be cleared.
                let rows = rows_timed(
                    db,
                    stmt(
                        &format!(
                            "SELECT v.id AS via, v.type_key, CASE WHEN EXISTS ( \
                                 {MARKED}) \
                               THEN '' ELSE v.title END AS title, h.ids \
                             FROM (SELECT DISTINCT via FROM ({NEAR}) n WHERE n.valid_to IS NULL) n \
                             JOIN objects v ON v.id = n.via AND v.valid_to IS NULL \
                               AND v.erased_at IS NULL \
                             CROSS JOIN LATERAL (SELECT array_agg(y.id) AS ids FROM ( \
                               SELECT DISTINCT y.id FROM ( \
                                 SELECT b.source_object_id AS id FROM resource_edges b \
                                 WHERE b.target_object_id = v.id AND b.org_id = $1 \
                                   AND b.relation = $2 AND b.valid_to IS NULL \
                                   AND b.attributes @> $3::jsonb \
                                 UNION ALL \
                                 SELECT b.target_object_id FROM resource_edges b \
                                 WHERE b.source_object_id = v.id AND b.org_id = $1 \
                                   AND b.relation = $2 AND b.valid_to IS NULL \
                                   AND b.attributes @> $3::jsonb) t \
                               JOIN objects y ON y.id = t.id AND y.type_key = $5 \
                                 AND y.valid_to IS NULL AND y.erased_at IS NULL \
                               WHERE NOT y.id = ANY($4) LIMIT $6) y) h \
                             WHERE h.ids IS NOT NULL ORDER BY v.id LIMIT 500"
                        ),
                        vec![
                            org_id.into(),
                            c.key.clone().into(),
                            only(c),
                            vec![me.id].into(),
                            me.type_key.clone().into(),
                            (HOLDERS_MAX as i64 + 1).into(),
                        ],
                    ),
                )
                .await?;
                for r in &rows {
                    let class = s
                        .object_type(&r.try_get::<String>("", "type_key")?)
                        .map(|t| t.title_classification)
                        .unwrap_or_default();
                    let title: String = r.try_get("", "title")?;
                    out.push((i, shown(class, &title, &c.key), r.try_get("", "ids")?));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The clues that only weigh a pair already found: close names, and what says the opposite.
async fn weigh(
    db: &DatabaseConnection,
    s: &OrgSchema,
    org_id: i64,
    me: &crate::models::_entities::objects::Model,
    found: &mut HashMap<Uuid, Hits>,
) -> Result<()> {
    use crate::models::_entities::objects as rows;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    let Some(def) = s.object_type(&me.type_key) else {
        return Ok(());
    };
    let others: Vec<rows::Model> = rows::Entity::find()
        .filter(rows::Column::OrgId.eq(org_id))
        .filter(rows::Column::Id.is_in(found.keys().copied()))
        .filter(rows::Column::ValidTo.is_null())
        .filter(rows::Column::ErasedAt.is_null())
        .all(db)
        .await?;
    // An archived or erased record holds nothing any more.
    let live: HashSet<Uuid> = others.iter().map(|o| o.id).collect();
    for (_, h) in found.iter_mut().filter(|(x, _)| !live.contains(x)) {
        *h = Hits::default();
    }
    if others.is_empty() {
        return Ok(());
    }
    let mut ids: Vec<Uuid> = live.into_iter().collect();
    ids.push(me.id);
    for (i, c) in def.clues.iter().enumerate() {
        match (c.on, c.weight) {
            (ClueOn::Property, ClueWeight::Against) => {
                let of =
                    |o: &rows::Model| o.properties.get(&c.key).filter(|v| !v.is_null()).cloned();
                let Some(v) = of(me) else { continue };
                for o in others.iter().filter(|o| of(o).is_some_and(|w| w != v)) {
                    let hits = found.entry(o.id).or_default();
                    hits.add(i, c, String::new());
                }
            }
            (ClueOn::Name, _) => {
                let mut names: HashMap<Uuid, Vec<Name>> = HashMap::new();
                for o in others.iter().chain([me]) {
                    let name = Name::new(&o.title, def.title_classification);
                    names.entry(o.id).or_default().push(name);
                }
                if !c.key.is_empty() {
                    for r in far_ends(db, org_id, c, &ids, "NULL", NAMES_MAX).await? {
                        let class = s
                            .object_type(&r.try_get::<String>("", "type_key")?)
                            .map(|t| t.title_classification)
                            .unwrap_or_default();
                        let name = Name::new(&r.try_get::<String>("", "title")?, class);
                        names.entry(r.try_get("", "me")?).or_default().push(name);
                    }
                }
                let ours = names.remove(&me.id).unwrap_or_default();
                for (id, theirs) in names {
                    let near = ours
                        .iter()
                        .flat_map(|a| theirs.iter().map(move |b| (a, b)))
                        .filter(|(a, b)| a.close(b))
                        .map(|(a, b)| a.both(b))
                        .min_by_key(|w| (!w.starts_with("= "), w.clone()));
                    if let Some(why) = near {
                        found.entry(id).or_default().add(i, c, why);
                    }
                    // Long names add up: let the others run between two records.
                    tokio::task::yield_now().await;
                }
            }
            (ClueOn::Place, _) => {
                let mut at: HashMap<Uuid, Vec<Stay>> = HashMap::new();
                for r in far_ends(db, org_id, c, &ids, "NOT NULL", STAYS_MAX).await? {
                    if let Some((id, stay)) = stay(s, &r)? {
                        at.entry(id).or_default().push(stay);
                    }
                }
                let ours = at.remove(&me.id).unwrap_or_default();
                for (id, theirs) in at {
                    let apart = ours.iter().any(|a| {
                        theirs.iter().any(|b| {
                            a.from <= b.to
                                && b.from <= a.to
                                && pnex_core::track::haversine_m(a.lon_lat, b.lon_lat) > FAR_M
                        })
                    });
                    if apart {
                        found.entry(id).or_default().add(i, c, String::new());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// A presence somewhere whose start and end are both known.
struct Stay {
    from: DateTimeWithTimeZone,
    to: DateTimeWithTimeZone,
    lon_lat: (f64, f64),
}

/// The objects that the links of a clue join to `ids`, the `each` latest of every one; `ended`
/// is what the end of the link must be, `NULL` or `NOT NULL`.
async fn far_ends(
    db: &DatabaseConnection,
    org_id: i64,
    c: &Clue,
    ids: &[Uuid],
    ended: &str,
    each: i64,
) -> Result<Vec<QueryResult>> {
    let near = NEAR.replace("ANY($4)", "x.id");
    Ok(db
        .query_all_raw(stmt(
            &format!(
                "SELECT n.me, n.valid_from, n.valid_to, v.title, v.type_key, v.properties, \
                   p.latitude::float8 AS lat, p.longitude::float8 AS lon \
                 FROM unnest($4::uuid[]) AS x(id) \
                 CROSS JOIN LATERAL (SELECT * FROM ({near}) l WHERE l.valid_to IS {ended} \
                   ORDER BY l.valid_from DESC LIMIT $6) n \
                 JOIN objects v ON v.id = n.via AND v.valid_to IS NULL AND v.erased_at IS NULL \
                 LEFT JOIN map_pins p ON v.type_key = $5 AND p.org_id = $1 \
                   AND p.id::text = v.native_id \
                 WHERE NOT EXISTS ({MARKED})"
            ),
            vec![
                org_id.into(),
                c.key.clone().into(),
                only(c),
                ids.to_vec().into(),
                KIND_MAP_PIN.into(),
                each.into(),
            ],
        ))
        .await?)
}

/// The position is the one of the point of interest, or the first `geo_point` of the type.
fn stay(s: &OrgSchema, r: &QueryResult) -> Result<Option<(Uuid, Stay)>> {
    let pin = r
        .try_get::<Option<f64>>("", "lon")?
        .zip(r.try_get::<Option<f64>>("", "lat")?);
    let lon_lat = match pin {
        Some(p) => Some(p),
        None => {
            let props: Value = r.try_get("", "properties")?;
            s.object_type(&r.try_get::<String>("", "type_key")?)
                .and_then(|t| {
                    t.properties
                        .iter()
                        .find(|p| matches!(p.kind, PropertyKind::GeoPoint))
                })
                .and_then(|p| props.get(&p.key))
                .and_then(|v| v.get("lon")?.as_f64().zip(v.get("lat")?.as_f64()))
        }
    };
    Ok(match lon_lat {
        Some(lon_lat) => Some((
            r.try_get("", "me")?,
            Stay {
                from: r.try_get("", "valid_from")?,
                to: r.try_get("", "valid_to")?,
                lon_lat,
            },
        )),
        None => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_close_in_any_order_up_to_a_few_letters() {
        let name = |s: &str| Name::new(s, Classification::Personal);
        for (a, b) in [
            ("Jean Dupont", "DUPONT Jean"),
            ("Jean Dupont", "Jean Dupond"),
            ("Élodie Martin-Leroy", "elodie martin leroy"),
        ] {
            assert!(name(a).close(&name(b)), "{a} / {b}");
        }
        for (a, b) in [
            ("Jean Dupont", "Paul Dupont"),
            ("Jean Dupont", ""),
            ("Al", "Bo"),
        ] {
            assert!(!name(a).close(&name(b)), "{a} / {b}");
        }
        assert_eq!(name("b").both(&name("a")), name("a").both(&name("b")));
        let hidden = Name::new("a", Classification::Sensitive);
        assert_eq!(name("a").both(&hidden), "≈ name");
    }
}
