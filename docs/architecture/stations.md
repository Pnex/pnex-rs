# Postes : une application graphique dans un pod, vue VNC et messageries (D1615–D1629)

| | |
|---|---|
| **Statut** | Proposé le 2026-12-31 (demande de Shan). Le lot ST1 est codé dans `pnex-rust` : routes, relais, chart et vue. L'essai de bout en bout a passé sur dev le 2027-01-01 : écran, clic et frappe. L'image de la variante `firefox` existe dans `Pnex/pnex-images` (`stations/firefox`). Le même jour, Shan a fait les choix D1615, D1618, D1619, D1620, D1624 et D1627 à D1629. Le poste d'essai du cluster de la maison est supprimé. |
| **Repose sur** | `browser-agents.md` (D254, D255, D264, D265), `agents.md` §3.20 (D1097), `mail.md` (D455, D458, D461), `proposals.md` (D1135), `operational-platform.md` (D563), `security.md` §6 |
| **Lots** | ST1–ST4 |

## 1. Résumé

Un poste est un pod qui tourne sans arrêt. Il porte une application sans API et un écran VNC. La personne ouvre le poste dans PNeX et s'en sert comme de son ordinateur. La première variante est `firefox`, avec l'extension PNeX.

La personne lit sa messagerie web dans le poste. L'extension lit les conversations que la personne a cochées. Les messages vont dans l'ontologie. L'IA écrit un brouillon de réponse. La personne envoie elle-même. La première messagerie est WhatsApp Web.

## 2. Concepts

- **Poste** : un pod permanent, une application graphique, un profil, un compte de l'application, un propriétaire.
- **Variante** : l'application que porte le poste, avec son image. La première variante est `firefox`. Une autre application sans API devient une autre variante.
- **Lecteur** : ce qui lit les données d'une variante. Pour `firefox`, c'est l'extension PNeX. Une autre variante a son propre lecteur.
- **Vue** : l'écran du poste, affiché dans PNeX par noVNC.
- **Relais du poste** : petit binaire Rust du pod. Il ouvre une connexion sortante vers PNeX et y transporte le VNC.
- **Conversation autorisée** : conversation que le propriétaire a cochée. L'extension ne lit aucune autre conversation.
- **Trou** : période où des messages ont pu manquer. PNeX l'affiche.

```mermaid
classDiagram
  Poste "1" --> "1" Variante
  Poste "1" --> "1" Propriétaire
  Poste "1" --> "1" Vue
  Poste "1" --> "1" Relais
  Variante "1" --> "1" Lecteur
  Lecteur "1" --> "*" ConversationAutorisée
```

## 3. Fonctionnement

### 3.1 Architecture

```mermaid
---
config:
  layout: elk
---
flowchart LR
  user[Propriétaire] --> ui[PNeX, noVNC]
  ui <--> srv[Serveur PNeX]
  subgraph pod[Pod du poste]
    relay[Relais Rust] --- vnc[Xvfb + x11vnc + openbox]
    vnc --- app[Application de la variante]
    app --- ext[Lecteur : extension PNeX]
    app --- vol[(Profil chiffré)]
  end
  relay -->|WebSocket sortant| srv
  ext -->|lien existant| srv
  app --> wa[WhatsApp Web]
```

- Le pod n'expose aucun port. `x11vnc` écoute sur un socket Unix, que seul le relais du pod atteint.
- Le profil reste sur un volume. La connexion à l'application survit à un redémarrage.
- D1097 passe par CDP, propre au navigateur du serveur. Le poste emploie VNC : VNC montre tout l'écran et ne dépend pas de l'application.

### 3.2 Lire et répondre (variante `firefox`)

```mermaid
sequenceDiagram
  participant P as Propriétaire
  participant F as Firefox du poste
  participant X as Extension
  participant S as PNeX
  P->>F: ouvre une conversation
  X->>X: conversation autorisée ?
  X->>S: messages affichés, puis nouveaux
  S->>S: retire les doublons, relie à la personne
  S->>P: brouillon avec contexte
  P->>F: corrige et envoie
  X->>S: message envoyé
  S->>S: garde le brouillon et le texte final
```

- L'extension lit le texte affiché, par un script de contenu isolé. Elle n'emploie pas `hook.js`.
- L'extension ne clique pas, ne défile pas, n'ouvre pas de conversation et n'envoie rien.
- Un échange traité sur le téléphone entre quand le propriétaire rouvre la conversation dans le poste.
- L'historique ancien entre par le fichier « Exporter la discussion » de WhatsApp (lot ST4).

