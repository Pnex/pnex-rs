//! Connectors (pipelines.md D352): saved access to an outside database. Only
//! this server connects, through the egress rule of `pnex_core::connectors`, to the
//! address it checked, so that a name resolving elsewhere later changes nothing.

use std::net::SocketAddr;
use std::time::Duration;

use pnex_core::connectors::{
    egress_policy, Connector, ConnectorHosts, ConnectorInput, ConnectorKind, ConnectorTest,
    RestAuth, RestSettings, S3Settings, WebhookSeries, WebhookSettings, ALLOWED_HOSTS_MAX,
    HOST_MAX,
};
use pnex_core::err_codes;
use pnex_core::named_query::node::{DirectAuth, DirectProxy, DirectTarget};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlSslMode};
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use sqlx::{ConnectOptions, Connection, Executor, PgConnection};
use uuid::Uuid;

use crate::services::clickhouse::ChTarget;
use crate::services::mongo::MongoTarget;
use crate::services::mssql::MsTarget;
use crate::services::search::SearchTarget;
use crate::services::secrets::store::{self, StoreError, Writer};
use crate::services::secrets::{connector as vault, Keyring};
use crate::services::trino::TrinoTarget;
use crate::services::webhook_series;

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum ConnectorError {
    Invalid { field: String, token: String },
    NotFound,
    NameTaken,
    VersionConflict { current: i32 },
    Store(StoreError),
    Db(DbErr),
}

impl From<DbErr> for ConnectorError {
    fn from(e: DbErr) -> Self {
        Self::Db(e)
    }
}

impl From<StoreError> for ConnectorError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// Who writes: a typed password needs the right to write secrets.
#[derive(Clone, Copy)]
pub struct Author {
    pub user_id: i64,
    pub can_write_secrets: bool,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const SELECT: &str = "SELECT id, name, kind, host, port, database, username, tls, \
    settings, secret_id IS NOT NULL AS has_password, secret_id, \
    (SELECT s.name FROM org_secrets s WHERE s.id = connectors.secret_id) AS secret_id_name, collection, version, \
    (SELECT jsonb_build_object('error', s.error, 'unseen_fields', s.unseen, 'kept_until', \
       to_char(s.kept_until AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')) \
     FROM series_subscriptions s WHERE s.connector_id = connectors.id) AS series_state, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at, \
    to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at \
    FROM connectors";

fn kind_of(r: &QueryResult) -> Result<ConnectorKind, DbErr> {
    let wire: String = r.try_get("", "kind")?;
    ConnectorKind::parse(&wire)
        .ok_or_else(|| DbErr::Custom(format!("unknown connector kind {wire}")))
}

/// The settings of a REST connector; a stored value that no longer parses reads as
/// the defaults rather than failing the whole list.
fn rest_of(r: &QueryResult, kind: ConnectorKind) -> Result<Option<RestSettings>, DbErr> {
    if kind != ConnectorKind::Rest {
        return Ok(None);
    }
    let v: serde_json::Value = r.try_get("", "settings")?;
    Ok(Some(serde_json::from_value(v).unwrap_or_default()))
}

fn webhook_of(r: &QueryResult, kind: ConnectorKind) -> Result<Option<WebhookSettings>, DbErr> {
    if kind != ConnectorKind::Webhook {
        return Ok(None);
    }
    let v: serde_json::Value = r.try_get("", "settings")?;
    Ok(Some(serde_json::from_value(v).unwrap_or_default()))
}

fn s3_of(r: &QueryResult, kind: ConnectorKind) -> Result<Option<S3Settings>, DbErr> {
    if kind != ConnectorKind::S3 {
        return Ok(None);
    }
    let v: serde_json::Value = r.try_get("", "settings")?;
    Ok(Some(serde_json::from_value(v).unwrap_or_default()))
}

/// What goes into the `settings` column.
fn settings_json(input: &ConnectorInput) -> String {
    let json = match input.kind {
        ConnectorKind::Rest => input.rest.as_ref().map(serde_json::to_string),
        ConnectorKind::Webhook => Some(serde_json::to_string(
            &input.webhook.clone().unwrap_or_default(),
        )),
        ConnectorKind::S3 => input.s3.as_ref().map(serde_json::to_string),
        ConnectorKind::Postgres
        | ConnectorKind::Mysql
        | ConnectorKind::Sqlserver
        | ConnectorKind::Clickhouse
        | ConnectorKind::Trino
        | ConnectorKind::Mongodb
        | ConnectorKind::Elasticsearch
        | ConnectorKind::Git
        | ConnectorKind::Syslog => None,
    };
    json.and_then(Result::ok).unwrap_or_else(|| "{}".into())
}

fn view(r: &QueryResult) -> Result<Connector, DbErr> {
    let kind = kind_of(r)?;
    Ok(Connector {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        name: r.try_get("", "name")?,
        kind,
        host: r.try_get("", "host")?,
        port: r.try_get("", "port")?,
        database: r.try_get("", "database")?,
        username: r.try_get("", "username")?,
        tls: r.try_get("", "tls")?,
        rest: rest_of(r, kind)?,
        webhook: webhook_of(r, kind)?,
        s3: s3_of(r, kind)?,
        series_state: r
            .try_get::<Option<serde_json::Value>>("", "series_state")?
            .and_then(|v| serde_json::from_value(v).ok()),
        has_password: r.try_get("", "has_password")?,
        password: crate::services::secrets::store::view_of(r, "secret_id")?,
        collection: r.try_get("", "collection")?,
        version: r.try_get("", "version")?,
        created_at: r.try_get("", "created_at")?,
        updated_at: r.try_get("", "updated_at")?,
    })
}

fn series_of(input: &ConnectorInput) -> Option<&WebhookSeries> {
    let webhook = (input.kind == ConnectorKind::Webhook).then_some(input.webhook.as_ref());
    webhook.flatten()?.series.as_ref()
}

fn checked(input: &ConnectorInput) -> Result<(), ConnectorError> {
    match input.violation() {
        Some((field, token)) => Err(ConnectorError::Invalid {
            field: field.into(),
            token,
        }),
        None => Ok(()),
    }
}

/// The collection a connector serves: none, one of the org's, an installed pack's, or an
/// API's of the catalogue.
async fn collection_ok(
    db: &DatabaseConnection,
    org_id: i64,
    input: &ConnectorInput,
) -> Result<(), ConnectorError> {
    let c = input.collection.trim();
    let found = c.is_empty()
        || crate::services::named_requests::collections::of_org(db, org_id, c)
            .await?
            .is_some()
        || db
            .query_one_raw(stmt(
                "SELECT 1 AS x FROM packs WHERE org_id = $1 AND key = $2",
                vec![org_id.into(), c.into()],
            ))
            .await?
            .is_some()
        || crate::services::named_requests::catalogue::has(db, org_id, c).await?;
    if found {
        Ok(())
    } else {
        Err(ConnectorError::Invalid {
            field: "collection".into(),
            token: "invalid".into(),
        })
    }
}

pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Connector, ConnectorError> {
    let sql = format!("{SELECT} WHERE org_id = $1 AND id = $2");
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), id.into()]))
        .await?
        .ok_or(ConnectorError::NotFound)?;
    Ok(view(&row)?)
}

pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<Connector>), ConnectorError> {
    let total = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM connectors WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    let sql = format!("{SELECT} WHERE org_id = $1 ORDER BY name LIMIT $2 OFFSET $3");
    let rows = db
        .query_all_raw(stmt(&sql, vec![org_id.into(), limit.into(), offset.into()]))
        .await?;
    Ok((total, rows.iter().map(view).collect::<Result<_, _>>()?))
}

fn writer(org_id: i64, by: Author) -> Writer {
    Writer {
        org_id: Some(org_id),
        user_id: Some(by.user_id),
    }
}

pub async fn create(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    by: Author,
    input: &ConnectorInput,
) -> Result<Connector, ConnectorError> {
    checked(input)?;
    collection_ok(db, org_id, input).await?;
    let name = input.name.trim();
    let id = Uuid::new_v4();
    let txn = db.begin().await?;
    if named(&txn, org_id, name).await? {
        return Err(ConnectorError::NameTaken);
    }
    let secret = vault::save(
        &txn,
        ring,
        writer(org_id, by),
        by.can_write_secrets,
        id,
        name,
        None,
        None,
        input.password.as_ref(),
    )
    .await?;
    insert(&txn, org_id, by.user_id, id, input, secret).await?;
    webhook_series::save(&txn, org_id, id, series_of(input), false).await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// Creates the connector a pack ships, without a secret, unless the org has one of
/// that name: that one is the org's and is left alone (connectors.md D1232).
pub async fn create_shipped(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    shipped: &pnex_core::connectors::PackConnector,
    pack: &str,
) -> Result<(), ConnectorError> {
    // It serves the requests of its pack (D1292).
    let input = ConnectorInput {
        collection: pack.to_string(),
        ..ConnectorInput::from(shipped.clone())
    };
    checked(&input)?;
    if !named(db, org_id, input.name.trim()).await? {
        insert(db, org_id, user_id, Uuid::new_v4(), &input, None).await?;
    }
    Ok(())
}

async fn named<C: ConnectionTrait>(db: &C, org_id: i64, name: &str) -> Result<bool, DbErr> {
    Ok(db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM connectors WHERE org_id = $1 AND name = $2",
            vec![org_id.into(), name.into()],
        ))
        .await?
        .is_some())
}

async fn insert<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    user_id: i64,
    id: Uuid,
    input: &ConnectorInput,
    secret: Option<Uuid>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        "INSERT INTO connectors (id, org_id, name, kind, host, port, database, username, tls, \
           secret_id, created_by, settings, collection) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12::jsonb, $13)",
        vec![
            id.into(),
            org_id.into(),
            input.name.trim().into(),
            input.kind.wire().into(),
            input.host.trim().into(),
            input.port.into(),
            input.database.trim().into(),
            input.username.trim().into(),
            input.tls.into(),
            secret.into(),
            user_id.into(),
            settings_json(input).into(),
            input.collection.trim().into(),
        ],
    ))
    .await?;
    Ok(())
}

pub async fn update(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    by: Author,
    id: Uuid,
    input: &ConnectorInput,
) -> Result<Connector, ConnectorError> {
    checked(input)?;
    collection_ok(db, org_id, input).await?;
    let Some(expected) = input.expected_version else {
        return Err(ConnectorError::Invalid {
            field: "expected_version".into(),
            token: "required".into(),
        });
    };
    let current = get(db, org_id, id).await?;
    let name = input.name.trim();
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT secret_id FROM connectors WHERE org_id = $1 AND id = $2 FOR UPDATE",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(ConnectorError::NotFound)?;
    let held: Option<Uuid> = row.try_get("", "secret_id")?;
    let taken = txn
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM connectors WHERE org_id = $1 AND name = $2 AND id <> $3",
            vec![org_id.into(), name.into(), id.into()],
        ))
        .await?
        .is_some();
    if taken {
        return Err(ConnectorError::NameTaken);
    }
    let secret = vault::save(
        &txn,
        ring,
        writer(org_id, by),
        by.can_write_secrets,
        id,
        name,
        Some(&current.name),
        held,
        input.password.as_ref(),
    )
    .await?;
    // A connector pointed elsewhere keeps no password unless one is given again: the
    // stored password must not be sent to a host its author never meant it for.
    let token_url = |r: Option<&RestSettings>| r.map(|r| r.token_url.trim().to_string());
    let moved = current.host != input.host.trim()
        || current.port != input.port
        || current.kind != input.kind
        || (current.tls && !input.tls)
        || token_url(current.rest.as_ref()) != token_url(input.rest.as_ref());
    if moved && input.password.is_none() && held.is_some() {
        return Err(ConnectorError::Invalid {
            field: "password".into(),
            token: "required".into(),
        });
    }
    // Naming the secret in place again is wiring it to the new host (R9).
    store::keep_destination(
        by.can_write_secrets,
        "password",
        held,
        input.password.as_ref(),
        moved,
    )?;
    let done = txn
        .execute_raw(stmt(
            "UPDATE connectors SET name = $3, kind = $4, host = $5, port = $6, database = $7, \
               username = $8, tls = $9, secret_id = $10, settings = $12::jsonb, \
               collection = $13, version = version + 1, updated_at = now() \
             WHERE org_id = $1 AND id = $2 AND version = $11",
            vec![
                org_id.into(),
                id.into(),
                name.into(),
                input.kind.wire().into(),
                input.host.trim().into(),
                input.port.into(),
                input.database.trim().into(),
                input.username.trim().into(),
                input.tls.into(),
                secret.into(),
                expected.into(),
                settings_json(input).into(),
                input.collection.trim().into(),
            ],
        ))
        .await?;
    if done.rows_affected() != 1 {
        return Err(ConnectorError::VersionConflict {
            current: current.version,
        });
    }
    let before = current.webhook.as_ref().and_then(|w| w.series.as_ref());
    let series = series_of(input);
    let sums = |s: &WebhookSeries| (s.name.clone(), s.spec.clone());
    let changed = before.map(sums) != series.map(sums);
    webhook_series::save(&txn, org_id, id, series, changed).await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), ConnectorError> {
    let current = get(db, org_id, id).await?;
    let txn = db.begin().await?;
    vault::release(&txn, Some(org_id), id, &current.name).await?;
    txn.execute_raw(stmt(
        "DELETE FROM connectors WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    txn.commit().await?;
    Ok(())
}

pub async fn allowed_hosts(db: &DatabaseConnection, org_id: i64) -> Result<ConnectorHosts, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT host FROM connector_allowed_hosts WHERE org_id = $1 ORDER BY host",
            vec![org_id.into()],
        ))
        .await?;
    let hosts = rows
        .iter()
        .map(|r| r.try_get("", "host"))
        .collect::<Result<_, _>>()?;
    Ok(ConnectorHosts { hosts })
}

