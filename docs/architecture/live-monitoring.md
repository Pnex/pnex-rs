# Surveillance par abonnement : flux live, deux horizons, absence (D1391–D1401)

| | |
|---|---|
| **Statut** | Proposé le 2026-12-19. Rien n'est codé. |
| **Numérotation** | D1391–D1401, lots SV0–SV6, questions Q-SV1–Q-SV9. |
| **Repose sur** | `it-operations.md` (D1001, D1002, D1012, D1018), `flow-engine.md` (§3.12, D1294), `runtime.md` (D1128), `pipelines.md` (D795, D1078), `notebooks.md` (NB2), `vision.md` §3.10, `cases.md` (K30), `analysis.md` (D829, D830) |

## 1. Résumé

PNeX ne devient pas un SIEM (D1012). Il s'abonne au flux live d'un client, agrège les événements en séries par entité et garde seulement ces séries (D1001). Il surveille chaque série sur deux horizons : une normale apprise sur l'historique, et une rupture récente. Une série qui se tait est une alerte en soi. Une détection devient une proposition dans un dossier d'enquête, qu'une personne retient ou rejette.

Le même mécanisme sert à la sécurité d'un cloud, aux pompes d'un industriel et aux prix d'un marché.

## 2. Concepts

| Terme | Définition |
|---|---|
| **Broker** | Serveur de messages du client : Kafka ou NATS JetStream. |
| **Abonnement** | Lecture continue d'un sujet d'un broker. PNeX valide sa position seulement après l'écriture du résultat. |
| **Série d'entité** | Compte ou somme par entité et par pas de temps. Exemple : échecs de connexion par compte et par minute. |
| **Court terme** | Nœud `anomaly` sur la fenêtre récente de la série. Il voit les ruptures brutales. |
| **Normale apprise** | Modèle entraîné dans un carnet sur l'historique, par entité et par heure de la semaine. Il voit les dérives lentes. |
| **Absence** | Aucun point d'une série depuis N minutes. |

```mermaid
---
config:
  layout: elk
---
flowchart LR
  B[(Broker du client)] -->|abonnement| A[Agrégation par entité]
  A --> S[(Séries)]
  S --> C[Court terme]
  S --> N[Normale apprise]
  S --> R[Règle d'absence]
  C & N & R --> P[Proposition]
  P --> D[Dossier d'enquête]
  D -->|retenu ou rejeté| N
  H[(Historique du client)] -->|pipeline| T[(Table)]
  T -->|carnet| N
```

## 3. Fonctionnement

### 3.1 Règle d'absence (SV1)

Une règle (D829) reçoit un troisième genre : `silence`. Le passage de 5 minutes lit le dernier point de la série. La règle se déclenche si ce point est plus vieux que `silent_minutes`. Elle se déclenche une seule fois tant que la série reste muette. Le retour d'un point termine le déclenchement.

La règle couvre aussi deux états que PNeX affiche sans les notifier : un device silencieux (`device_liveness`) et un pipeline `stalled`.

### 3.2 Entrée des événements (SV2)

Les SIEM et les stores de logs n'offrent pas d'abonnement avec reprise. PNeX accepte donc trois modes, par ordre de préférence :

| Mode | Sources | Dans PNeX |
|---|---|---|
| **Broker en amont** | Kafka ou JetStream, placé par le client avant son SIEM | Nouveau : connecteurs `kafka` et `nats_jetstream` |
| **Envoi par la source** | SIEM ou store de logs qui sait envoyer ses événements ou ses alertes par HTTP | Connecteur `webhook` et sa boîte `connector_inbox` (D795), avec les limites ci-dessous |
| **Lecture avec curseur** | SIEM ou store de logs interrogeable par une API, historique | Proposé : D1002, lot IT1 d'`it-operations.md` |

SV2 code le premier mode. Les trois modes passent par la même agrégation.

