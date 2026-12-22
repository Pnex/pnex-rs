# vendor/ — dépendances vendored

## pnex-flow

- **Source** : notre moteur de flow compatible Node-RED en Rust, <https://github.com/Pnex/pnex-flow>.
  C'est un hard fork d'EdgeLinkd (<https://github.com/oldrev/edgelinkd>) : il suit les versions de
  Node-RED, sans synchronisation ni PR avec EdgeLinkd.
- **Version épinglée** : le commit `1af107e` de `main` (version `5.0.12-beta.1`, sans tag), compatible
  avec Node-RED 5.0.12. Il porte `rquickjs` 0.15 (RUSTSEC-2026-0709). Le numéro de version est celui de
  Node-RED. On épingle un tag de release : le tag de cette version reste à poser.
- **Licence** : Apache-2.0 (`vendor/pnex-flow/LICENSE` et `NOTICE`), Copyright Li Wei and other
  contributors, et PNeX contributors. Le code garde sa licence (workspace : MIT).
- **Comportements dont la plateforme dépend** (à garder à chaque mise à jour) :
  - SEC-3 : l'environnement du processus n'est pas copié dans le magasin d'env du moteur ;
  - SEC-67 : budget du nœud `function` (128 Mio de mémoire, 1 Mio de pile, 10 s par appel) ;
  - SEC-103 : chaque nœud `function` tourne sur son propre thread système, pour qu'une
    boucle sans fin ne bloque pas les threads de tokio partagés ;
  - SEC-104 : chaque store de contexte garde au plus 16 Mio et refuse l'écriture au-delà ;
  - D1100 : `runtime::usage` compte le temps CPU de chaque flow et le tas du nœud `function` ;
    le runtime le vide toutes les 60 s (`flow-engine.md` §3.9).

  On étend toujours d'abord par nœuds custom (`crates/pnex-node-*`) et par notre binaire
  (`crates/pnex-flow-runtime`). Un changement du moteur se fait dans le dépôt pnex-flow, jamais ici.
- **Mise à jour** : `git -C vendor/pnex-flow fetch --tags`, puis `git -C vendor/pnex-flow checkout <tag>`.
  Ré-épingler le tag et le SHA ici, mettre à jour `Cargo.lock`, puis faire passer les tests de
  `pnex-flow-runtime` et des `pnex-node-*`. Le nœud debug sort du JSON compact (`"k":v`) : un test
  ne doit jamais chercher `"k": v` avec une espace.
- **Sous-module `3rd-party/node-red` volontairement NON initialisé** (clone Node-RED complet,
  ~100 Mo, inutile à la compilation de `pnex-flow-core`). Ne jamais faire
  `git submodule update --recursive` ici.
- **Intégration** : `pnex-flow-core` est consommé en path-dependency
  (`default-features = false, features = ["core", "js"]`) depuis les `crates/pnex-node-*` et
  `crates/pnex-flow-runtime`. Le backend Loco **ne lie jamais** ces crates (isolation
  process, mode B).

## CoolProp

- **Amont** : <https://github.com/CoolProp/CoolProp> — bibliothèque C++ de propriétés
  thermophysiques (fluides purs, mélanges, air humide). Épinglé au **tag `v8.0.0`**
  (SHA `ae81610e7d23efc57f9d051c8e70a4d66e87537f`)  : on épingle le
  tag de release (le SHA est juste documenté).
- **Licence** : MIT (`vendor/CoolProp/LICENSE`), compatible avec la licence MIT du
  workspace.
- **Patch autorisé ici** (contrairement à pnex-flow) :
  `vendor/patches/coolprop/exception-guards.patch` — les wrappers KSI dépréciés d'amont
  (`Props1`, `PropsS`, `cair_sat`) ne rattrapent pas leurs exceptions C++ ; une exception
  qui traverse la frontière `extern "C"` est UB (abort) pour l'appelant FFI. Le patch
  ajoute les mêmes try/catch que les autres exports. **Appliqué par le `build.rs` de
  `crates/pnex-coolprop-sys`** (idempotent : `git apply --check`), jamais commité dans
  le submodule. Retour amont possible via PR CoolProp. Effet de bord assumé : après un
  build, `git status` affiche `modified: vendor/CoolProp` — cosmétique et auto-réparant
  (`git -C vendor/CoolProp checkout -- src/CoolPropLib.cpp` ou laisser le `build.rs`
  re-appliquer au build suivant). Pour taire le bruit localement :
  `git config submodule."vendor/CoolProp".ignore dirty` (config locale, à refaire après
  un clone frais).
- **Intégration** : compilée en bibliothèque **statique** par CMake au build du crate
  `crates/pnex-coolprop-sys` (FFI brut, 71 exports de `CoolPropLib.h`), consommée par le
  wrapper safe `crates/pnex-coolprop` (appel **in-process** — remplace le plan initial
  d'un service HTTP séparé, cf. coolprop-rs). Le backend Loco peut lier `pnex-coolprop`
  directement ; l'état CoolProp (config, errstring, handles AbstractState) est
  process-global et sérialisé par le wrapper.
- **Si le submodule n'est pas initialisé** (checkout frais), le `build.rs` clone
  automatiquement le tag épinglé en repli (`git submodule update --init vendor/CoolProp`
  reste la voie propre).
