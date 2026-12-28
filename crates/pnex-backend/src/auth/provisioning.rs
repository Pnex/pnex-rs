//! JIT provisioning (multi-tenant):
//! on the first authenticated request of an unknown IdP user, we
//! create in one transaction:
//!
//! 1. `users` (idp_sub = IdP `sub`, email, full_name)
//! 2. `user_profiles` (default values)
//! 3. their **personal organization** (owner) on the **Free** tier
//!
//! An already known user is resynchronized if their email/name changes on the
//! Rauthy side. Idempotent and concurrency-safe (re-check inside the tx).

use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set,
    TransactionTrait,
};

use crate::models::_entities::{
    organization_members, organizations,
    sea_orm_active_enums::{OrgMemberRole, UiTheme},
    user_profiles, users,
};

use super::claims::Claims;

#[derive(Debug, thiserror::Error)]
pub enum ProvisionError {
    #[error("the token carries no email — required on first login")]
    MissingEmail,
    /// An account already uses this email, and the IdP did not verify it:
    /// relinking would let anyone claiming the address take the account
    /// over (SEC-W5).
    #[error("email already used by another account and not verified by the identity provider")]
    UnverifiedEmailRelink,
    #[error(transparent)]
    Db(#[from] sea_orm::DbErr),
}

/// Finds the user by `idp_sub`, or creates them with their profile and
/// their personal owner org (Free tier).
///
/// Then promotes the user to platform admin when their email is listed in
/// `PNEX_PLATFORM_ADMIN_EMAILS` and the IdP verified it (SEC-77; the flag is
/// never revoked automatically: the database stays the source of truth).
pub async fn get_or_create_user(
    db: &DatabaseConnection,
    claims: &Claims,
) -> Result<users::Model, ProvisionError> {
    let user = find_or_create_user(db, claims).await?;
    if claims.email_verified != Some(true) {
        return Ok(user);
    }
    // The directory of an org granted this verified address (iam.md D1575).
    if !user.is_service {
        crate::services::directory::join_granted(db, user.id, &user.email).await?;
    }
    ensure_platform_admin(db, user).await
}

/// Lowercased emails from `PNEX_PLATFORM_ADMIN_EMAILS` (comma separated),
/// read once per process.
fn platform_admin_emails() -> &'static [String] {
    static EMAILS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    EMAILS.get_or_init(|| {
        parse_admin_emails(&std::env::var("PNEX_PLATFORM_ADMIN_EMAILS").unwrap_or_default())
    })
}

fn parse_admin_emails(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .collect()
}

async fn ensure_platform_admin(
    db: &DatabaseConnection,
    user: users::Model,
) -> Result<users::Model, ProvisionError> {
    if user.platform_admin {
        return Ok(user);
    }
    let email = user.email.to_lowercase();
    if !platform_admin_emails().contains(&email) {
        return Ok(user);
    }
    let mut active: users::ActiveModel = user.into();
    active.platform_admin = Set(true);
    let promoted = active.update(db).await?;
    tracing::info!(
        user_id = promoted.id,
        "user promoted to platform admin (PNEX_PLATFORM_ADMIN_EMAILS)"
    );
    Ok(promoted)
}