- Le worker lit le broker. Un flow ne le lit jamais : le runtime interdit les nœuds socket (`node_types.rs`, SEC-1).
- Le worker valide la position après l'écriture des séries. Un crash rejoue des événements et n'en perd aucun.
- Un rejeu ne doit pas compter un événement deux fois. L'agrégation est donc idempotente par entité et par pas.
- L'agrégation est déclarée (groupement, pas, mesure). Elle n'est pas un script.

**Limites du webhook actuel.** Trois points du code s'opposent à un flux live :

- `connector_inbox` garde le corps brut de chaque appel dans PostgreSQL, 7 jours au plus. Cela contredit D1393 (Q-SV6).
- Une boîte garde 100 000 appels non lus, puis répond `503 hook-inbox-full`. Un limiteur compte aussi les appels.
- Chaque appel doit porter une signature HMAC. Il reste à vérifier que ces sources savent signer.

### 3.3 Deux horizons (SV3, SV4, SV5)

- **Démarrage à chaud (SV3)** : au déploiement, `anomaly` remplit sa fenêtre depuis une Table d'historique. Aujourd'hui, une série nouvelle part vide. Le plafond de 64 séries par nœud (`PREDICT_MAX_SERIES`) monte après une mesure du coût Valkey.
- **Normale apprise (SV4)** : un carnet entraîne la normale par entité, sur une version de Table. L'entraînement exclut les incidents connus. L'algorithme est non supervisé. `linfa` 0.9 n'a pas de forêt d'isolation : il faut l'ajouter.
- **Combinaison (SV5)** : le flow compare chaque point aux deux horizons. Le score combine la rupture récente et l'écart à la normale. Au-dessus du seuil, le flow dépose une proposition `case_event`. Les décisions humaines servent au réglage des seuils et au prochain entraînement.

### 3.4 Ce que le code permet déjà

| Besoin | Existe | Manque |
|---|---|---|
| Court terme | `anomaly` (z robuste, bande de prévision, rupture), `forecast` (ETS, linéaire) | Démarrage à chaud. Plafonds : 64 séries par nœud, 5 000 points par série |
| Fenêtres persistées | Valkey, 30 jours (`series.rs`) | — |
| Règles | Seuil sur une série ou filtre d'objets, passage de 5 minutes, rejeu (D830) | Absence |
| Échec de pipeline | Notifié (`notified_at`) | `stalled` non notifié |
| Entraînement | Carnets (NB1), registre `ml_models` | `ml.train` (NB2, bloqué par Q-NB9 et Q-NB10) |
| Enquête | Dossiers, détecteurs, propositions `case_event` | Proposition issue d'une série |
| Abonnement | Webhook et sa boîte | Connecteurs `kafka` et `nats_jetstream`, lecteur avec curseur (IT1) |
| Durabilité | Spec D1294 | Code. Le banc du 2026-12-15 a perdu 33 % des événements d'un flow en retard |

## 4. Exigences

1. Un crash du worker pendant un abonnement ne doit perdre aucun événement confirmé par le broker. Le banc suit le modèle de `benches/flow-durability`.
2. PNeX ne doit garder aucun événement brut (D1001).
3. Aucun flow ne doit ouvrir de socket (SEC-1).
4. Une règle d'absence doit se déclencher 5 minutes au plus après `silent_minutes`, et une seule fois par silence.
5. Une série nouvelle doit avoir une fenêtre remplie dès son premier point, si la Table d'historique la contient (SV3).
6. Un entraînement doit garder la version de la Table, les paramètres, les métriques et la liste des incidents exclus.
7. Aucune détection ne doit entrer dans un dossier sans geste humain (K30).
8. Une proposition rejetée ne doit jamais revenir (K30).
9. Une org doit lire seulement ses propres séries. Les propriétés masquées doivent rester masquées (`redact.rs`).

## 5. Décisions

Toutes sont proposées le 2026-12-19. Aucune n'est acceptée.