### 3.3 Image

L'image d'une variante vit dans `Pnex/pnex-images`, dossier `stations/<variante>`. Elle se publie sous le nom `shanisma/pnex-station-<variante>`. La variante `firefox` part de Wolfi, comme les autres images de ce dépôt. Elle porte le Firefox ESR de Mozilla, épinglé par somme de contrôle pour chaque architecture (D1627) :

- `Xvfb` donne l'écran, `openbox` gère les fenêtres, `x11vnc` sert l'écran sur le socket Unix `PNEX_VNC_SOCKET` (`/tmp/vnc.sock` par défaut).
- `policies.json` force l'installation de l'extension depuis `/opt/pnex/extension.xpi`, que le pod monte. Il ouvre une page d'accueil locale avec le logo PNeX, et un nouvel onglet vide, sans tuile sponsorisée.
- Le fond d'écran porte le logo PNeX (`feh`).
- Le script de démarrage écrit `user.js` dans le profil à chaque lancement. Ce fichier admet l'extension non signée.
- Quand Firefox s'arrête, le conteneur s'arrête, et le pod le redémarre avec le même profil.
- `/usr/share/licenses/pnex-station/NOTICE` donne la licence et la source de chaque programme tiers (D1628).

L'essai du 2026-12-31 sur le cluster de la maison a montré ceci :

- Sous les limites d'un pod PNeX (sans root, racine en lecture seule, aucune capacité), Firefox tourne avec son propre bac à sable. Le socket VNC répond `RFB 003.008`.
- L'extension non signée s'installe et reste active. Firefox lit `xpinstall.signatures.required` dans `user.js` seulement, pas dans `defaults/pref`.
- La politique réseau laisse passer `web.whatsapp.com` en 443. Elle refuse le port 80, les réseaux privés, l'API du cluster et `169.254.169.254`.
- Firefox refuse un profil écrit par une version plus récente. Un profil de Firefox 162 a bloqué ESR 153.

**Attention :** ne mettez jamais un Firefox plus ancien sur un profil. Sinon, le profil ne s'ouvre plus, et le poste reste vide.

## 4. Exigences

**Poste**

1. Un poste doit porter un seul compte et un seul propriétaire.
2. Le pod doit tourner sans root et sans jeton de compte de service. En production, il doit tourner sous une `RuntimeClass` durcie (Kata ou gVisor).
3. La politique réseau doit refuser toute entrée. Elle doit admettre en sortie le DNS, PNeX et l'internet public en 443. Elle doit refuser les réseaux privés et `169.254.169.254`.
4. Le volume du profil doit être chiffré, et exclu des sauvegardes partagées.
5. L'image doit être épinglée par digest, et reconstruite à chaque version de sécurité de l'application. Une nouvelle image ne doit jamais porter une version de l'application plus ancienne que celle du profil.
6. Après un redémarrage du pod, le compte doit rester connecté.

**Vue**

7. Seul le propriétaire doit pouvoir ouvrir la vue. Un admin peut arrêter ou supprimer le poste, jamais voir l'écran.
8. PNeX ne doit garder ni touche, ni image, ni presse-papiers. Le journal note le début et la fin de la vue.
9. Aucun modèle ne doit recevoir l'écran du poste.

**Messages**

10. L'extension doit lire seulement les conversations autorisées. La liste est vide au départ.
11. Un message relu ne doit pas créer de doublon.
12. PNeX doit afficher un trou quand la continuité n'est pas prouvée.
13. PNeX ne doit jamais fusionner deux personnes sur un nom seul. Il propose, le propriétaire valide.
14. Les messages doivent être `personal`, avec une durée de conservation et l'effacement par personne (modèle D461).

**Brouillon**

15. Le contexte doit venir seulement des échanges du propriétaire avec cette personne.
16. Le texte reçu est une donnée non fiable (D458). Le modèle qui rédige ne doit avoir aucun outil ni secret.
17. PNeX doit garder le brouillon et le texte envoyé, sans écraser l'un par l'autre (D1135).

**Marche continue**

18. Le poste doit tourner en permanence, vue ouverte ou fermée.
19. PNeX doit prévenir le propriétaire si le poste s'arrête, si le lecteur se tait ou si l'application demande une nouvelle connexion.
20. Quand la vue se ferme, aucun message reçu ensuite ne doit passer en « lu ».
21. Une mise à jour ou une fuite de mémoire doit se régler par un redémarrage du pod, sans nouvelle connexion.

