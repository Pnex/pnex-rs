//! What a page holds for the rest of the org: its text in `text_chunks` (search) and its
//! `mentions` links in the ontology (pages.md P6). A pass reads again the pages whose
//! content changed, whatever wrote them: an editor, a flow, a template, a case.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::doc_extract::{chunk, ExtractedDoc, Section};
use pnex_core::ontology::api::LinkInput;
use pnex_core::ontology::REL_MENTIONS;
use pnex_core::pages::{page_href, DocReference, MAX_REFERENCE_SNIPPETS};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, FromQueryResult, QueryFilter,
    QuerySelect, Statement, TransactionTrait,
};
use uuid::Uuid;
use yrs::types::Attrs;
use yrs::{Any, Doc, ReadTxn, Text, Transact};

use super::content::{self, Target};
use super::{load, load_locked, write_server, PageError};
use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
use crate::models::_entities::{docs, resource_edges};
use crate::services::ontology::{self, links, Actor, OntologyError};

const EVERY: Duration = Duration::from_secs(5);
const BATCH: u64 = 50;
/// Pages read at most to find the ones that name a title (noura's bound).
const MAX_CANDIDATES: u64 = 200;
/// A shorter title names too many things to be worth a link.
const MIN_NAME_CHARS: usize = 3;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(sea_orm::DbBackend::Postgres, sql, values)
}

pub fn spawn_indexer(ctx: &AppContext) {
    let db = ctx.db.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(EVERY).await;
            if crate::services::singleton::my_turn(&db, "page-index", EVERY).await {
                if let Err(e) = index_due(&db).await {
                    tracing::warn!(error = %e, "pages: index pass failed");
                }
            }
        }
    });
}

/// Reads again the pages changed since they were last read.
pub async fn index_due(db: &DatabaseConnection) -> Result<(), PageError> {
    let due: Vec<Uuid> = docs::Entity::find()
        .select_only()
        .column(docs::Column::Id)
        .filter(sea_orm::sea_query::Expr::cust(
            "indexed_at IS DISTINCT FROM updated_at",
        ))
        .limit(BATCH)
        .into_tuple()
        .all(db)
        .await?;
    for id in due {
        if let Err(e) = index_page(db, id).await {
            tracing::warn!(doc_id = %id, error = %e, "pages: page not indexed");
        }
    }
    Ok(())
}

async fn index_page(db: &DatabaseConnection, id: Uuid) -> Result<(), PageError> {
    let txn = db.begin().await?;
    let Some(row) = docs::Entity::find_by_id(id)
        .lock_exclusive()
        .one(&txn)
        .await?
    else {
        return Ok(());
    };
    let read_at = row.updated_at;
    match load_locked(&txn, id, false).await {
        Ok(doc) => {
            let lines = content::lines(&doc);
            let chunks = chunk(&sections(&lines));
            crate::services::doc_search::write_chunks(&txn, row.org_id, "doc_id", id, &chunks)
                .await?;
            link(&txn, &row, &lines).await?;
        }
        // Read again only once its content changes: it will not get better by itself.
        Err(PageError::Corrupt(e)) => {
            tracing::warn!(doc_id = %id, error = %e, "pages: unreadable page skipped")
        }
        Err(e) => return Err(e),
    }
    docs::Entity::update_many()
        .col_expr(
            docs::Column::IndexedAt,
            sea_orm::sea_query::Expr::value(read_at),
        )
        .filter(docs::Column::Id.eq(id))
        .exec(&txn)
        .await?;
    txn.commit().await?;
    Ok(())
}

fn sections(lines: &[content::Line]) -> ExtractedDoc {
    let mut sections = vec![Section::default()];
    for l in lines {
        if l.heading && !l.text.trim().is_empty() {
            sections.push(Section {
                heading: Some(l.text.trim().to_string()),
                ..Default::default()
            });
        }
        // The heading is in the text too: a page may hold nothing else.
        let cur = sections.last_mut().expect("never empty");
        cur.text.push_str(&l.text);
        cur.text.push('\n');
    }
    ExtractedDoc {
        sections,
        page_count: None,
    }
}

