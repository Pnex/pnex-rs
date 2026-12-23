//! Masking by classification (crm.md D443): the properties, link
//! attributes and titles a caller's role may not read are removed from what
//! the ontology reads return. Pure functions on the org schema; the
//! controllers build a [`Redaction`] from the principal.

use pnex_core::ontology::api::{
    ChangeFeed, ChangeView, HierarchyView, LinkView, Neighborhood, ObjectInput, ObjectRef,
    ObjectView, QueryResult,
};
use std::collections::HashSet;
use std::sync::Arc;

use pnex_core::ontology::proposal::{ProposalKind, ProposalView};
use pnex_core::ontology::schema::Classification;
use serde_json::{Map, Value};

use super::OrgSchema;

/// Read permission of personal data (D443).
pub const PERSONAL_READ: &str = "ontology.personal:read";
/// Read permission of sensitive data (D443).
pub const SENSITIVE_READ: &str = "ontology.sensitive:read";

/// Key listed in `redacted` when the title is hidden.
pub const TITLE: &str = "title";

/// What the caller may not read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Redaction {
    pub personal: bool,
    pub sensitive: bool,
    /// Objects carrying a marking the caller is not cleared for (governance.md
    /// D801): masked whole, title and every property.
    pub objects: Option<Arc<HashSet<String>>>,
    /// Types whose rows the caller reads in part (ontology-evolution.md D1442).
    pub rows: Option<Arc<Vec<RowRule>>>,
    /// Among the objects of a response, those out of the caller's rows
    /// ([`Self::for_response`]): they leave it, with their links.
    pub gone: Option<Arc<HashSet<String>>>,
}

/// The caller reads the objects of `type_key` whose `property` holds one of `values`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRule {
    pub type_key: String,
    pub property: String,
    pub values: Vec<String>,
}

impl Redaction {
    /// Nothing hidden.
    pub const NONE: Self = Self {
        personal: false,
        sensitive: false,
        objects: None,
        rows: None,
        gone: None,
    };
    /// Everything classified hidden: the history of an erased object (D446).
    pub const ALL: Self = Self {
        personal: true,
        sensitive: true,
        objects: None,
        rows: None,
        gone: None,
    };

    /// From the caller's permissions.
    pub fn of(can: impl Fn(&str) -> bool) -> Self {
        Self {
            personal: !can(PERSONAL_READ),
            sensitive: !can(SENSITIVE_READ),
            objects: None,
            rows: None,
            gone: None,
        }
    }

    /// Adds the marked objects `user` is not cleared for and the row policies they are
    /// subject to.
    pub async fn with_markings(
        mut self,
        db: &impl sea_orm::ConnectionTrait,
        org_id: i64,
        user: i64,
    ) -> Result<Self, sea_orm::DbErr> {
        let hidden = crate::services::governance::hidden_objects(db, org_id, user).await?;
        self.objects = (!hidden.is_empty()).then(|| Arc::new(hidden));
        let rules = super::row_policies::rules_of(db, org_id, user).await?;
        self.rows = (!rules.is_empty()).then(|| Arc::new(rules));
        Ok(self)
    }

    /// Also hides what `user` may not read: an object hidden from either reader stays hidden,
    /// and both readers' rows apply (business-automation.md D1419).
    pub async fn and_markings(
        mut self,
        db: &impl sea_orm::ConnectionTrait,
        org_id: i64,
        user: i64,
    ) -> Result<Self, sea_orm::DbErr> {
        let mut hidden = crate::services::governance::hidden_objects(db, org_id, user).await?;
        hidden.extend(self.objects.iter().flat_map(|o| o.iter().cloned()));
        self.objects = (!hidden.is_empty()).then(|| Arc::new(hidden));
        let mut rules = super::row_policies::rules_of(db, org_id, user).await?;
        rules.extend(self.rules().iter().cloned());
        self.rows = (!rules.is_empty()).then(|| Arc::new(rules));
        Ok(self)
    }

