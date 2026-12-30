# Hub de kits : partage communautaire

| | |
|---|---|
| **Statut** | P1 à P4 codés (2026-12-26) : CLI des kits, dépôt `Pnex/hub`, page « Kits », source du hub, essais et mises à jour. P5 codé (2026-12-29) : taps par org, signature des kits, « Partager » (D1587–D1590). |
| **Licence** | MIT (projet), DCO sur les contributions |
| **Renvois** | `api.md` §3.5 (manifestes, D1350–D1356, D1410), `ontology.md` (D184, D190), `security.md` (R1–R23, coffre D110), `business-automation.md` (kits FDE, ontologie commune, D1429–D1433) |

## 1. Résumé

Le hub permet de partager un kit : un lot d'objets PNeX prêts à l'emploi (flow, règle, tableau de bord, processus…). Un kit est un dossier de manifestes YAML, ceux de `pnex apply`, avec un fichier `kit.yaml` (D1514). Une personne exporte un kit depuis son org et l'installe dans une autre org. Le hub n'a pas de backend : un dépôt Git, une CI et un index statique suffisent.

**État du code** : `crates/pnex-manifests/src/kit.rs` lit, contrôle, exporte et installe un kit. La CLI porte `pnex kit new`, `export`, `check`, `test`, `publish`, `install` et `digest`. Le dépôt public `Pnex/hub` existe. Sa CI contrôle la signature DCO de chaque commit et contrôle chaque kit. Ensuite, elle lance `pnex kit test` sur chaque kit, dans un PNeX jetable : la pile de pnex-rust démarre depuis ses images publiées, et la CI se connecte comme sa personne d'amorçage. La CI prend la CLI dans la pré-release `nightly` de pnex-rust. Puis elle fait une capture de la page du kit et de chaque tableau de bord du kit, dans l'artefact `screenshots` du run. La page « Kits » lit le catalogue du hub et des taps de l'org, montre l'état de la signature, installe un kit et enregistre l'installation. Le bouton « Partager en kit » rend le dossier d'un kit en ZIP.

Hors périmètre de la v1 : notation et commentaires, lien vivant avec la source (un kit installé est une copie), télémétrie et médias lourds, fichiers KiCad. Les kits payants sont admis au lot OP12 (D562).

## 2. Concepts

| Terme | Définition |
|---|---|
| **Kit** | Dossier versionné : `kit.yaml`, un `README.md`, les manifestes de `objects/` et ceux de `fixtures/`. |
| **Fixture** | Manifeste de `fixtures/` : un objet que `pnex kit test` crée dans l'org jetable, pour qu'un slot le vise. |
| **Org jetable** | Org que `pnex kit test` crée pour un essai, puis supprime. |
| **Manifeste** | Forme YAML d'un objet de configuration (`api.md` §3.5). Il désigne un autre objet par son nom, jamais par son id. |
| **Slot** | Objet de l'org qui installe le kit, d'un `kind` donné. Un manifeste l'écrit `"${slot:<nom>}"`. |
| **Liaison** | Nom de l'objet de l'org que la personne donne à un slot, à l'installation. |
| **Paramètre** | Valeur réglable, avec une valeur par défaut. Un manifeste l'écrit `"${param:<nom>}"`. |
| **Besoin** | Secret du coffre, par son nom. Un manifeste l'écrit `{secret: <nom>}`. |
| **Tap** | Dépôt Git qui suit la structure du hub. Le hub de la plateforme est le tap `hub` de chaque org. |
| **Clé du tap** | Clé publique ECDSA P-256 (format PEM de cosign), réglée sur le tap. Elle vérifie la signature de ses kits. |
| **Empreinte** | Texte qui liste le SHA-256 de chaque fichier d'un kit. La CI du tap signe ce texte. |
| **Signature** | Fichier `kit.sig` d'un kit : la signature de son empreinte par la clé privée du tap. |

**Principe** : un kit ne nomme aucune org, ne contient aucun id, aucune adresse IP ni aucun secret. Ce qu'il prend de l'org qui l'installe est un slot, un paramètre ou un besoin.