/// Opens and closes the `mentions` links of the page so that they match its text.
/// The writer is the page: citing an object changes nothing on it, whatever its write role.
async fn link<C: ConnectionTrait>(
    db: &C,
    page: &docs::Model,
    lines: &[content::Line],
) -> Result<(), PageError> {
    let Some(source) = page.object_id else {
        return Ok(());
    };
    let actor = Actor {
        user_id: None,
        source_ref: format!("page:{}", page.id),
        ..Actor::manual(0, OrgMemberRole::Owner)
    };
    let mut wanted: HashSet<Uuid> = HashSet::new();
    let mut pages: Vec<Uuid> = Vec::new();
    for (_, target) in lines.iter().flat_map(|l| &l.cites) {
        match target {
            Target::Object(id) => {
                wanted.insert(*id);
            }
            Target::Page(id) => pages.push(*id),
        }
    }
    if !pages.is_empty() {
        let ids: Vec<Option<Uuid>> = docs::Entity::find()
            .select_only()
            .column(docs::Column::ObjectId)
            .filter(docs::Column::OrgId.eq(page.org_id))
            .filter(docs::Column::Id.is_in(pages))
            .into_tuple()
            .all(db)
            .await?;
        wanted.extend(ids.into_iter().flatten());
    }
    wanted.remove(&source);
    let open = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(page.org_id))
        .filter(resource_edges::Column::Relation.eq(REL_MENTIONS))
        .filter(resource_edges::Column::SourceObjectId.eq(source))
        .filter(resource_edges::Column::ValidTo.is_null())
        .all(db)
        .await?;
    for edge in open {
        let kept = edge.target_object_id.is_some_and(|t| wanted.remove(&t));
        // A link someone opened by hand is theirs.
        if !kept && edge.source_ref.as_deref() == Some(actor.source_ref.as_str()) {
            skip_refused(
                links::close(db, page.org_id, &actor, edge.id, None).await,
                page.id,
            )?;
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let schema = ontology::schema(db, page.org_id).await?;
    for target in wanted {
        let input = LinkInput {
            link_type: REL_MENTIONS.into(),
            source_id: source.to_string(),
            target_id: target.to_string(),
            ..Default::default()
        };
        skip_refused(
            links::create_with(db, &schema, page.org_id, &actor, &input).await,
            page.id,
        )?;
    }
    Ok(())
}

/// An object archived, erased or of another org gets no link; the page stays as it is.
fn skip_refused<T>(result: Result<T, OntologyError>, page: Uuid) -> Result<(), PageError> {
    match result {
        Ok(_) => Ok(()),
        Err(OntologyError::Db(e)) => Err(e.into()),
        Err(e) => {
            tracing::debug!(doc_id = %page, error = %e, "pages: mention without a link");
            Ok(())
        }
    }
}

// ─────────────────────────── Reads ───────────────────────────

#[derive(FromQueryResult)]
struct PageRow {
    id: Uuid,
    title: String,
    updated_at: sea_orm::prelude::DateTimeWithTimeZone,
}

impl PageRow {
    fn view(self, snippets: Vec<pnex_core::pages::DocSnippet>) -> DocReference {
        DocReference {
            id: self.id,
            title: self.title,
            updated_at: self.updated_at.to_rfc3339(),
            snippets,
        }
    }
}

/// Pages that cite the page `id` (its object: `object`), latest first.
pub async fn backlinks(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    object: Uuid,
    hidden: &[Uuid],
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<DocReference>), PageError> {
    const FROM: &str = "FROM docs d WHERE d.org_id = $1 AND d.object_id <> ALL($3) AND EXISTS ( \
         SELECT 1 FROM resource_edges e WHERE e.org_id = $1 AND e.relation = 'mentions' \
           AND e.valid_to IS NULL AND e.target_object_id = $2 AND e.source_object_id = d.object_id)";
    let scope: Vec<sea_orm::Value> = vec![org_id.into(), object.into(), hidden.to_vec().into()];
    let count: i64 = db
        .query_one_raw(stmt(&format!("SELECT count(*) AS n {FROM}"), scope.clone()))
        .await?
        .map(|r| r.try_get("", "n"))
        .transpose()?
        .unwrap_or(0);
    let mut values = scope;
    values.extend([limit.into(), offset.into()]);
    let rows = PageRow::find_by_statement(stmt(
        &format!(
            "SELECT d.id, d.title, d.updated_at {FROM} \
             ORDER BY d.updated_at DESC, d.id LIMIT $4 OFFSET $5"
        ),
        values,
    ))
    .all(db)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let doc = load(db, row.id).await?;
        let snippets = content::lines(&doc)
            .iter()
            .flat_map(|l| l.cites.iter().map(move |c| (l, c)))
            .filter(|(_, (_, t))| *t == Target::Object(object) || *t == Target::Page(id))
            .take(MAX_REFERENCE_SNIPPETS)
            .map(|(l, (r, _))| content::snippet(&l.text, r.clone()))
            .collect();
        out.push(row.view(snippets));
    }
    Ok((count, out))
}

