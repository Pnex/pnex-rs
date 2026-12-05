use super::*;

// ─────────────────────── Versioned write ───────────────────────

/// Content of a new version (grouped for write_version's arity).
/// `pub(crate)`: reused by the server stitch worker (Take 360 V2),
/// which publishes its HD panorama as version n+1 of the asset.
pub(crate) struct IncomingVersion {
    pub filename: String,
    pub content_type: String,
    pub note: Option<String>,
    /// Ref-counted body: moved to the store without copying.
    pub bytes: axum::body::Bytes,
    /// Who wrote the version (D1066).
    pub prov: pnex_core::provenance::Provenance,
}

/// Writes a new version: **storage first, DB next** (an orphan blob
/// is acceptable/purgeable, a row without a blob is not);
/// on DB failure, the freshly written blob is deleted (best effort).
/// The new version becomes the asset's current version.
///
/// `pub(crate)` + `org_id` as a parameter (and not `&OrgContext`): the stitch
/// worker runs outside an HTTP request — it only carries an `org_id` re-read
/// from the job. Deliberate deviation from the original shape to avoid duplication.
pub(crate) async fn write_version(
    ctx: &AppContext,
    org_id: i64,
    asset: &media_assets::Model,
    incoming: IncomingVersion,
    settings: &MediaSettings,
) -> Result<media_versions::Model> {
    let IncomingVersion {
        filename,
        content_type,
        note,
        bytes,
        prov,
    } = incoming;
    // Per-version metadata (GPano); the content must fit the asset's kind.
    let sniff = media_sniff::detect(&filename, &bytes)
        .filter(|_| media_sniff::accepts(&asset.kind, &filename, &bytes))
        .ok_or_else(super::helpers::format_unsupported)?;
    let sha = sha256_hex(&bytes);
    let next = next_version_number(ctx, asset.id).await?;
    let key = MediaSettings::storage_key(org_id, asset.id, next, &filename);
    let store = settings.store().map_err(|_| Error::InternalServerError)?;
    store
        .put(&key, bytes.clone())
        .await
        .map_err(|_| Error::InternalServerError)?;
    record_version(
        ctx,
        org_id,
        asset,
        StoredVersion {
            number: next,
            filename,
            content_type,
            note,
            key,
            size: bytes.len() as i64,
            sha256: sha,
            sniff,
            prov,
        },
        store,
    )
    .await
}

/// Number of the next version of an asset (flow_versions school: incremental per asset).
pub(crate) async fn next_version_number(ctx: &AppContext, asset_id: Uuid) -> Result<i64> {
    Ok(media_versions::Entity::find()
        .filter(media_versions::Column::AssetId.eq(asset_id))
        .select_only()
        .column_as(media_versions::Column::VersionNumber.max(), "maxv")
        .into_tuple::<Option<i64>>()
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
        .flatten()
        .unwrap_or(0)
        + 1)
}

/// A version whose bytes are already at `key`.
pub(crate) struct StoredVersion {
    pub number: i64,
    pub filename: String,
    pub content_type: String,
    pub note: Option<String>,
    pub key: String,
    pub size: i64,
    pub sha256: String,
    pub sniff: crate::services::media_sniff::Sniff,
    /// Who wrote the version (D1066).
    pub prov: pnex_core::provenance::Provenance,
}

/// Records a stored version and makes it current; on DB failure the blob is deleted
/// (best effort): no row without a blob.
pub(crate) async fn record_version(
    ctx: &AppContext,
    org_id: i64,
    asset: &media_assets::Model,
    stored: StoredVersion,
    store: std::sync::Arc<dyn crate::services::media::MediaStore>,
) -> Result<media_versions::Model> {
    let StoredVersion {
        number: next,
        filename,
        content_type,
        note,
        key,
        size,
        sha256: sha,
        sniff,
        prov,
    } = stored;
    let version = media_versions::ActiveModel {
        id: Set(Uuid::new_v4()),
        asset_id: Set(asset.id),
        org_id: Set(org_id),
        version_number: Set(next),
        filename: Set(filename),
        // Allowlisted at write time (SEC-5): the stored type is what is
        // served. No declared type: the one of the identified content.
        content_type: Set(
            crate::services::media::safe_content_type(match content_type.trim() {
                "" | "application/octet-stream" => sniff.mime.unwrap_or(""),
                declared => declared,
            })
            .to_string(),
        ),
        size_bytes: Set(size),
        storage_key: Set(key.clone()),
        sha256: Set(Some(sha)),
        metadata: Set(sniff.metadata),
        note: Set(note),
        source_ref: Set(prov.source_ref.clone()),
        ai_generated: Set(prov.ai_generated),
        ai_model: Set(prov.ai_model.clone()),
        approved_by: Set(prov.approved_by),
        approved_at: Set(crate::services::provenance::approved_at(&prov)),
        ..Default::default()
    };
    let txn = ctx
        .db
        .begin()
        .await
        .map_err(|_| Error::InternalServerError)?;
    let version = match version.insert(&txn).await {
        Ok(v) => v,
        // Lost the version number to a concurrent upload: its file is ours alone.
        Err(_) => {
            tokio::spawn(async move {
                let _ = store.delete(&key).await;
            });
            return Err(Error::InternalServerError);
        }
    };
    // The new version becomes current.
    let mut a: media_assets::ActiveModel = asset.clone().into();
    a.current_version_id = Set(Some(version.id));
    a.updated_at = Set(chrono::Utc::now().into());
    a.update(&txn)
        .await
        .map_err(|_| Error::InternalServerError)?;
    txn.commit().await.map_err(|e| {
        // DB failed after put: purge the freshly written blob (best
        // effort) — no row without a blob.
        let store = store.clone();
        let key = key.clone();
        tokio::spawn(async move {
            let _ = store.delete(&key).await;
        });
        let _ = e;
        Error::InternalServerError
    })?;
    if crate::services::doc_search::is_indexed_kind(&asset.kind) {
        // The upload stands even if queuing fails: reindex recovers it (F4).
        if let Err(e) = crate::services::doc_search::enqueue(ctx, org_id, version.id).await {
            tracing::warn!(version = %version.id, error = %e, "document index not queued");
        }
    }
    Ok(version)
}