```mermaid
classDiagram
  class Tap {
    clé publique
  }
  class Signature
  class Kit {
    nom
    version semver
    plage pnex
  }
  class Manifeste
  class Slot
  class Parametre
  class Besoin
  class Liaison
  Tap "1" --> "*" Kit
  Kit "1" --> "0..1" Signature
  Kit "1" --> "*" Manifeste
  Kit "1" --> "*" Slot
  Kit "1" --> "*" Parametre
  Kit "1" --> "*" Besoin
  Slot "1" --> "1" Liaison : à l'installation
```

## 3. Fonctionnement

### 3.1 Cycle de vie d'un kit

```mermaid
---
config:
  layout: elk
---
flowchart LR
  a[Org A] -->|pnex kit export| k[Dossier du kit]
  k -->|pnex kit check| k
  k -->|pnex kit publish| c[Clone du hub]
  c -->|demande de fusion| hub[Dépôt du hub]
  hub -->|lecture Git, à la demande| cat[Page Kits de l'org B]
  k -->|pnex kit install| b[Objets de l'org B, non déployés]
  cat -->|Installer| b
```

La page « Kits » n'est pas codée (§7).

### 3.2 Export

`pnex kit export <dossier> --name <kit> <Kind>/<nom>…` lit chaque objet comme `pnex get`, avec les droits de la personne. Ensuite :

- Un champ de `REFS` qui nomme un objet hors du kit devient un slot, avec le `kind` de ce champ. Le slot prend le nom de ce `kind` (`notifychannel`, puis `notifychannel_2`), jamais celui de l'objet de l'org (D1598).
- Un champ qui nomme un objet du kit garde son nom.
- Chaque `{secret: <nom>}` devient un besoin. Sa valeur n'est jamais lue.
- `metadata.org` est retiré.
- La plage `pnex` prend la version mineure du serveur.

L'auteur complète ensuite `kit.yaml` : les packs d'ontologie, les paramètres, le secteur, le processus. Le moteur ne tire pas un paramètre d'un objet : l'auteur choisit la valeur réglable et écrit `"${param:<nom>}"` à sa place. Pour l'aider, l'export liste chaque champ texte en `*_id` qui reste tel quel (un appareil, une pompe). La liste va dans la sortie de la commande et dans la section « Before you share » du `README.md` (D1598). « Partager » écrit le même `README.md`.

### 3.3 Contrôle

`pnex kit check <dossier>` ne lit aucun serveur. Il refuse le kit dans ces cas :

| Contrôle | Refus |
|---|---|
| Org | Un manifeste porte `metadata.org`. |
| Secret | Un manifeste est un `kind: Secret`, ou un secret utilisé n'est pas dans `needs`. |
| Portabilité | Une valeur contient un UUID ou une adresse IPv4. |
| Cohérence | Un `${slot:…}` ou `${param:…}` n'est pas déclaré, ou n'est pas la valeur entière. Un slot, un paramètre ou un besoin n'est utilisé par aucun manifeste. |
| Forme | `kit.yaml` n'a pas la forme du §6, ou le `kind` d'un slot est inconnu. |

L'installation refait ce contrôle. La CI d'un tap le refera aussi (P2).

### 3.4 Installation

```mermaid
---
config:
  layout: elk
---
flowchart LR
  a[Lire et contrôler le kit] --> b{Version de PNeX dans la plage ?}
  b -->|non| x[Refus]
  b -->|oui| c{Packs installés aux versions demandées ?}
  c -->|non| x
  c -->|oui| d[Lier chaque slot, régler les paramètres]
  d --> e[pnex apply des manifestes]
  e --> f[Objets créés, non déployés]
```

`pnex kit install <dossier> --bind <slot>=<nom> --set <paramètre>=<valeur>` suit ces étapes. Chaque slot doit être lié. Un paramètre sans `default` est obligatoire : l'installation le refuse sans valeur (D1597). Un autre paramètre sans valeur prend sa valeur par défaut. Une valeur se lit comme du JSON, sinon comme un texte.

Avec une session, la CLI envoie les fichiers du kit au serveur (D1599) :

1. `POST /api/v1/kits/folder/query` rend le kit avec les choix de la dernière installation depuis un dossier, puis ceux de la commande. La CLI montre chaque objet créé ou modifié, et chaque retouche de l'org depuis cette installation.
2. Si l'installation écrit sur un objet retouché, la CLI refuse sans `--overwrite`. La personne règle la valeur par un paramètre, ou relance avec `--overwrite`. `--yes` ne suffit pas : chaque kit avec une règle l'exige déjà (D1600).
3. `POST /api/v1/kits/folder/install` écrit les manifestes, puis enregistre l'installation avec le tap `folder` et le digest des fichiers comme commit.

