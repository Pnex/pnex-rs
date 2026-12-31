# Couches géographiques et fournisseurs géo

Liens : `viz.md` (D27 carte, D37 regroupement des sites, D38 positions GPS), `media.md` (D21 octets hors base, MediaStore), `agents.md` (jobs par capacité), `ontology.md` (D181 temps des objets, D184 provenance), `security.md` §9 (D110 coffre, D116, D119 fournisseurs d'org), `runtime.md` §3.7 (D108 Valkey), `labor-market.md` (M5, M6), `roadmap.md` (P2.16, décision #20).

## 1. Résumé

Une org affiche sur la carte ses propres données vectorielles : zones, réseaux, parcelles, emprises. Ces données forment des couches géographiques, stockées dans PostGIS et servies en tuiles MVT par le backend, sans GeoServer. L'org branche aussi ses propres fournisseurs géo : fond de carte, géocodage, géocodage inverse et routage. PNeX donne l'adaptateur, le coffre, le proxy et le cache, jamais le moteur. Les fournisseurs (phase F) et le socle des couches (phase A) sont codés. L'import de fichier, le cache des tuiles, la mise à jour partielle et l'éditeur de style (phases B à E) sont proposés. La vue « Globe 3D » et le fournisseur « Relief » sont codés (§3.5).

## 2. Concepts

- **Couche géographique** : ensemble de géométries d'une org, d'une seule famille (point, ligne ou polygone), servie en tuiles. Ligne de `geo_layers`.
- **Feature** : une géométrie et ses attributs (`props`). Ligne de `geo_features`.
- **Génération** : compteur de la couche. Un remplacement complet l'incrémente. Elle fait partie de l'URL des tuiles.
- **Tuile MVT** : tuile vectorielle `z/x/y`, encodée par PostGIS (`ST_AsMVT`).
- **Fournisseur géo** : moteur externe déclaré par l'org, avec une URL, une clé facultative et des capacités. Ligne de `geo_providers`.
- **Capacité** : service d'un fournisseur : `basemap`, `geocode`, `reverse`, `autocomplete`, `route`, `isochrone`, `matrix`, `terrain`.
- **Fond de carte** : fournisseur `basemap`, un style MapLibre v8 chargé par le navigateur.
- **Vue plate** : la carte `/map` en projection Mercator, vue par défaut.
- **Globe 3D** : la même carte en projection globe, avec atmosphère et relief.
- **Relief** : fournisseur `terrain`, une archive PMTiles de tuiles d'élévation (un objet sur S3) ou un TileJSON.
- **Authentification** : façon dont un fournisseur reçoit son secret : `query`, `bearer`, `header`, `basic` ou `s3`.
- **Source** : version de média importée. **Dérivé** : feature, tuile en cache, seed ou staging, recalculable depuis une source (proposé).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  org[Org] --> layer[Couche géographique]
  layer --> feat[Features]
  layer --> gen[Génération]
  gen --> tile[Tuiles MVT]
  feat --> tile
  org --> prov[Fournisseurs géo]
  prov --> base[Fond de carte]
  prov --> geocode[Géocodage, inverse]
  prov --> route[Routage]
  map[Carte /map] --> base
  map --> tile
```

## 3. Fonctionnement

### 3.1 Créer une couche et servir ses tuiles

```mermaid
sequenceDiagram
  participant C as Client
  participant B as Backend
  participant P as PostGIS
  C->>B: POST /geo/layers (FeatureCollection)
  B->>P: ST_MakeValid, remplacement complet
  P-->>B: génération + 1, emprise
  B-->>C: couche
  C->>B: GET /geo/layers/{id}/tiles/{gen}/{z}/{x}/{y}
  B->>P: ST_AsMVTGeom, ST_AsMVT
  P-->>B: MVT
  B-->>C: MVT, immutable si gen courante
```

Le client crée une couche depuis un FeatureCollection GeoJSON de 32 Mo au plus. La couche accepte une seule famille de géométrie. Le serveur refuse une forme dégénérée. `services::geo::layers::replace_features` remplace tout le contenu et incrémente la génération. Un pipeline peut écrire une couche par ce service (`labor-market.md` M5).

La tuile porte une couche source `features`, avec les `props` comme attributs. Elle contient 20 000 features au plus. Une nouvelle génération donne de nouvelles URL, donc aucune purge n'est nécessaire.

Sur `/map`, `pnexMap.setLayers` dessine les couches sous les zones, les traces et les marqueurs. `transformRequest` ajoute le Bearer et `X-Org-Id` aux seules URL de tuiles. Le panneau de la carte montre une case par couche. Un style vide prend le style par défaut de la famille.

### 3.2 Importer un fichier (proposé)

```mermaid
stateDiagram-v2
  [*] --> pending
  pending --> sniffing
  sniffing --> awaiting_mapping
  awaiting_mapping --> ingesting
  ingesting --> ready
  ready --> publishing
  publishing --> published
  sniffing --> failed
  ingesting --> failed
  ready --> failed
  awaiting_mapping --> cancelled
  ingesting --> cancelled
  ready --> cancelled
```

Le principe est : envoi, puis import, puis publication. L'envoi crée un média (genre `vector` ou `raster`). Un job `import_geo` lit cette version de média et remplit un staging. La publication bascule le staging en contenu servi, dans une transaction courte.

- **sniffing** : octets magiques, inspection d'archive avec garde contre les bombes zip, CRS, types, aperçu.
- **awaiting_mapping** : l'utilisateur confirme le CRS. Si le CRS manque, l'import attend. Le serveur ne le devine jamais.
- **ingesting** : lecture en flux, `COPY` par lots, `ST_MakeValid` et `ST_Transform` en SQL. Une feature invalide est comptée, pas bloquante.
- **ready** : le diff (« +120, ~34, −8, 2 invalides ») s'affiche avant publication.

La case « Vider avant import » choisit le mode. Cochée, le résultat est exactement le fichier, avec une nouvelle génération. Décochée, l'import met à jour par clé d'identité. Une ligne `_op = delete` supprime une feature.

### 3.3 Cache des tuiles (proposé)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  req[Requête tuile] --> seed{Seed de la génération, tuile propre ?}
  seed -->|oui| pm[Lecture PMTiles]
  seed -->|non| cache{Clé Valkey ?}
  cache -->|oui| hit[MVT en cache]
  cache -->|non| pg[PostGIS ST_AsMVT]
  pg --> put[Écrire Valkey avec TTL]
```

La clé de cache est `pnex:{db}:tile:{org}:{layer}:{gen}:{z}:{x}:{y}`. Un verrou `SET NX PX` évite qu'une même tuile soit calculée deux fois. Une mise à jour partielle supprime les tuiles touchées (`UNLINK`) et les place dans le set dirty de la couche. Ces tuiles contournent le seed jusqu'au prochain seed. Après chaque publication, un job supprime le seed et le staging de l'ancienne génération.

### 3.4 Fournisseurs géo

```mermaid
sequenceDiagram
  participant N as Navigateur
  participant B as Backend
  participant V as Valkey
  participant F as Fournisseur
  N->>B: GET /geo/geocode?q=...
  B->>V: réponse en cache ?
  alt en cache
    V-->>B: résultat
  else
    B->>V: jeton de débit du fournisseur
    B->>F: requête + clé du coffre (egress R8)
    F-->>B: réponse native
    B->>V: écrire avec TTL
  end
  B-->>N: GeocodeResult normalisé
```

L'org déclare ses fournisseurs dans sa page, comme ses fournisseurs LLM. Chaque capacité a un fournisseur par défaut. PNeX ne livre aucun fond de carte. Sans fond, la carte montre un fond neutre et un message avec un lien vers la page de l'org. Les sites restent utilisables. Sans fournisseur de géocodage, la recherche s'affiche « non configurée ».

Le navigateur n'appelle jamais un fournisseur de géocodage ou de routage. Le backend relaie, avec la clé tirée du coffre et ajoutée sous `key_param`. Il garde une réponse de géocodage 7 jours et une route 10 minutes. Si `store_allowed` est faux, il garde tout 10 minutes au plus. Le débit par défaut est d'une requête par seconde (politique publique de Nominatim).

Un fond de carte est l'exception. Sa clé est une clé navigateur, présente dans l'URL du style et visible des membres. Le fournisseur la restreint par référent. L'utilisateur bascule entre les fonds depuis la carte, et son choix reste dans le navigateur (`pnex.basemap.<org id>`).

Le bouton « Tester » fait un vrai appel sans cache et rend la latence. Pour un fond, il vérifie `version: 8` du style. Pour un géocodeur, il fait un géocodage inverse connu. Pour un routeur, il calcule une route connue.

Sur `/map`, la barre de recherche géocode une adresse. La création d'un site propose l'adresse du point par géocodage inverse. Le bouton « Itinéraire » dessine la route entre deux adresses, avec sa distance et sa durée. Rien n'est gardé. La route est aussi disponible par l'API et le MCP.

### 3.5 Globe 3D et relief

Le Globe 3D n'est pas une seconde carte. MapLibre change la projection de la carte ouverte. Le style de l'org, les couches, les sites, les regroupements et les clics restent donc en place.

```mermaid
sequenceDiagram
  participant N as Navigateur
  participant B as Backend
  participant S as S3
  N->>B: GET /geo/basemaps
  B-->>N: fond et adresse du relief
  N->>B: GET /geo/terrain.pmtiles (Range)
  B->>S: GET archive (Range) + secret du coffre
  S-->>B: 206, octets de la tuile
  B-->>N: 206, octets de la tuile
```

L'org déclare son relief comme un géocodeur : une URL, une authentification, un défaut, un bouton « Tester ». Le backend lit l'archive par plages d'octets, sans la copier. Le bucket peut donc rester privé, et le secret ne quitte jamais le serveur. Un TileJSON suit une autre voie : le navigateur le lit seul, avec une clé d'URL au plus.

PNeX ne livre aucun relief. L'archive mondiale pèse 355 Go, trop pour une image Docker.

- **Bâtiments** : ils viennent du style de l'org, s'il a une couche `fill-extrusion`. PNeX n'en ajoute pas. Un monument prend la forme de son emprise au sol.
- **Affichage du relief** : il apparaît seulement dans le Globe 3D, si l'org a un relief par défaut. Sans relief, le globe reste lisse et la page n'affiche aucun message.
- **Couches et zones** : MapLibre les pose sur le relief.
- **Choix de vue** : il reste dans le navigateur (`pnex.mapview.<org id>`), comme le choix de fond (L25).

## 4. Exigences

1. Le backend doit lire le `org_id` depuis le principal pour chaque couche, tuile et fournisseur (D2, R1).
2. Un appel sortant vers un fournisseur doit passer par `pnex_core::egress` (R8).
3. Une clé de géocodage ou de routage ne doit jamais quitter le serveur ni apparaître dans un log.
4. Une tuile d'une génération courante doit porter `Cache-Control: private, immutable`.
5. Une couche doit contenir une seule famille de géométrie.
6. L'import ne doit jamais deviner un CRS absent (proposé).
7. Le lecteur de fichier doit tourner dans un worker, jamais dans un handler HTTP (proposé).
8. Une archive doit passer la garde contre les bombes zip et `PNEX_MEDIA_MAX_BYTES` (proposé).
9. Le cache des tuiles doit vivre dans Valkey seulement, sans cache mémoire en Rust (proposé).
10. Une publication ne doit jamais bloquer les lecteurs de tuiles (proposé).

Exigences du Globe 3D et du relief :

11. Le Globe 3D doit garder la même instance de carte : même centre, même zoom, mêmes sites et mêmes couches après chaque bascule.
12. Le Globe 3D doit lire seulement le fond et le relief déclarés par l'org (L26). PNeX ne doit poser aucun relief par défaut.
13. Un relief en erreur ne doit pas masquer la carte. Le globe reste lisse.
14. Un clic sur un site doit ouvrir le même détail dans les deux vues. Un test e2e doit le vérifier.
15. Les regroupements doivent rester justes dans le globe, y compris pour une emprise qui passe l'antiméridien (`east` supérieur à 180). Un test doit le vérifier.
16. L'attribution du fond et celle du relief, lue dans l'archive ou le TileJSON, doivent rester visibles.
17. Les libellés doivent exister dans `fr-FR.ftl` et `en-US.ftl`. « Globe 3D » / « 3D globe » doit entrer au lexique (`design-system.md` §7) et dans `lexicon_guard.rs`.
18. Le secret d'un relief ne doit jamais atteindre le navigateur, sauf une clé d'URL sur un TileJSON (L27).
19. Une lecture du relief doit demander une plage fermée de 8 Mio au plus. Le backend doit refuser toute réponse autre que `206`.

## 5. Décisions

Les décisions de ce document gardent leurs numéros L1–L33. Elles ne sont pas renumérotées en Dn.

| # | Décision | État |
|---|---|---|
| L1 | PostGIS dans le PostgreSQL existant, image multi-arch | livrée (dev, CI, cluster CNPG) |
| L2 | Un fichier géo est un média, genres `vector` et `raster` | proposée (B) |
| L3 | Octets dans le MediaStore (`fs`, `s3`), jamais en base (D21) | proposée (B) |
| L4 | Registre `geo_layers` avec `generation` et style MapLibre en JSONB, appliqué par le client | livrée en partie (A) |
| L5 | Une table `geo_features` partagée, `geom` 4326 et `geom_3857` générée, index GiST | livrée (A) |
| L6 | Tuiles MVT des couches servies par le backend, le fond reste à Martin | livrée sans simplification par zoom (A) |
| L7 | Import par job `import_geo`, cycle d'états, annulable | proposée (B) |
| L8 | Lecteurs Rust en flux vers `geozero`, reprojection en PostGIS, pas de GDAL | proposée (B, E) |
| L9 | Case « Vider avant import » : remplacement ou mise à jour par clé, diff interne | proposée (D) |
| L10 | Publication sans coupure, bascule par génération au-delà d'un seuil | proposée (B) |
| L11 | Les données temps réel restent en GeoJSON lu en boucle, hors tuiles | appliquée |
| L12 | Cache des tuiles dans Valkey seulement, verrou anti-ruée, tuiles vides cachées | proposée (C) |
| L13 | Seed facultatif : un PMTiles par couche et génération, servi par le backend | proposée (C) |
| L14 | Nettoyage des dérivés en job, retour arrière = nouvelle génération | proposée (C) |
| L15 | Couche publique et seedée déléguable à Martin | proposée |
| L16 | Table `geo_providers` par org, un défaut par capacité, pas de repli plateforme | livrée (F) |
| L17 | Adaptateurs natifs, plus un adaptateur `generic-http` | livrée en partie : Nominatim, Photon, Valhalla, GraphHopper |
| L18 | DTO normalisés dans `pnex-core` : `GeocodeResult`, `Route` | livrée (F) |
| L19 | Une clé d'API facultative, au coffre, en paramètre d'URL (`key_param`) | livrée (F) |
| L20 | Proxy serveur obligatoire pour géocodage et routage | livrée pour `geocode`, `reverse`, `route` et le nœud de flow `geo_geocode` |
| L21 | Cache Valkey des réponses, débit par fournisseur | livrée (F) |
| L22 | `store_allowed` faux : rien de gardé au-delà d'un TTL court | livrée pour le cache et le nœud `geo_geocode`, qui refuse l'appel (`geo-store-forbidden`) |
| L23 | Bouton « Tester », statut visible | livrée (F) |
| L24 | Fond de carte = fournisseur `basemap`, variante sombre facultative | livrée pour le style par URL |
| L25 | Fond par défaut de l'org, sélecteur sur la carte, choix gardé par utilisateur | livrée (F) |
| L26 | Aucun fond fourni par PNeX : fond neutre et message | livrée (F) |
| L27 | Fond en mode `direct` : clé navigateur visible des membres | livrée (F) |
| L28 | « Tester » un fond : style v8, sources, première tuile, WebGL1 | livrée pour le contrôle `version: 8` |
| L29 | Globe 3D = une vue de la carte `/map`, la vue plate reste la vue par défaut | codée |
| L30 | Moteur = MapLibre 6, déjà livré. Le moteur WebGPU `@artembobkin/immersive-map` est écarté : second moteur, archives en plus, WebGPU obligatoire | codée (choix de Shan, 2026-12-22) |
| L31 | Relief = fournisseur géo `terrain` : archive PMTiles lue par le backend, ou TileJSON lu par le navigateur | codée (choix de Shan, 2026-12-22) |
| L32 | Bouton « Globe 3D » visible dès qu'un fond est déclaré, relief seulement s'il existe | codée |
| L33 | Cinq authentifications par fournisseur : clé d'URL, jeton, en-tête, identifiant et mot de passe, clés S3 signées (SigV4, relief seulement). Un fond garde la clé d'URL seule (L27) | codée (choix de Shan, 2026-12-22) |

Choix tranchés : la phase F passe avant la 0.2.0, les phases B à E après. La phase A est avancée pour `labor-market.md` (M6). Le seed garde la génération courante seulement. La 0.2.0 reste sur PostgreSQL 18, et l'image PostGIS se construit sur 18. Les fournisseurs sont de la configuration, pas des objets de l'ontologie.

Décisions liées, tenues ailleurs : D2, D14, D21, D24, D27, D37, D38, D108, D110, D116, D119, D181, D184.

## 6. Interfaces

| Route | Permission | MCP |
|---|---|---|
| `GET/POST /api/v1/geo/layers` | `geo:read` / `geo:write` | exposé |
| `DELETE /api/v1/geo/layers/{id}` | `geo:delete` | exclu |
| `GET /api/v1/geo/layers/{id}/tiles/{generation}/{z}/{x}/{y}` | `geo:read` | exclu (binaire) |
| `GET/POST /api/v1/geo/providers` | `geo:read` / `geo:write` (Admin) | lecture exposée |
| `PUT/DELETE /api/v1/geo/providers/{id}` | `geo:write` / `geo:delete` | exclu |
| `POST /api/v1/geo/providers/{id}/test` | `geo:test` (Admin) | exposé |
| `GET /api/v1/geo/basemaps` | `geo:read` | exposé |
| `GET /api/v1/geo/terrain.pmtiles` | `geo:read` | exclu (binaire) |
| `GET /api/v1/geo/geocode`, `/reverse`, `/route` | `geo:read` | exposé |

Codes : `geo-provider-not-found`, `geo-provider-name-taken`, `geo-not-configured`, `geo-rate-limited`, `geo-provider-failed`, `geo-layer-not-found`, `geo-layer-name-taken`.

Profils de route : `auto`, `bicycle`, `pedestrian`, `truck`. Une instance sert seulement les profils qu'elle a construits. Les autres répondent `geo-provider-failed`.

Tables :

- `geo_providers` (`m20261011_000005_geo_providers`) : `name`, `kind`, `capabilities`, `base_url`, `secret_id`, `key_param`, `auth`, `username` (`m20261222_000279_geo_provider_auth`), `params`, `rate_limit_per_s`, `timeout_ms`, `store_allowed`. `geo_provider_defaults (org_id, capability, provider_id)`.
- `geo_layers` et `geo_features` (`m20261114_000151_geo_layers`). Index GiST sur `geom_3857`, unicité partielle `(layer_id, fid)`.

Colonnes proposées par les phases B à D : `identity_key`, `cache_policy`, `attributes_schema`, `seed`, `source_media_version_id` sur `geo_layers`. `content_hash` et `source_media_version_id` sur `geo_features`. Tables `geo_import_jobs` et `geo_features_staging`.

Exemple d'un relief dans un bucket privé (`POST /api/v1/geo/providers`) :

```json
{
  "name": "relief",
  "kind": "terrain",
  "capabilities": ["terrain"],
  "default_for": ["terrain"],
  "base_url": "https://s3.example.com/geo/planet.pmtiles",
  "auth": "s3",
  "username": "<clé d'accès>",
  "api_key": { "value": "<clé secrète>" },
  "params": { "region": "us-east-1" }
}
```

L'archive doit être au format Mapterhorn : tuiles de 512 pixels, encodage Terrarium. Un TileJSON doit donner son `encoding`.

L'archive mondiale se télécharge à l'adresse <https://download.mapterhorn.com/planet.pmtiles> (355 Go, fichier du 2026-09-11).

Formats proposés :

| Format | Lecteur |
|---|---|
| GeoJSON | `geozero` |
| Shapefile (zip) | `shapefile` + `zip` |
| GeoPackage | sqlite + WKB via `geozero` |
| FlatGeobuf | `flatgeobuf` |
| KML / KMZ | `kml` + `zip` |
| GPX | `gpx` |
| CSV (lat/lon ou WKT) | `csv` + `wkt` |
| GeoParquet | `geoarrow` (si la crate reste légère sur le serveur de référence) |
| DXF | `dxf` (CRS local à ancrer à la main) |

Chaque licence doit être vérifiée dans `deny.toml` avant l'ajout.

## 7. Reste à faire

- Phases B à E : import de fichier, cache et seed, mise à jour partielle, éditeur de style et formats restants.
- Simplification par zoom et plafond d'octets par tuile (L6). Mesure sur le serveur de référence : import de 100 000 features et p95 d'une tuile à froid.
- `pnex-deploy` : poser `CREATE EXTENSION postgis` dans `postInitApplicationSQL` avant de déployer. Sur une base existante, un superuser crée l'extension une fois. Non vérifié depuis ce dépôt.
- Image commune PostGIS et pgvector (`doc-search.md`) : à valider ensemble.
- Fournisseurs : adaptateurs Pelias, OSRM et `generic-http`. Routes `autocomplete` et `isochrone`. Fond par gabarit de tuiles ou archive PMTiles. Contrôles de L28 au-delà de `version: 8`.
- Colonne adresse à l'import (géocodage par lots).
- Nœud de flow `geo_route` avec son `NodeDoc`, et outils de l'assistant, par le même service.
- Mode `proxied` d'un fond (le backend relaie style et tuiles).
- Webview Android : tuiles cross-origin par `addProtocol` et le pont Rust.
- Globe 3D : vérifier la webview Android et le desktop Linux (WebKitGTK).
- Relief : copier l'archive mondiale (<https://download.mapterhorn.com/planet.pmtiles>) sur le S3 de PNeX, puis mesurer la latence d'une tuile à travers le backend.
- Globe 3D, choix de Shan du 2026-12-31 : le chantier comprend la même vue dans la carte d'un dossier d'enquête, les modèles 3D de monuments (GLB de la médiathèque, placés sur un objet de l'ontologie) et l'export vidéo d'un trajet.
- Phases B à E, choix de Shan du 2026-12-31 : elles comprennent le raster (GeoTIFF et COG), OGC API – Features en lecture, le lien d'une feature à un objet (D177, D179) et les lecteurs comme nœuds de flow. Les plafonds sont des réglages globaux de la plateforme, pas des plafonds par tier.
- Routage : seulement le profil `car` sur l'instance GraphHopper de référence. Tester tous les profils et une couverture monde après le déploiement complet.
- Référentiels publics à resynchroniser (source, fréquence, clé stable, fermetures). À voir avec `pipelines.md` à l'arrivée sur ce chantier.