    /// Hides every type of the org out of `keep` (business-automation.md D1419): a row rule
    /// with no value allowed, so the reads, the walks and the writes of these types all stop.
    pub async fn only_types(
        mut self,
        db: &impl sea_orm::ConnectionTrait,
        org_id: i64,
        keep: &[String],
    ) -> Result<Self, sea_orm::DbErr> {
        let rows = db
            .query_all_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT key FROM object_types WHERE org_id = $1 AND NOT (key = ANY($2))",
                vec![org_id.into(), keep.to_vec().into()],
            ))
            .await?;
        let mut rules = self.rules().to_vec();
        for r in rows {
            rules.push(RowRule {
                type_key: r.try_get("", "key")?,
                property: String::new(),
                values: Vec::new(),
            });
        }
        self.rows = (!rules.is_empty()).then(|| Arc::new(rules));
        Ok(self)
    }

    /// The objects `doc` names that are out of the caller's rows, looked up in one query.
    pub async fn for_response(
        mut self,
        db: &impl sea_orm::ConnectionTrait,
        org_id: i64,
        doc: &Value,
    ) -> Result<Self, sea_orm::DbErr> {
        if let Some(rules) = &self.rows {
            let mut ids = HashSet::new();
            named_objects(doc, &mut ids);
            let gone = super::row_policies::out_of_rows(db, org_id, rules, ids).await?;
            self.gone = (!gone.is_empty()).then(|| Arc::new(gone));
        }
        Ok(self)
    }

    /// The row policies the caller is subject to.
    pub fn rules(&self) -> &[RowRule] {
        self.rows.as_ref().map_or(&[], |r| r.as_slice())
    }

    /// ` AND …`: SQL true for the objects `alias` the caller reads, within their rows and
    /// without a marking they lack. For a list or a count outside the ontology queries.
    pub fn readable(&self, alias: &str, mut bind: impl FnMut(sea_orm::Value) -> String) -> String {
        let mut sql = String::new();
        if !self.rules().is_empty() {
            let within = super::row_policies::within(self.rules(), alias, &mut bind);
            sql.push_str(&format!(" AND {within}"));
        }
        if let Some(marked) = &self.objects {
            let ids: Vec<uuid::Uuid> = marked.iter().filter_map(|id| id.parse().ok()).collect();
            sql.push_str(&format!(" AND NOT {alias}.id = ANY({})", bind(ids.into())));
        }
        sql
    }

    /// The object is out of the caller's rows.
    pub fn is_gone(&self, id: &str) -> bool {
        self.gone.as_ref().is_some_and(|g| g.contains(id))
    }

    pub fn is_none(&self) -> bool {
        !self.personal && !self.sensitive && self.objects.is_none() && self.rows.is_none()
    }

    /// The object carries a marking the caller lacks, or is out of their rows: masked
    /// whole wherever it cannot leave the response.
    pub fn hides_object(&self, id: &str) -> bool {
        self.objects.as_ref().is_some_and(|o| o.contains(id)) || self.is_gone(id)
    }

    fn link_is_gone(&self, l: &LinkView) -> bool {
        self.is_gone(&l.source.id) || self.is_gone(&l.target.id)
    }

    /// The links that name an object out of the caller's rows leave.
    pub fn links(&self, s: &OrgSchema, links: &mut Vec<LinkView>) {
        links.retain(|l| !self.link_is_gone(l));
        links.iter_mut().for_each(|l| self.link(s, l));
    }

    pub fn hides(&self, c: Classification) -> bool {
        match c {
            Classification::Personal => self.personal,
            Classification::Sensitive => self.sensitive,
            Classification::Public | Classification::Internal => false,
        }
    }

    fn hides_title(&self, s: &OrgSchema, type_key: &str) -> bool {
        s.object_type(type_key)
            .is_some_and(|t| self.hides(t.title_classification))
    }

    /// Types whose title the caller may not read: a query never searches
    /// nor sorts on it (else the result would reveal it).
    pub fn title_hidden_types(&self, s: &OrgSchema) -> Vec<String> {
        if self.is_none() {
            return Vec::new();
        }
        s.types
            .iter()
            .map(|(t, _, _)| t)
            .filter(|t| self.hides(t.title_classification))
            .map(|t| t.key.clone())
            .collect()
    }

    /// Types where the property `key` is hidden from the caller: a query
    /// never filters nor sorts on it there.
    pub fn property_hidden_types(&self, s: &OrgSchema, key: &str) -> Vec<String> {
        if self.is_none() {
            return Vec::new();
        }
        s.types
            .iter()
            .map(|(t, _, _)| t)
            .filter(|t| {
                t.properties
                    .iter()
                    .any(|p| p.key == key && self.hides(p.classification))
            })
            .map(|t| t.key.clone())
            .collect()
    }

    /// The definition no longer names the property: what it was classified is unknown, so a
    /// masked caller does not read it in the history (D1437).
    fn hides_unnamed(&self) -> bool {
        self.personal || self.sensitive
    }

    /// Removes the hidden properties of an object of `type_key`; returns
    /// the removed keys.
    fn properties(
        &self,
        s: &OrgSchema,
        type_key: &str,
        props: &mut Map<String, Value>,
    ) -> Vec<String> {
        let Some(def) = s.object_type(type_key) else {
            return Vec::new();
        };
        let hidden: Vec<String> = props
            .keys()
            .filter(|k| match def.properties.iter().find(|p| p.key == **k) {
                Some(p) => self.hides(p.classification),
                None => self.hides_unnamed(),
            })
            .cloned()
            .collect();
        for k in &hidden {
            props.remove(k);
        }
        hidden
    }

    /// [`Self::properties`] for the attributes of a link. A system link type holds
    /// attributes its definition does not name.
    fn attributes(&self, def: &pnex_core::ontology::LinkTypeDef, attrs: &mut Map<String, Value>) {
        attrs.retain(|k, _| match def.attributes.iter().find(|a| a.key == *k) {
            Some(a) => !self.hides(a.classification),
            None => def.system || !self.hides_unnamed(),
        });
    }

    pub fn object(&self, s: &OrgSchema, v: &mut ObjectView) {
        if self.is_none() {
            return;
        }
        // What a composed link reaches is named like any linked object (D1451).
        for r in v.composed.iter_mut().flat_map(|c| c.objects.iter_mut()) {
            self.object_ref(s, r);
        }
        if self.hides_object(&v.id) {
            v.composed.clear();
            let mut hidden: Vec<String> = std::mem::take(&mut v.properties)
                .into_iter()
                .map(|(k, _)| k)
                .collect();
            v.title = masked(&v.id);
            v.position = None;
            hidden.push(TITLE.into());
            v.redacted = hidden;
            return;
        }
        let mut hidden = self.properties(s, &v.type_key, &mut v.properties);
        if self.hides_title(s, &v.type_key) {
            v.title = masked(&v.id);
            hidden.push(TITLE.into());
        }
        v.redacted = hidden;
    }

    /// A masked caller writes back what it was shown: what it may not read
    /// stays as stored, or the mask would overwrite the real value (SEC-55).
    pub fn keep_hidden(&self, s: &OrgSchema, stored: &ObjectView, input: &mut ObjectInput) {
        if self.hides_title(s, &stored.type_key) {
            input.title = stored.title.clone();
        }
        if let Some(def) = s.object_type(&stored.type_key) {
            for p in def
                .properties
                .iter()
                .filter(|p| self.hides(p.classification))
            {
                restore(&mut input.properties, &stored.properties, &p.key);
            }
        }
    }

    /// [`Self::keep_hidden`] for the attributes of a link.
    pub fn keep_hidden_attributes(
        &self,
        s: &OrgSchema,
        link_type: &str,
        stored: &Map<String, Value>,
        input: &mut Map<String, Value>,
    ) {
        if let Some(def) = s.link_type(link_type) {
            for a in def
                .attributes
                .iter()
                .filter(|a| self.hides(a.classification))
            {
                restore(input, stored, &a.key);
            }
        }
    }

    pub fn object_ref(&self, s: &OrgSchema, r: &mut ObjectRef) {
        self.title(s, &r.id, &r.type_key, &mut r.title);
    }

    /// The title of an object read outside the ontology routes.
    pub fn title(&self, s: &OrgSchema, id: &str, type_key: &str, title: &mut String) {
        if self.hides_object(id) || self.hides_title(s, type_key) {
            *title = masked(id);
        }
    }

    pub fn link(&self, s: &OrgSchema, l: &mut LinkView) {
        if self.is_none() {
            return;
        }
        if self.hides_object(&l.source.id) || self.hides_object(&l.target.id) {
            l.attributes.clear();
        } else if let Some(def) = s.link_type(&l.link_type) {
            self.attributes(def, &mut l.attributes);
        }
        self.object_ref(s, &mut l.source);
        self.object_ref(s, &mut l.target);
    }

    pub fn refs(&self, s: &OrgSchema, refs: &mut Vec<ObjectRef>) {
        refs.retain(|r| !self.is_gone(&r.id));
        for r in refs {
            self.object_ref(s, r);
        }
    }

    /// A proposal as the caller may read it: the values it proposes and the values it
    /// replaces (ontology.md D1069) lose what the object or link read would hide. A
    /// proposal on a marked object keeps no value at all.
    pub fn proposal(&self, s: &OrgSchema, p: &mut ProposalView) {
        if self.is_none() {
            return;
        }
        let marked = p.refs.iter().any(|r| self.hides_object(&r.id));
        self.refs(s, &mut p.refs);
        let hidden: Vec<String> = match p.kind {
            ProposalKind::ObjectCreate | ProposalKind::ObjectUpdate => {
                if marked || self.hides_title(s, &p.type_key) {
                    p.title = p.title.as_ref().map(|_| masked(&p.id));
                }
                s.object_type(&p.type_key)
                    .map(|d| {
                        d.properties
                            .iter()
                            .filter(|a| marked || self.hides(a.classification))
                            .map(|a| a.key.clone())
                            .collect()
                    })
                    .unwrap_or_default()
            }
            ProposalKind::LinkCreate | ProposalKind::LinkUpdate | ProposalKind::LinkClose => s
                .link_type(&p.type_key)
                .map(|d| {
                    d.attributes
                        .iter()
                        .filter(|a| marked || self.hides(a.classification))
                        .map(|a| a.key.clone())
                        .collect()
                })
                .unwrap_or_default(),
            // A detection names its members in its title.
            ProposalKind::CaseEvent => {
                if marked || p.refs.iter().any(|r| self.hides_title(s, &r.type_key)) {
                    p.title = p.title.as_ref().map(|_| masked(&p.id));
                }
                Vec::new()
            }
            // A parameter may be written in any property: one that is hidden hides them all.
            ProposalKind::ActionRun => {
                if marked || self.hides_title(s, &p.type_key) {
                    p.title = p.title.as_ref().map(|_| masked(&p.id));
                }
                let hides = s
                    .object_type(&p.type_key)
                    .is_none_or(|d| d.properties.iter().any(|a| self.hides(a.classification)));
                match hides || self.hides_unnamed() {
                    true => vec!["params".to_string()],
                    false => Vec::new(),
                }
            }
            _ => return,
        };
        if marked {
            p.values.clear();
            p.changes.clear();
            p.evidence = Value::Null;
            return;
        }
        let objects = matches!(
            p.kind,
            ProposalKind::ObjectCreate | ProposalKind::ObjectUpdate
        );
        if let Some(d) = s.object_type(&p.type_key).filter(|_| objects) {
            let named = |k: &str| k == TITLE || d.properties.iter().any(|a| a.key == k);
            if self.hides_unnamed() {
                p.values.retain(|k, _| named(k));
                p.changes.retain(|c| named(&c.key));
            }
        }
        p.values.retain(|k, _| !hidden.contains(k));
        p.changes.retain(|c| !hidden.contains(&c.key));
    }

    pub fn neighborhood(&self, s: &OrgSchema, n: &mut Neighborhood) {
        self.refs(s, &mut n.nodes);
        self.links(s, &mut n.links);
        n.colors.retain(|id, _| !self.is_gone(id));
    }

    /// Node titles; the other parents named in `also_under` are masked
    /// when the tree is built (`hierarchy::tree`).
    pub fn hierarchy(&self, s: &OrgSchema, h: &mut HierarchyView) {
        if self.is_none() {
            return;
        }
        for n in &mut h.nodes {
            if self.hides_object(&n.id) || self.hides_title(s, &n.type_key) {
                n.title = masked(&n.id);
            }
        }
        for i in &mut h.inherited {
            self.object_ref(s, &mut i.object);
            if let Some(via) = &mut i.via {
                self.object_ref(s, via);
            }
        }
        for g in &mut h.around {
            for l in &mut g.links {
                self.link(s, l);
            }
            for p in &mut g.peers {
                self.object_ref(s, &mut p.object);
            }
        }
    }

    pub fn feed(&self, s: &OrgSchema, f: &mut ChangeFeed) {
        f.changes.retain(|e| {
            !e.object.as_ref().is_some_and(|o| self.is_gone(&o.id))
                && !e.link.as_ref().is_some_and(|l| self.link_is_gone(l))
        });
        for e in &mut f.changes {
            if let Some(o) = &mut e.object {
                self.object(s, o);
            }
            if let Some(l) = &mut e.link {
                self.link(s, l);
            }
        }
    }

    pub fn query(&self, s: &OrgSchema, r: &mut QueryResult) {
        // A filter on a value would tell which hidden objects hold it: they leave
        // the result instead of showing masked.
        r.rows.retain(|row| !self.hides_object(&row.object.id));
        for row in &mut r.rows {
            self.object(s, &mut row.object);
            self.links(s, &mut row.links);
        }
    }

    /// A journal entry: `before` / `after` hold an object or a link view.
    pub fn change(&self, s: &OrgSchema, c: &mut ChangeView) {
        if self.is_none() {
            return;
        }
        for doc in [&mut c.before, &mut c.after] {
            self.doc(s, doc);
        }
    }

    /// Any JSON made of object views, references, links and journal
    /// entries (the case reads, D443): every map naming an object (`id` +
    /// `type_key`) or a link (`link_type`) is masked, at every depth.
    pub fn json(&self, s: &OrgSchema, v: &mut Value) {
        if self.is_none() {
            return;
        }
        match v {
            Value::Array(items) => {
                items.retain(|x| !self.names_gone(x));
                for x in items {
                    self.json(s, x);
                }
            }
            Value::Object(o) => {
                let lt = o.get("link_type").and_then(Value::as_str).map(String::from);
                if let (Some(def), Some(Value::Object(attrs))) =
                    (lt.and_then(|k| s.link_type(&k)), o.get_mut("attributes"))
                {
                    self.attributes(def, attrs);
                }
                let key = |k: &str| o.get(k).and_then(Value::as_str).map(String::from);
                if let (Some(t), Some(id)) = (key("type_key"), key("id")) {
                    let whole = self.hides_object(&id);
                    if let Some(Value::Object(props)) = o.get_mut("properties") {
                        if whole {
                            props.clear();
                        } else {
                            self.properties(s, &t, props);
                        }
                    }
                    if (whole || self.hides_title(s, &t)) && o.contains_key(TITLE) {
                        o.insert(TITLE.into(), Value::String(masked(&id)));
                    }
                }
                for x in o.values_mut() {
                    self.json(s, x);
                }
            }
            _ => {}
        }
    }

    /// `v` is an object out of the caller's rows, or a link to one.
    fn names_gone(&self, v: &Value) -> bool {
        let id_of = |v: &Value| v.get("id").and_then(Value::as_str).map(String::from);
        let gone = |v: &Value| id_of(v).is_some_and(|id| self.is_gone(&id));
        gone(v)
            || ["source", "target", "object"]
                .iter()
                .any(|k| v.get(k).is_some_and(gone))
    }

    fn doc(&self, s: &OrgSchema, doc: &mut Value) {
        if doc.get("link_type").is_some() {
            if let Ok(mut l) = serde_json::from_value::<LinkView>(doc.clone()) {
                self.link(s, &mut l);
                *doc = serde_json::to_value(l).unwrap_or(Value::Null);
            }
            return;
        }
        let Some(type_key) = doc
            .get("type_key")
            .and_then(Value::as_str)
            .map(String::from)
        else {
            return;
        };
        let id = doc
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let whole = self.hides_object(&id);
        let title_hidden = whole || self.hides_title(s, &type_key);
        let Some(o) = doc.as_object_mut() else {
            return;
        };
        if let Some(Value::Object(props)) = o.get_mut("properties") {
            if whole {
                props.clear();
            } else {
                self.properties(s, &type_key, props);
            }
        }
        if title_hidden && o.contains_key(TITLE) {
            o.insert(TITLE.into(), Value::String(masked(&id)));
        }
    }
}