L'écriture est celle de `pnex apply` : mêmes routes, mêmes droits, même 409 (R1, R2). Une clé d'accès dépose une proposition `manifest_apply` (D1355), sans enregistrement : une installation enregistrée est l'acte d'une personne. Rien n'est déployé et aucune action physique n'a lieu (D123). Un besoin n'est pas créé : le secret doit exister au coffre de l'org, sous son nom.

La version de PNeX se compare sans sa pré-version : la plage `>=0.4.0, <0.5.0` admet `0.4.0-beta.2`.

### 3.5 Publication

`pnex kit publish <dossier> --hub <clone>` ne lit aucun serveur. Il refait le contrôle du §3.3. Ensuite il copie le kit dans `kits/<nom>/` du clone d'un hub. Il refuse le kit dans ces cas :

- Le clone n'a pas de dossier `kits/`.
- Le kit n'a pas de `README.md`.
- Le hub contient déjà ce kit à une version égale ou plus haute.

Seuls `kit.yaml`, `README.md`, les manifestes de `objects/` et de `fixtures/`, et `media/` sont copiés. Un autre fichier du dossier (`.env`, notes) reste chez l'auteur. La personne crée ensuite la branche, signe le commit (`git commit -s`), pousse et ouvre la demande de fusion. Aucune commande `pnex` ne fait ces étapes Git.

`metadata.name` est le nom d'un dossier du hub : des minuscules, des chiffres et `-`.

Dans l'interface, le bouton « Partager » de la page « Kits » fait l'export du §3.2 (D1590). La personne choisit les objets de l'org et le nom du kit. Le serveur lit ces objets avec les droits de la personne, puis rend une archive ZIP du dossier du kit. Le `kit.yaml` de l'archive porte les slots et les besoins trouvés. Ensuite, la fenêtre montre les étapes Git : copier le dossier dans `kits/<nom>/` d'un clone du tap, `pnex kit check`, `git commit -s`, pousser, ouvrir la demande de fusion. Aucune commande `pnex` ne fait ces étapes Git, et PNeX ne garde aucun jeton de forge.

### 3.6 Taps

Un administrateur de l'org ajoute un tap sur la page « Kits », onglet « Taps » (D1588). Un tap suit la structure du hub et réutilise la CI publiée par PNeX. Cas d'usage : hub interne d'une org, hub d'un fabricant de cartes, fork communautaire.

Un tap a ces champs :

- `name` : des minuscules, des chiffres et `-`. Le nom `hub` est réservé.
- `url` : l'adresse HTTPS du dépôt Git, avec les règles de la source du hub (§3.7).
- `token` : optionnel, rangé au coffre de l'org (D110). La lecture l'envoie comme mot de passe de l'utilisateur `git`.
- `public_key` : optionnelle, la clé du tap (§3.11).

Le tap `hub` est la source de la plateforme (§3.7). Il est actif dans chaque org. Un administrateur de l'org peut le couper pour son org. Une source coupée par la plateforme reste coupée, quel que soit le réglage de l'org. Une org a au plus 10 taps.

Le catalogue se lit tap par tap, avec la même lecture que le hub (§3.8) : garde de sortie (R8), délai, taille maximale et cache par adresse. Une adresse privée n'est lue que si la garde de sortie de la plateforme l'ouvre. Un tap qui ne répond pas ne gêne ni les autres taps ni le reste de PNeX. L'installation enregistre le tap, son adresse et son commit.

### 3.7 Source du hub

Un administrateur de la plateforme règle la source du hub sur la page « Statut plateforme » (menu « Système »), carte « Hub des kits ». La source est l'une de ces deux valeurs :

- L'URL HTTPS d'un dépôt Git : le hub public `https://github.com/Pnex/hub`, ou un dépôt interne. Un dépôt interne peut demander un jeton, rangé au coffre de la plateforme.
- Aucune : le hub est coupé. La page « Kits » le dit, et `pnex kit install` depuis un dossier reste possible.

Sans réglage, la source vient de `PNEX_HUB_URL` au déploiement. Une valeur vide coupe le hub : un environnement souverain démarre ainsi sans aucune sortie vers le hub.