/// Replaces the list. Platform admin only (Q-P2): every member owns a personal org,
/// so an org admin must not open the network of the deployment.
pub async fn set_allowed_hosts(
    db: &DatabaseConnection,
    org_id: i64,
    hosts: &[String],
    by: i64,
) -> Result<ConnectorHosts, ConnectorError> {
    let invalid = |token: String| ConnectorError::Invalid {
        field: "hosts".into(),
        token,
    };
    if hosts.len() > ALLOWED_HOSTS_MAX {
        return Err(invalid(format!("max_items:{ALLOWED_HOSTS_MAX}")));
    }
    let clean: Vec<String> = hosts.iter().map(|h| h.trim().to_lowercase()).collect();
    if clean.iter().any(|h| h.is_empty() || h.len() > HOST_MAX) {
        return Err(invalid("invalid".into()));
    }
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "DELETE FROM connector_allowed_hosts WHERE org_id = $1",
        vec![org_id.into()],
    ))
    .await?;
    for host in &clean {
        txn.execute_raw(stmt(
            "INSERT INTO connector_allowed_hosts (org_id, host, updated_by) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
            vec![org_id.into(), host.clone().into(), by.into()],
        ))
        .await?;
    }
    txn.commit().await?;
    Ok(allowed_hosts(db, org_id).await?)
}

/// A checked way to reach a connector. Holds its secret as long as the run needs it.
pub(crate) enum Target {
    Pg(Box<PgTarget>),
    My(Box<MyTarget>),
    Ms(Box<MsTarget>),
    Ch(Box<ChTarget>),
    Trino(Box<TrinoTarget>),
    Mongo(Box<MongoTarget>),
    Search(Box<SearchTarget>),
    Rest(Box<RestTarget>),
    /// The same requests, with what git asks around them (code-map.md D1368).
    Git(Box<RestTarget>),
    /// A bucket of the org (governance.md D1581).
    S3(Box<S3Target>),
    /// A syslog server (governance.md D1580).
    Syslog(SyslogTarget),
    /// Reached by nobody: an import reads its inbox (D795).
    Webhook {
        id: Uuid,
        has_secret: bool,
    },
}

pub(crate) struct PgTarget {
    options: PgConnectOptions,
}

/// Why no connection: codes only, the text of an outside server stays in the logs.
pub(crate) type Refusal = &'static str;

