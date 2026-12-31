# Gouvernance des données : marquages, habilitations, finalité (OP3, D798–D806)

| | |
|---|---|
| Statut | Livré (lots G1 à G7). La piste d'audit se télécharge et part vers un SIEM ou un bucket (D1578–D1582, livrés). SAML, I4 général et le reste d'I5 sont à faire (§7) |
| Repose sur | `iam.md` (D285–D299, I4, I5), `crm.md` (D442, D443 masque, D446 effacement), `pipelines.md` (D569–D578, lignage), `pipelines.md` |

## Résumé

La gouvernance protège les données sensibles d'une org : RH, santé, données d'un client. Seule une
personne habilitée lit une donnée marquée, pour une finalité déclarée. Chaque lecture laisse une
trace. Les tables et les objets dérivés d'une donnée marquée héritent de ses marquages. L'admin
d'org décide, sans rôle dédié, et le journal enregistre chaque geste.

## 1. Concepts

- **Marquage** : compartiment nommé par l'org, avec une clé anglaise (`hr`, `health`). La clé et le nom sont uniques dans l'org (le nom sans tenir compte de la casse).
- **Habilitation** : droit d'une personne à lire un marquage, pour une **finalité** (texte libre,
  200 caractères au plus), jusqu'à une échéance.
- **Habilitation complète** : une habilitation active pour **tous** les marquages de la donnée.
- **Déclassification** : retrait explicite d'un marquage, avec une justification.
- **Pseudonyme** : empreinte stable d'une valeur, calculée par `pseudonym()` dans un pipeline.
- **Journal de gouvernance** : flux O2 `governance_reads`.

```mermaid
classDiagram
  direction LR
  Org "1" --> "*" Marquage : définit
  Habilitation --> Utilisateur : à
  Habilitation --> Marquage : pour
  Table "*" --> "*" Marquage : porte
  Objet "*" --> "*" Marquage : porte
  Table --> Objet : synchro
```

## 2. Fonctionnement

### 2.1 Lire une donnée marquée

```mermaid
---
config:
  layout: elk
---
flowchart TD
  R[Lecture] --> M{Marquée ?}
  M -- non --> OK[Contenu]
  M -- oui --> H{Habilitation complète ?}
  H -- oui --> J[Trace au journal] --> OK
  H -- non --> K{Table ou objet ?}
  K -- table --> E[403 marking-required]
  K -- objet --> C[Objet caviardé]
```

Le serveur vérifie l'habilitation à chaque lecture de contenu, jamais d'après l'UI.
- **Table** : les métadonnées restent visibles (nom, colonnes, versions, lignage). Le serveur refuse
  le contenu : échantillon, profil, lecture d'une version, export, requête d'analyse.
- **Objet** : le masque de D443 caviarde l'objet entier (titre `•••• <id>`, sans propriétés), partout
  où le masque passe. L'objet est absent des requêtes, des agrégats et des listes de marchés, car un
  filtre ou une somme révélerait ses valeurs. Mise à jour, archivage et effacement : `403 marking-required`.
- **Assistant, MCP, comptes de service** : mêmes routes, donc même refus. Un compte de service n'est
  jamais habilité (R22).

### 2.2 Cycle de vie d'une habilitation

```mermaid
stateDiagram-v2
  [*] --> Active : l'admin habilite
  Active --> Echue : échéance passée
  Active --> Revoquee : l'admin révoque
```

Une habilitation échue ne vaut plus rien, sans nettoyage. Une révocation vaut dès l'appel suivant.

### 2.3 Propagation par le lignage

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Table hr] --> P[Pipeline ou build]
  B[Table health] --> P
  P --> V[Version hr + health]
  V --> S[Synchro] --> O[Objets hr + health]
  V -. déclassification justifiée .-> D[Version sans health]
