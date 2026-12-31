# Reconstruction splat : images, 360 et vidéo vers splat

| | |
|---|---|
| **Roadmap** | P2.52 |
| **Statut** | PRD, proposition non construite. Rien n'est codé. Le lot 0 (banc, §7.1) passe avant toute ligne de code. |
| **Repose sur** | `media.md` (bibliothèque D21, analyses D212–D215, process `pnex-asr` §3.6), `vision.md` (annotations D147), `agents.md` §3.18 (plancher GPU) |

## 1. Résumé

La reconstruction transforme des médias de la bibliothèque en splat. La source est une photo, un lot de photos, un panorama 360, un lot de panoramas ou une vidéo. PNeX choisit la méthode selon le nombre de points de vue, entraîne le splat et l'enregistre comme nouveau média `splat`. Le splat s'ouvre dans la visionneuse existante (D21), s'annote (D147) et s'exporte pour Blender, un moteur 3D ou un SIG. La brique sert la visite 3D de site, l'inspection et le jumeau numérique, sans logiciel tiers.

## 2. Concepts

- **Reconstruction** : job qui produit un splat à partir d'une ou plusieurs sources. Table `splat_reconstructions`.
- **Source** : version de média lue par la reconstruction. Une source est une `photo`, un `panorama` ou une `video`.
- **Point de vue** : position de la caméra au moment d'une prise. Une vidéo ou un lot de photos donne beaucoup de points de vue. Une photo ou un panorama seul en donne un.
- **Mode multi-vues** : reconstruction à partir de plusieurs points de vue. Le splat est fidèle dans toute la zone couverte.
- **Mode vue unique** : reconstruction à partir d'un seul point de vue, par profondeur estimée. Le splat est fidèle seulement près du point de prise.
- **Image clé** : image retenue pour l'entraînement. Elle vient d'une photo, d'une frame de vidéo ou d'une face perspective d'un panorama.
- **Pose** : position et orientation de la caméra pour une image clé.
- **Alignement** : calcul des poses et du nuage de points initial (structure from motion, SfM).
- **Profondeur estimée** : distance par pixel prédite par un modèle depuis une seule image.
- **Zone fiable** : rayon autour du point de prise où un splat en mode vue unique reste fidèle.
- **Process `pnex-splat`** : process séparé qui fait l'alignement, l'estimation de profondeur et l'entraînement. Il suit le modèle de `pnex-asr` (`media.md` §3.6).

```mermaid
classDiagram
  class Reconstruction["splat_reconstructions"]
  class Source["media_versions (photo, panorama, video)"]
  class SplatAsset["media_assets (splat)"]
  class SplatVersion["media_versions (.ply)"]
  Reconstruction "1" --> "1..*" Source : sources
  Reconstruction --> SplatAsset : result_asset_id
  SplatAsset "1" --> "1..*" SplatVersion : une version par passe
```

## 3. Fonctionnement

### 3.1 Choix du mode

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[sources] --> n{points de vue}
  n -->|une photo| mono[vue unique : profondeur perspective]
  n -->|un panorama| pano[vue unique : profondeur 360]
  n -->|plusieurs photos| multi[multi-vues]
  n -->|plusieurs panoramas| multi
  n -->|une vidéo| multi
  mono --> tr[entraînement]
  pano --> tr
  multi --> al[alignement] --> tr
  tr --> ply[média splat]
```

Le serveur choisit le mode à partir des sources. L'utilisateur ne le choisit pas. Une reconstruction mélange des photos et des panoramas, mais une vidéo reste seule (§7).

### 3.2 Mode multi-vues

- **Vidéo** : le décodeur confiné (celui de `detect`) extrait les frames. La sélection garde au plus `max_frames` images clés. Elle écarte une image floue (variance du laplacien sous le seuil) et une image trop proche de la précédente.
- **Lot de photos** : chaque photo est une image clé. L'EXIF donne la focale si elle existe.
- **Lot de panoramas** : chaque panorama est découpé en 6 à 8 faces perspectives. Les faces d'un même panorama partagent la même position. L'alignement reçoit cette contrainte.

L'alignement calcule les poses. Ensuite, l'entraînement optimise les gaussiennes avec Brush (Rust, `burn` + `wgpu`, Apache-2.0). Brush lit des images posées au format COLMAP.

### 3.3 Mode vue unique

Un modèle de profondeur estime une distance par pixel. Le process projette chaque pixel en 3D et initialise une gaussienne par point. Un entraînement court affine les gaussiennes depuis le point de prise.

- **Photo** : modèle de profondeur perspective (famille Depth Anything).
- **Panorama** : modèle de profondeur 360 (DA360 ou DAP), exporté en ONNX et exécuté par `ort`, comme `pnex-stitcher`.

Le résultat est fidèle seulement dans la zone fiable. Hors de cette zone, les parties cachées n'ont pas de données : elles donnent des trous et des étirements. La reconstruction ne génère jamais de contenu inventé pour combler ces trous (exigence 9). La visionneuse limite le déplacement de la caméra à la zone fiable.

### 3.4 Cycle de vie

```mermaid
stateDiagram-v2
  [*] --> queued
  queued --> preparing
  preparing --> aligning : multi-vues
  preparing --> estimating : vue unique
  aligning --> training
  estimating --> training
  training --> done
  preparing --> failed
  aligning --> failed : trop peu d'images alignées
  training --> failed
  done --> [*]
  failed --> [*]
  cancelled --> [*]