**Attention :** employez d'abord un numéro secondaire (D265). WhatsApp limite les outils tiers. Ce poste réduit le risque de perdre le compte. Il ne l'annule pas.

## 5. Décisions

### D1615 — Un poste porte une application graphique, le navigateur est une variante
Choix de Shan du 2026-12-31. Le poste est générique : pod, vue, relais, volume, propriétaire et alertes servent toute application sans API. Le lecteur des données reste propre à chaque variante. `firefox` est la première.

### D1616 — La vue passe par un relais sortant, en VNC
Proposé. Le pod n'a aucun port ouvert. Le relais Rust ouvre un WebSocket vers PNeX et transporte le VNC du socket Unix. PNeX affiche la vue par noVNC.

### D1617 — La vue est réservée au propriétaire
Codé. Un membre crée son propre poste et en devient le propriétaire. Un admin supprime un poste, il ne voit jamais l'écran. PNeX ne garde rien de la vue, sauf son début et sa fin au journal. Aucun modèle ne reçoit l'écran.

### D1618 — Pod durci en production, pod ordinaire pour les essais
Choix de Shan du 2026-12-31. Les essais du lot ST1 tournent sur un pod ordinaire du cluster de dev, sans root, sans jeton et sous la politique réseau. Kata ou gVisor est obligatoire avant tout usage réel.

### D1619 — Exception bornée à D265 pour le poste
Choix de Shan du 2026-12-31. Le propriétaire se connecte lui-même dans son poste. La session reste dans le volume chiffré de son poste. PNeX ne lit jamais ces cookies et ne remplit aucun formulaire de connexion. Hors du poste, D265 et les choix du 2026-12-31 sur `agents.md` §3.20 restent vrais.

### D1620 — Levée bornée de D254 pour les conversations autorisées
Choix de Shan du 2026-12-31. L'extension d'un poste lit des conversations privées : seulement celles du propriétaire, qu'il a cochées, et seulement ce qu'il affiche. Elle rejoint les cas bornés D333, D779, D784 et D976.

### D1621 — La mission `watch_chat` lit sans agir
Proposé. Une cible par conversation, déclarée une par une (D254). L'extension lit le texte affiché et ne fait aucun geste.

### D1622 — Les messages vont dans `chat_messages`
Proposé. Le type système `chat_message` vaut pour toute messagerie, sur la forme de D455. Une clé de doublon empêche une seconde copie. Un trou s'affiche quand la continuité n'est pas prouvée.

### D1623 — Le brouillon reste une proposition, la personne envoie
Proposé. Le contexte vient seulement des échanges du propriétaire avec la personne. Le modèle n'a aucun outil ni secret. PNeX garde la paire brouillon et texte envoyé (D1135). Un envoi automatique passerait par la Cloud API, dans un connecteur.

### D1624 — Une release Helm par poste, posée par un admin
Choix de Shan du 2026-12-31. Un `StatefulSet` à 1 réplique. PNeX crée le poste et donne un jeton de liaison. Un admin installe le chart avec ce jeton, par ArgoCD ou Helm. Le serveur PNeX n'a aucun droit Kubernetes. Un runner détruit son pod à la fin du job : il ne convient pas.

### D1625 — L'image d'une variante vit dans `pnex-images`
Choix de Shan du 2026-12-31. Dossier `stations/<variante>`, nom publié `shanisma/pnex-station-<variante>`, base Wolfi (§3.3).

### D1627 — La variante `firefox` porte le Firefox ESR de Mozilla
Choix de Shan du 2026-12-31. Le Firefox de Wolfi exige une extension signée. ESR admet l'extension non signée. L'archive vient de `archive.mozilla.org`, avec sa somme de contrôle épinglée.

### D1628 — Programmes tiers sous GPL ou MPL dans l'image du poste
Choix de Shan du 2026-12-31. `x11vnc` et `openbox` (GPL-2.0) et Firefox ESR (MPL-2.0) sont des programmes séparés, non modifiés. Aucun code PNeX ne s'y lie. L'image porte leur notice et le lien vers leurs sources, comme ffmpeg.

### D1629 — La vue utilise noVNC, non modifié
Choix de Shan du 2026-12-31. noVNC (MPL-2.0) reste dans ses propres fichiers, intacts, servis à part du code PNeX, avec sa notice.