Le hub ne bloque jamais PNeX. Le serveur ne lit le dépôt qu'à l'ouverture de la page « Kits », jamais au démarrage. La lecture a un délai court et une taille maximale. Son résultat reste en cache quelques minutes. Si le dépôt ne répond pas, seule la page « Kits » le dit. Le reste de PNeX ne change pas.

### 3.8 Catalogue et installation dans l'interface

```mermaid
sequenceDiagram
  participant P as Personne
  participant S as Serveur PNeX
  participant H as Dépôt du hub
  P->>S: ouvre la page Kits
  S->>H: lecture Git, profondeur 1, kits/
  H-->>S: fichiers du dernier commit
  S-->>P: catalogue, avec le commit lu
  P->>S: Installer, avec liaisons et paramètres
  S->>S: contrôle, version, packs, rendu
  S->>S: apply avec les droits de la personne
  S-->>P: objets écrits, installation enregistrée
```

Le serveur lit le dépôt par le protocole Git version 2, en HTTPS, à la profondeur 1. Tout hôte Git convient (GitHub, GitLab, Gitea). Il garde les fichiers de `kits/` du dernier commit de la branche par défaut.

L'installation refait le contrôle du §3.3 sur le kit du commit affiché. Elle écrit comme `pnex apply`, avec les droits de la personne (R1, R2). Chaque installation est enregistrée : kit, version, source, commit, personne, date, et les objets écrits (`kind`, nom). Cet enregistrement est l'`origin` des objets (D184). La page « Kits » (menu « Connaissance ») liste les installations de l'org, même quand le hub est coupé.

Avant l'installation, chaque objet de la page s'ouvre sur son manifeste YAML entier, avec ses slots et ses paramètres (SEC-160).

Seule une personne installe un kit. Un agent, un flow ou une clé de service reçoit 403 (D563). Le commit envoyé doit être le commit lu : si le hub a changé entre-temps, le serveur refuse avec `kit-changed`.

### 3.9 Squelette et essai

`pnex kit new <dossier> --name <kit>` ne lit aucun serveur. Il écrit un `kit.yaml` en version `0.1.0`, `draft`, avec la plage de la version mineure de la CLI. Il crée aussi un `README.md`, `objects/` et `fixtures/`.

`pnex kit test <dossier>` essaie le kit dans une org jetable (D1525) :

```mermaid
sequenceDiagram
  participant C as pnex kit test
  participant S as Serveur PNeX
  C->>C: contrôle du kit et des fixtures, rendu de spec.test
  C->>S: crée l'org jetable
  C->>S: installe les packs de spec.packs
  C->>S: apply des fixtures, puis du kit
  C->>S: relit chaque objet du kit
  C->>S: essaie chaque flow de spec.test.flows dans un scénario
  C->>S: supprime l'org jetable
  C-->>C: réussi si chaque objet est relu tel quel et chaque essai finit done
```

- `spec.test.binds` lie chaque slot au nom d'une fixture. `spec.test.sets` règle les paramètres. Un paramètre sans valeur prend sa valeur par défaut.
- Une fixture suit les règles du contrôle (§3.3) : pas d'org, pas de secret, pas d'id ni d'adresse. Elle ne prend ni slot ni paramètre.
- Le contrôle et le rendu se font avant la création de l'org. Un kit mal formé ne crée donc rien.
- L'org est supprimée même si l'essai échoue. Si la suppression échoue, la CLI donne le nom et l'id de l'org à supprimer à la main.
- Avec `--keep`, l'org d'un essai réussi reste, et la CLI écrit `Organisation <id> kept`. Un essai qui échoue supprime toujours son org.
- Seule une personne connectée lance l'essai : une clé d'accès ne crée pas d'org. La personne devient propriétaire de l'org jetable.
- Rien n'est déployé. Une écriture marquée dangereuse demande `--yes`, comme `pnex apply`.
- `spec.test.flows` donne les flows du kit à essayer (D1534). Chaque entrée nomme le flow, l'id de son nœud de déclencheur d'ontologie et l'objet qui le lance.
- La CLI crée cet objet dans l'org jetable, puis lance un essai de flow (D1449) dans un scénario. L'essai n'écrit rien de réel. Un nœud hors de la liste des essais (mail, appareil, appel externe) ne tourne pas.
- La CLI attend la fin de chaque essai, 60 s au plus. L'essai réussit s'il finit `done`.