async fn find_or_create_user(
    db: &DatabaseConnection,
    claims: &Claims,
) -> Result<users::Model, ProvisionError> {
    let idp_sub = claims.sub.clone();

    if let Some(user) = users::Entity::find()
        .filter(users::Column::IdpSub.eq(&idp_sub))
        .one(db)
        .await?
    {
        return sync_user(db, user, claims).await;
    }

    let email = claims.email.clone().ok_or(ProvisionError::MissingEmail)?;
    let full_name = claims.display_name();
    let email_verified = claims.email_verified == Some(true);

    db.transaction(|txn| {
        Box::pin(async move {
            // Re-check inside the transaction: two simultaneous requests from the
            // same new user must produce only one users row.
            if let Some(existing) = users::Entity::find()
                .filter(users::Column::IdpSub.eq(&idp_sub))
                .one(txn)
                .await?
            {
                return Ok(existing);
            }

            // Link by email: same person with an unknown `sub` (migrated
            // IdP — real case: Keycloak → Rauthy, subs change; or a
            // re-imported realm). `users.email` is unique: we RE-LINK the existing
            // row instead of inserting a duplicate (which would violate the constraint).
            if let Some(existing) = users::Entity::find()
                .filter(users::Column::Email.eq(&email))
                .one(txn)
                .await?
            {
                // A service account identity never signs in (iam.md §7).
                if !email_verified || existing.is_service {
                    return Err(ProvisionError::UnverifiedEmailRelink);
                }
                let mut active: users::ActiveModel = existing.into();
                active.idp_sub = Set(Some(idp_sub.clone()));
                if !full_name.is_empty() {
                    active.full_name = Set(Some(full_name.clone()));
                }
                let relinked = active.update(txn).await?;
                tracing::info!(
                    user_id = relinked.id,
                    "user re-linked by email (IdP sub changed, Keycloak→Rauthy migration)"
                );
                return Ok(relinked);
            }

            let user = users::ActiveModel {
                idp_sub: Set(Some(idp_sub.clone())),
                email: Set(email),
                full_name: Set(Some(full_name.clone())),
                ..Default::default()
            }
            .insert(txn)
            .await?;

            user_profiles::ActiveModel {
                user_id: Set(user.id),
                language: Set("en".into()),
                timezone: Set("UTC".into()),
                theme: Set(UiTheme::Light),
                ..Default::default()
            }
            .insert(txn)
            .await?;

            create_personal_org(txn, &user, &full_name).await?;

            Ok(user)
        })
    })
    .await
    .map_err(|err| match err {
        sea_orm::TransactionError::Connection(db_err) => ProvisionError::Db(db_err),
        sea_orm::TransactionError::Transaction(callback_err) => callback_err,
    })
}

/// Resyncs email/name from the IdP when they diverge; the email only once
/// the IdP verified it (SEC-77: an unverified address never replaces it).
async fn sync_user(
    db: &DatabaseConnection,
    user: users::Model,
    claims: &Claims,
) -> Result<users::Model, ProvisionError> {
    let email = claims
        .email
        .clone()
        .filter(|e| !e.is_empty() && claims.email_verified == Some(true));
    let full_name = claims.display_name();
    let email_changed = email.as_ref().is_some_and(|e| *e != user.email);
    if email_changed || user.full_name.as_deref() != Some(full_name.as_str()) {
        let mut active: users::ActiveModel = user.into();
        if let Some(email) = email.filter(|_| email_changed) {
            active.email = Set(email);
        }
        active.full_name = Set(Some(full_name));
        return Ok(active.update(db).await?);
    }
    Ok(user)
}

/// Personal org: default tier (`PNEX_DEFAULT_ORG_TIER`, dev: Admin
/// to unlock the test account — Free otherwise), the user is its owner.
async fn create_personal_org<C>(
    db: &C,
    user: &users::Model,
    display: &str,
) -> Result<(), sea_orm::DbErr>
where
    C: sea_orm::ConnectionTrait,
{
    let tier_id = crate::controllers::orgs::default_org_tier(db).await;
    // Self-hosted deployments have no tiers by design: only warn in SaaS.
    if tier_id.is_none()
        && crate::services::retention::DeploymentMode::from_env()
            == crate::services::retention::DeploymentMode::Saas
    {
        tracing::warn!(
            user_id = user.id,
            "no subscription tier found (seed not run?): personal org created without tier"
        );
    }

    // Language-neutral name: the UI renders it as is in every locale (O41).
    let base = display.to_string();
    // `organizations.name` is unique: we suffix with the user id on
    // collision (two "Alice Martin" can exist).
    let name = match organizations::Entity::find()
        .filter(organizations::Column::Name.eq(&base))
        .one(db)
        .await?
    {
        Some(_) => format!("{base} #{}", user.id),
        None => base,
    };

    let org = organizations::ActiveModel {
        name: Set(name),
        subscription_tier_id: Set(tier_id),
        personal_of: Set(Some(user.id)),
        ..Default::default()
    }
    .insert(db)
    .await?;

    organization_members::ActiveModel {
        org_id: Set(org.id),
        user_id: Set(user.id),
        role: Set(OrgMemberRole::Owner),
        ..Default::default()
    }
    .insert(db)
    .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_admin_emails;

    #[test]
    fn admin_emails_are_trimmed_lowercased_and_non_empty() {
        assert_eq!(
            parse_admin_emails(" Admin@Example.com, ,ops@pnex.io "),
            vec!["admin@example.com".to_string(), "ops@pnex.io".to_string()]
        );
        assert!(parse_admin_emails("").is_empty());
    }
}
