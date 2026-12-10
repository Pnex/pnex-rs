# Vidéo vers texte : briques ouvertes et souveraines (2026-12-09)

## Résumé

Shan veut savoir quelles briques ouvertes peuvent remplacer un service fermé de compréhension vidéo. Ce service a deux modèles : un modèle d'embeddings vidéo pour la recherche, et un modèle vidéo vers texte. Cette note fait le point des modèles ouverts au 2026-12-09. Le vidéo vers texte a des candidats sérieux. La recherche vidéo ouverte reste nettement en retard. Aucune licence ci-dessous n'est vérifiée sur le fichier `LICENSE` réel : chaque brique doit l'être avant tout ajout.

## Concepts

- **Embedding vidéo** : vecteur qui représente un passage de vidéo (image, son, texte à l'écran). La recherche compare ce vecteur au vecteur d'une question.
- **Modèle vidéo vers texte** : modèle de langage qui lit une vidéo et écrit un résumé, des chapitres, une réponse ou une sortie structurée.
- **Poids ouverts** : les paramètres du modèle sont publiés. Les données d'entraînement peuvent rester fermées.
- **Modèle tout ouvert** : poids, code et données d'entraînement publiés.

## Service fermé de référence

| Brique | Rôle | État au 2026-12-09 |
|---|---|---|
| Embeddings | Recherche de moments horodatés, avec un score | Version 3.5, dimension configurable |
| Vidéo vers texte | Résumé, chapitres, questions, sortie structurée. Lit le texte à l'écran et les logos | Version 1.6, vidéo à la première personne. Environ 1 $ en entrée et 5 $ en sortie par million de jetons |

Le service vend un déploiement privé ou sur site, mais avec ses modèles fermés. Ce déploiement n'est donc pas souverain.

## Constats

### Vidéo vers texte

| Modèle | Licence annoncée | Constat |
|---|---|---|
| Qwen3-VL (2B à 235B) | Apache-2.0 (fiche du 8B) | Vidéo longue, horodatage en texte, sous-titres denses, localisation dans le temps. Origine chinoise. |
| Molmo 2 (4B, 8B, 7B-O) | Licence des poids non trouvée | Tout est publié. Le 7B-O repose sur Olmo et forme la seule chaîne tout ouverte. |
| InternVideo3-8B | Non confirmée. Les poids dérivés de Qwen peuvent porter la licence `qwen` | Spécialiste vidéo. Annoncé devant Qwen3-VL-8B sur Video-MME et MLVU. Le dépôt officiel est incertain. |
| WeMM-Video | Code Apache-2.0, poids sous une licence séparée | Audio et vidéo dans un seul modèle (2B à 35B-A3B). |

### Parole

- **Voxtral** (Mini 3B, Small 24B, Realtime) : Apache-2.0, origine européenne. L'éditeur annonce un meilleur résultat que Whisper large-v3. Ce chiffre n'est pas vérifié.
- `pnex-asr` sert déjà Whisper et sherpa-onnx (`media.md` §3.6).

### Recherche vidéo

- Un banc publié par un vendeur donne 0,47 de NDCG@10 au meilleur modèle ouvert (X-CLIP), contre 0,75 ou plus pour les API fermées.
- Une recherche ouverte combine donc deux index. Le premier porte des embeddings d'image sur des images clés (SigLIP ou CLIP). Le second porte des embeddings de texte sur la transcription et les descriptions.
- La licence de Jina v5 omni interdit l'usage commercial.

## Forme proposée

```mermaid
---
config:
  layout: elk
---
flowchart LR
  V[Vidéo] --> F[ffmpeg : images et plans]
  V --> A[pnex-asr : transcription]
  F --> M[Modèle vidéo vers texte]
  A --> M
  M --> T[Texte horodaté]
  F --> E[Embeddings d'image]
  T --> R[Recherche par moment]
  E --> R
```

- PneX a déjà l'échantillonnage (D203), la transcription (D164–D167), la description d'image (`vision_caption`, D195) et la fusion (`media_fuse`, D196).
- Le modèle vidéo vers texte peut tourner dans llama.cpp (MIT), qui charge les projecteurs Qwen-VL. Un serveur vLLM reste possible, en déploiement Python séparé et optionnel (D553).
- Le résultat comble l'écart « résumé d'un audio ou d'une vidéo » de `media.md` §7.

## Reste à vérifier

- Lire le fichier `LICENSE` de chaque modèle retenu.
- Mesurer Qwen3-VL-8B contre Molmo 2 7B-O sur des vidéos réelles de l'org de démo.
- Mesurer Voxtral Mini contre Whisper large-v3-turbo sur du français, avec le WER de `media.md` §3.6.
- Mesurer un index d'images clés (SigLIP) avec un index de texte, contre une recherche par texte seule.

## Choix de Shan

- Poids ouverts d'origine chinoise (Qwen3-VL) ou chaîne tout ouverte (Molmo 2 7B-O).
- Usage dans les dossiers d'enquête : reporté.

## Sources

- Service fermé : site, notes de version, annonce de la version 1.6, documentation de l'hébergeur cloud.
- Modèles : fiche Hugging Face de Qwen3-VL-8B, dépôt `qwenlm/qwen3-vl`, blog Ai2 et article arXiv 2601.10611 (Molmo 2), collection `OpenGVLab/internvideo3`, dépôt `Tencent/WeMM-Video`.
- Parole : annonces Voxtral et Voxtral Transcribe 2.
- Recherche : banc des embeddings vidéo 2026 publié par Mixpeek (vendeur).
