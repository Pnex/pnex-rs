//! What a deleted org leaves outside the database: its files in the object
//! storage and its telemetry in OpenObserve. The cascade removed every row,
//! so the job carries what is needed to find them.

use async_trait::async_trait;
use loco_rs::bgworker::BackgroundWorker;
use loco_rs::prelude::*;
use sea_orm::EntityTrait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::_entities::organizations;
use crate::services::artifact_store::S3Config;
use crate::services::openobserve::{Client, OpenobserveSettings};

/// Waits between two attempts (restart of the storage or of OpenObserve).
const RETRY_DELAYS_S: [u64; 3] = [5, 30, 120];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeOrgArgs {
    pub org_id: i64,
    /// Identifier in OpenObserve, `None` when the org never had telemetry.
    pub o2_org: Option<String>,
    /// Their frames are stored outside the `org_{id}/` prefix.
    pub stitch_jobs: Vec<Uuid>,
}

pub struct PurgeOrgWorker {
    ctx: AppContext,
}

impl PurgeOrgWorker {
    async fn purge(&self, args: &PurgeOrgArgs) -> Result<(), String> {
        let store = S3Config::from_config(&self.ctx.config).store()?;
        let mut files = store
            .delete_prefix(&format!("org_{}/", args.org_id))
            .await?;
        for job in &args.stitch_jobs {
            files += store.delete_prefix(&format!("stitch_jobs/{job}/")).await?;
        }
        let mut streams = 0;
        if let Some(o2_org) = &args.o2_org {
            let settings = OpenobserveSettings::from_config(&self.ctx.config)
                .ok_or("OpenObserve is not configured on this worker")?;
            streams = Client::new(&settings)
                .purge_org_streams(o2_org)
                .await?
                .len();
        }
        tracing::info!(org_id = args.org_id, files, streams, "deleted org purged");
        Ok(())
    }
}

#[async_trait]
impl BackgroundWorker<PurgeOrgArgs> for PurgeOrgWorker {
    fn build(ctx: &AppContext) -> Self {
        Self { ctx: ctx.clone() }
    }

    async fn perform(&self, args: PurgeOrgArgs) -> Result<()> {
        // Never the files of a living org, whatever the queue says.
        if organizations::Entity::find_by_id(args.org_id)
            .one(&self.ctx.db)
            .await?
            .is_some()
        {
            return Err(Error::string("the organization still exists: not purged"));
        }
        let mut delays = RETRY_DELAYS_S.iter();
        loop {
            let Err(err) = self.purge(&args).await else {
                return Ok(());
            };
            // A failed job keeps its arguments in the queue table.
            let Some(delay) = delays.next() else {
                tracing::error!(org_id = args.org_id, %err, "purge of a deleted org failed");
                return Err(Error::string(&err));
            };
            tracing::warn!(org_id = args.org_id, %err, "purge of a deleted org failed, retrying");
            tokio::time::sleep(std::time::Duration::from_secs(*delay)).await;
        }
    }
}