- **D1391** — PNeX s'abonne, il ne collecte pas. La collecte et le stockage des logs restent chez le client.
- **D1392** — Le worker porte l'abonnement et valide la position après l'écriture.
- **D1393** — Seules les séries agrégées entrent dans PNeX.
- **D1394** — La règle d'absence est un genre de règle (`RuleKind::Silence`), sur le passage existant.
- **D1395** — `anomaly` démarre à chaud depuis une Table.
- **D1396** — Deux horizons : le court terme dans le flow, la normale apprise dans un carnet.
- **D1397** — La normale se calcule par entité et par heure de la semaine.
- **D1398** — L'entraînement exclut les incidents connus.
- **D1399** — Une détection donne une proposition `case_event`, jamais une action directe.
- **D1400** — PNeX garde les décisions humaines sur les propositions, pour le réglage et le réentraînement.
- **D1401** — Les règles Sigma se compilent en SQL, sur le store du client ou DataFusion. Personne ne les réécrit à la main. D1401 propose une réponse à Q-IT6.

**Hors périmètre** (D1012) : SIEM complet, stockage de logs bruts, nœuds socket dans les flows, remédiation autonome, scan réseau actif, sondes eBPF.

## 6. Interfaces

Condition d'une règle d'absence (`pnex-core/src/rules.rs`) :

| Champ | Sens |
|---|---|
| `kind` | `silence` |
| `device_id`, `metric` | La série surveillée, comme pour une règle `series` |
| `silent_minutes` | Durée sans point avant le déclenchement |

Les formes des connecteurs et de l'agrégation se fixent avec SV2, après Q-SV1 à Q-SV3.

## 7. Reste à faire

| Lot | Contenu | Dépend de |
|---|---|---|
| **SV0** | Banc : débit et latence de détection, au débit annoncé par le client | Q-SV1 |
| **SV1** | Règle d'absence | — |
| **SV2** | Abonnement Kafka et JetStream, agrégation en séries. La même agrégation sert au webhook et au lecteur IT1 | Q-SV2, Q-SV3, Q-SV6 à Q-SV8, IT1 pour la lecture avec curseur |
| **SV3** | `anomaly` : démarrage à chaud, plafond de séries relevé | Q-SV4 pour le plafond |
| **SV4** | Normale apprise : entraînement par entité, saisonnalité hebdomadaire | NB2 |
| **SV5** | Score combiné, proposition `case_event`, retours humains | SV3, SV4, Q-SV5, Q-SV9 |
| **SV6** | Règles Sigma compilées en SQL | Plus tard |

Ordre conseillé : SV1 et SV3 (petits, utiles partout), puis SV0, puis SV2.

Mesures de départ pour SV0, sans fiche dans `docs/journal/` (à refaire) :

- VM de 12 vCPU, 2026-12-17 : 139 500 messages par seconde depuis Kafka (100 octets), 32 800 depuis JetStream, en entrée seule.
- Portable, une seule mesure : environ 10 000 messages JSON traités par seconde sur 1 thread, 19 800 sur 4 threads.

Questions ouvertes :

- **Q-SV1** : quel débit d'événements et quelle latence de détection le client attend-il ?
- **Q-SV2** : les logs du client passent-ils déjà par Kafka avant son SIEM ? Sinon, quel SIEM ou quel store ? La réponse choisit entre l'envoi et la lecture avec curseur. Iggy (D1128) reste interne à PNeX.
- **Q-SV3** : où vivent les séries ? Métriques OpenObserve (remote-write existant), Table, ou les deux ?
- **Q-SV4** : quelle cardinalité viser (entités × mesures), et quel coût Valkey au-delà de 64 séries par nœud ?
- **Q-SV5** : quels seuils par défaut pour le score combiné, et qui les règle ?
- **Q-SV6** : le webhook garde le corps brut jusqu'à 7 jours. Faut-il agréger à la réception, ou admettre ce tampon dans D1393 ?
- **Q-SV7** : un broker de cloud interne est une source privée. L'outpost est la seule voie vers une telle source (D1018). L'abonnement passe-t-il par l'outpost, avec l'agrégation chez le client ?
- **Q-SV8** : l'agrégation en fenêtre utilise-t-elle Arroyo (D1059, prévu pour le flux continu), ou un code propre au worker ?
- **Q-SV9** : une proposition `case_event` appartient à un dossier. Quel dossier reçoit une détection sans enquête ouverte ?