Un pack de `spec.packs` s'installe à la version livrée par le serveur. Si elle est hors de la plage du kit, l'essai échoue.

### 3.10 Mise à jour

Une org qui a installé un kit l'ouvre de nouveau sur la page « Kits ». Si la version du hub est plus récente, la page montre ce que la mise à jour change (D1537) :

```mermaid
sequenceDiagram
  participant P as Personne
  participant S as Serveur PNeX
  P->>S: ouvre le kit installé
  S->>S: rendu de la nouvelle version avec les liaisons et paramètres de l'installation
  S->>S: compare chaque objet à l'org, et l'org à ce que l'installation a écrit
  S-->>P: à créer, à modifier, inchangé, plus dans le kit ; retouches de l'org
  P->>S: Mettre à jour le kit
  S->>S: apply, puis nouvelle installation enregistrée
```

- L'installation garde ses liaisons, ses paramètres et les manifestes rendus qu'elle a écrits (`kit_installs.binds`, `sets`, `written`).
- Une retouche est un objet de l'org qui n'est plus tel que l'installation l'a écrit. La page la montre avant la mise à jour, qui l'écrase.
- Un objet absent de la nouvelle version reste dans l'org. Une mise à jour ne supprime rien.
- Un slot nouveau n'a pas de liaison. La page montre les changements quand la personne l'a lié.
- La mise à jour est une installation : mêmes droits, même accord d'une personne, même contrôle du commit.

### 3.11 Signature

```mermaid
sequenceDiagram
  participant A as Auteur
  participant C as CI du tap
  participant T as Dépôt du tap
  participant S as Serveur PNeX
  A->>T: demande de fusion, DCO
  T->>C: fusion dans la branche par défaut
  C->>C: pnex kit digest, cosign sign-blob
  C->>T: commit de kits/<nom>/kit.sig
  S->>T: lecture du catalogue
  S->>S: empreinte des fichiers lus, vérification avec la clé du tap
```

La CI du tap signe chaque kit après la fusion (D1587). Elle calcule l'empreinte avec `pnex kit digest`, puis la signe avec `cosign sign-blob` et la clé privée du tap. La clé privée reste un secret de la CI. Aucun serveur Sigstore n'est appelé : un PNeX sans accès à Internet vérifie aussi.

L'empreinte compte les fichiers que `pnex kit publish` copie : `kit.yaml`, `README.md`, `objects/`, `fixtures/` et `media/`. Elle a une ligne par fichier, triée par chemin : le SHA-256 en hexadécimal, deux espaces, le chemin dans le dossier du kit. `kit.sig` n'en fait pas partie.

À la lecture, le serveur calcule l'empreinte des fichiers du commit lu. Puis il vérifie `kit.sig` avec la clé du tap. Chaque kit reçoit un de ces états :

| État | Condition | Effet |
|---|---|---|
| `verified` | Le tap a une clé et la signature est bonne | Badge « Signé » (D1589) |
| `unsigned` | Le tap n'a pas de clé, ou le kit n'a pas de `kit.sig` | Pas de badge, la page dit « Non signé » |
| `invalid` | Le tap a une clé et la signature ne correspond pas | La page le dit. L'installation est refusée avec `kit-signature` |

« Signé » dit que le kit est celui que la CI du tap a contrôlé, sans changement depuis. Il ne dit pas qu'une personne de PNeX l'a relu. Le mot « Vérifié » reste au niveau de maturité `verified`. La page du kit dit « Signé », « Non signé » ou « Signature fausse ».

## 4. Exigences

