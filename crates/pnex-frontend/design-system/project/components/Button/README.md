# Button

Les boutons de `ui.rs` : un seul bouton plein (`BTN_PRIMARY`, encre) par écran.

- `BTN_PRIMARY` / `_SM` : l'action principale. Le libellé dit l'action (« Créer », « Enregistrer »).
- `BTN_SECONDARY` / `_SM` : annuler, exporter.
- `BTN_GHOST` : action discrète dans une ligne, en `color-signal`.
- `BTN_DANGER` : suppression avant confirmation. `BTN_DANGER_SOLID` seulement dans la modale de confirmation.
- Appui : `scale(0.97)` 150 ms. Désactivé : opacité 0,4.