/// Resolves the connector of the org with its secret and the address it may reach.
pub(crate) async fn target<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    org_id: i64,
    name: Option<&str>,
    id: Option<Uuid>,
) -> Result<Target, Refusal> {
    let by_db = |_e: DbErr| err_codes::CONNECTOR_UNREACHABLE;
    const COLUMNS: &str =
        "SELECT id, kind, host, port, database, username, tls, settings, secret_id FROM connectors";
    let row = match (name, id) {
        (Some(name), _) => {
            db.query_one_raw(stmt(
                &format!("{COLUMNS} WHERE org_id = $1 AND name = $2"),
                vec![org_id.into(), name.into()],
            ))
            .await
        }
        (_, Some(id)) => {
            db.query_one_raw(stmt(
                &format!("{COLUMNS} WHERE org_id = $1 AND id = $2"),
                vec![org_id.into(), id.into()],
            ))
            .await
        }
        _ => Ok(None),
    }
    .map_err(by_db)?
    .ok_or(err_codes::CONNECTOR_NOT_FOUND)?;
    let kind = kind_of(&row).map_err(by_db)?;
    if kind == ConnectorKind::Webhook {
        let secret: Option<Uuid> = row.try_get("", "secret_id").map_err(by_db)?;
        return Ok(Target::Webhook {
            id: row.try_get("", "id").map_err(by_db)?,
            has_secret: secret.is_some(),
        });
    }
    let host: String = row.try_get("", "host").map_err(by_db)?;
    let port: i32 = row.try_get("", "port").map_err(by_db)?;
    let tls: bool = row.try_get("", "tls").map_err(by_db)?;
    let username: String = row.try_get("", "username").map_err(by_db)?;
    let secret: Option<Uuid> = row.try_get("", "secret_id").map_err(by_db)?;

    let listed = db
        .query_one_raw(stmt(
            "SELECT 1 AS x FROM connector_allowed_hosts WHERE org_id = $1 AND host = $2",
            vec![org_id.into(), host.to_lowercase().into()],
        ))
        .await
        .map_err(by_db)?
        .is_some();
    let process = pnex_core::egress::policy();
    let policy = egress_policy(listed, process);
    if pnex_core::egress::check_host(&host, policy).is_some() {
        return Err(err_codes::CONNECTOR_HOST_REFUSED);
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port as u16))
        .await
        .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?
        .collect();
    let Some(addr) = pnex_core::egress::filter_addrs(addrs, policy)
        .into_iter()
        .next()
    else {
        return Err(err_codes::CONNECTOR_HOST_REFUSED);
    };
    // Without TLS the secret crosses the network in the clear: a host the platform
    // admin listed only, or a development server.
    if !tls && !listed && process != pnex_core::egress::EgressPolicy::Open {
        return Err(err_codes::CONNECTOR_HOST_REFUSED);
    }
    let secret = match secret {
        Some(secret) => Some(
            store::reveal(db, ring, Some(org_id), secret)
                .await
                .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?,
        ),
        None => None,
    };
    if kind == ConnectorKind::Rest {
        let settings = rest_of(&row, kind).map_err(by_db)?.unwrap_or_default();
        return RestTarget::new(host, addr, tls, settings, username, secret)
            .map(|t| Target::Rest(Box::new(t)));
    }
    if kind == ConnectorKind::Syslog {
        return Ok(Target::Syslog(SyslogTarget { host, addr, tls }));
    }
    if kind == ConnectorKind::S3 {
        let settings = s3_of(&row, kind).map_err(by_db)?.unwrap_or_default();
        let bucket: String = row.try_get("", "database").map_err(by_db)?;
        return S3Target::new(
            &host,
            addr,
            tls,
            &bucket,
            &settings.region,
            &username,
            secret,
        )
        .map(|t| Target::S3(Box::new(t)));
    }
    if kind == ConnectorKind::Git {
        return RestTarget::git(host, addr, tls, username, secret)
            .map(|t| Target::Git(Box::new(t)));
    }
    if kind == ConnectorKind::Mysql {
        // TLS is required by the input check; a row older than it is refused here
        // too, so that the password never goes out RSA-encrypted (D792).
        if !tls {
            return Err(err_codes::CONNECTOR_HOST_REFUSED);
        }
        let mut options = MySqlConnectOptions::new()
            .host(&addr.ip().to_string())
            .port(addr.port())
            .database(
                row.try_get::<String>("", "database")
                    .map_err(by_db)?
                    .as_str(),
            )
            .username(&username)
            // shortcut: TLS without checking the certificate, as for PostgreSQL above.
            .ssl_mode(MySqlSslMode::Required);
        if let Some(password) = &secret {
            options = options.password(password);
        }
        return Ok(Target::My(Box::new(MyTarget { options })));
    }
    if kind == ConnectorKind::Clickhouse {
        let database: String = row.try_get("", "database").map_err(by_db)?;
        let password = secret.unwrap_or_default();
        return ChTarget::new(&host, addr, tls, username, password, database)
            .map(|t| Target::Ch(Box::new(t)));
    }
    if kind == ConnectorKind::Trino {
        let database: String = row.try_get("", "database").map_err(by_db)?;
        return TrinoTarget::new(&host, addr, tls, username, secret, database)
            .map(|t| Target::Trino(Box::new(t)));
    }
    if kind == ConnectorKind::Elasticsearch {
        return SearchTarget::new(&host, addr, tls, username, secret)
            .map(|t| Target::Search(Box::new(t)));
    }
    if kind == ConnectorKind::Mongodb {
        return Ok(Target::Mongo(Box::new(MongoTarget {
            host,
            addr,
            tls,
            username,
            password: secret.unwrap_or_default(),
            database: row.try_get("", "database").map_err(by_db)?,
        })));
    }
    if kind == ConnectorKind::Sqlserver {
        if !tls {
            return Err(err_codes::CONNECTOR_HOST_REFUSED);
        }
        let mut config = tiberius::Config::new();
        // The name goes to a server that hosts several; the socket goes to the address.
        config.host(&host);
        config.port(addr.port());
        config.database(row.try_get::<String>("", "database").map_err(by_db)?);
        config.authentication(tiberius::AuthMethod::sql_server(
            &username,
            secret.as_deref().unwrap_or_default(),
        ));
        config.application_name("pnex-connector");
        config.encryption(tiberius::EncryptionLevel::Required);
        // shortcut: TLS without checking the certificate, as for PostgreSQL below.
        config.trust_cert();
        return Ok(Target::Ms(Box::new(MsTarget { addr, config })));
    }
    let mut options = PgConnectOptions::new()
        .host(&addr.ip().to_string())
        .port(addr.port())
        .database(
            row.try_get::<String>("", "database")
                .map_err(by_db)?
                .as_str(),
        )
        .username(&username)
        // shortcut: TLS without checking the certificate, since the connection goes to
        // the checked address and not the name; pass the name to verify it when a
        // customer asks for it.
        .ssl_mode(if tls {
            PgSslMode::Require
        } else {
            PgSslMode::Disable
        })
        .application_name("pnex-connector")
        // Set at startup: a query cannot undo it with a COMMIT.
        .options([("default_transaction_read_only", "on")]);
    if let Some(password) = secret {
        options = options.password(&password);
    }
    Ok(Target::Pg(Box::new(PgTarget { options })))
}

impl PgTarget {
    pub(crate) async fn connect(
        self,
        statement_timeout: Duration,
    ) -> Result<PgConnection, Refusal> {
        let timeout = format!("{}", statement_timeout.as_millis());
        let options = self
            .options
            .options([("statement_timeout", timeout.as_str())])
            .disable_statement_logging();
        match tokio::time::timeout(CONNECT_TIMEOUT, options.connect()).await {
            Ok(Ok(conn)) => Ok(conn),
            Ok(Err(e)) => {
                tracing::info!(error = %e, "connector not connected");
                Err(err_codes::CONNECTOR_UNREACHABLE)
            }
            Err(_) => Err(err_codes::CONNECTOR_UNREACHABLE),
        }
    }
}

pub(crate) struct MyTarget {
    options: MySqlConnectOptions,
}

impl MyTarget {
    /// A session that reads only, with a time limit per statement.
    pub(crate) async fn connect(self, timeout: Duration) -> Result<MySqlConnection, Refusal> {
        let options = self.options.disable_statement_logging();
        let mut conn = match tokio::time::timeout(CONNECT_TIMEOUT, options.connect()).await {
            Ok(Ok(conn)) => conn,
            Ok(Err(e)) => {
                tracing::info!(error = %e, "connector not connected");
                return Err(err_codes::CONNECTOR_UNREACHABLE);
            }
            Err(_) => return Err(err_codes::CONNECTOR_UNREACHABLE),
        };
        if (&mut conn)
            .execute("SET SESSION TRANSACTION READ ONLY")
            .await
            .is_err()
        {
            return Err(err_codes::CONNECTOR_UNREACHABLE);
        }
        // MySQL only; MariaDB has no such variable and keeps the run's own limit.
        let limit = format!("SET SESSION MAX_EXECUTION_TIME = {}", timeout.as_millis());
        let _ = (&mut conn).execute(sqlx::AssertSqlSafe(limit)).await;
        Ok(conn)
    }
}