```

Le trigger `dataset_markings_inherit` donne à la version écrite l'union des marquages de ses
entrées. Une synchro lit avec les droits de son auteur : un auteur non habilité fait échouer le run
(`marking-required`). Un pipeline SQL lit aussi avec les droits de qui le lance : le lancement manuel répond 403 `marking-required`, et l'étape d'une build échoue avec ce code. La synchro marque les objets écrits avant de déclarer le run fini. La
propagation suivante remet un marquage déclassifié seulement si une entrée le porte encore.

### 2.4 Détection de données personnelles

```mermaid
sequenceDiagram
  participant W as Boucle horaire
  participant T as Table
  participant A as Admin
  W->>T: lit 200 lignes de la nouvelle version
  W->>A: proposition dataset_mark par colonne
  A->>T: accepte : marquage de la catégorie, sinon personal
```

Le détecteur reconnaît e-mail, téléphone, IBAN (clé mod 97), carte (Luhn) et NIR (avec sa clé). Une
colonne déclenche une proposition à partir de 5 valeurs reconnues et de 60 % de la colonne. Une
table déjà marquée est ignorée. Une proposition refusée ne revient pas pour la même colonne. Seule une
personne avec `governance:write` accepte. La proposition porte le marquage dont la clé est la catégorie (`email`, `phone`, `iban`, `card`, `nir`), si l'org en a un. Sinon elle porte `personal`, que le premier accord crée.

### 2.5 Pseudonymisation

```mermaid
---
config:
  layout: elk