/// Pages whose text names `title` without linking it, latest first.
// shortcut: reads at most MAX_CANDIDATES pages per call; keep the mentions found by the
// index pass once an org goes past that.
pub async fn unlinked(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    title: &str,
    hidden: &[Uuid],
) -> Result<Vec<DocReference>, PageError> {
    let title = title.trim();
    if title.chars().count() < MIN_NAME_CHARS {
        return Ok(Vec::new());
    }
    let mut pattern = String::from("%");
    for c in title.chars() {
        if matches!(c, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    let rows = PageRow::find_by_statement(stmt(
        "SELECT d.id, d.title, d.updated_at FROM docs d \
         WHERE d.org_id = $1 AND d.id <> $2 AND d.object_id <> ALL($5) AND d.id IN ( \
           SELECT c.doc_id FROM text_chunks c \
           WHERE c.org_id = $1 AND c.doc_id IS NOT NULL AND c.content ILIKE $3) \
         ORDER BY d.updated_at DESC, d.id LIMIT $4",
        vec![
            org_id.into(),
            id.into(),
            pattern.into(),
            (MAX_CANDIDATES as i64).into(),
            hidden.to_vec().into(),
        ],
    ))
    .all(db)
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let doc = load(db, row.id).await?;
        let snippets: Vec<_> = content::lines(&doc)
            .iter()
            .flat_map(|l| {
                l.mentions_of(title)
                    .into_iter()
                    .map(|r| content::snippet(&l.text, r))
                    .collect::<Vec<_>>()
            })
            .take(MAX_REFERENCE_SNIPPETS)
            .collect();
        if !snippets.is_empty() {
            out.push(row.view(snippets));
        }
    }
    Ok(out)
}

/// Turns each unlinked `title` in the page `source` into a link to the page `target`.
/// Only a mark is added: the text, its style and its comments stay as they are.
pub async fn link_mentions(
    db: &DatabaseConnection,
    valkey_url: Option<String>,
    source: Uuid,
    target: Uuid,
    title: &str,
) -> Result<usize, PageError> {
    let doc = load(db, source).await?;
    let (linked, update) = add_links(&doc, title, target);
    if linked > 0 {
        write_server(db, valkey_url, source, update).await?;
    }
    Ok(linked)
}

fn add_links(doc: &Doc, title: &str, target: Uuid) -> (usize, Vec<u8>) {
    let lines = content::lines(doc);
    let before = doc.transact().state_vector();
    let mut linked = 0;
    {
        let mut txn = doc.transact_mut();
        for l in &lines {
            for found in l.mentions_of(title) {
                let Some(p) = l
                    .plain
                    .iter()
                    .find(|p| p.range.start <= found.start && found.end <= p.range.end)
                else {
                    continue;
                };
                let href = HashMap::from([("href".to_string(), Any::from(page_href(target)))]);
                let attrs = Attrs::from([("link".into(), Any::from(href))]);
                let at = p.at + (found.start - p.range.start) as u32;
                p.node.format(&mut txn, at, found.len() as u32, attrs);
                linked += 1;
            }
        }
    }
    let update = doc.transact().encode_state_as_update_v1(&before);
    (linked, update)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linking_a_mention_keeps_the_text_and_its_style() {
        let doc = Doc::new();
        super::super::seed::append_markdown(
            &doc,
            "Été : read the Pump **man**ual, then the pump manual.",
        );
        let peer = Doc::new();
        super::super::apply(&peer, &super::super::encode(&doc)).unwrap();
        let target = Uuid::new_v4();
        let (n, update) = add_links(&doc, "Pump manual", target);
        assert_eq!(n, 2);
        // An editor holding the page receives only the marks.
        super::super::apply(&peer, &update).unwrap();
        super::super::schema::validate(&peer).unwrap();
        let l = &content::lines(&peer)[0];
        assert_eq!(l.text, "Été : read the Pump manual, then the pump manual.");
        let cited: Vec<&str> = l.cites.iter().map(|(r, _)| &l.text[r.clone()]).collect();
        assert_eq!(cited, ["Pump manual", "pump manual"]);
        assert!(l.cites.iter().all(|(_, t)| *t == Target::Page(target)));
        assert!(l.mentions_of("pump manual").is_empty());
        assert!(super::super::pdf::markdown_of(&peer)
            .contains(&format!("**[man](/pages?id={target})**")));
        assert_eq!(
            add_links(&peer, "Pump manual", target).0,
            0,
            "once is enough"
        );
    }
}
