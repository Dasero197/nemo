# Nemo — Arrêt sûr et notifications système

Statut :
- **Arrêt sûr : livré** (crate `nemo-shutdown`, voir `docs/developer-guide.md` §9 et
  `docs/cli-reference.md`). Écarts avec la proposition ci-dessous :
  - deux gardes, `protect` (écriture sensible) et `activity` (travail long annulable) ;
  - la confirmation n'est demandée que si une activité ou une protection est en cours ;
  - la réponse est lue sur `/dev/tty`, pour ne pas disputer l'entrée standard à la commande ;
  - `signal-hook` sous Unix (signal exact, donc code de sortie exact) et `ctrlc` sous Windows.
  - Processus externes : `process::isolate` les place dans leur propre groupe de
    processus, et `process::supervise` les compte comme activités et termine leur
    groupe à l'arrêt. Cela couvre Whisper, faster-whisper, FFmpeg, les outils PDF et
    Typst.
  - Activité gracieuse (`graceful_activity`) : une activité arrêtée sans question,
    comme la capture audio, qui se finalise.
  - Couverture : voir la liste « Déjà branchés » du guide développeur §9.
- **Notifications : livré** (crate `nemo-notify`, voir `docs/cli-reference.md`
  § Notifications et `docs/developer-guide.md` §9). Écarts avec la section 2 :
  - pas de dépendance (`notify-rust`, `zbus`) : séquence OSC du terminal d'abord
    (clic → bon onglet), puis commande système (`notify-send`, `osascript`, toast
    PowerShell) ;
  - le retour à la fenêtre au clic n'est garanti que par la voie OSC ; pas
    d'`xdg-activation` ni d'activation X11 ;
  - la fin de commande est notifiée une fois, au niveau de `nemo-cli`, avec le temps
    de travail actif (le temps passé à répondre est retiré) ;
  - pas de type « arrêt en attente » : la question « Quitter Nemo ? » est une
    question en attente (`InputRequired`) avec rappel ;
  - focus reporting seulement pendant les opérations longues (reporters de
    progression et téléchargement de modèle), en pause pendant la lecture touche
    par touche ; non suivi sous Windows (focus inconnu) ;
  - sous tmux ou screen, pas de séquence OSC : notification système ;
  - questions imbriquées ou simultanées (prompt et question de Ctrl+C) : un seul
    rappel par fil et un temps de réponse compté une fois ;
  - réglages : `notifications.enabled`, `events`, `min_task_seconds`,
    `input_wait_seconds`, `when_focus_unknown`, `backend`, `focus_detection`, et
    `NEMO_NO_NOTIFY=1`.

Les deux fonctionnalités respectent la règle d'autonomie des crates. Chacune
est une crate primitive, sans dépendance vers les crates de domaine. Les
modules qui en ont besoin l'appellent ; elle ne connaît pas leur métier.

---

## 1. Arrêt sûr : confirmation de Ctrl-C et opérations sensibles

### Besoin

- Un Ctrl-C dans le terminal ne ferme pas Nemo immédiatement : Nemo demande
  confirmation.