---
flowchart LR
  K[PNEX_PSEUDONYM_KEY] -- HMAC pseudonym:org --> C[Clé de l'org]
  C --> F["pseudonym(col)"] --> T[Table dérivée sans valeur réelle]
```

`pseudonym(text)` calcule un HMAC-SHA256 et garde 16 octets en hexadécimal. NULL reste NULL. Le
pseudonyme est stable dans l'org, donc les jointures marchent. La table dérivée peut perdre son
marquage par déclassification justifiée. PNeX ne réidentifie jamais.

**Attention :** sans `PNEX_PSEUDONYM_KEY` (32 octets au moins) chez le worker, la
transformation échoue, et son erreur nomme cette variable. Changer la clé change tous les pseudonymes.

### 2.6 Export d'audit

La **piste d'audit** d'une org réunit les flux O2 qui disent qui a fait quoi (D1578). Une ligne est un
événement, avec le nom de son flux dans `stream`. Elle porte des identifiants, jamais les données lues
(D803). Trois sorties existent, et l'org peut les employer ensemble :

- **Téléchargement** : un admin prend une période en lignes JSON, depuis l'UI ou la CLI (D1579).
- **Envoi au SIEM** : PNeX envoie chaque événement au SIEM de l'org, en HTTP JSON ou en syslog sur TLS
  (D1580).
- **Stockage objet** : PNeX écrit un fichier par jour dans le bucket de l'org (D1581).

Une **destination** nomme un connecteur de l'org : `rest` (un SIEM en HTTP, avec un format et un
chemin), `syslog` ou `s3`. Une personne la crée dans Accès > Marquages et habilitations.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  F[Flux O2 de l'org] --> P[Piste d'audit]
  P --> T[Téléchargement JSON lines]
  P --> W[Travailleur d'export]
  W -->|position par org| S[SIEM : HTTP JSON ou syslog TLS]
  W -->|un fichier par jour| B[Bucket de l'org]
  W -->|échec, retour| J[Journal de gouvernance]
```

Le **travailleur d'export** passe chaque minute. Il lit les flux de l'org à partir de la position de la
destination, une heure au plus, et seulement les événements de plus de 5 minutes : O2 reçoit les
événements avec du retard. Il envoie un lot, puis il avance la position. Un lot ne coupe jamais un
groupe d'événements du même instant. Un échec garde la position : le lot repart au tour suivant. Un
événement peut donc arriver deux fois. Son `event_id` permet au SIEM de garder une seule copie. Le
fichier d'un jour s'écrit après la fin de ce jour, en UTC. Un nouvel essai remplace le même fichier.
Une destination part de sa création. Le téléchargement donne ce qui précède.

L'envoi est une action d'une machine vers l'extérieur (D563, D1582). Une personne choisit la
destination. Le travailleur n'en choisit jamais une. La création, la suppression, le premier échec et le
retour d'une destination laissent une ligne au journal de gouvernance. La destination garde le nombre
d'événements envoyés et sa dernière erreur.

## 3. Exigences

1. Une lecture de contenu marqué doit exiger une habilitation complète, vérifiée côté serveur.
2. Une habilitation doit avoir une finalité et une échéance de 365 jours au plus.
3. Une déclassification doit porter une justification de 10 caractères au moins.
4. Un marquage porté par une donnée ne doit pas se supprimer (`marking-in-use`).
5. Une version dérivée doit porter l'union des marquages de ses entrées.
6. La clé de pseudonymisation ne doit jamais sortir du serveur et du worker (R4, R16).
7. Le journal doit contenir les identifiants lus, jamais les données.
8. La détection doit seulement proposer.
9. La piste d'audit doit contenir les flux de D1578, et seulement eux.
10. Un téléchargement doit couvrir 31 jours au plus et exiger `audit:read`.
11. Une destination d'export doit exiger `audit:write`. Son secret doit rester au coffre (R4, R16).
12. Un échec d'envoi ne doit pas perdre d'événement. Un événement peut arriver deux fois, avec le même `event_id`.
13. Un fichier du jour doit se remplacer à chaque essai, jamais se compléter.

## 4. Décisions

### D798 — Un marquage est un compartiment de l'org
L'admin d'org crée et retire les marquages (`governance:write`). Un Lecteur voit leur liste, jamais les données.

### D799 — Une habilitation = personne × marquage × finalité × échéance
Finalité et échéance obligatoires, révocable, sans séparation des tâches (§2.2).

### D800 — Ce qui porte un marquage
Une table (toutes ses versions) et un objet. Une colonne sensible va dans une autre table ou passe par `pseudonym()`. Un média portera aussi des marquages (`media.md` D1388, pas codé).

### D801 — Lire = être habilité pour tous les marquages
Table refusée, objet caviardé, exécutions sous les droits de leur auteur (§2.1).

### D802 — Le lignage propage, la déclassification est explicite
Union des marquages des entrées. Retrait par route dédiée, justifié, journalisé (§2.3).

### D803 — Chaque lecture marquée laisse une trace
`governance_reads` : qui, quoi, quels marquages, sous quelle habilitation, par où. Les gestes d'admin y vont aussi.

### D804 — La détection propose
Proposition D371 dans « À valider », jamais de changement seul (§2.4).

### D805 — La pseudonymisation remplace la valeur à l'écriture
HMAC par org. La clé dérive d'une clé maître du worker, qui n'a pas accès au coffre (§2.5).

### D806 — Droit d'accès d'une personne
L'admin exporte en JSON tout ce que l'org détient sur une personne. L'effacement existe déjà (D446).

### D1578 — La piste d'audit est une liste fermée de flux
`iam_decisions`, `governance_reads`, `case_reads`, `ai_audit`, `agent_tool_calls`, `object_changes`,
`object_transitions` et `ev_agent_events`. Les flux d'usage et de métriques n'en font pas partie. Un
nouveau flux d'audit entre par une ligne de cette liste. Proposé le 2026-12-28.

### D1579 — Le téléchargement donne des lignes JSON
`GET /audit/export?from&to&streams` répond en `application/x-ndjson`, les plus anciennes d'abord. La
période fait 31 jours au plus, 30 jours par défaut. Un appel donne 100 000 événements au plus : le
suivant repart de la dernière heure. La CLI lit la même route. Livré le 2026-12-28.

### D1580 — Le SIEM reçoit en HTTP JSON ou en syslog sur TLS
HTTP JSON : un lot de 500 événements au plus, posté par un connecteur REST de l'org. La destination
choisit un format dans une liste fermée : lignes JSON (Graylog, Wazuh, Vector), Splunk HEC, ou `_bulk`
d'Elastic et d'OpenSearch avec `event_id` comme id du document. Syslog : RFC 5424 sur TCP et TLS, une ligne par événement, le
JSON dans le message, trame par longueur (RFC 5425). Envoi au moins une fois, avec `event_id`. Choix de
Shan du 2026-12-28, livré le même jour.

### D1581 — Le stockage objet reçoit un fichier par jour
`audit/<org>/<AAAA-MM-JJ>.jsonl.gz` dans le bucket de l'org, nommé par un connecteur de type `s3`
(adresse, région, bucket, clé au coffre). Le fichier s'écrit après la fin du jour, en UTC, et un
nouvel essai le remplace. Choix de Shan du 2026-12-28, livré le même jour. Le connecteur `s3` emploie
des adresses de chemin (`path-style`) seulement : le nom du bucket ne change jamais l'hôte vérifié.

### D1582 — Une personne choisit la destination
L'export est une action d'une machine vers l'extérieur : une ligne au tableau de D563, mode
`autonomous`, car une personne a choisi la destination. Le travailleur ne crée et ne change aucune
destination. Le journal reçoit la création, la suppression, le premier échec et le retour, pas chaque
envoi : une ligne par envoi serait elle-même exportée au tour suivant, sans fin. Livré le 2026-12-28.

## 5. Interfaces

Préfixe `/api/v1`. Permissions au registre `pnex-api-contract/src/iam.rs`.

| Route | Permission |
|---|---|
| `GET` / `POST /governance/markings`, `DELETE …/{id}` | `governance:read` / `write` / `delete` |
| `GET` / `POST /governance/clearances`, `POST …/{id}/revoke` | `governance:write` |
| `POST /datasets/{id}/markings`, `POST /datasets/{id}/declassify` | `governance:write` |
| `GET` / `POST /ontology/objects/{id}/markings`, `POST …/declassify` | `governance:read` / `write` |
| `GET /governance/journal?from&to` (CSV) | `governance:write` |
| `GET /ontology/objects/{id}/export` (JSON) | `governance:write` |
| `GET /audit/export?from&to&streams` (JSON lines) | `audit:read` |
| `GET /audit/destinations` | `audit:read` |
| `POST /audit/destinations` `{connector_id, format?, path?}` | `audit:write` |
| `DELETE /audit/destinations/{id}` | `audit:delete` |
| `GET` / `PUT /audit/destinations`, `GET …/status` | `audit:read` / `audit:write` |

- Le MCP expose seulement `governance_markings_list` et `ontology_objects_markings`.
- Journal : 10 000 lignes au plus, récentes d'abord, 30 jours par défaut. Sans O2 :
  `503 governance-journal-unavailable`.
- Export : objet, liens passés et présents, 10 000 changements au plus, masque de l'appelant.
  `history_complete: false` signale un journal O2 absent.
- Erreurs : `marking-required`, `marking-not-found`, `marking-key-taken`, `marking-name-taken`, `marking-in-use`,
  `clearance-not-found`, `governance-journal-unavailable`, `audit-unavailable`.
- UI : onglet « Marquages et habilitations » de `/access` (`?tab=governance`), avec « Télécharger la piste
  d'audit » pour `audit:read`, panneau
  `components/markings.rs` sur une table et une fiche d'objet.
- Tests : `crates/pnex-backend/tests/governance.rs`, `e2e/tests/governance.spec.ts`.

## 6. Limites assumées

- Un objet caviardé reste visible dans une lecture directe ou un lien, tant qu'I4 et I5 ne filtrent
  pas les listes. Un parcours de graphe peut passer par lui.
- Le serveur charge tous les objets cachés à chaque requête (`shortcut:` dans le code).

## 7. Reste à faire

- L'envoi `elastic_bulk` est prouvé contre un vrai OpenSearch en CI (2026-12-28). Les formats
  `jsonl`, `splunk_hec` et syslog sont prouvés seulement contre un récepteur du test. Les événements
  viennent du test : O2 manque dans la CI.
- Un bucket qui n'accepte que les hôtes virtuels (`<bucket>.<hôte>`) n'est pas servi.
- SAML : OIDC suffit pour le moment, à traiter plus tard (choix de Shan du 2026-12-28). Rauthy fédère
  seulement des fournisseurs OIDC. I4 général et le reste d'I5 : `iam.md` §16.
- Marquage par défaut d'un type : un pack doit pouvoir poser un marquage sur tout objet d'un type à sa création. Premier usage : le litige de `business_relations` (`business-relations.md` Q-BR4).
- Hors dépôt : `PNEX_PSEUDONYM_KEY` en secret dans le chart `pipelineWorker` de `pnex-deploy`.
- L'onglet « Marquages et habilitations » n'a pas de passe axe dédiée.