```

Chaque état actif peut passer à `cancelled`. La progression suit les états. Pendant `training`, elle donne le pas courant sur le total. Une relance ajoute une version au même média `splat`.

### 3.5 Process `pnex-splat`

Le process est séparé du serveur, comme `pnex-asr`. Un crash natif ne tue donc pas le serveur. Le process s'arrête après 10 min d'inactivité. Il est confiné (`PNEX_SPLAT_SANDBOX`, `none` pour un GPU) et borné en mémoire (`PNEX_SPLAT_MAX_MEMORY_MB`).

- Le plancher GPU est Vulkan, pas CUDA (`agents.md` §3.18).
- Sans adaptateur Vulkan ou sans binaire, l'UI grise l'action et l'API répond `409 splat-unavailable`.

### 3.6 Géométrie et profondeur

Un splat 3DGS standard vise le rendu, pas la géométrie. Sur une surface sans texture, brillante ou transparente, la profondeur du splat est fausse. Une mesure ou un mesh tiré de ce splat est donc faux.

- La profondeur estimée (§3.3) peut aussi guider l'entraînement en mode multi-vues. Le banc du lot 0 dit si elle améliore le résultat.
- Une variante orientée surfaces (2DGS, PGSR) est un choix ouvert (§7).
- Une mesure dans la visionneuse affiche son incertitude. Sans échelle connue, elle n'affiche pas d'unité.

### 3.7 Formats de sortie

| Format | Usage | Statut |
|---|---|---|
| `.ply` 3DGS | format de travail, Blender 5.3 en natif, la plupart des outils | défaut |
| `.spz` | stockage compressé, diffusion web | export |
| glTF + `KHR_gaussian_splatting` | échange standard, 3D Tiles, moteurs | export, extension en release candidate |

Le média garde toujours le `.ply`. Un export crée un fichier à la demande. Il ne crée pas de version.

### 3.8 Guide de capture

L'UI affiche ce guide avant l'envoi d'une source multi-vues :

- Déplacez-vous lentement. Ne tournez pas sur place.
- Bloquez l'exposition et la balance des blancs.
- Pour une vidéo, filmez en 4K à 30 fps avec une vitesse d'obturation rapide.
- Pour des panoramas, prenez une station tous les 1 à 2 m, avec un recouvrement entre stations.
- Évitez les personnes en mouvement dans le champ.

## 4. Exigences

1. Une reconstruction doit accepter de 1 à 500 sources de la même org.
2. Le serveur doit choisir le mode à partir des sources, selon §3.1.
3. Une vidéo doit être la seule source de sa reconstruction.
4. La sélection doit garder au plus `max_frames` images clés (défaut 200, borne 1000).
5. La sélection doit écarter une image floue sous `blur_threshold`.
6. En mode multi-vues, l'alignement doit échouer avec `splat-alignment-failed` si moins de 60 % des images clés ont une pose.
7. Le résultat doit être un nouveau média `splat` de la même org, jamais une version d'une source.
8. Une relance doit ajouter une version au média `splat` de la reconstruction.
9. La reconstruction ne doit jamais générer de contenu pour une zone sans donnée source.
10. Un splat en mode vue unique doit porter `mode = single_view` et `reliable_radius_m` dans `metadata`.
11. Tout splat doit porter `mode`, `source_version_ids`, `frames_used`, `frames_aligned`, `steps` et `gaussians` dans `metadata`.
12. Une seule reconstruction à la fois doit tourner par org (`409 splat-busy`).
13. Une annulation doit arrêter le process et laisser `cancelled`, sans média partiel.
14. Un timeout (`PNEX_SPLAT_TIMEOUT_MIN`, défaut 120) doit donner `failed`.
15. Les images clés doivent être supprimées après la passe, réussie ou non.
16. Le lancement doit exiger `media:write`, la lecture `media:read`.
17. Chaque route doit être annotée, inscrite dans `iam.rs` et `exposure.rs` (lancement et annulation dans `EXCLUDED`, motif « runtime »).
18. Chaque nouveau code d'erreur doit être dans `pnex_core::err_codes::ALL` et dans les deux `.ftl`.
19. La page de reconstruction et le guide de capture doivent avoir une fiche `assistant-kb` (D142–D145).
20. Le lexique de `design-system.md` §7 doit recevoir « Reconstruction » avant la première clé `.ftl`.

## 5. Décisions

- D21 : bibliothèque média, `kind = splat`, visionneuse gsplat.
- D147 : annotations ancrées sur un splat.
- D212–D215 : analyses d'un fichier. Une vidéo propose « Reconstruire en 3D » dans la carte Analyses. L'action crée une reconstruction.
- D553, D1314 : cœur en Rust, pas de Python, sauf la chaîne de build du firmware.

## 6. Interfaces

### 6.1 Routes

```http
POST   /api/v1/splat-reconstructions
GET    /api/v1/splat-reconstructions/{id}
GET    /api/v1/splat-reconstructions?source_asset_id={uuid}
POST   /api/v1/splat-reconstructions/{id}/cancel
GET    /api/v1/media/{id}/versions/{n}/export?format=spz|gltf
```

Corps du lancement :

```json
{
  "source_version_ids": ["…"],
  "quality": "standard",
  "max_frames": 200,
  "result_asset_id": null
}
```

- `quality` est une enum fermée : `preview` (7 000 pas), `standard` (30 000 pas), `high` (60 000 pas).
- `result_asset_id` vide crée un média. Rempli, il ajoute une version à ce média (relance).

### 6.2 Données

```sql
CREATE TABLE splat_reconstructions (
  id                 uuid PRIMARY KEY,
  org_id             bigint NOT NULL,
  mode               text NOT NULL,      -- multi_view | single_view
  state              text NOT NULL,      -- queued | preparing | aligning | estimating | training | done | failed | cancelled
  progress           real NOT NULL DEFAULT 0,
  params             jsonb NOT NULL,
  source_version_ids uuid[] NOT NULL,
  result_asset_id    uuid,
  error_code         text,
  created_by         bigint NOT NULL,
  created_at         timestamptz NOT NULL,
  finished_at        timestamptz
);
```

### 6.3 Codes d'erreur

| Code | Cas |
|---|---|
| `splat-unavailable` | binaire absent ou pas d'adaptateur Vulkan |
| `splat-busy` | une reconstruction tourne déjà dans l'org |
| `splat-sources-invalid` | source d'un autre `kind`, vidéo mélangée à d'autres sources, plus de 500 sources |
| `splat-alignment-failed` | moins de 60 % des images clés alignées |
| `splat-training-failed` | erreur du process pendant l'entraînement |

### 6.4 Variables d'environnement

| Variable | Défaut | Rôle |
|---|---|---|
| `PNEX_SPLAT_BIN` | vide (action grisée) | chemin du binaire `pnex-splat` |
| `PNEX_SPLAT_MODELS_DIR` | `deploy/models/` | modèles ONNX de profondeur |
| `PNEX_SPLAT_SANDBOX` | `kernel` | confinement, `none` pour un GPU |
| `PNEX_SPLAT_MAX_MEMORY_MB` | 16384 | borne mémoire du process |
| `PNEX_SPLAT_TIMEOUT_MIN` | 120 | durée maximale d'une passe |

## 7. Reste à faire

### 7.1 Lot 0 : banc avant la construction

Le banc tranche les choix ci-dessous sur des captures réelles, avant toute ligne de code de la brique. Son rapport va dans `docs/journal/bench/splat-reconstruction.md`.

| Cas | Source |
|---|---|
| objet | vidéo en orbite |
| pièce | vidéo, puis 5 panoramas |
| zone d'usine | vidéo, puis 10 panoramas, surfaces sans texture et métal |
| vue unique | un panorama de la pièce |

Mesures par cas : PSNR, SSIM et LPIPS sur des vues de test, temps, VRAM, nombre de gaussiennes. Mesure de géométrie : erreur sur 2 cotes mesurées au mètre. Matériel : le GPU de référence de PNeX.

Comparaisons :

- entraînement : Brush contre gsplat CUDA (référence, hors produit) ;
- alignement : GLOMAP contre SuperPoint + LightGlue (`pnex-stitcher`) avec un ajustement de faisceaux ;
- profondeur 360 : DA360 contre DAP ;
- profondeur estimée comme guide en multi-vues : avec contre sans.

### 7.2 Choix de Shan

- **Alignement** : GLOMAP (C++, BSD-3) en binaire, ou SuperPoint + LightGlue plus un ajustement de faisceaux en Rust. Spirula Studio reste une option tout-en-un, licence à vérifier.
- **Variante orientée surfaces** (2DGS, PGSR) : nécessaire ou non pour le jumeau numérique, selon l'erreur de géométrie du lot 0.
- **Emplacement** : worker du serveur ou worker GPU de la fabric (`agents.md` §3.18, non construite).
- **Échelle et orientation** : métadonnées de la vidéo (GPS, gyroscope), profondeur métrique de DAP, ou cote saisie par l'utilisateur.
- **Vie privée** (tranché le 2026-12-31 par Shan) : PNeX floute visages et plaques avant l'entraînement, par défaut. L'org peut couper le flou.
- **Vidéo mélangée** : autoriser une vidéo avec des photos dans la même reconstruction.

### 7.3 Hors périmètre

- génération de contenu pour les zones cachées (contraire à l'exigence 9) ;
- nettoyage des floaters par un modèle de diffusion vidéo ;
- splat animé (4D) ;
- extraction d'un mesh texturé depuis le splat ;
- diffusion par 3D Tiles d'un grand site.