/// A bucket of the org, reached at the checked address only: no redirect, no proxy,
/// and path-style addresses, so that the name of the bucket never changes the host.
// shortcut: path-style only; a store that takes virtual hosts only (some AWS regions
// for new buckets) needs `{bucket}.{host}` pinned to a second checked address.
pub(crate) struct S3Target {
    operator: opendal::Operator,
}

impl S3Target {
    fn new(
        host: &str,
        addr: SocketAddr,
        tls: bool,
        bucket: &str,
        region: &str,
        access_key: &str,
        secret: Option<String>,
    ) -> Result<Self, Refusal> {
        let secret = secret.ok_or(err_codes::CONNECTOR_UNREACHABLE)?;
        let scheme = if tls { "https" } else { "http" };
        let client = reqwest013::Client::builder()
            .resolve(host, addr)
            .redirect(reqwest013::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REST_TIMEOUT)
            .user_agent("pnex-connector")
            .build()
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?;
        let builder = opendal::services::S3::default()
            .bucket(bucket)
            .endpoint(&format!("{scheme}://{host}:{}", addr.port()))
            .region(region)
            .access_key_id(access_key)
            .secret_access_key(&secret)
            // No credential of the machine PNeX runs on, ever (R6).
            .disable_config_load()
            .disable_ec2_metadata();
        crate::services::artifact_store::ensure_http_transport();
        let transport = opendal::HttpTransporter::new(
            opendal_http_transport_reqwest::ReqwestTransport::new(client),
        );
        let operator = opendal::Operator::new(builder)
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?
            .with_context(opendal::OperationContext::new().with_http_transport(transport))
            .layer(opendal::layers::RetryLayer::default());
        Ok(Self { operator })
    }

    /// A cheap list of the bucket.
    pub(crate) async fn check(&self) -> Result<(), Refusal> {
        self.operator.check().await.map_err(|e| {
            tracing::info!(error = %e, "s3 connector check failed");
            err_codes::CONNECTOR_UNREACHABLE
        })
    }

    /// Writes one object; the same key replaces it.
    pub(crate) async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), Refusal> {
        self.operator
            .write(key, bytes)
            .await
            .map(|_| ())
            .map_err(|e| {
                tracing::info!(error = %e, "s3 connector write failed");
                err_codes::CONNECTOR_UNREACHABLE
            })
    }
}

/// A syslog server, reached at the checked address only. Lines are framed by their
/// length (RFC 5425 §4.3), so that a line may hold any character.
pub(crate) struct SyslogTarget {
    host: String,
    addr: SocketAddr,
    tls: bool,
}

impl SyslogTarget {
    /// Opens one connection and writes every line; no line = the server only has to
    /// accept the connection (and its TLS).
    pub(crate) async fn send(&self, lines: &[String]) -> Result<(), Refusal> {
        use tokio::io::AsyncWriteExt;
        let unreachable = |e: std::io::Error| {
            tracing::info!(error = %e, "syslog connector failed");
            err_codes::CONNECTOR_UNREACHABLE
        };
        let mut framed = Vec::new();
        for line in lines {
            framed.extend_from_slice(format!("{} {line}", line.len()).as_bytes());
        }
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect(self.addr))
            .await
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?
            .map_err(unreachable)?;
        let write = async {
            if self.tls {
                let name = rustls::pki_types::ServerName::try_from(self.host.clone())
                    .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?;
                let mut s =
                    tokio_rustls::TlsConnector::from(crate::services::mail::imap::tls_config())
                        .connect(name, tcp)
                        .await
                        .map_err(unreachable)?;
                s.write_all(&framed).await.map_err(unreachable)?;
                s.shutdown().await.map_err(unreachable)
            } else {
                let mut s = tcp;
                s.write_all(&framed).await.map_err(unreachable)?;
                s.shutdown().await.map_err(unreachable)
            }
        };
        tokio::time::timeout(REST_TIMEOUT, write)
            .await
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?
    }
}

/// Tries per request on a 429, a 5xx or a network failure.
const REST_TRIES: u32 = 5;
const REST_TIMEOUT: Duration = Duration::from_secs(120);
/// A history may take long to come.
const GIT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const TOKEN_MAX_BYTES: usize = 64 * 1024;
/// Bytes of the answer to a write-back call.
const ANSWER_MAX_BYTES: usize = 1024 * 1024;

/// A REST connector ready to send GETs (connectors.md D793). The client reaches the
/// connector's host at the address checked above only, follows no redirect, and every
/// other host (the OAuth2 token endpoint) goes through the guarded resolver.
pub(crate) struct RestTarget {
    client: reqwest::Client,
    base: reqwest::Url,
    settings: RestSettings,
    username: String,
    secret: Option<String>,
    token: Option<String>,
    /// An answer that is not JSON is given as a text (D1237).
    text: bool,
    /// Time one answer may take, its body included.
    timeout: Duration,
    /// Cadence shared with the other pipelines: its key, and the ms between two calls.
    pace: Option<(String, u64)>,
}