1. L'export doit convertir en slot chaque objet nommé hors du kit, et en besoin chaque secret.
2. Le contrôle doit refuser un kit qui nomme une org, contient un secret, un id ou une adresse.
3. Un kit fusionné dans un tap doit passer le contrôle (CI, P2).
4. L'installation doit créer des objets enregistrés et non déployés.
5. Installer un kit doit passer par les routes publiques, avec l'org prise du principal (R1, R2).
6. L'installation doit refuser une version de PNeX hors de la plage du kit.
7. L'installation doit refuser un pack absent ou hors de sa plage.
8. L'installation par la page « Kits » doit enregistrer le commit du hub qu'elle a lu (D1517).
9. L'interface doit montrer avant l'installation ce que le kit crée et ce qu'il lit (P3).
10. La lecture du hub doit passer par la garde de sortie (R8), avec un délai, une taille maximale et un cache.
11. Chaque geste utilisateur (export, installation, taps) doit exister dans l'interface (P3). La CLI sert aux contributeurs.
12. Un changement de slots, de paramètres ou de besoins doit monter la version majeure du kit.
13. Un administrateur de la plateforme doit pouvoir couper le hub, ou changer son URL (D1520).
14. Un hub coupé ou injoignable ne doit gêner aucune autre fonction de PNeX (D1520).
15. `pnex kit test` doit supprimer son org jetable, que l'essai réussisse ou non (D1525).
16. Avant une mise à jour, la page d'un kit installé doit montrer chaque objet que l'org a modifié depuis l'installation (D1537).
17. Seul un administrateur de l'org doit pouvoir ajouter, retirer ou couper un tap (D1588).
18. Le jeton d'un tap ne doit jamais sortir du coffre de l'org, ni dans une lecture, ni dans un journal (R4, R16).
19. La vérification d'une signature ne doit appeler aucun serveur extérieur (D1587).
20. L'installation doit refuser un kit `invalid` (D1589).
21. « Partager » doit lire les objets avec les droits de la personne, et ne mettre aucune valeur de secret dans l'archive (D1590).
22. L'installation doit refuser un paramètre obligatoire sans valeur (D1597).
23. Avant d'écrire, une installation depuis un dossier doit montrer chaque objet que l'org a modifié depuis la dernière installation (D1599).

Critères d'acceptation de la v1 : un tableau de bord multi-appareils exporté de l'org A s'installe dans une org B vierge et marche. Un développeur exporte et publie un kit en moins de 2 minutes.

## 5. Décisions

| Dn | Décision |
|---|---|
| **D1517** | Le serveur lit le catalogue dans le dépôt Git du hub, sans index ni archive par kit. Le commit lu tient lieu de checksum (Shan, 2026-12-25). |
| **D1518** | Chaque installation d'un kit est enregistrée avec les objets écrits. Cet enregistrement porte l'`origin` (D184) pour tout `kind` (Shan, 2026-12-25). |
| **D1519** | Une page « Kits » dans le menu, près de Packs : catalogue, installation, installations de l'org (Shan, 2026-12-25). |
| **D1520** | La source du hub est un réglage de la plateforme : une URL Git, avec un jeton optionnel, ou aucune. Le hub n'est lu qu'à la demande et ne bloque jamais PNeX. Les taps par org restent en P5 (Shan, 2026-12-25). |
| **D1525** | `pnex kit test` installe le kit dans une org jetable, avec ses fixtures et `spec.test`, puis relit chaque objet. Rien n'est déployé. Les essais de flow viennent avec D1534 (Shan, 2026-12-25). |
| **D1537** | Mise à jour d'un kit : la page rend la nouvelle version avec les liaisons et paramètres de la dernière installation, montre le diff de chaque objet et les retouches de l'org. Une personne applique. Rien n'est supprimé (Shan, 2026-12-26). |
| **D1534** | `spec.test.flows` : `pnex kit test` essaie chaque flow nommé dans un scénario, lancé par un objet créé dans l'org jetable, et attend sa fin `done`. Rien n'est déployé (Shan, 2026-12-26). |
| **D1587** | La CI d'un tap signe chaque kit avec une paire de clés cosign. Le serveur vérifie avec la clé publique du tap, sans serveur Sigstore (Shan, 2026-12-29). |
| **D1588** | Un administrateur de l'org ajoute ses taps. La source de la plateforme est le tap `hub` de chaque org, et l'org peut le couper pour elle (Shan, 2026-12-29). |
| **D1589** | Le badge « Signé » dit que la signature du kit correspond à la clé de son tap. Un kit à la signature fausse ne s'installe pas (Shan, 2026-12-29). |
| **D1590** | « Partager » rend une archive du dossier du kit et montre les étapes Git. PNeX n'ouvre aucune demande de fusion (Shan, 2026-12-29). |
| **D1597** | Un paramètre sans `default` est obligatoire. L'installation, l'essai (`spec.test.sets`) et la page « Kits » le demandent (Shan, 2026-12-30). |
| **D1598** | L'export nomme un slot par son `kind` et liste les valeurs `*_id` restées telles quelles, dans sa sortie et dans le `README.md` (Shan, 2026-12-30). |
| **D1599** | Une installation par la CLI avec une session passe par le serveur et s'enregistre (tap `folder`). La suivante reprend ses choix et montre les retouches de l'org avant d'écrire (Shan, 2026-12-30). |
| **D1600** | Écrire sur une retouche de l'org exige `--overwrite`, distinct de `--yes` qui couvre les objets qui envoient un message (Shan, 2026-12-30). |
| **D1514** | Un kit est un dossier de manifestes YAML avec un `kit.yaml`. Les classes de sensibilité par champ de `pnex-core` sont abandonnées : `REFS` et `{secret: <nom>}` en tiennent lieu (Shan, 2026-12-24). |
| **D1515** | L'ontologie commune attend la règle des trois kits (D1431). Un kit nomme les packs dont il a besoin. Aucun type n'est déplacé avant (Shan, 2026-12-24). |
| **D1516** | Un kit s'installe d'abord depuis un dossier. Le dépôt `Pnex/hub` et sa CI viennent dans un lot suivant (Shan, 2026-12-24). |