- N'importe quel module peut déclarer qu'une **opération sensible** est en
  cours (écriture atomique d'un manifeste, commit d'un import, migration,
  finalisation d'une réservation de quota…).
- Tant qu'une opération sensible est en cours, toute demande d'arrêt est mise
  en attente jusqu'à sa fin, avec un délai maximal, puis Nemo se ferme
  proprement.
- Une demande d'arrêt peut aussi déclencher l'**annulation coopérative** des
  opérations longues annulables (par exemple `AiCancellation` de nemo-ai). Ces
  opérations s'arrêtent à leur prochaine frontière sûre et restent
  reprenables.

### Proposition : crate primitive `nemo-shutdown`

API envisagée :

```rust
// Déclarer une section critique (RAII) : l'arrêt attend sa fin.
let _guard = nemo_shutdown::sensitive("écriture du manifeste d'import");

// S'abonner à la demande d'arrêt pour annuler proprement un travail long.
let token = nemo_shutdown::cancellation_token();
if token.is_requested() { /* s'arrêter à la prochaine frontière sûre */ }

// Point d'entrée du binaire : installe les gestionnaires une seule fois.
nemo_shutdown::install(ShutdownPolicy {
    confirm_interrupt: true,           // demander confirmation au 1er Ctrl-C
    sensitive_timeout: Duration::from_secs(30),
    force_on_second_interrupt: true,   // 2e Ctrl-C pendant l'attente = forcer
})?;
```

Comportement :

1. **Signaux interceptés :** SIGINT (Ctrl-C), SIGTERM et SIGHUP (fermeture du
   terminal) ; Ctrl-C et Ctrl-Break sous Windows. SIGKILL et une coupure de
   courant ne peuvent pas être interceptés : la reprise après crash de chaque
   domaine (opérations nemo-ai, journal d'import…) reste la garantie de
   dernier recours.
2. **Confirmation :** si stdin est un TTY interactif, demander « Quitter Nemo ?
   (o/N) ». Sans TTY (CI, pipe), ou pour SIGTERM et SIGHUP, il n'y a pas de
   confirmation.
3. **Attente des sections critiques :** afficher ce qui est en cours (libellés
   déclarés), attendre jusqu'à `sensitive_timeout`, puis quitter. Un second
   Ctrl-C force l'arrêt avec un avertissement explicite.
4. **Annulation coopérative :** positionner le jeton d'arrêt. nemo-app le
   relie à `AiCancellation` et aux autres mécanismes d'annulation ; la crate
   ne dépend pas de nemo-ai.
5. **Code de sortie** distinct pour une sortie interrompue (130 pour SIGINT,
   143 pour SIGTERM).

Points d'attention :

- **Prompts de saisie :** si Nemo attend déjà une saisie de l'utilisateur, la
  confirmation doit s'intégrer au même mécanisme d'entrée (dialoguer ou
  équivalent) pour ne pas se disputer stdin.
- **Coût des sections critiques :** elles doivent rester courtes (quelques
  écritures disque). Les opérations longues utilisent le jeton d'annulation,
  pas une section critique.
- **Tests :** garde RAII et compteur, délai d'attente, politique sans TTY,
  double interruption et envoi d'un vrai signal à un processus enfant de test.

### Candidats de dépendances

`signal-hook` (Unix) ou `ctrlc` avec la feature `termination` (multiplateforme).
Le choix est à confirmer avec la politique de licences du dépôt (`cargo deny`).

---

## 2. Notifications système quand le terminal n'a pas le focus

### Besoin

Quand Nemo termine une tâche longue, attend une réponse (prompt) ou échoue,
et que la fenêtre du terminal n'a pas le focus, Nemo envoie une notification
système. Un clic sur la notification ramène à la bonne fenêtre de terminal
pour continuer.

### Proposition : crate primitive `nemo-notify`

```rust
nemo_notify::notify(Notice {
    kind: NoticeKind::InputRequired, // TaskCompleted, TaskFailed, InputRequired
    title: "Nemo attend votre réponse",
    body: "Valider le digest de « Cours 3 » ?",
})?;
```

Comportement :

1. **Détection du focus :** activer le *focus reporting* du terminal
   (`CSI ? 1004 h`). Le terminal envoie alors `CSI I` (focus gagné) et `CSI O`
   (focus perdu), ce qui est pris en charge par la plupart des terminaux
   modernes (GNOME Terminal/VTE, Konsole, kitty, WezTerm, Alacritty,
   foot, Windows Terminal, iTerm2). Si le terminal ne gère pas ce mode,
   l'état est « inconnu » et la politique de configuration décide : toujours
   notifier ou jamais.
2. **Envoi :**
   - Linux : notifications freedesktop par D-Bus ;
   - macOS : centre de notifications ;
   - Windows : toast.

   Il n'y a pas de notification si le focus est confirmé.
3. **Retour à la fenêtre au clic :**
   - Linux Wayland : action « default » de la notification, puis jeton
     `xdg-activation` transmis au terminal quand il le gère ; sinon la
     notification sert seulement de rappel.
   - Linux X11 : activation de la fenêtre du terminal par son identifiant
     (`WINDOWID`, ou recherche par PID parent).
   - macOS et Windows : activation de l'application terminal.

   Le retour au bon onglet dépend du terminal : il est garanti seulement là
   où le terminal expose une API (kitty, WezTerm, tmux). Ailleurs, la fenêtre
   est activée.
4. **Séquence OSC en complément :** certains terminaux affichent eux-mêmes une
   notification cliquable qui ramène au bon onglet (`OSC 9`, `OSC 777` ou
   `OSC 99` pour kitty). C'est préférable quand c'est disponible, car c'est le
   terminal qui gère le focus.
5. **Configuration Nemo :** `notifications.enabled`, les types d'événements à
   notifier, la durée minimale d'une tâche avant de notifier (par exemple
   30 s) et `when_focus_unknown`.
6. **Confidentialité :** le corps de la notification ne contient ni secret ni
   contenu complet de document, seulement des libellés courts.

Points d'intégration :

- nemo-cli émet les notifications pour une opération terminée, une opération
  échouée ou un prompt en attente.
- nemo-shutdown peut notifier une demande d'arrêt mise en attente.

Tests prévus :

- parseur des séquences de focus ;
- politique de décision (focus connu ou inconnu, durée minimale) ;
- sortie dans un backend factice.

L'envoi réel se vérifie manuellement sur chaque plateforme.

### Candidats de dépendances

`notify-rust` (Linux D-Bus, macOS, Windows). Ou `zbus` directement pour gérer
les actions et l'activation sous Linux. À valider avec `cargo deny`.