impl RestTarget {
    /// An address written by hand (connectors.md D1237): no connector and no allowed
    /// host, so the egress rule of the process decides at each resolution.
    pub(crate) fn direct(
        t: &DirectTarget,
        secret: Option<String>,
        proxy_password: Option<&str>,
    ) -> Result<Self, Refusal> {
        let checked = |url: &str| {
            let url = reqwest::Url::parse(url).map_err(|_| err_codes::CONNECTOR_HOST_REFUSED)?;
            match pnex_core::egress::check_url(&url) {
                Some(_) => Err(err_codes::CONNECTOR_HOST_REFUSED),
                None => Ok(url),
            }
        };
        let base = checked(&t.url)?;
        let (auth, username, header_name) = match &t.auth {
            DirectAuth::None => (RestAuth::None, String::new(), String::new()),
            DirectAuth::Bearer { .. } => (RestAuth::Bearer, String::new(), String::new()),
            DirectAuth::Basic { username, .. } => {
                (RestAuth::Basic, username.clone(), String::new())
            }
            DirectAuth::Header { name, .. } => (RestAuth::Header, String::new(), name.clone()),
        };
        let mut client = pnex_core::egress::guarded(reqwest::Client::builder())
            // A key in its own header would follow a redirect to another host (R9).
            .redirect(match auth {
                RestAuth::Header => reqwest::redirect::Policy::none(),
                _ => pnex_core::egress::redirect_policy(10),
            })
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REST_TIMEOUT)
            .user_agent("pnex-connector")
            .default_headers(json_first());
        client = match &t.proxy {
            DirectProxy::None => client.no_proxy(),
            DirectProxy::Custom { url, username, .. } => {
                let mut proxy = reqwest::Proxy::all(checked(url)?)
                    .map_err(|_| err_codes::CONNECTOR_HOST_REFUSED)?;
                if let Some(user) = username {
                    proxy = proxy.basic_auth(user, proxy_password.unwrap_or_default());
                }
                client.proxy(proxy)
            }
        };
        Ok(Self {
            client: client
                .build()
                .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?,
            base,
            settings: RestSettings {
                auth,
                header_name,
                ..Default::default()
            },
            username,
            secret,
            token: None,
            text: true,
            timeout: REST_TIMEOUT,
            pace: None,
        })
    }

    /// The JSON of an answer, or its text where that is allowed.
    pub(crate) fn answer(&self, bytes: &[u8]) -> Result<serde_json::Value, Refusal> {
        match answer(bytes) {
            Err(_) if self.text => Ok(String::from_utf8_lossy(bytes).into_owned().into()),
            parsed => parsed,
        }
    }

    fn new(
        host: String,
        addr: SocketAddr,
        tls: bool,
        settings: RestSettings,
        username: String,
        secret: Option<String>,
    ) -> Result<Self, Refusal> {
        let scheme = if tls { "https" } else { "http" };
        // An IPv6 literal needs brackets inside a URL.
        let shown = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        let base = reqwest::Url::parse(&format!(
            "{scheme}://{shown}:{}{}",
            addr.port(),
            settings.base_path
        ))
        .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?;
        let client = pnex_core::egress::guarded(reqwest::Client::builder())
            .resolve(&host, addr)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REST_TIMEOUT)
            .user_agent("pnex-connector")
            .default_headers(json_first())
            .build()
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?;
        Ok(Self {
            client,
            base,
            settings,
            username,
            secret,
            token: None,
            text: false,
            timeout: REST_TIMEOUT,
            pace: None,
        })
    }

    /// A git server: version 2 of its protocol, the secret as a password. Most of
    /// them take any user name with a token.
    fn git(
        host: String,
        addr: SocketAddr,
        tls: bool,
        username: String,
        secret: Option<String>,
    ) -> Result<Self, Refusal> {
        let auth = match secret {
            Some(_) => RestAuth::Basic,
            None => RestAuth::None,
        };
        let headers = [
            ("git-protocol", "version=2"),
            ("content-type", "application/x-git-upload-pack-request"),
        ];
        let settings = RestSettings {
            base_path: "/".into(),
            auth,
            headers: headers.map(|(k, v)| (k.into(), v.into())).into(),
            ..Default::default()
        };
        let username = match username.trim() {
            "" => "git".to_string(),
            user => user.to_string(),
        };
        Ok(Self {
            timeout: GIT_TIMEOUT,
            ..Self::new(host, addr, tls, settings, username, secret)?
        })
    }

    /// A git repository by its HTTPS clone address, set by a platform admin (the hub
    /// of kits, hub.md D1520), with the path of the repository on its server. The
    /// egress rule of the process decides at each resolution; no redirect is followed.
    pub(crate) fn git_url(url: &str, secret: Option<String>) -> Result<(Self, String), Refusal> {
        let url = reqwest::Url::parse(url).map_err(|_| err_codes::CONNECTOR_HOST_REFUSED)?;
        let path = url.path().trim_matches('/').to_string();
        if url.scheme() != "https"
            || path.is_empty()
            || pnex_core::egress::check_url(&url).is_some()
        {
            return Err(err_codes::CONNECTOR_HOST_REFUSED);
        }
        let mut base = url.clone();
        base.set_path("/");
        base.set_query(None);
        let headers = [
            ("git-protocol", "version=2"),
            ("content-type", "application/x-git-upload-pack-request"),
        ];
        let settings = RestSettings {
            base_path: "/".into(),
            auth: match secret {
                Some(_) => RestAuth::Basic,
                None => RestAuth::None,
            },
            headers: headers.map(|(k, v)| (k.into(), v.into())).into(),
            ..Default::default()
        };
        let client = pnex_core::egress::guarded(reqwest::Client::builder())
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REST_TIMEOUT)
            .user_agent("pnex-hub")
            .build()
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?;
        let target = Self {
            client,
            base,
            settings,
            username: "git".into(),
            secret,
            token: None,
            text: false,
            timeout: REST_TIMEOUT,
            pace: None,
        };
        Ok((target, path))
    }

    /// The base URL followed by `path` (already checked by `RestQuery::check`).
    pub(crate) fn url(&self, path: &str) -> reqwest::Url {
        let mut url = self.base.clone();
        if !path.is_empty() {
            let joined = format!("{}{path}", url.path().trim_end_matches('/'));
            url.set_path(&joined);
        }
        url
    }

    pub(crate) fn host(&self) -> String {
        self.base.host_str().unwrap_or_default().to_string()
    }

    /// Whether `url` stays on the connector's scheme, host and port.
    pub(crate) fn same_origin(&self, url: &reqwest::Url) -> bool {
        url.origin() == self.base.origin()
    }

    async fn bearer(&mut self) -> Result<Option<String>, Refusal> {
        if self.settings.auth != RestAuth::Oauth2ClientCredentials {
            return Ok(None);
        }
        if let Some(t) = &self.token {
            return Ok(Some(t.clone()));
        }
        let mut form = vec![("grant_type", "client_credentials".to_string())];
        if !self.settings.scope.trim().is_empty() {
            form.push(("scope", self.settings.scope.trim().to_string()));
        }
        let res = self
            .client
            .post(&self.settings.token_url)
            .basic_auth(&self.username, self.secret.as_deref())
            .form(&form)
            .send()
            .await
            .map_err(|e| {
                tracing::info!(error = %e, "connector token request failed");
                err_codes::CONNECTOR_UNREACHABLE
            })?;
        if !res.status().is_success() {
            tracing::info!(status = %res.status(), "connector token refused");
            return Err(err_codes::CONNECTOR_REST_DENIED);
        }
        let mut res = res;
        let mut body = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?
        {
            body.extend_from_slice(&chunk);
            if body.len() > TOKEN_MAX_BYTES {
                return Err(err_codes::CONNECTOR_REST_NOT_JSON);
            }
        }
        let token = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("access_token")?.as_str().map(str::to_string))
            .ok_or(err_codes::CONNECTOR_REST_NOT_JSON)?;
        // shortcut: the token is kept for the whole run, not refreshed at expiry; a run
        // longer than the token's life fails with rest-denied, refresh when one does.
        self.token = Some(token.clone());
        Ok(Some(token))
    }

    /// The connector's credentials and fixed headers on a request.
    fn authed(
        &self,
        mut req: reqwest::RequestBuilder,
        bearer: &Option<String>,
    ) -> reqwest::RequestBuilder {
        req = req.timeout(self.timeout);
        for (k, v) in &self.settings.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        match (self.settings.auth, bearer, &self.secret) {
            (RestAuth::Oauth2ClientCredentials, Some(t), _) => req.bearer_auth(t),
            (RestAuth::Bearer, _, Some(s)) => req.bearer_auth(s),
            (RestAuth::Header, _, Some(s)) => req.header(
                self.settings.header_name.as_str(),
                format!("{}{s}", self.settings.header_prefix),
            ),
            (RestAuth::Basic, _, s) => req.basic_auth(&self.username, s.as_deref()),
            _ => req,
        }
    }

    /// One call per duration from now on, tries again included (connectors.md D1379).
    pub(crate) fn pace(&mut self, pace: Option<(String, u64)>) {
        self.pace = pace;
    }

    async fn wait_turn(&self) {
        if let Some((key, ms)) = &self.pace {
            crate::services::pipeline_engine::pace::wait_turn(key, *ms).await;
        }
    }

    /// Adds the fixed headers of a query; they win over the connector's.
    pub(crate) fn with_headers(&mut self, headers: &std::collections::BTreeMap<String, String>) {
        for (k, v) in headers {
            self.settings
                .headers
                .retain(|h, _| !h.eq_ignore_ascii_case(k));
            self.settings.headers.insert(k.clone(), v.clone());
        }
    }

    /// How this service pages, for a query that says nothing (connectors.md D1234).
    pub(crate) fn paging(&self) -> Option<&pnex_core::named_query::QueryPaging> {
        self.settings.paging.as_ref()
    }

    /// One declared call of a write-back (ontology.md D1069), its JSON answer back.
    pub(crate) async fn send(
        &mut self,
        method: reqwest::Method,
        url: reqwest::Url,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, Refusal> {
        let res = self.call(method, url, &[], Some(body)).await?;
        let bytes = body_up_to(res, ANSWER_MAX_BYTES)
            .await?
            .ok_or(err_codes::CONNECTOR_REST_NOT_JSON)?;
        answer(&bytes)
    }

    /// One call that may change something at the other end. Sent again only when the
    /// tool did not take it: a `429`, or a connection that failed before the request
    /// left. A lost answer is never resent: a second `message_post` would write a
    /// second note.
    pub(crate) async fn call(
        &mut self,
        method: reqwest::Method,
        url: reqwest::Url,
        params: &[(String, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<reqwest::Response, Refusal> {
        self.send_payload(method, url, params, body.map(Payload::Json))
            .await
    }

    /// `call` with a JSON body or the fields of a form (D1285).
    pub(crate) async fn send_payload(
        &mut self,
        method: reqwest::Method,
        url: reqwest::Url,
        params: &[(String, String)],
        body: Option<Payload<'_>>,
    ) -> Result<reqwest::Response, Refusal> {
        let bearer = self.bearer().await?;
        let mut wait = Duration::from_secs(1);
        for attempt in 1..=REST_TRIES {
            self.wait_turn().await;
            let mut req = self.client.request(method.clone(), url.clone());
            if !params.is_empty() {
                req = req.query(params);
            }
            if let Some(Payload::Form(fields)) = body {
                req = req.form(fields);
            }
            if let Some(Payload::Lines(text)) = body {
                req = req
                    .header(reqwest::header::CONTENT_TYPE, "application/x-ndjson")
                    .body(text.to_string());
            }
            if let Some(Payload::Json(body)) = body {
                let declared = self
                    .settings
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-type"));
                req = match (body, declared) {
                    // Another type of content: the text as it is.
                    (serde_json::Value::String(s), Some((_, v)))
                        if !v.to_lowercase().contains("json") =>
                    {
                        req.body(s.clone())
                    }
                    (body, Some(_)) => req.body(body.to_string()),
                    (body, None) => req.json(body),
                };
            }
            let last = attempt == REST_TRIES;
            match self.authed(req, &bearer).send().await {
                Ok(res) if res.status().is_success() => return Ok(res),
                Ok(res) if res.status().as_u16() == 429 && !last => {}
                Ok(res) => {
                    tracing::info!(status = %res.status(), "connector write refused");
                    return Err(match res.status().as_u16() {
                        401 | 403 => err_codes::CONNECTOR_REST_DENIED,
                        404 => err_codes::CONNECTOR_REST_NOT_FOUND,
                        _ => err_codes::CONNECTOR_REST_STATUS,
                    });
                }
                Err(e) if e.is_connect() && !last => {}
                Err(e) => {
                    tracing::info!(error = %e, "connector write failed");
                    return Err(err_codes::CONNECTOR_UNREACHABLE);
                }
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(60));
        }
        Err(err_codes::CONNECTOR_UNREACHABLE)
    }

    /// One GET with the connector's credentials, retried on 429, 5xx and network
    /// failures. A refused or unexpected status is a code, never the server's text.
    pub(crate) async fn get(
        &mut self,
        url: reqwest::Url,
        params: &[(String, String)],
    ) -> Result<reqwest::Response, Refusal> {
        let bearer = self.bearer().await?;
        let mut wait = Duration::from_secs(1);
        for attempt in 1..=REST_TRIES {
            self.wait_turn().await;
            let req = self.authed(self.client.get(url.clone()).query(params), &bearer);
            let last = attempt == REST_TRIES;
            match req.send().await {
                Ok(res) if res.status().is_success() => return Ok(res),
                Ok(res) => {
                    let status = res.status();
                    let again = status.as_u16() == 429 || status.is_server_error();
                    if !again || last {
                        tracing::info!(%status, "connector request refused");
                        return Err(match status.as_u16() {
                            401 | 403 => err_codes::CONNECTOR_REST_DENIED,
                            404 => err_codes::CONNECTOR_REST_NOT_FOUND,
                            _ => err_codes::CONNECTOR_REST_STATUS,
                        });
                    }
                    let asked = res
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok());
                    if let Some(secs) = asked {
                        wait = Duration::from_secs(secs.min(60));
                    }
                }
                Err(e) if last => {
                    tracing::info!(error = %e, "connector request failed");
                    return Err(err_codes::CONNECTOR_UNREACHABLE);
                }
                Err(_) => {}
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(60));
        }
        Err(err_codes::CONNECTOR_UNREACHABLE)
    }
}

/// The body of an answer; `None` past `max` bytes.
pub(crate) async fn body_up_to(
    mut res: reqwest::Response,
    max: usize,
) -> Result<Option<Vec<u8>>, Refusal> {
    let mut out = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|_| err_codes::CONNECTOR_UNREACHABLE)?
    {
        out.extend_from_slice(&chunk);
        if out.len() > max {
            return Ok(None);
        }
    }
    Ok(Some(out))
}

/// The JSON of an answer; an empty one (`204`) is `null`.
fn answer(bytes: &[u8]) -> Result<serde_json::Value, Refusal> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_slice(bytes).map_err(|_| err_codes::CONNECTOR_REST_NOT_JSON)
}