Décisions reprises :

- **Kit = pack** (2026-10-10) : un pack métier D190 est un kit officiel.
- **Identité de l'auteur** (2026-10-10) : le compte GitHub seul (demande de fusion + DCO), sans lien avec le compte Rauthy.
- **D562** : le lot OP12 dégèle le hub et admet les kits payants. Les kits payants sont dans le même catalogue, avec une marque et un filtre (`business-automation.md`, Q-BA6).
- **D184** : `origin` est la provenance de l'objet installé.
- **D110** : un besoin se résout au coffre de l'org.

## 6. Interfaces

Structure d'un kit et d'un tap :

```text
hub/
  kits/<nom>/kit.yaml
  kits/<nom>/README.md
  kits/<nom>/objects/<kind>.<nom>.yaml
  kits/<nom>/fixtures/<kind>.<nom>.yaml
  kits/<nom>/media/cover.png
  .github/workflows/
```

`kit.yaml` :

```yaml
apiVersion: pnex.io/v1
kind: Kit
metadata: { name: pump-watch }
spec:
  version: 1.0.0
  pnex: ">=0.4.0, <0.5.0"
  maturity: draft                 # draft | deployed | verified
  sector: industry                # optional
  process: maintenance            # optional
  license: MIT                    # optional
  packs: { maintenance: ">=1.13.0" }
  connectors: [erp]               # connectors of the catalogue it expects
  slots:
    - { name: ops, kind: NotifyChannel }
  params:
    - { name: pump, default: pump-1 }
    - { name: silent_minutes, default: 10 }
  needs:
    - { secret: erp-password }
  test:                           # optional, read by pnex kit test
    binds: { ops: Night desk }    # a slot and the name of a fixture
    sets: { silent_minutes: 5 }
    flows:                        # tried once in a scenario, nothing deployed
      - flow: Pump alert
        trigger: on_pump          # id of its ontology trigger node
        object: { type_key: pump, title: Pump 1, properties: { code: P1 } }
```

Un manifeste du kit :

```yaml
apiVersion: pnex.io/v1
kind: Rule
metadata: { name: Pump silent }
spec:
  channel_id: "${slot:ops}"
  condition:
    kind: silence
    device_id: "${param:pump}"
    silent_minutes: "${param:silent_minutes}"
```

| Commande | Effet |
|---|---|
| `pnex kit new <dossier> --name <kit>` | Écrit le squelette d'un kit, sans serveur |
| `pnex kit export <dossier> --name <kit> <Kind>/<nom>…` | Écrit le kit des objets de l'org |
| `pnex kit check <dossier>` | Contrôle le kit, sans serveur |
| `pnex kit publish <dossier> --hub <clone>` | Contrôle le kit, puis le copie dans `kits/<nom>/` du clone d'un hub |
| `pnex kit test <dossier> [--yes]` | Installe le kit dans une org jetable, relit chaque objet, puis supprime l'org |
| `pnex kit install <dossier> [--bind <slot>=<nom>]… [--set <param>=<valeur>]… [--reason <texte>] [--overwrite] [--yes]` | Lie, règle, montre les changements, puis applique et enregistre l'installation (D1599) |
| `pnex kit digest <dossier>` | Écrit l'empreinte du kit, que la CI du tap signe |