### D1626 — Marche continue
Proposé. Le poste tourne vue fermée. À la fermeture de la vue, le relais retire le focus de l'application, si l'essai du §7 montre que c'est nécessaire.

Décisions liées : D563 (deux lignes au tableau d'état, `operational-platform.md` §6), D1097 (vue en direct d'un passage, `agents.md`).

## 6. Interfaces

| Élément | Valeur |
|---|---|
| Routes | `GET/POST /api/v1/stations`, `GET/DELETE /api/v1/stations/{id}`. La vue prend le ticket commun de `POST /api/v1/ws-ticket` |
| WebSocket | `/ws/stations/{id}/view?ticket=` (propriétaire, octets VNC), `/ws/stations/link` (relais, `Authorization: Bearer`, trames `Envelope` de `pnex_core::stations`) |
| Bus | `pnex:station:<id>:up` vers le relais, `pnex:station:<id>:down` depuis le relais. La vue et le relais peuvent être sur deux pods du serveur. Un trou du bus ferme la vue |
| IAM | `stations:read` (lecteur), `stations:manage` (membre : crée son poste), `stations:delete` (admin). La vue est réservée au propriétaire |
| MCP | `stations_list` et `stations_get` exposées. `stations_create` exclue (secret), `stations_delete` exclue (suppression) |
| Relais | crate `pnex-station-relay`, image `shanisma/pnex-station-relay-rs`. Variables `PNEX_STATION_URL`, `PNEX_STATION_TOKEN`, `PNEX_VNC_SOCKET`, `PNEX_STATION_CA_FILE` |
| Chart | `deploy/station/chart` : `StatefulSet` à 2 conteneurs (variante et relais), `/tmp` partagé pour le socket, politique réseau, volume du profil |
| `chat_message` | plateforme, conversation, auteur, sens, heure, texte, type de média, clé de doublon |
| Image | `shanisma/pnex-station-firefox`, socket `PNEX_VNC_SOCKET`, écran `PNEX_SCREEN` (`1280x800x24`), profil `/profile`, extension `/opt/pnex/extension.xpi` |
| Ressources | 1 Gio demandé, 2 Gio au plus, `/dev/shm` de 512 Mio. À mesurer |

## 7. Reste à faire

| Lot | Contenu | Fini quand |
|---|---|---|
| **ST1. Poste** | Chart, jeton de liaison, relais, vue noVNC. L'image `firefox` existe et tourne sur le cluster de la maison | Le compte reste connecté après 7 jours et 3 redémarrages. Un autre membre reçoit un refus |
| **ST2. Lecture** | `watch_chat`, conversations autorisées, ontologie | 200 messages réels : aucun doublon, aucun message hors liste, chaque trou affiché |
| **ST3. Brouillon** | Contexte par personne, paire brouillon et texte final | Sur 30 réponses, le propriétaire garde plus de la moitié des brouillons avec peu de retouches |
| **ST4. Suite** | Import de l'export WhatsApp, puis TikTok, Facebook, Instagram | Un lecteur par plateforme, sans changer le poste |

À vérifier en premier :

- Firefox garde-t-il son propre bac à sable sous la `RuntimeClass` choisie ? Sur un pod ordinaire, oui (essai du 2026-12-31). S'il faut le couper sous Kata ou gVisor, changer de `RuntimeClass`.
- WhatsApp Web donne-t-il un identifiant stable par message dans la page ? Sinon, la clé de doublon combine auteur, heure, texte et rang.
- Une conversation laissée ouverte envoie-t-elle les coches bleues quand la vue est fermée ? Si oui, le relais retire le focus de Firefox à la fermeture (D1626).
- Le mot « Poste » / « Station » va au lexique (`design-system.md` §7) et à sa garde, avec le premier écran.

Choix de Shan :

1. Correctif de SEC-165 : le bus garde l'écran et les touches sur le disque d'Iggy. Option A : `pnex-bus` chiffre chaque message avec une clé du serveur, pour tous les sujets (ferme aussi SEC-162). Option B : la vue passe hors du bus, d'un pod serveur à l'autre.
2. Où tourne le premier poste : serveur à la maison ou cluster cloud ?
3. Kata ou gVisor ? Kata demande la virtualisation sur le nœud.
4. Durée de conservation : 90 jours par défaut, comme les mails ?
5. Usage privé ou professionnel ? Un usage professionnel demande une base légale et l'information des personnes.