/// Tries the connection, without returning any data.
pub async fn test(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    id: Uuid,
) -> Result<ConnectorTest, ConnectorError> {
    get(db, org_id, id).await?;
    let outcome = async {
        match target(db, ring, org_id, None, Some(id)).await? {
            Target::Pg(target) => {
                let mut conn = target.connect(Duration::from_secs(10)).await?;
                conn.ping().await.map_err(|e| {
                    tracing::info!(error = %e, "connector ping failed");
                    err_codes::CONNECTOR_UNREACHABLE
                })?;
                let _ = conn.close().await;
            }
            Target::My(target) => {
                let mut conn = target.connect(Duration::from_secs(10)).await?;
                conn.ping().await.map_err(|e| {
                    tracing::info!(error = %e, "connector ping failed");
                    err_codes::CONNECTOR_UNREACHABLE
                })?;
                let _ = conn.close().await;
            }
            Target::Ch(target) => target.ping().await?,
            Target::Trino(target) => target.ping().await?,
            Target::Search(target) => target.ping().await?,
            Target::Mongo(target) => {
                target.connect().await?;
            }
            Target::Ms(target) => {
                let conn = target.connect().await?;
                let _ = conn.close().await;
            }
            Target::Rest(mut target) => {
                let base = target.url("");
                target.get(base, &[]).await?;
            }
            // A step names the repositories: here the server only has to answer.
            Target::Git(mut target) => {
                target.timeout = REST_TIMEOUT;
                let base = target.url("");
                match target.get(base, &[]).await {
                    Ok(_)
                    | Err(err_codes::CONNECTOR_REST_STATUS | err_codes::CONNECTOR_REST_NOT_FOUND) =>
                        {}
                    Err(code) => return Err(code),
                }
            }
            Target::S3(target) => target.check().await?,
            Target::Syslog(target) => target.send(&[]).await?,
            Target::Webhook { has_secret, .. } => {
                if !has_secret {
                    return Err(err_codes::HOOK_SECRET_MISSING);
                }
            }
        }
        Ok::<(), Refusal>(())
    }
    .await;
    Ok(match outcome {
        Ok(()) => ConnectorTest {
            ok: true,
            code: None,
        },
        Err(code) => ConnectorTest {
            ok: false,
            code: Some(code.to_string()),
        },
    })
}