| Route | Rôle | Effet |
|---|---|---|
| `GET /api/v1/kits` | `kits:read` (lecteur) | Catalogue du hub. 503 `kit-hub-off` ou `kit-hub-unreachable` |
| `GET /api/v1/kits/{name}` | `kits:read` | Un kit : README, objets, slots avec les objets de l'org, paramètres, besoins, packs |
| `POST /api/v1/kits/{name}/install` | `kits:install` (membre), une personne | Installe le kit du commit envoyé (`commit`, `binds`, `sets`) |
| `GET /api/v1/kits/installs` | `kits:read` | Installations de l'org, sans lire le hub |
| `GET`, `PUT /api/v1/system/hub` | Administrateur de la plateforme | Source du hub : `url` (absente = coupé), `token`, `remove_token`, `public_key` |
| `GET`, `POST /api/v1/kits/taps` | `kits:read` ; `kits.taps:write` (administrateur) | Taps de l'org, `hub` compris ; ajout d'un tap |
| `PATCH`, `DELETE /api/v1/kits/taps/{name}` | `kits.taps:write`, `kits.taps:delete` (administrateur) | Change ou retire un tap. `hub` se coupe (`enabled`), il ne se retire pas |
| `POST /api/v1/kits/share` | `kits:share` (membre), une personne | Archive ZIP du kit des objets choisis (`name`, `objects`) |

Les routes du catalogue prennent `tap` (`hub` par défaut). `KitSummary` porte `tap` et `signature` (`verified`, `unsigned`, `invalid`).

Codes d'erreur : `kit-hub-off`, `kit-hub-unreachable`, `kit-none`, `kit-changed`, `kit-pnex`, `kit-pack`, `kit-bind`, `kit-signature`, `kit-tap-none`, `kit-tap-taken`.

## 7. Reste à faire

| Phase | Contenu |
|---|---|
| P1 | **Codé** (2026-12-25) : format, squelette, export, contrôle, essai dans une org jetable (D1525), installation par la CLI |
| P2 | **Codé** (2026-12-24) : le dépôt `Pnex/hub`, sa CI de contrôle et `pnex kit publish`. La CI prend la CLI dans la pré-release `nightly` (2026-12-29). Reste : prendre une release versionnée, quand une release porte `pnex kit` (D1516) |
| P3 | **Codé** (2026-12-25) : source du hub (D1520), catalogue lu dans le dépôt (D1517), installation et liaison dans l'interface, enregistrement des installations (D1518), page « Kits » (D1519). Reste : les captures du guide |
| P4 | **Codé** (2026-12-26) : essais de flow (D1534), mises à jour (D1537), `pnex kit test` dans la CI du hub, sur un PNeX jetable. Captures en CI dans l'artefact `screenshots` (2026-12-29). Reste : poster les captures en commentaire de la demande de fusion |
| P5 | P5a taps par org (D1588) et P5b signature avec badge « Signé » (D1587, D1589) : **codés** (2026-12-29). P5c « Partager » (D1590) : **codé** (2026-12-29). Reste, hors dépôt et plus tard (choix de Shan, 2026-12-29) : la paire de clés de `Pnex/hub`, sa clé privée en secret de sa CI, et la clé publique livrée avec PNeX. Sans elle, aucun kit du hub public ne se montre « Signé » |

Limites de P1 :

- Un slot non lié bloque l'installation. L'état « non lié » de l'ancien format n'existe pas.
- Une installation par une clé d'accès n'est pas enregistrée (D1599).
- Un paramètre ou un slot dans le texte d'un `Chart` ou d'un `Notebook` est refusé.
- Seuls les champs de `REFS` deviennent des slots. Un autre champ qui vise un objet local (un appareil par son nom, par exemple) reste tel quel : l'export le liste quand son nom finit par `_id`, et l'auteur en fait un paramètre (D1598).
- L'installation est un `pnex apply` : un objet de même nom dans l'org est modifié, pas doublé.

Questions ouvertes à Shan :

1. Kit « matériel d'abord » : faut-il un objet `firmware_profile`, ou la variante de carte et ses capabilities suffisent-elles ? Le firmware custom (D87–D94) est candidat.
2. Fonctions en source seule. À revoir si WASM entre un jour dans la stack.
3. Modération : des co-mainteneurs par catégorie (`CODEOWNERS`) quand le volume monte ?