/// Every uuid of `doc`: an object is named under many keys (`id`, `source_id`, a reference
/// of a property), and an id that is no object of a governed type matches nothing.
fn named_objects(doc: &Value, ids: &mut HashSet<uuid::Uuid>) {
    match doc {
        Value::String(s) if s.len() == 36 => ids.extend(s.parse::<uuid::Uuid>().ok()),
        Value::Array(items) => items.iter().for_each(|v| named_objects(v, ids)),
        Value::Object(o) => o.values().for_each(|v| named_objects(v, ids)),
        _ => {}
    }
}

/// The title shown in place of a hidden one: neutral, translated by
/// nobody, still telling two objects apart.
fn restore(input: &mut Map<String, Value>, stored: &Map<String, Value>, key: &str) {
    match stored.get(key) {
        Some(v) => input.insert(key.to_string(), v.clone()),
        None => input.remove(key),
    };
}

pub fn masked(id: &str) -> String {
    format!("•••• {}", short(id))
}

/// First 8 characters of an id.
pub fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::ontology::api::QueryRow;
    use pnex_core::ontology::{LinkTypeDef, ObjectTypeDef};
    use serde_json::json;

    fn schema() -> OrgSchema {
        let person: ObjectTypeDef = serde_json::from_value(json!({
            "key": "person", "name": "Person", "title_classification": "personal",
            "properties": [
                {"key": "notes", "kind": "text", "classification": "personal"},
                {"key": "health", "kind": "text", "classification": "sensitive"},
                {"key": "wikidata", "kind": "text"}
            ]
        }))
        .unwrap();
        let org: ObjectTypeDef =
            serde_json::from_value(json!({"key": "organization", "name": "Org"})).unwrap();
        let employs: LinkTypeDef = serde_json::from_value(json!({
            "key": "employs", "from_types": ["organization"], "to_types": ["person"],
            "attributes": [
                {"key": "position", "kind": "text", "classification": "personal"},
                {"key": "source", "kind": "text"}
            ]
        }))
        .unwrap();
        OrgSchema {
            types: vec![(person, 1, None), (org, 1, None)],
            links: vec![(employs, 1, None)],
            transition_rules: Vec::new(),
        }
    }

    fn ann() -> ObjectView {
        serde_json::from_value(json!({
            "id": "1a2b3c4d-0000-0000-0000-000000000000", "type_key": "person", "title": "Ann Smith",
            "native_id": "", "system": false, "version": 1, "valid_from": "", "created_at": "", "updated_at": "",
            "properties": {"notes": "met at the fair", "health": "x", "wikidata": "Q1"}
        }))
        .unwrap()
    }

    #[test]
    fn a_viewer_without_personal_read_sees_a_masked_person() {
        let s = schema();
        let r = Redaction::of(|p| p == SENSITIVE_READ);
        let mut v = ann();
        r.object(&s, &mut v);
        assert_eq!(v.title, "•••• 1a2b3c4d");
        assert_eq!(
            v.properties,
            json!({"health": "x", "wikidata": "Q1"})
                .as_object()
                .cloned()
                .unwrap()
        );
        assert_eq!(v.redacted, vec!["notes".to_string(), TITLE.into()]);
    }

    #[test]
    fn a_property_the_type_lost_is_hidden_from_a_masked_caller() {
        let s = schema();
        let mut v = ann();
        v.properties.insert("phone".into(), json!("0102"));
        let full = v.clone();
        Redaction::NONE.object(&s, &mut v);
        assert_eq!(v, full);
        Redaction::of(|p| p == PERSONAL_READ).object(&s, &mut v);
        assert!(!v.properties.contains_key("phone"), "{:?}", v.properties);
        assert_eq!(v.properties["wikidata"], "Q1");
    }

    #[test]
    fn a_proposal_hides_what_the_object_read_hides() {
        let s = schema();
        let mut p: ProposalView = serde_json::from_value(json!({
            "id": "9f000000-0000-0000-0000-000000000000", "kind": "object_update",
            "status": "proposed", "type_key": "person", "title": "Ann Smith",
            "refs": [{"id": "1a2b3c4d-0000-0000-0000-000000000000", "type_key": "person", "title": "Ann Smith"}],
            "values": {"health": "y", "wikidata": "Q2"}, "evidence": null, "origin": "flow:1@1:n",
            "created_at": "", "escalated": false,
            "changes": [{"key": "health", "before": "x", "after": "y"},
                        {"key": "wikidata", "before": "Q1", "after": "Q2"}]
        }))
        .unwrap();
        let full = p.clone();
        Redaction::of(|_| true).proposal(&s, &mut p);
        assert_eq!(p, full);
        // Without sensitive read: the stored and proposed values of `health` go.
        Redaction::of(|q| q == PERSONAL_READ).proposal(&s, &mut p);
        assert_eq!(
            p.values,
            json!({"wikidata": "Q2"}).as_object().cloned().unwrap()
        );
        assert_eq!(p.changes.len(), 1);
        assert_eq!(p.title.as_deref(), Some("Ann Smith"));
        // A marked object keeps no value and no name.
        let mut p = full.clone();
        let r = Redaction {
            objects: Some(Arc::new(
                ["1a2b3c4d-0000-0000-0000-000000000000".to_string()].into(),
            )),
            ..Redaction::NONE
        };
        r.proposal(&s, &mut p);
        assert!(p.values.is_empty() && p.changes.is_empty());
        assert_eq!(p.title.as_deref(), Some("•••• 9f000000"));
        assert_eq!(p.refs[0].title, "•••• 1a2b3c4d");
        // So does a detection about it, whose title may name it (SEC-133).
        for (r, values) in [(&r, 0), (&Redaction::ALL, 2)] {
            let mut p = full.clone();
            p.kind = ProposalKind::CaseEvent;
            p.type_key = "event".into();
            r.proposal(&s, &mut p);
            assert_eq!(p.title.as_deref(), Some("•••• 9f000000"));
            assert_eq!(p.values.len(), values);
        }
    }

    #[test]
    fn full_rights_change_nothing() {
        let s = schema();
        let mut v = ann();
        Redaction::of(|_| true).object(&s, &mut v);
        assert_eq!(v, ann());
    }

    #[test]
    fn sensitive_hidden_alone_keeps_the_name() {
        let s = schema();
        let mut v = ann();
        Redaction::of(|p| p == PERSONAL_READ).object(&s, &mut v);
        assert_eq!(v.title, "Ann Smith");
        assert_eq!(v.redacted, vec!["health".to_string()]);
    }

    #[test]
    fn links_lose_personal_attributes_and_masked_ends() {
        let s = schema();
        let mut l: LinkView = serde_json::from_value(json!({
            "id": 1, "link_type": "employs", "valid_from": "",
            "source": {"id": "org-1", "type_key": "organization", "title": "Acme"},
            "target": {"id": "1a2b3c4d-9", "type_key": "person", "title": "Ann Smith"},
            "attributes": {"position": "CEO", "source": "registry"}
        }))
        .unwrap();
        Redaction::ALL.link(&s, &mut l);
        assert_eq!(
            l.attributes,
            json!({"source": "registry"}).as_object().cloned().unwrap()
        );
        assert_eq!(l.source.title, "Acme");
        assert_eq!(l.target.title, "•••• 1a2b3c4d");
    }

    #[test]
    fn journal_entries_are_redacted_on_both_sides() {
        let s = schema();
        let before = serde_json::to_value(ann()).unwrap();
        let mut c = ChangeView {
            at: String::new(),
            action: "object.update".into(),
            source_ref: String::new(),
            before: before.clone(),
            after: before,
        };
        Redaction::ALL.change(&s, &mut c);
        for doc in [&c.before, &c.after] {
            assert_eq!(doc["title"], "•••• 1a2b3c4d");
            assert_eq!(doc["properties"], json!({"wikidata": "Q1"}));
        }
    }

    #[test]
    fn query_rows_are_redacted() {
        let s = schema();
        let mut r = QueryResult {
            count: 1,
            entities: None,
            rows: vec![QueryRow {
                object: ann(),
                latest: Default::default(),
                external_ids: Default::default(),
                links: vec![serde_json::from_value(json!({
                    "id": 1, "link_type": "employs", "valid_from": "",
                    "source": {"id": "2", "type_key": "organization", "title": "Acme", "native_id": ""},
                    "target": {"id": "1", "type_key": "person", "title": "Ann Smith", "native_id": ""},
                    "attributes": {"position": "CTO", "source": "register"}
                }))
                .unwrap()],
                links_truncated: false,
                identity: None,
            }],
        };
        Redaction::ALL.query(&s, &mut r);
        let l = &r.rows[0].links[0];
        assert!(l.target.title.starts_with("••••"), "{l:?}");
        assert_eq!(
            Value::Object(l.attributes.clone()),
            json!({"source": "register"})
        );
        assert_eq!(r.rows[0].object.title, "•••• 1a2b3c4d");
    }
}