/// Gives the connector a new secret PneX generated, returned this once (D795). The
/// sender must be given it again: the previous one stops working at once.
pub async fn regenerate_secret(
    db: &DatabaseConnection,
    ring: &Keyring,
    org_id: i64,
    by: Author,
    id: Uuid,
) -> Result<String, ConnectorError> {
    let current = get(db, org_id, id).await?;
    let mut bytes = [0u8; 32];
    rand::RngExt::fill(&mut rand::rng(), &mut bytes);
    let secret: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT secret_id FROM connectors WHERE org_id = $1 AND id = $2 FOR UPDATE",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(ConnectorError::NotFound)?;
    let held: Option<Uuid> = row.try_get("", "secret_id")?;
    let saved = vault::save(
        &txn,
        ring,
        writer(org_id, by),
        by.can_write_secrets,
        id,
        &current.name,
        Some(&current.name),
        held,
        Some(&pnex_core::SecretFieldInput::Value {
            value: secret.clone(),
        }),
    )
    .await?;
    txn.execute_raw(stmt(
        "UPDATE connectors SET secret_id = $3, version = version + 1, updated_at = now() \
         WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into(), saved.into()],
    ))
    .await?;
    txn.commit().await?;
    Ok(secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No connector and no allowed host: the rule of the process holds (R8).
    #[test]
    fn an_address_written_by_hand_never_reaches_this_machine() {
        for url in [
            "http://127.0.0.1/x",
            "http://169.254.169.254/",
            "file:///etc/passwd",
        ] {
            let t = DirectTarget {
                url: url.into(),
                ..Default::default()
            };
            assert!(RestTarget::direct(&t, None, None).is_err(), "{url}");
            let behind = DirectTarget {
                url: "https://example.com".into(),
                proxy: DirectProxy::Custom {
                    url: url.into(),
                    username: None,
                    password: Default::default(),
                },
                ..Default::default()
            };
            assert!(RestTarget::direct(&behind, None, None).is_err(), "{url}");
        }
    }
}

/// What a REST connector asks for: JSON first, since PNeX reads only JSON, and any type
/// after it, so a server strict on its own media type still answers. Some servers answer
/// HTML or a redirect to a call that does not ask for JSON.
pub const ACCEPT_JSON: &str = "application/json, */*;q=0.5";

fn json_first() -> reqwest::header::HeaderMap {
    let mut h = reqwest::header::HeaderMap::new();
    h.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static(ACCEPT_JSON),
    );
    h
}

/// The body of a REST call.
#[derive(Clone, Copy)]
pub(crate) enum Payload<'a> {
    Json(&'a serde_json::Value),
    /// Sent as `application/x-www-form-urlencoded` (D1285).
    Form(&'a [(String, String)]),
    /// JSON lines, sent as `application/x-ndjson` (governance.md D1580).
    Lines(&'a str),
}
