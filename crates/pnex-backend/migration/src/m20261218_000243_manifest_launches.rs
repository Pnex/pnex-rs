//! A machine applies manifests through a request (api.md D1355).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN
                   ('object_create', 'object_update', 'link_create', 'link_update',
                    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark',
                    'instruction_version', 'outpost_read', 'manifest_apply'));

                 CREATE TABLE manifest_approvals (
                   service_account_id uuid PRIMARY KEY
                     REFERENCES iam_service_accounts(id) ON DELETE CASCADE,
                   automatic boolean NOT NULL,
                   routing jsonb NOT NULL,
                   updated_at timestamptz NOT NULL DEFAULT now()
                 );

                 CREATE TABLE manifest_launches (
                   proposal_id uuid PRIMARY KEY REFERENCES proposals(id) ON DELETE CASCADE,
                   org_id bigint NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
                   service_account_id uuid NOT NULL,
                   key_id uuid NOT NULL,
                   ciphertext bytea,
                   nonce bytea,
                   dek_id uuid REFERENCES secret_data_keys(id) ON DELETE SET NULL,
                   changes jsonb NOT NULL,
                   result jsonb NOT NULL DEFAULT '[]',
                   error text,
                   applying_until timestamptz,
                   created_at timestamptz NOT NULL DEFAULT now()
                 );
                 CREATE INDEX manifest_launches_open ON manifest_launches
                   (org_id, service_account_id) WHERE ciphertext IS NOT NULL;

                 -- The documents may hold secrets: they go with the decision, however it
                 -- is taken (a person, a validator, the expiry sweep).
                 CREATE FUNCTION pnex_forget_manifest() RETURNS trigger LANGUAGE plpgsql AS $f$
                 BEGIN
                   UPDATE manifest_launches
                     SET ciphertext = NULL, nonce = NULL, dek_id = NULL, applying_until = NULL
                     WHERE proposal_id = NEW.id;
                   RETURN NULL;
                 END $f$;
                 CREATE TRIGGER proposals_forget_manifest AFTER UPDATE OF status ON proposals
                   FOR EACH ROW WHEN (NEW.kind = 'manifest_apply' AND NEW.status <> 'proposed')
                   EXECUTE FUNCTION pnex_forget_manifest();",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "DROP TRIGGER proposals_forget_manifest ON proposals;
                 DROP FUNCTION pnex_forget_manifest();
                 DROP TABLE manifest_launches;
                 DROP TABLE manifest_approvals;
                 DELETE FROM proposals WHERE kind = 'manifest_apply';
                 ALTER TABLE proposals DROP CONSTRAINT proposals_kind;
                 ALTER TABLE proposals ADD CONSTRAINT proposals_kind CHECK (kind IN
                   ('object_create', 'object_update', 'link_create', 'link_update',
                    'link_close', 'case_event', 'object_erase', 'tool_call', 'dataset_mark',
                    'instruction_version', 'outpost_read'));",
            )
            .await?;
        Ok(())
    }
}
