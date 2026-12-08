# GreptimeDB à la place d'OpenObserve : isolation des orgs (2026-12-08)

## Résumé

OpenObserve (O2) est sous AGPL-3.0. Shan cherche une alternative open source plus petite. GreptimeDB (Apache-2.0, Rust, DataFusion, Parquet) couvre les métriques et les journaux en un seul binaire. Cette note répond à une question : GreptimeDB isole-t-il les orgs ? Réponse : pas dans la version open source. PneX doit donc porter l'isolation, comme il le fait déjà en partie avec O2.

## Constats

Sources : code de `GreptimeTeam/greptimedb` (branche principale du 2026-12-08, v1.3.2), crates `auth` et `frontend`.

- **Utilisateurs** : le fournisseur statique (`static_user_provider.rs`) lit un fichier d'utilisateurs. Chaque utilisateur a un seul mode global : `rw`, `ro` ou `wo` (`user_info.rs`).
- **Droits** : le contrôleur par défaut (`DefaultPermissionChecker`) vérifie seulement ce mode. Ensuite, il autorise tout (« default allow all »). Il ne regarde ni la base ni la table.
- **Droits par table** : le trait `PermissionChecker` reçoit le catalogue, la base et la table (`PermissionTableTarget`). Seule une implémentation fournie par un plugin s'en sert. Le code marque ces chemins `#[cfg(feature = "enterprise")]`.
- **Séparation par catalogue** : l'option `disallow_cross_catalog_query` interdit une requête sur un autre catalogue que celui de la connexion. Le client choisit ce catalogue. L'option ne lie donc pas un utilisateur à une org.

Conclusion : dans la version open source, un utilisateur qui lit une base peut lire toutes les bases.

## Comparaison avec O2 aujourd'hui

O2 crée une org et des identifiants par org PneX. Cette séparation ne protège pas le runtime de flows. Les nœuds `device` et `metric` lisent et écrivent avec le compte root d'O2 (`pnex-node-device/src/o2.rs`). Le serveur injecte l'org dans la configuration du nœud. L'isolation repose donc déjà sur PneX : liste blanche des nœuds (R5) et environnement caché au code utilisateur (R6). `security.md` garde le remplacement du mot de passe root par un jeton par org hors du périmètre actuel.

## Forme proposée

```mermaid
---
config:
  layout: elk
---
flowchart LR
  S[Serveur PneX] -->|base org_N| G[(GreptimeDB)]
  R[Runtime de flows] -->|API interne| S
  U[UI, assistant] -->|API PneX| S
```

- Une base GreptimeDB par org PneX (`org_<id>`).
- Seul le serveur PneX a un compte GreptimeDB. Ni le runtime de flows, ni l'UI, ni un client externe ne parlent à GreptimeDB.
- Le runtime lit et écrit la télémétrie par une route interne du serveur. Le serveur prend l'org du principal (R1). Le mot de passe root d'O2 sort ainsi de l'environnement du runtime.
- Un accès externe direct à GreptimeDB reste exclu. Il demanderait un contrôleur de droits par base, à écrire comme plugin.

## Reste à vérifier

- Mémoire et CPU au repos de GreptimeDB en standalone, sur le profil `small`.
- Rétention par base (TTL) pour remplacer la rétention par org de D72.
- Lecture PromQL instantanée (`last_over_time`) pour le nœud `device read`.
- Ingestion Prometheus remote-write avec le paramètre `db`, à partir de l'encodeur existant (`services/openobserve/promwrite`).
- Reprise du code : environ 30 fichiers appellent O2.
- Index plein texte pour les journaux (notifications, audit de l'assistant).

## Questions pour Shan

- **Q-GT1** : GreptimeDB remplace-t-il O2, avec l'isolation portée par le serveur PneX seul ?
- **Q-GT2** : le runtime de flows passe-t-il par une route interne du serveur, au lieu d'un accès direct à la base ?

## Choix de Shan (2026-12-08)

PneX garde OpenObserve. GreptimeDB ne le remplace pas pour le moment. Q-GT1 et Q-GT2 sont donc fermées. Cette note reste la référence si la question revient (licence AGPL, poids, isolation).
