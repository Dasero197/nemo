# Changelog

## [0.6.0] — 2026-12-25

### Ajouté

- Les tentatives de traitement conservent dans la base les empreintes SHA-256 et tailles des
  manifestes d'entrée et des sorties; `nemo jobs show` expose l'empreinte de sortie après
  suppression des dossiers temporaires. `nemo clean` prévisualise les restes sûrs (L0/L1),
  reproduit les WAV éligibles au niveau L2 avant quarantaine/restauration, et peut mettre en
  quarantaine un ancien résultat IA payé au niveau L3, après affichage du coût,
  `--include-paid`, `--yes` et confirmation de l'identifiant; résultat et checkpoints se
  restaurent ensemble avec `--restore-operation`. L1 couvre les WAV normalisés après réussite et
  validation de toutes les transcriptions associées,
  `nemo deps prune` liste les versions gérées périmées, et `nemo backup prune --keep N` garde
  les sauvegardes vérifiées choisies ainsi que la dernière vérifiée. `nemo backup remove REF`
  protège également cette dernière copie.

- `nemo storage` (options `--root`, `--refresh`, `--redact-paths`) dresse un
  rapport local versionné des tailles apparentes et allouées, des espaces libres,
  des caches connus et des vaults découverts. Il classe les fichiers de chaque
  vault, indique pourquoi Nemo les conserve, garde les mesures dix minutes et
  permet de masquer les chemins. Il ne suit pas les liens symboliques; le comptage
  des liens durs est exact quand la plateforme expose une identité stable, et
  `allocated_bytes` reste indisponible sous Windows.
- `nemo ingest add --sensitive`, `nemo doc mark <ref> --sensitive`, `nemo doc unmark <ref>`
  et `nemo doc withhold <ref>` gèrent l'état confidentiel et le retrait des originaux.
  `nemo export` omet les originaux
  confidentiels par défaut (`--include-sensitive` les inclut explicitement), marque
  les retraits dans les packages 1.1 et les signale dans les exports dossier/ZIP.
  `nemo transcribe --allow-sensitive-remote` autorise au cas par cas l'ASR distant
  d'un audio confidentiel ; `nemo backup --exclude-sensitive` exclut les originaux
  sensibles et leurs dérivations audio en inscrivant le retrait dans la copie SQLite.
- Accueil des nouveaux utilisateurs (`nemo onboarding`) : un guide court, la
  configuration pas à pas de chaque fonction, puis une seule commande à copier
  pour tous les téléchargements, terminée par `nemo doctor` (variantes bash/zsh/fish,
  PowerShell et cmd), que Nemo peut aussi lancer. Proposé à la première commande
  lancée dans un terminal (Oui, Plus tard, Ne plus demander ; « Plus tard » repousse de
  24 h, réglable par `onboarding.postpone_hours`), jamais avec `--json`,
  `--no-interactive`, `--yes`, `CI` ou `NEMO_NO_ONBOARDING=1` (les désinstalleurs
  lancent le binaire avec cette variable). Une installation configurée
  avant cette version le voit aussi, une fois, comme une nouvelle : seul compte
  le fait que l'accueil ait déjà été lancé, et chaque étape propose de garder les
  réglages existants. Interrompu, remis à plus tard ou refusé par « Ne plus
  demander », il reprend à l'étape quittée quand tu lances `nemo onboarding` ;
  `--restart` le recommence. Échap à la proposition lance la commande demandée
  sans rien retenir ; Échap dans le guide ou dans une étape met l'accueil en pause
  (`nemo onboarding` le reprend là, code de sortie 0 avec `nemo onboarding` seul)
  et « Quitter le guide » passe à l'étape suivante. L'état est gardé dans `onboarding.toml`, dans la configuration
  utilisateur ; un fichier illisible est mis de côté (`onboarding.toml.illisible-<date>`)
  avec un avertissement d'une ligne et l'accueil repart de zéro, un fichier venu
  d'une version plus récente de Nemo n'est jamais modifié, et `--restart` ne
  remplace qu'un état valide. Tant qu'un accueil tourne (verrou `onboarding.lock`, libéré
  par le système même si Nemo est tué), les autres terminaux et les commandes qu'il
  enchaîne ne le reproposent pas, et `nemo onboarding` y dit qu'il est déjà en cours.
  La proposition ne peut jamais faire échouer ta commande : si ton choix ne peut
  pas être enregistré ou si l'écran ne s'affiche pas, Nemo l'indique en une ligne
  et lance la commande ; Ctrl+C la quitte avec le code 130. Si tu suis l'accueil,
  Nemo te propose ensuite de lancer la commande que tu avais tapée (« Ta commande ») :
  elle est relancée telle quelle, avec les mêmes arguments, et son code de sortie est
  rendu ; « Pas maintenant » ou Échap quitte avec le code 75 pour qu'une chaîne
  de commandes avec `&&` s'arrête. Une étape en échec est signalée en une ligne, puis la question
  « Ta commande » est posée.
  Ctrl+C pendant les téléchargements lancés par l'accueil ou par `nemo setup`
  (« Lancer maintenant ») appartient à la commande lancée : la chaîne s'arrête sans
  diagnostic, « Téléchargements interrompus » s'affiche, le code de sortie vaut 130
  et l'accueil reprend à cette étape.
  La référence CLI liste désormais les codes de sortie.
- `nemo guide [page]` : ce qu'est un vault, comment Nemo range les cours, ce que
  fait chaque fonction, ce qui quitte l'ordinateur (texte pour l'IA, audio pour la
  transcription à distance, fichier par Cloudflare pour la réception depuis un autre appareil (`--upload-tunnel`),
  vérification de version), les commandes du quotidien et quoi taper dans le doute ;
  page par page dans un terminal (Échap ou « Quitter le guide » ferme la lecture
  sans erreur), en entier sinon, ou en JSON.
- `nemo setup` configure, dans un terminal, chaque fonction l'une après l'autre :
  vault, fournisseur IA (clé d'API, modèle local ou création d'une clé Gemini
  gratuite ; modèles listés, test au coût annoncé (un serveur local prévient qu'il charge le
  modèle en mémoire), profil complété par ce que le
  fournisseur publie ; pour Ollama, une fenêtre de contexte choisie selon la
  mémoire de la machine, jusqu'au maximum du modèle, une ligne vide ramenant au
  choix ; pour un serveur local, une sortie maximale égale à sa fenêtre, qui peut
  rester inconnue si le serveur ne la publie pas), transcription, débruiteur, OCR et supports PDF, puis une
  première année et un premier cours. `--section` limite le parcours à une partie ;
  Échap arrête le parcours en nommant la section à reprendre, sans erreur (Ctrl+C
  et Ctrl+D disent aussi comment reprendre), et
  les sections déjà réglées restent enregistrées ; les téléchargements déjà
  choisis restent à lancer : leur commande est affichée, et Échap à la dernière
  question termine sans erreur. Hors terminal, `--section vault`
  ne touche pas aux fournisseurs et `--section ai --provider …` ne crée pas de
  vault.
  Chaque partie affiche les commandes publiques équivalentes, dans l'ordre où les
  rejouer (celles de l'IA refont la même configuration depuis zéro ; `models`,
  qui ne change rien, vient en dernier) ; rien n'est
  téléchargé avant la fin ; la section IA n'écrit connexion, profil et défaut
  qu'à la fin, en une fois, sur le registre relu, et n'écrit rien si la connexion
  ou le profil ont changé entre-temps. Une nouvelle adresse qui emmène des
  profils est confirmée d'abord, et la saisie de la clé n'est plus proposée
  quand le trousseau est hors d'atteinte. Une saisie refusée (chemin du vault, adresse du
  serveur IA, clé, nom du modèle, année, cours) est expliquée puis redemandée, sans rien
  enregistrer d'invalide. Les questions d'emplacement développent `~` et
  refusent `~nom` et les variables (`$VAR`, `%VAR%`) plutôt que de créer un
  dossier nommé `~` (un tel dossier se tape `./~`). Un serveur du réseau local en HTTP se confirme ; un
  serveur public en HTTP est refusé, avec la commande
  `providers connections add --allow-insecure-http` pour le forcer. Deux saisies
  de la clé qui diffèrent, une saisie vide, ou un trousseau qui la refuse,
  proposent de la lire dans une variable d'environnement (un trousseau hors
  d'atteinte la demande toujours, même quand aucune variable n'est définie) ;
  un service qui demande une clé n'est ni interrogé ni testé sans elle, et la
  section finit en avertissement tant que la clé manque. Une clé refusée par le
  service se ressaisit au lieu de réessayer à l'identique. Hors terminal ou
  avec `--provider`, le parcours historique est inchangé.
- `nemo deps tools install <outil>…` installe les outils nommés (par exemple
  `tesseract typst`), à côté de `--needed` et `--all`.
- `nemo doctor` diagnostique les fournisseurs IA sans rien leur envoyer : profil
  retenu pour chaque capacité, clé lisible pour chaque connexion et chaque profil
  (trousseau ou variable, jamais affichée), fenêtre de contexte et sortie maximale
  connues, quotas renseignés ou page du fournisseur où les lire. Une variable de
  clé déclarée mais vide est signalée même quand le service n'exige pas de clé.
  Chaque avertissement donne la commande qui le corrige, adaptée à ce que publie
  le fournisseur.
- Documentation : [Fournisseurs IA, un par un](docs/ai-provider-guides.md), le mode
  d'emploi de chaque type (accès, ce que Nemo découvre seul, ce qu'il reste à
  renseigner, coût d'un test).
- `nemo config providers refresh` fait le point sur les profils, à la demande :
  relit la liste des modèles de chaque compte, teste les modèles configurés (coût
  annoncé et confirmé ; `--no-probe` pour s'en passer), puis propose de compléter
  fenêtre, sortie maximale et quotas observés. Une valeur choisie à la main n'est
  jamais remplacée : le profil note les valeurs écrites par un rafraîchissement
  (`discovered`, registre v5). Une fenêtre maximale (celle d'un modèle Ollama)
  n'est jamais écrite. Les modèles meilleurs sur un critère publié sont
  suggérés, jamais ajoutés ; un profil dont le modèle a disparu n'est retiré
  qu'après confirmation ou avec `--remove-missing`, et la question distingue un
  modèle introuvable au test d'un modèle seulement absent de la liste. Une liste
  incomplète ou vide ne déclare aucun modèle disparu ; `--remove-missing` ne
  retire sans question que les disparitions confirmées, par la liste ou par le
  test d'une capacité que le profil déclare. Chaque profil au modèle disparu a sa
  question, qui dit ce qui confirme la disparition. Un profil changé ou retiré
  pendant les tests ou les questions est laissé tel quel et signalé (`skipped`
  en JSON), et les changements s'écrivent sur le registre relu. Quand aucun
  profil n'a pu être interrogé (serveur injoignable, clé absente, trousseau
  inaccessible), le bilan n'affiche pas « à jour » : le statut JSON est
  `incomplete` et la commande échoue (code 2).
- `nemo config providers models` liste les modèles visibles avec une clé et ce
  que le fournisseur en publie : fenêtre, sortie maximale, capacités (oui, non,
  ou ? quand il ne dit rien), gratuité, arrêt annoncé ; une fenêtre maximale est
  affichée `≤ N`. Une stratégie par type de
  fournisseur (Gemini, Anthropic, OpenAI, compatibles OpenAI, Ollama, llama.cpp),
  sans catalogue de modèles dans Nemo. `nemo config providers test` vérifie un
  modèle par une requête minimale (génération JSON, embeddings, transcription),
  annonce son coût avant tout envoi et affiche les quotas que le fournisseur
  publie. Les deux commandes visent une connexion, un profil ou un type, et
  n'enregistrent rien. Une liste de modèles qui n'est peut-être pas complète
  (cycle de pages, suite annoncée sans curseur, `has_more`) est marquée
  incomplète avec sa raison (`truncation` en JSON) et une réponse mal formée est
  une erreur. Les identifiants reçus sont validés comme ceux d'un profil (les
  autres sont écartés et comptés : `ignored`), les noms nettoyés et coupés à 128
  caractères, une liste limitée à 10 000 modèles. Pour Ollama, tous les noms de
  `/api/tags` sont gardés ; seuls les détails sont lus dans un délai total
  (`ai.discovery.local_details_budget_seconds`, 60 s), et les modèles sans
  détails restent listés et comptés (`details_skipped`). Un 404 ne vise le
  modèle que si rien d'autre ne peut manquer (modèle dans l'adresse, route
  toujours présente, refus qui le nomme) ; sinon il est rapporté comme route ou
  modèle introuvable. Un 429 sur la liste reprend le délai conseillé
  (`Retry-After`, `retryDelay` de Gemini) et, pour un service distant, la page où
  lire le quota ; un corps de réponse qui s'arrête au-delà du délai est un délai
  dépassé, pas un serveur injoignable. Une redirection refusée cite la cible sans
  requête ni identifiants. `--api-key-env` est vérifié comme pour un profil
  (128 caractères au plus) et une valeur invalide n'est jamais recopiée dans
  l'erreur.
- Connexions fournisseurs partagées (`nemo config providers connections`) : une
  connexion porte le type, l'adresse et la clé d'un compte ; les profils qui s'y
  rattachent (`providers add --connection`, `connections attach`) lisent sa clé,
  enregistrée une seule fois dans le trousseau. Changer l'adresse d'une connexion
  met à jour tous ses profils ; changer son type ou son adresse retire sa clé du
  trousseau, qui appartenait à l'ancien service. `connections set-credential
  --from-profile` reprend sans la ressaisir la clé qu'envoie vraiment un profil
  (celle de sa connexion s'il y est rattaché), seulement depuis un profil qui
  vise la même adresse. Les profils sans connexion ne
  changent pas. `connections add` sur une connexion existante garde toute
  option omise (adresse, variable de clé, autorisation HTTP ; `--no-api-key-env`
  et `--https-only` les retirent) ; quand l'adresse change et que des profils la
  suivent, Nemo les nomme et demande confirmation (`--yes` hors terminal). Un
  changement de type, d'adresse ou de modèle d'un profil, par `providers add`,
  `nemo setup --provider`, une connexion ou `connections attach`, remet à zéro
  les seules valeurs de l'ancienne cible et les nomme ; une limite ou un quota
  saisi à la main n'est jamais remplacé. Rattacher un profil à une connexion
  annonce aussi ce qu'il perd : sa variable de clé (`--api-key-env`) n'est plus
  lue si la connexion ne la nomme pas, et son autorisation HTTP non chiffré ne
  le suit pas (`dropped_transport` en JSON), avec la commande `connections add`
  qui les redonne à la connexion. `connections detach` prépare la clé
  avant de détacher : une clé propre ne reste que si elle a été saisie pour
  l'adresse gardée, sinon celle de la connexion la remplace ; deux clés valables
  et différentes se départagent par une question, ou `--key own|connection`
  hors terminal. Une clé n'est jamais lue
  pour une autre adresse que celle de sa saisie : `rebind-credential` la garde
  pour la nouvelle adresse, après confirmation, quand elle y vaut aussi.
  Retirer une connexion signale la clé restée dans le trousseau (avertissement
  et `next_step` en JSON) et la commande qui la retire ;
  `connections remove-credential` accepte une connexion déjà supprimée. Nemo
  note l'adresse de chaque clé (`ai/credential-bindings.toml`, privé) et ne lit
  jamais une clé saisie pour une autre : toute modification des fournisseurs
  retire les clés devenues sans objet et l'annonce, ou signale celles que le
  trousseau garde. `providers remove --with-credential` retire
  d'emblée la clé du profil ; `nemo doctor` liste, sans ouvrir le trousseau, les
  clés restées sans propriétaire et celles qui attendent d'être retirées.
  Toute modification qui retire un profil ou une connexion copie d'abord
  `ai/providers.toml` dans `ai/backups/` (0600) et donne le chemin de la copie ;
  sans copie, rien n'est retiré. `ai.registry.backups_kept` (5 par défaut) fixe
  le nombre de copies gardées.
- Désinstallation : `--keep-credentials` (`-KeepCredentials` sous Windows) laisse
  les clés dans le trousseau et le dit à la fin. Les clés à retirer sont listées
  avant de continuer, aussi en `--dry-run`, sans renvoyer vers une commande Nemo
  qui n'existera plus une fois Nemo désinstallé. Les désinstalleurs retirent
  aussi l'état de l'accueil (`onboarding.toml`, son verrou, ses copies
  `onboarding.toml.illisible-*`).
- Transcribe Sets : options facultatives `best_of`, `vad_parameters` (seuil,
  durées minimales de parole et de silence, marge, durée maximale),
  `repetition_penalty`, `no_repeat_ngram_size` et
  `hallucination_silence_threshold` pour faster-whisper ; `vad_filter`,
  `vad_parameters`, `best_of`, `entropy_threshold`, `log_prob_threshold` et
  `suppress_non_speech_tokens` pour whisper.cpp. Absentes, le moteur garde sa
  valeur par défaut : un set existant transmet les mêmes options qu'avant.
- Prompt du cours : avec whisper.cpp et un set sans contexte textuel (dont
  `standard`), `whisper-cli` 1.9.6 l'ignore (`--max-context 0`) ; Nemo ne le
  passe pas et le dit. Chaque run consigne `prompt_delivery`,
  `submitted_prompt` et, pour whisper.cpp, `engine_arguments` ; la récupération
  et la détection des échos lisent ces valeurs au lieu de les redéduire. Le
  résultat d'une transcription affiche « Prompt du cours ». Avec faster-whisper,
  le prompt ne sert qu'aux 30 premières secondes : le lancement de la
  transcription et `nemo config asr course-profile set` le disent, et l'aide de
  `--prompt` le précise.
- Modèle Silero VAD de whisper.cpp (`ggml-org/whisper-vad`,
  `ggml-silero-v6.2.0.bin`, révision et SHA-256 épinglés) : installé par
  `nemo deps asr-models download <modèle> --engine whisper.cpp`, vérifié
  au préflight et par `nemo doctor` quand le set active le VAD. Il se gère
  aussi seul sous le nom `silero-vad` (`nemo deps asr-models
  list|show|download|verify|remove`), apparaît dans `nemo deps list`, et part
  avec le dernier modèle whisper.cpp retiré. Altéré, il est réparé par
  `nemo deps asr-models download silero-vad`, que donnent ses messages
  d'erreur et `nemo deps verify`. Si le VAD échoue alors que le modèle est
  installé, la commande sort en erreur et, avec `--json`, imprime d'abord le
  modèle vérifié (`status` `installed_companion_failed`, `vad_model.status`
  `failed`). `nemo doctor` contrôle le Transcribe Set par
  défaut (`asr_transcribe_set`) et ce qu'il exige (`asr_auxiliary_silero_vad`) :
  un set illisible, ou un VAD altéré ou absent alors que le modèle est installé,
  est une erreur. `engine set`, `transcribe-set set-default` et
  `transcribe-set validate` préviennent par un `warning` quand le VAD exigé
  manque. Un run verrouille le VAD jusqu'à la fin, revérifie son empreinte
  après la transcription et note sa révision, son SHA-256 et sa taille sous
  `auxiliary_artifacts` ; un VAD modifié en cours de route fait échouer le run.
- `nemo config audio` : profil de normalisation (`set-profile
  minimal|speech|lecture-room`) et débruitage vocal appliqués quand une commande
  ne les précise pas. `voice-enhancement set none|rnnoise|deep-filter` choisit
  le débruiteur par défaut (livré : `none`) ; `voice-enhancement rnnoise` et
  `voice-enhancement deep-filter` règlent chacun (livrés : modèle `sh` à 50 %,
  6 dB sans post-filtre). Les valeurs vivent dans `defaults.toml` (clés
  `audio.*`), que `nemo config defaults set` refuse en nommant la commande.
  `nemo doctor` signale en erreur un débruiteur par défaut sans ses ressources.
- Débruitage vocal RNNoise : `nemo audio normalize` et `nemo transcribe`
  acceptent `--voice-enhancement rnnoise`, ou l'appliquent quand il est le
  débruiteur par défaut. Le filtre `arnndn` de FFmpeg remplace alors la
  réduction de bruit `afftdn` du profil. Les six modèles
  `richardpl/arnndn-models` (révision et SHA-256 épinglés) s'installent avec
  `nemo deps voice-enhancement install rnnoise`. Un filtre ou un modèle
  manquant arrête la commande avant toute normalisation, sans repli silencieux.
  `nemo deps voice-enhancement list`, `nemo config audio` et `nemo doctor`
  sondent aussi FFmpeg : sans le filtre `arnndn`, RNNoise est « inutilisable »
  (`unusable` en JSON) et l'installation guidée ne propose plus de modèles qui
  ne suffiraient pas. Les modèles s'installent avec un `NOTICE.txt` qui donne
  leur provenance (dépôt, commit, empreintes) et renvoie aux licences
  d'origine ; `docs/dependencies.md` décrit leur origine et celle de
  DeepFilterNet.
  La méthode, ses réglages et la version du modèle entrent dans les options du
  run : une normalisation n'est réutilisée qu'avec le même débruitage.
- Débruitage vocal DeepFilterNet3 : `--voice-enhancement deep-filter`, ou
  débruiteur par défaut. FFmpeg convertit l'audio en 48 kHz, l'exécutable
  `deep-filter` le débruite, puis FFmpeg applique la fin de chaîne du profil
  sans `afftdn`. `deep-filter` (DeepFilterNet 0.5.6, version minimale) entre
  dans le catalogue des dépendances, rangé avec les débruiteurs : la release
  officielle est téléchargée avec un SHA-256 épinglé par plateforme par
  `nemo deps voice-enhancement install deep-filter`. La version et l'empreinte
  de l'exécutable sont consignées dans la trace de la normalisation.
  Le `deep-filter` installé par Nemo est vérifié à chaque usage contre
  l'empreinte SHA-256 et la version épinglées : une copie remplacée ou
  modifiée est signalée « altérée », refusée avant toute normalisation, et
  `install deep-filter` la remplace. Un `deep-filter` fourni par le système ou
  par `NEMO_DEEP_FILTER_BIN` reste accepté (version 0.5.6 ou plus récente),
  mais il est présenté comme non épinglé et cette origine est consignée avec
  son empreinte ; `install deep-filter` répond alors `system_provided` (code 0)
  au lieu de `already_installed`, et `--managed` installe la copie épinglée de
  Nemo. Un exécutable trop ancien ou qui ne répond pas est « inutilisable »
  (`unusable` en JSON), pas « altéré » : `install deep-filter` le remplace par
  la copie de Nemo, et l'installation guidée la met en file, sauf quand
  `NEMO_DEEP_FILTER_BIN` le désigne, car il faut alors corriger ou retirer la
  variable. Les normalisations faites avec un `deep-filter` qui n'est pas la
  copie de Nemo ne sont pas réutilisées par une exécution qui utilise la copie
  épinglée, et inversement. L'installation de `deep-filter` se termine par un
  test de fonctionnement : une seconde de silence à 48 kHz traverse l'exécutable
  publié et la sortie est relue avec FFprobe. En cas d'échec (modèle intégré
  illisible, instruction processeur absente), l'installation est annulée, la
  version précédente reste en place et l'erreur cite la fin du stderr de
  `deep-filter`. Ctrl+C pendant ce test annule aussi l'installation, sans
  publier un binaire non testé. Sans FFmpeg utilisable, le test est ignoré et
  signalé par `smoke_test` dans la sortie JSON.
  DeepFilterNet3 ne traite qu'une piste mono : une normalisation multicanal
  est refusée avant de commencer. Un `deep-filter` qui termine sans écrire son
  fichier est signalé comme tel, avec la fin de son stderr. Pendant une
  normalisation, `deep-filter` est verrouillé en lecture dans le magasin :
  `install` et `remove` refusent alors de le modifier, et la normalisation
  échoue si l'outil exécuté n'est pas celui vérifié avant le job.
  Les modèles RNNoise sont verrouillés de la même façon pendant une
  normalisation RNNoise : `install` et `remove` refusent de les modifier, et la
  normalisation échoue tout de suite si l'un des deux est en cours.
  Les fichiers de travail de la normalisation (WAV partiel, dossier de
  DeepFilterNet3) vivent sous `.nemo/work/audio/`, dans un dossier verrouillé
  par exécution : une exécution tuée en laisse un, que la normalisation
  suivante retire, et `nemo doctor` signale les dossiers orphelins sans y
  toucher, ainsi qu'un dossier de travail que Nemo ne peut pas utiliser
  (droits insuffisants, volume en lecture seule), avec le correctif. Ils
  n'apparaissent jamais dans une sauvegarde ni dans un export
  `.nemo-pack`.
  Avant de commencer, Nemo vérifie l'espace libre du volume de ce dossier
  (environ 0,8 Go par heure d'audio mono) et refuse la commande s'il manque,
  en disant combien et en proposant RNNoise. Le délai de l'étape de débruitage
  suit la durée de l'enregistrement : le plus grand de
  `audio.normalization_timeout_seconds` et de la durée multipliée par
  `audio.deep_filter_timeout_realtime_factor`, plafonné à 24 h. Le facteur livré
  (2) est une borne prudente, non mesurée : aucune vitesse de `deep-filter` n'a
  été mesurée. La progression est répartie entre les trois étapes
  (conversion 0-15 %, débruitage, fin de chaîne 85-99 %) et n'atteint 100 %
  qu'une fois la sortie vérifiée ; les autres modes de normalisation suivent la
  même règle.
- `nemo deps voice-enhancement list|install|remove` : état, installation et
  retrait des ressources des débruiteurs vocaux.
- `nemo config asr local set-model <modèle>` choisit le modèle par défaut des
  moteurs locaux.
- `nemo doctor` affiche le `num_ctx` envoyé pour chaque profil Ollama, et
  avertit quand la fenêtre dépasse les tailles proposées sans avoir été
  confirmée. Ces tailles viennent de `ai.ollama.context_window_presets` (8 192 et
  32 768) et servent au setup guidé, au doctor et à la documentation. Une plus
  grande fenêtre se confirme dans `nemo setup` ou par `set-context-limit` (question,
  ou `--yes`) et reste notée dans le profil (`large_context_confirmed`).
- Nemo reconnaît les terminaux sans capacités (`TERM` absent ou `dumb`, shell
  Emacs, consoles d'éditeur) : plus de couleurs ni de séquences d'écran, et les
  choix au clavier passent par des numéros au lieu des touches F1–F12.
- `nemo digest plan`, `nemo digest estimate`, `nemo digest run` et
  `nemo digest resume` mesurent la charge du digest avant tout appel : appels IA
  (Map, Reduce par le modèle, questions des sources ; l'enrichissement n'est pas
  compté), jetons envoyés et rapport à la taille des sources. Ils avertissent à
  40 appels ou 8 × les sources et demandent ton accord à 500 appels ou 20 ×
  (les seuils en × ne comptent qu'à partir de 8 appels) :
  dans un terminal, une question dont la réponse par défaut est « non » ; sans
  terminal, avec `--json` ou `--no-interactive`, `--yes` est exigé (code 2
  sinon, rien n'est créé ni envoyé). L'avis nomme les moyens de réduire (moins de
  documents, sources condensées, profil à plus grande fenêtre, fenêtre déclarée)
  et rappelle que les petits modèles locaux conviennent mieux à la compaction et
  à la transcription qu'au digest. Les seuils se règlent par `workload.*`
  (`nemo config defaults`, `0` désactive) et viennent d'une mesure sur des cours
  de 30 000 à 276 000 jetons (tableau dans `docs/digest-adaptive-budget.md`).
  Une reprise déjà acceptée ne redemande rien tant que le plan ne grandit pas ;
  `nemo digest runs show` montre la charge consignée, y compris pour un run
  échoué ou interrompu. `nemo topics suggest` et `nemo questions generate`
  suivent la même règle. `nemo digest plan --json`
  expose `workload`, `assessment` et `source_questions_plan`.

### Modifié

- `nemo config` configure, `nemo deps` télécharge. `nemo deps` est rangé par
  domaine : `tools list|install|upgrade|remove` (outils du catalogue),
  `asr-models list|show|download|verify|remove` (modèles des moteurs locaux)
  et `voice-enhancement list|install|remove` ; `deps list` donne la vue
  d'ensemble des trois et `deps verify` revérifie hors ligne tout ce que Nemo a
  installé, domaine par domaine : outils et modèles à partir de leurs reçus,
  VAD et modèles RNNoise contre les empreintes figées dans Nemo, `deep-filter`
  par son reçu et son épingle. Un modèle ASR jamais vérifié donne un
  avertissement qui nomme `nemo deps asr-models verify <modèle>` (en ligne) ;
  le code de sortie n'est non nul que si une ressource est altérée. Avec
  `--json`, `resources` reste la liste des reçus, `domains` donne le détail
  par domaine et `summary` compte les ressources intactes, à avertissement et
  altérées. Pour les débruiteurs, `install` installe ou ramène à la version
  épinglée et `list` donne l'état vérifié : pas de `verify` ni d'`upgrade`
  séparés.
  `nemo setup`, `nemo init` et `nemo upgrade` (le binaire Nemo) restent au
  premier niveau.
- Commandes déplacées : `nemo deps install|remove|upgrade` devient
  `nemo deps tools install|remove|upgrade` ; `nemo config asr local model
  list|show|download|verify|remove` devient `nemo deps asr-models …` et
  `model set-default` devient `nemo config asr local set-model` ;
  `nemo course transcription-profile-set|reset` devient
  `nemo config asr course-profile set|reset` ; `nemo pdf theme …` devient
  `nemo config pdf theme …` (toute autre sous-commande de `nemo pdf` répond que
  la commande n'existe plus et cite `nemo build` et `nemo extract`). Les
  anciennes formes restent reconnues, cachées de l'aide et de `nemo discover`,
  et échouent en nommant la nouvelle commande, sans lire ni écrire aucun
  réglage. La documentation ne les cite plus que comme anciennes formes.
- `--enhance` n'a plus de valeur figée dans l'aide : sans l'option, le profil
  vient de `nemo config audio` (livré : `speech`, comme avant). Les champs
  `cli.audio_enhancement` et `audio.normalization.enhancement` sont retirés du
  `defaults.json` livré et de son schéma ; un fichier installé qui les contient
  encore reste lisible. Un profil qu'ils personnalisaient dans un fichier que
  `NEMO_DEFAULTS_PATH` désigne (donc que l'installateur ne remplace pas) est
  repris une fois dans `audio.profile` (`defaults.toml`), avec une note ; si les
  deux divergent, celui de la transcription l'emporte. Un `audio.profile` déjà
  choisi n'est jamais remplacé. Les installateurs remplaçant le `defaults.json`
  installé, un profil édité à la main dans ce fichier est perdu à la mise à jour.
- `nemo deps list --json` ajoute `asr_models`, `asr_auxiliary_artifacts` (les
  artefacts partagés comme le modèle VAD, avec leur état) et
  `voice_enhancement` à côté de `target` et `resources`, inchangés.
- `nemo deps asr-models list` affiche un tableau (modèle, statut, format) au
  lieu de la liste brute des champs ; `show`, `download`, `verify` et `remove`
  affichent des groupes en français (moteur, format, installé oui ou non,
  intégrité, chemin) ; `nemo config audio voice-enhancement rnnoise` et
  `deep-filter` sans option font de même. `data` ne change pas, `title` et
  `sections` suivent désormais l'affichage.
- Le JSON de la CLI est une enveloppe : `data` est le contrat pour les scripts,
  ses changements sont annoncés ici ; `title`, `badge` et `sections` sont de
  la présentation et peuvent changer.
- Set `standard` : Silero VAD actif sur les deux moteurs locaux (seuil 0,5,
  coupure après 1 s de silence, marge de 400 ms), replis de température
  `[0.0, 0.4, 0.8]` avec deux tirages (`best_of = 2`), `suppress_non_speech_tokens`
  pour whisper.cpp. Les sets personnalisés (clonés, importés ou modifiés) ne
  changent pas.
- Profils audio `speech` et `lecture-room` : conversion en 16 kHz mono avant
  les filtres, passe-haut à 100 Hz, passe-bas à 7,6 kHz, réduction de bruit
  `afftdn` puis limiteur ; plus de `loudnorm`, `dynaudnorm` ni compresseur. Une
  normalisation produite par les anciennes chaînes n'est plus réutilisée.
- Les boucles de décodage avérées sont traitées au lieu d'être seulement
  signalées. Les copies consécutives d'un segment (cinq occurrences, ou trois
  dès quatre mots) sont retirées ; la première reste. Une courte séquence
  répétée en boucle dans un segment (deux à cinq mots au moins cinq fois, un
  mot seul au moins six fois) est ramenée à une occurrence : le segment reste,
  avec son horodatage, et un passage qui boucle ne disparaît plus. Copies et
  répétitions rejoignent la quarantaine avec la décision `discard` proposée ;
  `transcript reconcile` peut les réintégrer, à leur place.
- Deux défauts probables quittent aussi le transcript, mais attendent ta
  décision au lieu d'être rejetés d'office. Un segment qui recopie le prompt
  du cours (`prompt_echo`) est cherché seulement là où le modèle a reçu ce
  prompt : les 30 premières secondes de parole quand il ne s'applique qu'à la
  première fenêtre (faster-whisper sans contexte), toute la transcription
  sinon. Un segment écrit hors de l'alphabet latin dans une transcription en
  alphabet latin (`unexpected_script` : chinois ou cyrillique au milieu d'un
  cours en français) est retenu s'il compte plus de lettres étrangères que
  latines ; une écriture présente dans le lexique ou le prompt du cours est
  attendue. L'entrée de quarantaine porte la proposition du détecteur
  (`proposal`) et `"decision": null`.
- Le nettoyage ne retire jamais une grande part d'un cours : au-delà de 20 %
  de la parole transcrite et de trois segments, les défauts probables restent
  dans le transcript, signalés (`cleanup_suspended`). Quand la moitié au moins
  des lettres sont hors de l'alphabet de la langue retenue, c'est la langue
  qui est suspecte (`suspect_detected_language`) : aucun segment n'est retiré
  pour son écriture, et le diagnostic dit comment fixer la langue du cours.
- `nemo transcript validate` ne laisse plus de côté, sans le dire, les
  segments retirés qui attendent une décision : il donne leur nombre et la
  commande pour les décider, demande en terminal s'il faut valider sans eux, et
  exige `--yes` sinon. Le résultat JSON les compte (`pending_removals`).
- Le résultat de `nemo transcribe` et de `nemo transcript recover` résume le
  nettoyage automatique : boucles raccourcies, copies retirées, segments en
  attente de décision et durée retirée (avec sa part de la parole transcrite),
  avec un badge « Décisions en attente », « Nettoyage suspendu » ou « Langue
  suspecte ». Les anomalies sont comptées par nature, avec dix extraits au
  plus ; la quarantaine donne la suite. Le JSON porte le bilan dans
  `data.cleanup`, et chaque run consigne sa politique (`transcript_cleanup`) ;
  le schéma publié `transcription.schema.json` décrit cette clé.
- Les sets `legacy-threads-N` jamais modifiés suivent désormais le `standard`
  courant, threads conservés ; l'ancienne version est sauvegardée à côté.
  Seules les commandes ASR font cette mise à niveau, et elle ne bloque aucune
  commande : un set qu'elle ne peut pas traiter reste tel quel, sans empêcher
  `nemo config`, `nemo deps`, `nemo doctor` ou la lecture des préférences.
  Elle est annoncée une fois (sortie d'erreur, progression de
  `nemo transcribe`), avec la commande qui installe le VAD de whisper.cpp s'il
  manque ; `nemo doctor` la signale (`asr_transcribe_sets`) et
  `nemo config asr show --json` la détaille (`legacy_set_upgrades`).
- Dépendances mises à jour (`keyring` 4, `rusqlite` 0.44, `rand` 0.10, `sha2`
  et `sha1` 0.11, `toml` 1, `age` 0.13, `clap` 4.6 et versions correctives).
  `keyring` 4 relit les identifiants enregistrés par la version 3.
- Linux : le binaire ne demande plus `libdbus-1.so.3`. Avec `keyring` 4, Nemo
  parle au service de secrets par D-Bus sans bibliothèque système ; la
  documentation, la CI et la release n'installent plus ce paquet.
- Version minimale de Rust déclarée : 1.89, imposée par les dépendances (la
  valeur 1.85 était fausse depuis la 0.5.2). La CI compile le workspace avec
  cette version (`scripts/verify.sh msrv`).
- La CI bloque sur tout avis de sécurité RustSec des dépendances
  (`scripts/verify.sh advisories`). Les seules exceptions, chrono et
  chrono-tz (non maintenues, sans vulnérabilité connue), sont justifiées dans
  `deny.toml` ; leur remplacement par jiff fera l'objet de sa propre branche.
- Nouvelle crate primitive `nemo-fs` : écriture atomique (fichier temporaire
  unique, synchronisation sur disque, droits `0600` pour les fichiers privés,
  refus des liens symboliques), lecture bornée et verrou de fichier. Les
  écritures de configuration et d'état y passent une à une ;
  `scripts/verify.sh contracts` refuse tout nouveau renommage écrit à la main.
- Un outil, un modèle ou un moteur ASR, un type de fournisseur ou une capacité
  inconnus sont refusés dès la lecture des arguments, avant tout chargement,
  avec le même message qu'avant, sous le titre « Arguments invalides ».
- `nemo transcribe` prévient, avant une retranscription, que les digests gardent
  la révision approuvée (de n'importe quel run) tant que le nouveau run n'est
  pas validé par `nemo transcript validate`. L'aide de `nemo transcript
  show|edit|validate|reconcile` dit qu'elles visent le run le plus récent, ce
  qu'elles ont toujours fait (elle annonçait la dernière version approuvée).
- Les hésitations que la normalisation retire d'une transcription (« euh »,
  « hum »…) ne sont plus une liste fixe du programme : elles se règlent par la
  clé `transcript.hesitations`, livrée avec les mêmes sept mots (euh, heu, hum,
  hmm, mmh, uh, erm). `nemo config defaults add transcript.hesitations ben`
  et `nemo config defaults remove transcript.hesitations hum` ajoutent et
  retirent des mots (`add` et `remove` valent pour toute clé qui est une
  liste, par exemple `notifications.events`), `set` remplace la liste entière,
  une liste vide ne retire rien et `reset` rétablit la liste livrée.
  `nemo config defaults show` l'affiche. La liste entre dans la version de
  normalisation tracée avec chaque extrait : la changer rend les paquets Digest
  préparés avec l'ancienne liste périmés, alors que la liste livrée garde la
  version `normalisation@3` et les paquets existants (voir aussi
  « Compatibilité et migration » pour le retour arrière sur `defaults.toml`).

### Compatibilité et migration

- Les packages complets (format **1.0**, avec ou sans phrase secrète, codes de contrôle
  compris), la base SQLite, `defaults.toml`, le registre des fournisseurs et `nemo-vault.toml`
  écrits par la 0.5.2 sont relus sans perte : des fichiers produits par le vrai
  binaire 0.5.2 sont dans les tests, et un package complet exporté par cette version
  s'importe avec la 0.5.2. Un package contenant un original retiré passe au format **1.1**,
  non lu par la 0.5.2. Les trousseaux (Secret Service, Keychain, Windows)
  ne se testent pas hors de ces systèmes : leur compatibilité reste à confirmer
  par les retours des utilisateurs.
- La base SQLite passe aux migrations **17 à 19** (table `topic_redirects` créée vide,
  colonnes `sensitive`/`original_removed` sur `materials`, empreintes durables
  d'entrée/sortie sur `processing_runs`) : une base de la 0.5.2 est migrée à l'ouverture,
  et une base migrée ne s'ouvre plus avec la 0.5.2.
- Transcribe Sets : `schema_version` reste à 1, mais les nouvelles options
  (`vad_parameters`, `best_of`, `repetition_penalty`, `no_repeat_ngram_size`,
  `hallucination_silence_threshold`, `entropy_threshold`, `log_prob_threshold`,
  `suppress_non_speech_tokens`) sont inconnues d'une Nemo antérieure, qui
  refuse le fichier et ne peut plus lister les sets. Cela concerne tout set qui
  les utilise, dont les `legacy-threads-N` mis à niveau ; l'ancienne version de
  chacun est sauvegardée à côté (`.pre-standard-update.bak`) et se restaure en
  cas de retour en arrière.
- Avec whisper.cpp, le set `standard` active désormais le VAD : tant que le
  modèle Silero VAD n'est pas installé, `nemo transcribe` s'arrête en le
  disant. Après la mise à jour, lance `nemo deps asr-models download
  silero-vad`.
- La version de la normalisation audio change : une transcription distante
  interrompue avec la 0.5.2 ne reprend pas au premier morceau manquant, car
  l'audio est normalisé de nouveau et ses morceaux déjà envoyés ne sont plus
  reconnus. Relance-la depuis le début, ou termine-la avant la mise à jour.
- Un Transcribe Set créé par la 0.5.2 sous un nom réservé par Windows (`con`,
  `prn`, `aux`, `nul`, `com1` à `com9`, `lpt1` à `lpt9`) reste lisible et
  clonable ; seuls les nouveaux sets refusent ces noms. Pour le renommer :
  `nemo config asr local transcribe-set clone aux aux-fr`, puis supprime à la
  main l'ancien fichier `aux.toml` du dossier `transcribe-sets`.
- Le registre des fournisseurs (`ai/providers.toml`) reste en v4 tant qu'il ne
  contient ni connexion, ni valeur écrite par `providers refresh`
  (`discovered`), ni fenêtre Ollama confirmée au-delà de 32 768
  (`large_context_confirmed`). Dès qu'il en contient une, il passe en v5 et un
  Nemo antérieur le refuse.
- `defaults.toml` reçoit de nouvelles clés (`audio.*`, `onboarding.postpone_hours`,
  `transcript.hesitations`, `workload.*`) qu'une Nemo 0.5.2 refuse comme « clé
  de default inconnue », ce qui bloque presque toutes ses commandes. Les clés
  écrites sont celles des réglages modifiés (`audio.profile` par `set-profile`
  et par la migration de `cli.audio_enhancement`). Avant de revenir en arrière,
  retire celles que `nemo config defaults show` montre :
  `nemo config defaults reset <clé>` pour `audio.profile`,
  `audio.voice_enhancement`, `audio.rnnoise.*`, `audio.deep_filter.*`,
  `onboarding.postpone_hours`, `transcript.hesitations`, `workload.warn_calls`,
  `workload.confirm_calls`, `workload.warn_amplification` et
  `workload.confirm_amplification`. Un `nemo config defaults reset` complet
  garde une copie datée de l'ancien fichier.
- Les revues de digest effectuées avec cette version écrivent des
  enregistrements `digest_review_delta` dans `reviews/revision-NNNNNN.json`
  (instantané complet toutes les 50 actions ; nouveau schéma
  `schemas/digest-review-delta.schema.json`). Les anciennes revues restent
  lisibles, mais une Nemo 0.5.2 refuse ces enregistrements delta : `digest.json`
  n'est pas touché, mais termine ou abandonne les revues en cours avant tout
  retour en arrière.
- La normalisation des sources passe de `normalisation@2` (0.5.2) à
  `normalisation@3` (fins de ligne CR seules, liants U+200C/U+200D, mots répétés
  et traits d'union conservés). Après la mise à jour, `nemo digest prepare`
  re-normalise les sources : un digest terminé à partir d'un paquet préparé par
  la 0.5.2 n'est plus réutilisé aux mêmes entrées après nouvelle préparation, et
  les compactions `normalisation@2` sont refaites.
- La quarantaine d'une transcription passe en version 2 : `decision` vaut
  `reintegrate`, `discard` ou `null`, qui signifie désormais « en attente de
  décision ». `nemo transcript reconcile` laisse une entrée en attente en
  quarantaine et sépare « À corriger » de « En attente de ta décision »
  (`segments_to_correct`, `pending_decision_segments` en JSON). Un document de
  version 1 garde son sens : `null` y réintègre la correction.
- **Changement de comportement (Ollama)** : Nemo envoie désormais la fenêtre du
  profil (`max_context_tokens`) dans `options.num_ctx`. Avant, Ollama appliquait
  sa propre valeur (souvent 2 048 à 4 096 jetons, ou `OLLAMA_CONTEXT_LENGTH`) et
  tronquait les longues entrées sans erreur. Un profil réglé sur une grande
  fenêtre (par exemple 131 072) fait maintenant réserver cette mémoire au
  chargement du modèle : chargement plus lent, voire échec. `nemo doctor` affiche
  la valeur envoyée et avertit tant qu'une grande fenêtre n'est pas confirmée ;
  pour la réduire : `nemo config providers set-context-limit <profil> --tokens
  32768`. Les profils `openai-compatible` qui visent l'API `/v1` d'Ollama ne sont
  pas concernés.
- Les fichiers `.nemo-audio-*.partial.wav` que la 0.5.2 laisse dans
  `derived/audio/run-*` après une normalisation interrompue sont retirés à la
  prochaine normalisation lorsqu'ils ont plus de trois fois le délai de
  normalisation plus une heure (7 h avec la valeur par défaut) ; ils étaient
  jusqu'ici copiés dans les sauvegardes.
- Sous macOS et Windows, si `XDG_CONFIG_HOME`, `XDG_DATA_HOME` ou `XDG_CACHE_HOME`
  est définie, les logs, les thèmes PDF et le cache de vérification de mise à
  jour passent maintenant par `<XDG_CONFIG_HOME>/nemo`, `<XDG_DATA_HOME>/nemo` et
  `<XDG_CACHE_HOME>/nemo`, comme le reste de Nemo. Les thèmes PDF déjà créés
  restent dans l'ancien dossier de configuration : déplace-les vers
  `<XDG_CONFIG_HOME>/nemo/pdf/themes`.
- Sans terminal (ou avec `--json` ou `--no-interactive`), un digest, une
  suggestion de topics ou une génération de questions d'au moins 500 appels ou
  20 × la taille des sources exige désormais `--yes` (code de sortie 2 sinon).
  D'après la mesure, les fenêtres de 128 000 jetons et plus n'y arrivent pas
  sur des cours jusqu'à 276 000 jetons, celles de 64 000 jetons à partir d'environ
  170 000 jetons, celles de 32 000 jetons et moins dès 30 000 jetons : pas
  seulement des sources de plusieurs millions de jetons. Pour garder l'ancien
  comportement : `nemo config defaults set workload.confirm_calls 0` et
  `workload.confirm_amplification 0` (voir la note `defaults.toml` plus haut
  avant un retour arrière vers la 0.5.2). Dès 40 appels ou 8 × (à partir de
  8 appels), un avertissement s'ajoute sur la sortie d'erreur ;
  la sortie standard ne change pas.

### Corrigé

- Les écritures de répertoires privés de l'application passent toutes par les primitives
  privées de `nemo-fs`; `scripts/check-private-writes.sh` bloque les nouvelles créations
  directes non protégées. La validation des lexiques de transcription partage aussi la règle
  de rejet des caractères invisibles et bidirectionnels.
- Les commandes de configuration du fuseau horaire citent des exemples valides, dont
  `Europe/Paris`, `America/St_Johns` et `UTC`. Les messages affichés parlent de « notions »
  plutôt que de « topics ».
- Les sauvegardes conservent les données utilisateur `.nemo`; les sondes d'outils et le retrait
  de modèles ASR évitent respectivement de bloquer sur un processus enfant et de laisser un
  modèle supprimé dans l'état annoncé.
- Les retraits de fichiers confidentiels et les traitements qui lisent ou
  publient des originaux sont maintenant coordonnés : une sauvegarde ne peut
  plus copier un original retiré après avoir pris son inventaire, une
  transcription distante ou une normalisation ne peut pas passer derrière un
  retrait, et l'état restauré par import est réparé même après une interruption.
  Les copies d'un même SHA conservent aussi leur marque sensible ; les marqueurs
  d'export dossier et ZIP gardent des noms distincts des fichiers ordinaires.
- `nemo storage` distingue maintenant la base des runs et résultats IA, ne
  présente plus `nemo doctor` comme une commande de libération d’espace, et
  refuse les caches de rapport trop volumineux avant de les lire.
- `nemo backup` excluait tout le dossier `.nemo/` hors base SQLite et
  brouillons de transcription : une restauration perdait les digests,
  compactions, suggestions de topics, brouillons de questions, captures audio
  pas encore importées et traces d'imports. Ces sous-dossiers sont désormais
  inclus dans chaque sauvegarde (`--exclude-media` continue d'écarter l'audio
  des captures) ; les sauvegardes, journaux, caches et fichiers de travail
  restent exclus.
- `nemo doctor` signale désormais les dossiers de travail présents dans le
  magasin de ressources (`.staging-*`, `.removing-*`, `.replaced-*`,
  `.downloads`), sans jamais supprimer ceux nécessaires à un retour arrière ou
  à la reprise d'un téléchargement.
- Ollama : Nemo envoie la fenêtre de contexte déclarée du profil
  (`max_context_tokens`) dans `options.num_ctx`. Sans elle, Ollama appliquait le
  contexte par défaut de son serveur, souvent bien plus petit, et tronquait
  l'entrée d'un digest sans erreur.
- whisper.cpp : `condition_on_previous_text = false` passait `--no-context`,
  option que `whisper-cli` 1.9.6 ne connaît pas ; toute transcription locale
  whisper.cpp avec le set `standard` échouait au lancement. L'option devient
  `--max-context 0`, et un test vérifie chaque option transmise contre l'aide
  de la version épinglée.
- `cargo` signalait le champ `authors` du workspace comme inutilisé : chaque
  crate en hérite désormais.
- `schemas/defaults.schema.json` décrit exactement le `defaults.json` livré : il
  ne déclare plus les réglages fournisseur retirés (`multimodal_accounting`,
  `map_overlap_*`, `output_escalation_multiplier` du budget, l'ancien nom
  `reduce_output_group_balance_divisor`) et exige chaque clé livrée. Les limites
  journalières de `ai.runtime` sont livrées (`null`). Un test valide le fichier
  livré contre le schéma.
- Un `defaults.json` installé par une version antérieure est complété, à toute
  profondeur, par les clés du fichier embarqué qu'il ne contient pas ; seules
  les valeurs `user_defaults` l'étaient. Les copies Rust de certaines valeurs
  (pages des consoles fournisseurs, réglages `ai`) sont supprimées : elles
  divergeaient du fichier livré (`ai.runtime.max_quota_wait_seconds` valait
  « sans limite » au lieu de 900 s quand la clé manquait).
- Les clés de `defaults.toml` sont déclarées une seule fois, avec leurs valeurs
  acceptées : `config defaults set`, la lecture du fichier et
  `config defaults list` en dérivent. `quiz.repeat_after_days` est bornée à
  0–365 partout (la lecture acceptait n'importe quel entier, `set` refusait
  au-delà de 365) ; un message d'erreur nomme la clé, les valeurs acceptées et
  la valeur reçue.
- Un `defaults.toml` illisible était signalé comme une erreur de « migration
  ASR » et bloquait presque toutes les commandes sans dire comment le réparer.
  Le message tient sur une ligne, nomme le fichier et la réparation ;
  `nemo discover`, `nemo upgrade` et
  `nemo config defaults list|reset` restent utilisables, et le reset complet
  garde une copie horodatée de l'ancien fichier. La CLI et l'application lisent
  le fichier avec le même chargeur.
- `nemo doctor` s'arrêtait à la première source illisible (préférences, moteur
  ASR) sans rendre de rapport. Chaque source en échec
  devient un contrôle en erreur et les autres contrôles continuent ; avec un
  `defaults.toml` illisible, ils portent sur les valeurs livrées, ce que le
  rapport précise, et l'erreur n'est affichée qu'une fois.
- Quand FFmpeg, whisper-cli, le worker faster-whisper, un outil
  d'extraction PDF (Poppler, Tesseract) ou Typst échouait après une longue
  sortie, le message ne gardait que le début (bannière, progression) et perdait
  la vraie erreur, écrite en dernier. Il garde désormais le début et la fin de stderr et compte
  ce qui est omis ; l'échec enregistré dans le job aussi. Le code de sortie
  s'affiche en clair (« a terminé avec le code 1 », et non `Some(1)`). Une police
  inconnue signalée par Typst après ses 32 premiers Kio de diagnostics passait
  inaperçue (substitution silencieuse) : toute la sortie est désormais examinée.
- Ctrl+C à une question au clavier (touches F1–F12) quittait avec le code 2 et
  le message « sélection annulée par Ctrl+C ». Il quitte désormais avec le code
  130, comme partout ailleurs. Un SIGTERM ou la fermeture du terminal pendant une
  telle question laissait le terminal sans écho : son mode est rendu avant de
  quitter.
- Ctrl+C pendant l'installateur de `nemo upgrade`, l'éditeur de `nemo transcript
  edit` ou `nemo history -- …` (Git et son pager) arrêtait Nemo aussitôt, qui
  laissait le programme lancé seul dans le terminal. Ctrl+C appartient désormais
  à ce programme : Nemo attend sa fin et quitte avec le code 130.
- La démo des thèmes PDF (`nemo pdf theme demo`, aujourd'hui
  `nemo config pdf theme demo`) montrait une commande `nemo digest run` que la
  CLI refuse.
- Les commandes affichées à copier citaient mal, ou pas du tout, leurs valeurs.
  C'était le cas du récapitulatif de `nemo setup` et des aides de `doctor`, de
  `search`, du PDF et des commandes déplacées. Un nom de modèle à caractères spéciaux, un chemin avec
  apostrophe ou une liste à virgules sous PowerShell donnaient une commande
  cassée, voire dangereuse à coller. Une seule règle de citation par shell
  (POSIX, PowerShell, cmd) les écrit désormais toutes. Une valeur impossible à
  citer sans risque (caractère de contrôle, `"` sous PowerShell, `%` sous cmd)
  est remplacée par un nom entre chevrons. Sous Windows, les aides suivent les
  règles de PowerShell.
- Les autres commandes proposées avec une valeur la recopiaient sans la citer :
  clé à enregistrer, quotas et limites d'un profil, modèle ASR à télécharger ou
  vérifier, plan d'import, revue d'un digest, page suivante de `nemo search`,
  vault à initialiser… Un vault dans `Mes cours` donnait ainsi `nemo init
  --vault /home/moi/Mes cours`. Elles viennent toutes d'un seul catalogue, qui
  cite chaque valeur, écrit `--option=valeur` quand elle commence par `-`, et
  dont chaque commande est vérifiée par le parseur. Plusieurs étaient fausses ou
  incomplètes : changer le type d'un profil proposait `add <id> --kind …` sans `--model` ; les actions de revue tenaient
  sur une ligne (`approve <item-id> | reject …`) que le shell ne pouvait pas
  lancer, et sont désormais des commandes complètes.
- La référence CLI citait des formes que Nemo refuse
  (`transcribe-set list|show <id>`, `course transcription-profile-set|reset`,
  `nemo find`). Toute commande écrite dans le code ou la documentation est
  désormais vérifiée par les tests.
- Pour réparer un outil altéré, `nemo deps verify` proposait de le retirer puis
  `nemo deps tools install --all`, qui installait aussi tous les outils
  facultatifs absents. La réparation ne réinstalle plus que l'outil altéré.
- Un outil tout juste installé pouvait être déclaré inutilisable (« ne répond
  pas à `--version` ») si Nemo lançait un autre programme au même instant : le
  système refuse brièvement d'exécuter un fichier encore ouvert ailleurs. Le
  contrôle des dépendances réessaie alors, comme les lancements de FFmpeg et
  des moteurs ASR.
- Trousseau du système injoignable (session SSH, WSL, conteneur, serveur sans
  service de secrets) : Nemo affichait la cause brute en anglais, parfois
  réduite à « No default store has been set ». `doctor` et `credential-status`
  donnent maintenant la vraie cause en français et la variable d'environnement
  qui remplace le trousseau, avec la commande qui la déclare ; `set-credential` le signale avant de demander la clé,
  qui était sinon saisie pour rien.
- Avec un trousseau injoignable, une commande IA échouait d'emblée, même quand
  la chaîne du profil comptait un repli sans clé (Ollama, llama.cpp). Seul le
  profil dont la clé est illisible est maintenant écarté, et l'aide affichée
  après l'échec nomme la variable d'environnement à définir.
- `doctor`, la liste des profils, l'état d'une clé et toute commande qui ne fait
  que lire les fournisseurs réécrivaient `ai/providers.toml` quand il venait
  d'un ancien schéma ou de l'ancien emplacement, en perdant ses commentaires.
  La lecture n'écrit plus rien : la migration est enregistrée à la première
  modification.
- Deux commandes qui modifiaient les fournisseurs en même temps (par exemple
  `providers add` dans deux terminaux, ou `providers add` pendant `set-model-limits`)
  repartaient chacune du registre lu à leur lancement : la dernière effaçait
  le changement de l'autre. Chaque modification relit maintenant le registre à
  jour sous un verrou ; une commande qui attend plus de 10 secondes le dit et
  s'arrête sans rien écrire.
- Une clé enregistrée pouvait partir vers une autre adresse que celle pour
  laquelle elle avait été saisie, quand le trousseau refusait de la retirer au
  changement d'adresse d'un profil. Le changement d'adresse signale maintenant
  la clé que le trousseau garde.
- `providers add` sur un profil existant perdait sa tarification et son mode de
  sortie structurée, même sans changer de modèle. Il garde maintenant tout ce
  qu'aucune option ne change.
- `providers add` gardait la variable de clé (`--api-key-env`) et
  l'autorisation HTTP d'un profil même quand la commande changeait son type ou
  son adresse : une variable nommée pour un service suivait vers un autre, et
  l'autorisation HTTP ne pouvait plus être retirée. Omises, elles restent
  maintenant tant que type et adresse ne changent pas ; sinon Nemo les retire
  et le signale.
- `nemo setup --provider` sur un profil existant gardait capacités et limites
  d'un ancien modèle et remplaçait la variable de clé du profil par celle du
  type (`GEMINI_API_KEY`…). Il suit maintenant les règles de `providers add` :
  valeurs de l'ancienne cible remises à zéro et nommées, variable gardée tant
  que l'adresse ne change pas, clé de l'ancienne adresse retirée du trousseau.
- La clé d'un profil supprimé restait dans le trousseau sans que rien ne le
  dise. `providers remove` signale maintenant la clé restée et la commande qui
  la retire.
- `remove-all-credentials` supprimait sans aperçu ni confirmation, ne voyait
  que les profils du registre et taisait la cause d'un échec. Il liste
  maintenant toutes les clés de Nemo avec leur état (y compris, sous Linux et
  macOS, celles d'anciennes versions trouvées dans le trousseau), demande
  confirmation (`--yes` hors terminal), accepte `--dry-run`, continue après un
  échec et nomme chaque clé non retirée avec sa cause. Sans service de secrets
  joignable, l'aperçu le dit et réussit, mais le retrait échoue : les
  désinstalleurs s'arrêtent avant de supprimer les registres.
  Les scripts de désinstallation passent `--yes --no-interactive`.
- Les désinstalleurs ne retiraient les clés du trousseau que si l'ancien
  registre `providers.toml` existait : sur toute installation récente
  (registre sous `ai/`), les clés restaient dans le trousseau et plus rien ne
  pouvait les retirer une fois Nemo supprimé. Ils les retirent maintenant dès
  qu'un registre existe, et s'arrêtent sans rien supprimer si le retrait
  échoue. Le binaire appelé ne lit plus l'entrée standard, qui est le script
  sous `curl … | bash`, et n'interroge plus GitHub, n'affiche plus la bannière de
  mise à jour, n'écrit plus le cache de vérification et ne propose plus l'accueil
  (`NEMO_NO_UPDATE_CHECK=1`, `NEMO_NO_ONBOARDING=1`).
- Les désinstalleurs laissaient le dossier `ai` des données de Nemo (suivi
  d'usage, état des exécutions) sur toutes les plateformes et, sous macOS où
  configuration et données partagent un dossier, le registre `ai/`, le verrou
  de migration ASR, les sauvegardes `defaults.toml.*.bak` et le dossier
  `transcribe-sets` (jeux de transcription). Ils les retirent maintenant, sans jamais
  toucher au dossier `ai` d'un dossier de données qui est lui-même un vault.
  Le test du désinstalleur Unix vérifie les dispositions Linux et macOS sur
  tout hôte.
- L'aide de `nemo config providers add --timeout-seconds` annonçait 1 à 600
  secondes, alors qu'un profil en accepte jusqu'à 1 800. Elle donne la vraie
  borne, et une valeur hors bornes est refusée dès la lecture des arguments.
- Un segment réintégré depuis la quarantaine gardait l'espace de tête du JSON
  brut. Le texte proposé en correction est maintenant celui de l'objet brut
  sans ses espaces de bord, comme le texte de chaque segment transcrit.
- `nemo config defaults show` affiche, quand aucun fournisseur n'est résolu, le
  délai et la température qu'un nouveau profil reçoit réellement
  (`ai.generation`), au lieu de ceux de l'ancien bloc `llm`.
- Le fichier de valeurs par défaut est lu avec une borne de 1 Mio : un fichier
  trop gros, irrégulier ou non UTF-8 est refusé avec un message qui nomme le
  chemin et la limite.
- Une sauvegarde ne copie plus les fichiers temporaires de normalisation audio
  (`.nemo-audio-*.partial.wav`) laissés par une exécution interrompue.
- `NO_COLOR` (valeur non vide) est maintenant réellement respecté : les
  sorties colorées l'ignoraient alors que le changelog 0.5.x l'annonçait.
- Dans `nemo setup`, un chemin de vault refusé (fichier, lien symbolique, dossier
  illisible, vault existant avec `--timezone`) interrompait la commande après la
  saisie, et répondre « non » à un dossier non vide aussi. Le chemin est
  vérifié quand il est saisi : la raison s'affiche, puis le dossier est redemandé.
- `nemo setup --provider … --base-url http://…` vers un serveur distant répondait
  « ajoute --allow-insecure-http », une option que `setup` n'a pas. Le refus ne
  nomme plus d'option lui-même : chaque commande dit ce qu'elle accepte
  (`--allow-insecure-http` pour `providers add` ; pour
  `setup`, la connexion à créer d'abord avec `providers connections add`).
- `nemo doctor` renvoyait tout outil optionnel absent (Typst, Tesseract…) vers
  `nemo deps tools install --all`, qui installe tous les optionnels. Le
  diagnostic nomme maintenant l'outil : `nemo deps tools install tesseract`.
- Le parcours de `nemo setup` sans terminal complet (entrée au clavier, sortie
  redirigée) abandonnait toute la configuration sur un modèle ou une adresse
  invalide, ou sur deux saisies de clé différentes. Le modèle et l'adresse sont
  vérifiés quand ils sont saisis (HTTP vers un serveur distant est refusé avec la
  marche à suivre) et deux clés différentes proposent de ressaisir ou de lire la
  clé dans une variable d'environnement. Même choix pour `nemo config providers set-credential`.
- `nemo config defaults set digest.max_output_tokens` renvoyait vers
  `set-digest-ratios`, une commande retirée. Le refus cite maintenant
  `nemo config providers set-budget-ratios`.
- `nemo config asr local transcribe-set validate --engine remote` répondait
  « valide » alors que l'option ne couvre que faster-whisper et whisper.cpp :
  elle est refusée. `show`, `clone` et `set-default` sur un set inconnu
  affichaient deux fois l'erreur système sans dire que le set n'existe pas ;
  ils le disent et nomment `nemo config asr local transcribe-set list`.
- `nemo config asr engine set` annonçait que le moteur serait utilisé « à la
  prochaine ouverture d'une instance NemoApp », terme interne ; il est utilisé
  dès la prochaine transcription.
- `nemo transcribe` sans modèle installé répondait « conflit : conflit : … »
  avec l'erreur système en anglais et le chemin du cache. Il dit maintenant que
  le modèle n'est pas installé et cite `nemo deps asr-models download <modèle>`.
- Les identifiants de Transcribe Set réservés par Windows (`con`, `aux`, `nul`,
  `com1`…) étaient acceptés, puis donnaient un fichier impossible à créer sous
  Windows. Ils sont refusés à la création, à l'import et au clonage.
- Sans profil qui déclare la capacité demandée, les commandes IA répondaient
  « fournisseur `aucun profil compatible avec `text_generation`` introuvable »
  sans dire quoi faire. Le message nomme la capacité et `nemo config providers
  add … --capability <capacité>`, et `nemo config asr engine set remote` nomme
  le profil de transcription à déclarer et `nemo config asr remote set-provider`.
- Un profil sans fenêtre de contexte ou sans sortie maximale déclarée affichait
  « doit déclarer max_context_tokens » sans commande. Le message cite
  `nemo config providers set-model-limits` et, pour les types dont le
  fournisseur publie ses limites (Gemini, Anthropic, compatibles OpenAI),
  `nemo config providers refresh --profile <id> --no-probe` ; pour Ollama il
  cite `set-context-limit` pour la fenêtre. `providers add` donne la même étape
  selon le type quand les limites manquent.
- Un SIGTERM, Ctrl+C ou la fermeture du terminal pendant la saisie masquée d'une
  clé d'API ou de la phrase secrète d'un paquet d'export laissait le terminal
  sans écho : son mode est rendu avant que Nemo quitte.
- Deux opérations `nemo deps` qui créaient en même temps les dossiers d'une même
  ressource neuve (par exemple deux modèles de `nemo deps asr-models download`)
  pouvaient échouer l'une avec une erreur d'entrée-sortie « File exists » : un
  dossier créé entre-temps par l'autre est désormais accepté, et seul un verrou
  tenu sur la même clé refuse l'opération.
- `nemo config defaults reset <clé>` refusait une clé inconnue du fichier, alors
  que le message de chargement la désignait comme remède : la clé présente dans
  `defaults.toml` est retirée même si Nemo ne la prend plus en charge.
- Refuser une confirmation de `nemo deps` ne se terminait pas partout de la même
  façon : `asr-models remove` sortait en erreur (code 2), l'installation et la
  mise à jour imprimaient un simple texte hors du modèle de présentation. Les
  refus se terminent tous avec le code 0 et `{"status":"cancelled"}` en JSON.
- `nemo backup` ne copiait pas les brouillons de transcription non validés
  (`.nemo/transcript-workspaces`) : les corrections écrites après
  `nemo transcript path`, puis `nemo transcript reconcile`, n'existaient que là,
  et `nemo restore` rendait le transcript brut. Ils sont désormais dans la
  sauvegarde, comptés dans l'estimation d'espace et vérifiés par
  `nemo backup verify` ; le reste de `.nemo` (sauvegardes, fichiers de travail)
  n'y entre toujours pas.
- Une erreur d'entrée-sortie du vault répétait deux fois le texte du système, en
  anglais ; elle n'est plus doublée. `nemo ingest add` sur un fichier absent
  répond « le fichier à importer est introuvable ». `nemo init` sur un vault
  existant nomme `nemo setup --vault <chemin>` et
  `nemo config defaults set vault.path <chemin>` pour l'utiliser.
- `nemo deps verify` s'arrêtait à la première ressource dont le pointeur de
  version ou le reçu était illisible, sans rien afficher d'autre. Cette
  ressource est maintenant signalée comme altérée, avec la commande de
  réparation, et les autres sont contrôlées.
- Quand le JSON brut d'une transcription contenait un octet UTF-8 coupé ou un
  échappement de substitut isolé, les entrées de quarantaine n'avaient aucun
  texte source : un segment retiré ne pouvait pas être réintégré par
  `nemo transcript reconcile`. Le texte est relu après la même réparation
  Unicode que l'analyse.
- Les réglages décimaux d'un Transcribe Set étaient enregistrés avec un bruit
  de conversion (`--no-speech-thold 0.6000000238418579`) ; ils le sont avec
  les décimales écrites dans le set.
- `nemo deps asr-models verify` sur un modèle jamais téléchargé échouait sur une
  erreur d'entrée-sortie brute ; il dit maintenant que le modèle n'est pas
  installé et nomme la commande de téléchargement.
- Une interruption pendant `nemo deps tools remove`, pendant le nettoyage des
  anciennes versions qui suit une installation ou une mise à jour, ou pendant un
  retour arrière pouvait laisser un dossier de version sans reçu, que Nemo ne
  reconnaissait plus comme installé par lui et ne retirait plus. Le dossier est
  maintenant renommé avant d'être supprimé, et les restes sont balayés.
- `nemo deps tools remove` supprimait le fichier de verrou d'une ressource tant
  qu'il était tenu : une installation lancée au même instant pouvait verrouiller
  l'ancien fichier pendant qu'une autre en créait un nouveau, et les deux
  croyaient posséder la ressource. Le fichier de verrou n'est plus jamais
  supprimé ; un dossier de ressource retirée garde ce seul fichier.
- `nemo jobs retry` sur une transcription, une extraction ou une capture la
  remettait en file sans rien relancer, et le job ne pouvait plus être
  récupéré ni le cours archivé ; la même commande remettait aussi un digest en
  file sans rien relancer, et `nemo digest resume` refusait ensuite le run.
  `nemo jobs retry` ne remet plus aucun job en file : il refuse et nomme la
  commande qui fait le travail (`nemo digest resume <run>` pour un digest,
  `nemo transcribe <ressource> --recompute` ou `nemo transcript recover <job>`,
  `nemo extract <ressource>`, `nemo ingest recover`). `nemo transcript recover`
  dit qu'il n'y a rien à récupérer quand le JSON brut manque (au lieu d'une
  erreur d'entrée-sortie), accepte un job annulé, et pour un job resté « en
  cours » après un arrêt brutal nomme `nemo jobs cancel`. Le message d'archivage
  d'un cours ne promet plus que les transcriptions interrompues se relancent par
  `jobs retry`. Un job de transcription, de normalisation ou d'extraction resté
  « en cours » après un `kill -9` ou une coupure de courant n'est pas réconcilié
  automatiquement (seules les captures audio le sont) : `nemo jobs cancel <job>`
  est la sortie. L'erreur « document de travail obsolète » de `nemo transcript`
  nomme le fichier à supprimer avant de relancer `nemo transcript path`. Sur un
  job de normalisation audio tué (il n'a aucun run de transcription),
  `nemo transcript recover` répondait seulement qu'un run ASR était
  introuvable ; il dit maintenant que ce job est une normalisation, qu'il n'y a
  rien à récupérer, et nomme `nemo transcribe <ressource>`, comme les messages
  de `nemo jobs retry`.
- `nemo ingest discard` supprime maintenant une capture dont le manifeste est
  illisible (elle restait bloquée et signalée à chaque `nemo ingest recover`),
  et refuse de supprimer l'enregistrement d'un processus Nemo encore actif.
  `nemo ingest recover` nomme `nemo ingest recover --import <capture>` et
  `nemo ingest discard <capture>` au lieu de s'arrêter à la liste.
- `nemo config providers remove <profil>` retire aussi le profil des chaînes
  de secours des autres profils au lieu d'échouer avec une erreur de
  validation, et nomme les profils modifiés. `providers remove` et `providers
  set-capabilities` préviennent, en nommant `nemo config asr remote
  set-provider` et `nemo config asr engine set`, quand ce retrait ou ce
  changement de capacité laisse le moteur distant sans profil de
  transcription. `nemo config providers
  set-request-accounting` affiche une phrase de résultat au lieu du registre
  entier.
- `nemo config providers set-context-limit` laissait la capacité de sortie et
  l'entrée maximale déclarées au-dessus de la nouvelle fenêtre : le budget
  d'un digest devenait nul. Elles sont ramenées à la fenêtre quand elles la
  dépassent, et la commande le dit.
- Dans un terminal sans touches (mode ligne), la relance d'une question oui/non
  vouvoyait (« Répondez par oui ou non »). Elle tutoie maintenant, comme le
  reste de l'interface.
- Quand le système ne permet pas de poser un verrou de fichier (partage réseau
  sans verrous, erreur d'entrée-sortie), l'installation d'une ressource, un
  import, une édition de transcription, un run digest et une transcription
  distante annonçaient qu'une autre opération Nemo était en cours, et la vraie
  erreur était perdue. Seul un verrou réellement tenu ailleurs est présenté
  comme tel ; toute autre erreur garde sa cause.
- `nemo config providers add`, `set-context-limit`, `set-model-limits`,
  `set-tokenizer`, `set-budget-ratios`, `set-runtime`, `set-retry` et
  `set-fallbacks` affichaient tout le registre des fournisseurs dans un
  tableau Champ/Valeur aux clés internes. Elles affichent maintenant des
  phrases sur le réglage enregistré ; le document complet reste dans `--json`.
- Les commandes `nemo config asr` (`set-language`, `engine set`,
  `local set-model|set-engine|set-timeout|set-whisper-cpp-program`,
  `remote set-provider`, `transcribe-set list|show|clone|validate|set-default|export|
  import`), `nemo config defaults set|reset` et `nemo config providers
  remove|set-capabilities|defaults set|clear` affichaient un tableau
  Champ/Valeur aux clés internes en anglais. Elles affichent maintenant des
  phrases sur ce qui a été enregistré ; `transcribe-set list` affiche un
  tableau (identifiant, nom, origine, moteurs, défaut). Le document complet
  reste dans `--json`.
- Les logs, les thèmes PDF et le cache de vérification de mise à jour ignoraient
  `XDG_CONFIG_HOME`, `XDG_DATA_HOME` et `XDG_CACHE_HOME` sous macOS et Windows,
  alors que le reste de Nemo les honore et que les désinstalleurs les suivent. Ils
  passent par les mêmes dossiers que le reste (voir « Compatibilité et migration »).
- Un chemin saisi avec un caractère de contrôle, par exemple Échap tapé par
  réflexe à la question du vault, était accepté : Nemo créait un vault dans un
  dossier nommé d'après ce caractère, puis s'arrêtait sur une erreur obscure. Il
  est refusé et la question est reposée.
- Ctrl+D à une saisie masquée (clé API, phrase secrète d'un package) affichait un
  message anglais du système, doublé d'une seconde phrase. Il affiche maintenant
  « saisie interrompue : la question n'a pas reçu de réponse », comme les autres
  questions.
- Une commande dont la sortie est lue par un
  programme qui s'arrête avant la fin (`| head`) affichait `erreur: Broken pipe (os error
  32)` et rendait le code 2. Elle se termine sans message avec le code 141.
- Les opérations longues (`search.rebuild`, `backup.verify`, `pdf.extract`…)
  annonçaient « Démarrage de <identifiant technique> » et, en cas d'échec, une
  ligne générique avec un code interne avant l'erreur réelle. Elles annoncent
  maintenant ce qu'elles font en français, et l'erreur n'est affichée qu'une fois ;
  le flux `--json` garde les codes.
- Une question au clavier qui ne recevait plus d'entrée (fin de fichier, entrée
  fermée) renvoyait vers `nemo setup`, même pendant un quiz ou une relecture. Le
  message dit seulement que la question n'a pas reçu de réponse ; seuls les
  parcours qui ont une commande de reprise la donnent.
- Un fuseau horaire IANA refusé à `nemo setup` laissait passer le texte anglais de
  l'analyseur dans le message. Seule la phrase française reste.
- Un arrêt brutal de Nemo (kill -9, coupure de courant) juste après la
  publication de `normalized.wav` laissait un WAV complet sans manifeste, que rien
  ne retirait. Le balayage des restes audio, que `nemo doctor` compte aussi,
  retire maintenant un `normalized.wav` sans `normalization.json` quand il est
  abandonné depuis plus de trois fois le délai de normalisation, plus une heure.
- Un export refusé disait toujours « un fichier existant ne sera pas écrasé »,
  même pour un dossier absent ou un droit manquant, suivi d'une erreur système
  en anglais. Le message distingue maintenant le fichier déjà présent (avec
  `--output` pour un autre nom), le dossier absent et les autres causes.
- `nemo export` vers un fichier existant répondait « package invalide » après
  la double saisie de la phrase secrète, et vers un dossier absent « package
  introuvable : fichier absent ». La destination est maintenant contrôlée avant
  toute saisie, et le message nomme le fichier ou le dossier, `--force` ou
  `--output`. Une phrase secrète de package incorrecte n'est plus présentée
  comme un conflit : le message dit de relancer la commande.
- Un document du vault absent ou illisible pendant l'écriture du package
  d'`nemo export` était annoncé comme « package introuvable : fichier
  absent », comme si la destination était en cause. Le message nomme le
  fichier source, dit de le restaurer depuis une sauvegarde ou de le retirer,
  puis de relancer l'export. `nemo export --format zip|folder` fait de même
  pour un original modifié ou absent, au lieu d'un conflit qui parlait du
  « paquet digest » : le message nomme le document et l'étape de restauration.
- `nemo init` et `nemo setup --vault` enregistraient (et affichaient dans la
  commande d'adoption d'un vault déjà initialisé) le chemin `\\?\C:\…` que
  rend la résolution du chemin sous Windows ; ils utilisent maintenant le
  chemin lisible `C:\…`.
- Le bilan de `nemo transcript recover` écrivait la couverture temporelle avec
  un point décimal (`12.5 %`) ; il utilise la virgule du français (`12,5 %`).
- L'erreur affichée quand Typst ne peut pas être lancé disait seulement
  d'installer le compilateur, au vouvoiement ; elle cite
  `nemo deps tools install typst`.
- Un nom de variable de clé invalide (`nemo config providers add --api-key-env`)
  était refusé avec un message qui citait le champ interne `credential_env`, que
  personne ne saisit ; il nomme maintenant l'option `--api-key-env`. Un profil
  inconnu était annoncé « fournisseur `x` introuvable » ; les commandes disent
  « profil fournisseur `x` introuvable ».
- Quand la fenêtre déclarée d'un modèle ne suffisait pas aux consignes fixes
  d'un digest ou d'une compaction, `nemo digest estimate` et `nemo digest run`
  échouaient sur « stratégie IA invalide : le découpage métier ne réduit pas
  strictement la taille du contenu ». Le message dit maintenant que la fenêtre
  est trop petite, donne le minimum nécessaire et cite `nemo config providers
  set-model-limits` et `--provider`.
- L'échec d'une génération IA (`nemo digest run` et `resume`, `nemo compact
  run`, `nemo questions generate`, `nemo topics suggest`) accusait toujours le
  compte Gemini sur un 429, et ne disait rien d'un profil en attente de quota
  (relancer ne pouvait pas réussir), d'un délai dépassé, d'une requête trop
  grande pour la fenêtre, d'une réponse tronquée, d'une clé refusée (401/403),
  d'un modèle introuvable (404), d'une réponse bloquée ou illisible, ni d'une
  connexion coupée. Le conseil vient du type de l'erreur : il nomme le profil,
  le temps d'attente restant, `nemo ai cooldowns clear` (pause du profil
  seulement ; une limite locale de débit ou de concurrence renvoie vers
  `set-runtime`), `set-model-limits`,
  `set-credential` (celui de la connexion du profil s'il en a une), `nemo
  config providers test` ou `models`, puis la commande qui relance. Il ne cite
  que les réglages que la commande honore : `digest.timeout_seconds` et
  `--detail-level` pour un digest, `--timeout-seconds` du profil pour une
  compaction, des questions ou des topics, dont les lots déjà validés sont repris.
- Après un arrêt confirmé (Ctrl+C) pendant la génération d'un digest, y compris
  pendant l'extraction des questions des sources ou l'enrichissement, le job
  restait « running » et bloquait `nemo course archive`, alors que la commande
  annonçait une génération reprenable. Le job et son run passent à
  « interrompu », et le manifeste garde l'opération IA et ses étapes validées
  pour `nemo digest runs list`. L'appel au fournisseur n'attend plus sa réponse
  pour s'arrêter : un fournisseur qui ne répond pas ne fait plus dépasser les
  dix secondes de grâce. La commande nomme `nemo digest resume <run>` au lieu
  d'afficher une défaillance du fournisseur, et le processus attend que ce
  conseil soit écrit avant de quitter. Après l'arrêt ou l'échec d'une reprise,
  le conseil nomme le run de la nouvelle tentative, le seul que la reprise
  suivante retrouve.
- Un arrêt confirmé pendant `nemo questions generate` laissait l'opération IA
  « running » (visible dans `nemo ai list`), sans manifeste, quand le
  fournisseur ne répondait pas. L'opération passe à « interrompu » et le
  manifeste de la génération est écrit avec l'état `interrupted`. Après cet
  arrêt, `nemo questions generate` et `nemo topics suggest` nomment la commande
  à relancer, attendent que ce conseil soit écrit avant de quitter et rendent le
  code 130, comme le digest et la compaction.
- Une réponse HTTP 529 (« overloaded_error » d'Anthropic) n'était ni
  réessayée ni éligible au profil de repli, et s'affichait « HTTP 529 — erreur
  HTTP 529 ». Elle est traitée comme un HTTP 503 : nouvelles tentatives, repli,
  pause du profil et message « fournisseur surchargé temporairement ».
- `nemo ai show` refusait la référence courte que `nemo ai list` affiche
  (« identifiant d'opération IA invalide ») et n'acceptait que l'identifiant
  complet. Il accepte la référence courte ou un préfixe d'au moins quatre
  caractères, et liste les opérations en cause quand la référence est ambiguë.
- `nemo questions generate --max-questions 0` (ou au-delà de 500) démarrait la
  génération puis échouait avec « requête LLM invalide : max_questions… ». La
  valeur est refusée dès la lecture des arguments, avec un message qui nomme
  l'option.
- Un second Ctrl+C pendant la question « Quitter Nemo ? » ne forçait pas
  l'arrêt : le processus restait bloqué, la question gardant le verrou de la
  sortie d'erreur que l'avis d'arrêt forcé attend. L'arrêt forcé aboutit, comme
  pendant l'attente de fin.
- `nemo quiz`, `nemo quiz show`, `nemo quiz sessions` et `nemo stats` écrivaient
  les pourcentages avec un point (« 100.00% »). Ils s'écrivent avec la virgule
  et une espace insécable avant le signe (« 100,00 % »).
- `nemo quiz --answer` avec une clé inconnue échouait avec l'identifiant de la
  question et laissait une session vide sans le dire. Les réponses sont
  vérifiées avant d'en enregistrer une ; le message donne le numéro de la
  question, les clés acceptées et les commandes `nemo quiz resume` et
  `nemo quiz abandon`.
- `nemo quiz --answer` avec trop de réponses, ou avec plusieurs options pour une
  question à choix unique (`a,b`) ou une option répétée (`a,a`), échouait en
  laissant une session en cours que personne n'avait voulue ; l'erreur citait
  l'identifiant interne de la question. Ces réponses sont refusées avant la
  première, avec le numéro de la question et les clés acceptées, et la session
  créée par la commande est abandonnée. Pour `nemo quiz resume`, la session
  reste ouverte et le message donne les commandes `nemo quiz resume` et
  `nemo quiz abandon`.
- `nemo questions new` et `nemo questions revise` refusaient toute règle
  d'un QCM par la même phrase (« doivent rester des QCM corrigibles »). Le
  message dit maintenant la règle en cause : nombre d'options correctes
  trouvées pour le type, clés `true` et `false`, nombre d'options, notion
  manquante ou réponse attendue libre.
- Les preuves d'une question rédigée acceptaient une page 0, un intervalle
  inversé ou vide, une page mêlée à un intervalle audio, ou un extrait sans
  position, contrairement au schéma `question-input` et à la documentation ;
  `nemo questions show` affichait ensuite « page 0 » ou « position invalide ».
  Une nouvelle preuve désigne une page à partir de 1 ou un intervalle dont la
  fin suit le début ; l'extrait seul reste permis pour les questions extraites
  d'une source. Les questions déjà enregistrées restent lisibles.
- Le schéma `digest-review-snapshot.schema.json` refusait `correct_and_approve`
  dans `last_action`, valeur que Nemo écrit après `nemo iter correct` : il
  l'accepte, et un test garde le schéma aligné sur les valeurs écrites.
- `nemo digest resume` et `nemo digest run --resume` se terminaient par
  « Contexte non mis à jour : conflit : la limite des jobs doit être comprise
  entre 1 et 100 » : la séance du run n'était jamais sélectionnée après la
  reprise d'un run échoué ou interrompu. Elle l'est maintenant.
- Sur une fenêtre de 32 000 jetons, `nemo digest plan` et `nemo digest run`
  échouaient avec « stratégie IA invalide » : le budget d'une unité était plafonné
  sous les consignes fixes du Digest. Le plafond est désormais la fenêtre
  d'entrée sûre du modèle. Quand la fenêtre est trop petite pour laisser de
  la place au contenu (consignes fixes qui la remplissent, ou unité de
  quelques octets seulement), les commandes échouent avant de planifier des
  milliers d'unités, même quand toutes les sources sont courtes : le message
  donne la taille des consignes et, quand un regroupement d'essai en trouve
  une, une fenêtre vérifiée pour ce contenu (pas forcément la plus petite),
  et nomme `nemo config providers set-model-limits` et l'option `--provider`. Le seuil
  est une place d'au moins le quart du budget d'entrée Map (128 jetons au
  minimum) : une fenêtre qui le passe peut encore produire beaucoup d'unités,
  et `nemo digest plan` compte ses appels et la taille envoyée, que `nemo digest run`
  signale puis soumet à ton accord au-delà des seuils `workload.*`.
- `nemo digest runs show <run>` sur un run échoué, interrompu ou arrêté de
  force (second Ctrl+C) répondait par une erreur de persistance qui nommait un
  chemin absolu. Il affiche maintenant l'état du job, l'opération IA et les
  étapes validées ; pour un run arrêté avant l'écriture de son manifeste, il le
  dit et propose `nemo digest resume <run>`. Pour un run déjà
  repris ou abandonné, il répond que ce run n'est plus à relire (avec son état)
  et renvoie à `nemo digest runs list`, au lieu d'afficher l'erreur système.
- Après une réponse Reduce toujours tronquée, qui fait baisser le fan-in du
  niveau, une reprise renvoyait toute l'échelle de requêtes tronquées avant de
  replanifier de nouveau, et les payait une seconde fois. Le fan-in retenu est
  enregistré avec les checkpoints de l'opération et la reprise repart de lui.
- Sur un cours de texte long, la génération des questions sources pouvait
  échouer après le Digest (« stratégie IA invalide : … identifiants non vides,
  uniques et nouveaux ») : deux extraits aux plages qui se chevauchent se
  découpaient en une même moitié, dont l'identifiant était refusé comme doublon.
  Une moitié identique à une moitié déjà planifiée est maintenant reconnue
  comme déjà couverte.
- `nemo compact run --recompute` interrompu ou échoué ne pouvait pas être
  repris : chaque lancement avec `--recompute` créait une nouvelle opération et
  perdait les appels déjà payés, alors que la relance sans `--recompute` ne
  trouvait plus rien à compacter. `--recompute` reprend maintenant l'opération
  incomplète de mêmes entrées, et ne recalcule dans une nouvelle opération
  qu'une fois la précédente terminée. Après un Ctrl+C confirmé, la commande
  nomme la reprise, comme `nemo digest run`, avec `--provider`, `--model`,
  `--exclude`, les options OCR et `--recompute` de l'exécution interrompue :
  sans eux, la relance visait une autre opération.
- `nemo digest resume` après un changement des limites du profil
  (`nemo config providers set-model-limits`) replanifiait tout et renvoyait
  chaque requête sans le dire, alors que la fiche annonçait « étapes validées
  non rejouées ». Quand aucune étape validée n'est réutilisable, le titre et la
  fiche disent que les étapes ont été rejouées et pourquoi (disposition
  `resumed_replayed` en JSON).
- `nemo digest runs show` affichait les étapes validées dans le tableau
  générique clé-valeur : des clés coupées au milieu et plus de 600 lignes pour
  un run avec Reduce. Elles forment maintenant un tableau compact (étape,
  profil, modèle, jetons), une ligne par étape ; `--json` garde tout.
- `nemo config asr show`, `config asr local show`, `config asr remote show` et
  `config asr engine show` affichaient le document JSON dans un tableau
  « Champ / Valeur » aux clés anglaises coupées (`default model`,
  `engines[0].qualification`). Ils affichent maintenant des groupes en français
  (moteur, modèle, format, installé oui ou non, chemin, problème et commande
  qui le corrige) ; `--json` garde tous ses champs.
- Un outil lancé par FFmpeg ou Whisper qui laissait un processus derrière lui
  gardait ses flux ouverts, et Ctrl+C restait suspendu tant que ce processus
  vivait. L'attente des flux est bornée comme pour les outils PDF : deux
  secondes de grâce, puis le groupe du processus est terminé, puis les flux
  sont abandonnés avec une erreur qui nomme l'outil. Un arrêt demandé ne
  l'attend jamais.
- Les tailles de fichier (`1,5 Mio`) et la couverture d'une transcription
  récupérée (`87,5 %`) s'écrivent avec la virgule du français, et les derniers
  messages au vouvoiement (revue itérative, thèmes PDF, noms invalides) passent
  au tutoiement.
- Un terminal annoncé `TERM=dumb` ne reçoit plus de notification par séquence
  d'écran, même quand une variable d'un terminal graphique traîne dans
  l'environnement.
- Le fichier de valeurs par défaut livré portait deux copies des réglages du
  moteur IA, `ai` et l'ancien bloc `llm`, que personne ne lisait : modifier
  `llm` n'avait aucun effet. Le bloc `llm` est retiré du fichier livré et du
  schéma ; un fichier installé qui le contient encore est lu (`ai` fait foi,
  `llm` seul est migré vers `ai`). Le schéma contrôle aussi la forme de
  `app.timezone` et de l'empreinte `ai.tokenizer.sha256`.
- Une clé de ressource pouvait porter un nom réservé par Windows (`con`,
  `aux`, `com1`) ou finir par un point ; elle est maintenant refusée.
- `nemo deps upgrade` (aujourd'hui `nemo deps tools upgrade`) conseillait
  `nemo deps tools install --all` quand la compilation de whisper-cli manquait
  de CMake ou d'un compilateur : le message nomme les prérequis et renvoie vers
  `nemo deps list`.
- Les outils lancés par Nemo (FFmpeg, Whisper, outils PDF, gestionnaires de
  paquets) héritaient de tout l'environnement, clés d'API des fournisseurs
  comprises. Les variables dont le nom finit par `_API_KEY`, `_APIKEY`,
  `_SECRET_KEY` ou `_SECRET_ACCESS_KEY`, et la variable d'identifiant d'un
  profil lue par Nemo, ne leur sont plus transmises, pas plus qu'aux
  commandes de notification du système ; le reste de l'environnement
  (`PATH`, `HOME`, CUDA, proxys) est inchangé.
- Le message de progression du chargement du modèle faster-whisper et
  l'avertissement sur une position audio hors durée écrivaient les secondes
  avec un point décimal ; ils utilisent la virgule, comme le reste de
  l'interface.
- Quand la réinstallation d'un outil dans la même version échouait au dernier
  moment, à l'écriture de son `current.json`, le contenu neuf, jamais vérifié,
  restait actif. L'ancienne copie reprend maintenant sa place et la commande
  signale l'échec.
- `nemo ai usage --days` avec une durée démesurée (par exemple `4000000000`)
  faisait planter Nemo. La commande refuse maintenant la valeur et indique de
  choisir une durée plus courte.
- `nemo config providers set-runtime` acceptait des limites (`--tpm`,
  `--cooldown-max-seconds`) trop grandes pour le fichier des fournisseurs :
  il devenait illisible et il fallait l'éditer à la main. Ces valeurs sont
  maintenant refusées avant toute écriture.
- Deux exports du même document ne donnaient pas le même PDF : Typst y
  inscrivait la date et l'heure du moment, ou celle de la variable
  `SOURCE_DATE_EPOCH` de ton environnement. Le PDF porte maintenant la date du
  run digest qui a produit son contenu (à défaut, celle de la séance) et le
  même document donne le même fichier, octet pour octet.
- `nemo build` sans Typst installé répondait « lecture de la version Typst
  depuis typst : No such file or directory ». Le message dit maintenant que
  Typst est introuvable et indique `nemo deps tools install typst` (en 0.5.2 :
  `nemo deps install typst`), avec `nemo doctor` pour voir l'état.
- `nemo build` lançait un Typst trop ancien trouvé dans le `PATH` et finissait
  sur une erreur brute de compilation. La version minimale (0.14.0) est
  maintenant contrôlée avant toute compilation, et le message indique
  `nemo deps tools install typst`.
- Dans une carte du PDF, tout texte contenant « : » était coupé au premier
  « : » et sa première partie passait en gras, même quand c'était le début
  d'une phrase ; l'espace avant les deux-points disparaissait. Seul un
  libellé court d'une ligne, sans ponctuation de phrase, est maintenant mis en
  gras, et le séparateur est conservé tel qu'il est écrit (le kit de templates
  suit la même règle).
- Les PDF étaient déclarés en anglais et sans titre. Ils portent maintenant la
  langue française et le titre du document dans leurs propriétés, ce qui aide
  les lecteurs d'écran et l'affichage du titre.
- Le PDF de démonstration (`nemo pdf theme demo`, aujourd'hui
  `nemo config pdf theme demo`) et la validation d'un thème
  (`nemo pdf theme validate`, aujourd'hui `nemo config pdf theme validate`) ne
  couvraient que 19 des 33 catégories ; un thème personnalisé n'était jamais
  vérifié sur les 14 autres (principe, théorème ou loi, algorithme, piège
  courant...). Le jeu de démonstration contient maintenant un élément par
  catégorie, et la documentation des profils liste les 33 identifiants.
- `nemo build` : une catégorie inconnue ou absente, ou une sélection vide,
  donnait un message sans issue. Il nomme maintenant `nemo build
  list-elements` pour voir les catégories disponibles, et `nemo review <run>
  approve <item-id>` quand aucun élément n'est approuvé. Exclure avec
  `--exclude` une catégorie que le digest ne contient pas n'est plus une
  erreur : le résultat est celui qu'on voulait.
- `nemo build` et `nemo build list-elements` sur une séance sans digest
  répondaient « run digest introuvable » avec l'identifiant de la séance. Le
  message nomme maintenant la séance, propose `nemo digest run` pour générer le
  digest et `nemo digest runs list` pour voir les runs existants.
- `nemo build list-builds` échouait en entier dès qu'un seul enregistrement du
  catalogue était illisible, de schéma inconnu ou un lien symbolique. Les
  autres builds sont listés ; chaque fichier écarté est signalé avec son
  chemin, et le message dit de le supprimer s'il est abîmé.
- Quand le PDF ou son manifeste existe déjà, `nemo build` dit désormais comment
  s'en sortir : choisir un autre nom avec `--output`, ou supprimer le fichier
  et son manifeste `.manifest.json`. `nemo history restore` donne la même
  issue avec `--to`.
- Un mot très long sans espace ni `/` ni `-` (hachage, chaîne en base64)
  sortait de la carte et de la page dans un PDF, et le texte au-delà du bord
  était perdu. Ces mots se coupent maintenant en fin de ligne, sauf dans les
  blocs de code (commande clé, expression LaTeX) dont le texte reste exact et
  se copie sans caractère invisible.
- `nemo pdf theme list` (aujourd'hui `nemo config pdf theme list`) échouait
  entièrement, sans nommer le dossier fautif, dès que le répertoire des thèmes
  contenait un dossier parasite (`.git`, nom avec espace) ou un lien
  symbolique. Les thèmes valides sont listés ; les dossiers cachés sont ignorés
  et les autres entrées écartées sont signalées avec leur chemin (et dans la
  clé `ignored` en JSON).
- `nemo pdf theme validate` et `theme demo` (aujourd'hui
  `nemo config pdf theme validate` et `theme demo`) avec un nom de thème
  inexistant affichaient une erreur système brute (« lecture des métadonnées…
  No such file or directory »). Nemo dit maintenant que le thème est introuvable
  et propose `nemo config pdf theme list` et `nemo config pdf theme init <nom>`.
- `nemo build --output Cours.PDF` était refusé : l'extension `.pdf` n'était
  acceptée qu'en minuscules, alors que Windows et macOS ne distinguent pas la
  casse. `.PDF`, `.Pdf` (et `.TYP` avec `--format typst`) sont acceptés.
- Un titre, un contenu ou une formule contenant des caractères qu'aucune police
  fournie ne couvre (chinois, japonais, coréen, devanagari, emoji composés)
  donnait un PDF avec des cases vides, et `nemo build` annonçait quand même
  « PDF créé ». Nemo contrôle maintenant le texte avant la compilation et
  refuse le PDF en listant les caractères (point de code), l'élément concerné
  et la commande qui corrige ; une police du dossier `assets/` d'un thème qui
  les couvre lève le refus. Les collections `.ttc` et `.otc` sont lues et
  acceptées comme les autres polices, le texte d'origine que le gabarit affiche
  dans `glossary_table` est contrôlé aussi, et un fichier de police illisible
  n'annule jamais le contrôle : il est nommé dans le refus.
- Les installateurs n'installaient pas les textes de licence des polices
  intégrées (Inter, DejaVu) : ils sont désormais copiés dans le dossier
  `font-licenses`, à côté de `defaults.json`, et retirés par la désinstallation.
- Les erreurs de sélection d'un export PDF restaient vagues : « liste de
  catégories vide, mal formée ou trop longue » ne disait pas lequel des trois
  cas, « trop d'éléments » ne proposait rien, et « métadonnées invalides » ne
  nommait pas le champ. Chaque cas a maintenant son message précis et indique
  l'option ou la commande qui corrige (`--include`, `--exclude`, `--profile`,
  `nemo build list-elements`, `nemo session rename`).
- Si `state.sqlite3` disparaissait ou était vidé, la commande suivante recréait
  en silence une base vide : le vault semblait vide (« Aucune année ») alors
  que les documents étaient sur le disque. Nemo refuse maintenant d'ouvrir un
  vault qui contient des données sans sa base, dit si le fichier est introuvable
  ou vide, et indique `nemo backup list` puis
  `nemo restore <sauvegarde> --to <dossier>` (le catalogue de sauvegardes, sa
  vérification et la restauration par référence ne demandent pas la base) ;
  `nemo doctor` rapporte le même état. Seul `nemo init` crée une base. Comme
  les années et les cours n'existent que dans la base, Nemo laisse un témoin
  (`.nemo/database-created`) dès qu'elle est créée ; seul un vault dont
  l'initialisation a été interrompue avant ce moment peut encore la recréer.
- Quand la base était illisible, endommagée ou plus récente que Nemo, l'erreur
  conseillait `nemo init`, que Nemo refuse sur un vault existant, et répétait
  deux ou trois fois le texte de SQLite. Le conseil `nemo init` n'est donné que
  si le dossier n'est pas encore un vault ; sinon Nemo nomme la cause (base
  illisible : `nemo restore`, base trop récente : `nemo upgrade`, droits) une
  seule fois, en français. Les erreurs de fichier ne répètent plus leur cause.
- Les erreurs de SQLite s'affichaient telles quelles, en anglais et sans issue :
  « database is locked », « attempt to write a readonly database », « file is not
  a database », « UNIQUE constraint failed: academic_years.label ». Une seule
  traduction, partagée par le vault et par les catalogues d'usage et de registre
  de l'IA, dit maintenant la cause et la suite à donner : réessayer quand une
  autre commande écrit, rendre le fichier inscriptible, libérer de l'espace,
  restaurer une sauvegarde ou supprimer un catalogue recréable. Créer ou
  renommer une année ou un cours en doublon nomme l'élément en conflit et
  renvoie vers `nemo year list` ou `nemo course list`.
- `nemo restore --to` acceptait une destination à l'intérieur d'un vault : le
  vault restauré était alors recopié en entier par chaque sauvegarde suivante.
  La destination ne peut plus se trouver dans un vault.
- Un arrêt brutal pendant `nemo backup` laissait un dossier de sauvegarde à
  moitié rempli, listé « Invalide » avec une cause répétée et sans moyen de s'en
  défaire. La sauvegarde se construit maintenant dans un dossier provisoire,
  publié d'un seul renommage ; la sauvegarde suivante retire les dossiers
  provisoires abandonnés, et `nemo backup list` indique quoi faire d'un dossier
  sans `manifest.json`.
- Fusionner deux notions (`nemo topics merge`) rendait invisibles les questions
  qui citaient la notion absorbée : le tirage de `nemo quiz --topic`, les
  statistiques par notion et la révision cherchaient une notion supprimée. Les
  contenus de questions restant immuables, la fusion enregistre maintenant une
  redirection (migration SQLite 17) que toutes les lectures appliquent, y
  compris après plusieurs fusions successives ; une révision qui cite encore une
  notion absorbée est acceptée et rattachée à la notion conservée. Un package
  d'avant la fusion importé ensuite ne recrée pas la notion absorbée : ses liens
  et sa parenté visent la notion conservée.
- `nemo backup` copiait les fichiers du vault puis la base : un import lancé
  entre les deux donnait une sauvegarde dont la base citait des originaux
  absents, que `backup verify` et `restore` annonçaient pourtant comme valide.
  La base est maintenant prise avant les fichiers, et la création contrôle que
  chaque original cité par la base figure dans la sauvegarde (hors médias
  exclus) : un original présent dans le vault mais absent de la copie fait
  échouer la sauvegarde en disant de relancer `nemo backup`. Un original déjà
  perdu dans le vault lui-même ne bloque rien : la sauvegarde le reproduit et
  `backup`, `backup verify` et `restore` listent les documents concernés en
  avertissement.
- La validation d'une sauvegarde par `nemo restore` (essai à blanc compris)
  copiait la base du vault dans un dossier temporaire lisible par les autres
  comptes de la machine. Ce dossier est maintenant privé (droits 0700) et la
  copie aussi (0600).
- Deux commandes d'IA lancées ensemble à la toute première utilisation pouvaient
  échouer sur « base occupée » parce que le passage de `runtime.sqlite3` (et du
  catalogue d'usage) en mode WAL n'attendait pas l'autre processus. Ce passage
  réessaie maintenant pendant quelques secondes.
- Deux `nemo iter start` simultanés faisaient échouer le second sur une erreur
  SQL brute (« UNIQUE constraint failed »). Il reçoit maintenant le message
  habituel, qui indique de reprendre l'itération avec `nemo iter resume` ou de
  l'annuler avec `nemo iter cancel`, et les trois démarrages de revue (digest,
  notions, questions) tutoient et nomment ces commandes.
- Un document dont l'original avait été supprimé à la main restait coincé dans
  le catalogue : `nemo doc remove` échouait sur une erreur système brute et
  `nemo doctor` ne disait rien. Le retrait archive maintenant le document
  quand son fichier a disparu (il refuse toujours un fichier présent mais
  modifié), et `nemo doctor` liste les documents actifs sans original avec la
  commande qui les retire.
- Deux `nemo iter choose` lancés en même temps sur la même itération : celui
  qui perdait recevait un message au vouvoiement (« rechargez son état
  courant ») sans commande. Il dit maintenant qu'une autre commande a modifié
  l'itération, de vérifier son état avec `nemo iter show` et de relancer ton
  choix.
- Deux actions de `nemo review` lancées en même temps sur le même run : la
  seconde échouait sur une erreur de persistance brute (« artefact digest
  immuable … existe déjà »). Nemo explique maintenant que la revue a été
  modifiée par une autre commande, que ta décision n'est pas appliquée, et de
  consulter l'état avec `nemo review <run>` avant de recommencer.
- `nemo backup` recopiait en 0644 les fichiers privés du vault (prompts
  complets des opérations IA, journaux de run, manifeste) et créait ses
  dossiers en 0755, et `nemo restore` produisait aussi des fichiers 0644. Les
  sauvegardes et les vaults restaurés sont maintenant privés sous Unix :
  dossiers en 0700, fichiers en 0600.
- Le vault et les dossiers d'état de Nemo suivaient l'umask : originaux,
  extractions, transcriptions, digests, `nemo-vault.toml`, `state.sqlite3` et
  PDF construits étaient en 0644 (dossiers en 0755), lisibles par un autre
  compte d'une machine partagée. Ce que Nemo crée dans le vault, dans ses
  dossiers de travail et ses caches est maintenant privé sous Unix (dossiers en
  0700, fichiers en 0600), par un seul mécanisme de `nemo-fs` ; les modèles et
  outils téléchargés ou dépaquetés gardent les droits de leur archive, mais
  leurs dossiers sont en 0700, ce qui les protège. Une seule règle vaut aussi
  pour les sorties dont tu choisis le chemin (export en `.nemo-pack`, en ZIP
  ou en dossier, PDF, extraction, transcription) : Nemo les écrit en privé
  (fichiers en 0600, dossiers qu'il crée en 0700), sans suivre ton umask ;
  pour les partager avec un autre compte, change leurs droits toi-même.
  Un vault existant n'est pas modifié en silence : `nemo doctor` signale
  les dossiers et fichiers lisibles par d'autres comptes (examen borné, avec la
  mention d'une vérification partielle sur un très gros vault) et donne la
  commande qui corrige, par exemple `chmod -R go-rwx <vault>`.
- `nemo quiz web` et `nemo ingest add --upload` ne s'arrêtaient pas à
  l'échéance tant qu'un appareil du réseau local gardait une requête à moitié
  envoyée (en-têtes inachevés, corps annoncé mais jamais terminé) : une
  personne sans jeton pouvait les garder en vie. Les serveurs coupent
  maintenant une requête dont les en-têtes n'arrivent pas en 10 secondes,
  refusent (408) une réponse de quiz dont le corps n'arrive pas en entier, et
  n'attendent plus que 5 secondes les connexions restantes après l'arrêt.
- Après un Ctrl+C confirmé, `nemo quiz web` quittait avant d'afficher
  « Quiz non terminé : reprends-le avec `nemo quiz resume …` ». La commande
  reste active jusqu'à ce message. Quand la session n'est plus en cours et n'a
  pas de note, Nemo écrit « Session abandonnée. » ou « Session terminée sans
  note. » au lieu de l'anglais « Session close. ».
- Sans réseau privé, `nemo ingest add --upload` et `nemo quiz web --lan`
  répétaient l'erreur système deux fois, en anglais, sans dire quoi faire. Nemo
  l'affiche une seule fois, et un ordinateur sans réseau local reçoit un
  message dédié : se connecter à un réseau, ou lancer `nemo quiz web` sans
  `--lan` / `nemo ingest add --upload --upload-tunnel`. Le message « aucun
  fichier n'a été reçu » nomme maintenant la commande à relancer.
- `nemo ingest add --upload` acceptait un nom de fichier fait d'espaces ou de
  caractères invisibles (espace insécable, espace de largeur nulle) : le
  navigateur annonçait « Fichier reçu », puis l'import échouait sur un nom
  vide. Le serveur refuse ce nom dès l'envoi (« Nom de fichier invalide »).
- Pages web du quiz et de l'import : une coupure du Wi-Fi affichait le message
  brut du navigateur (« Failed to fetch ») et masquait le quiz, et recharger la
  page était impossible puisque le jeton avait quitté l'adresse. La page garde le
  quiz affiché avec un message français et un bouton « Réessayer », et conserve
  le lien dans le stockage de session de l'onglet (jamais dans l'adresse ni
  l'historique), donc un rechargement ne demande plus de rescanner le QR code.
  Si la coupure survient juste après l'envoi d'une réponse du quiz, la page dit
  que la réponse a peut-être été enregistrée et que, après la dernière
  question, le score est dans le terminal ; celle de l'import dit que la
  commande Nemo a pu s'arrêter.
- Quiz web : envoyer deux fois la même question (second onglet ou second
  appareil) répondait « n'accepte plus de réponse » alors que la session
  continuait, et la page se masquait. Le serveur distingue « question déjà
  répondue » de « session terminée », et la page relit l'état au lieu de tout
  masquer. Le message « Choisis une réponse » ne reste plus affiché pendant le
  retour sur la réponse suivante, et une option sans espace (adresse, formule)
  passe à la ligne au lieu d'élargir la page.
- Page d'import web : après un échec d'envoi, choisir de nouveau le même fichier
  ne faisait rien (le navigateur n'émet pas d'événement pour un fichier
  identique), et le message de coupure demandait un nouveau lien alors que le
  même lien reste valable. Le champ est vidé après l'échec, le message dit de
  choisir de nouveau le fichier et nomme `nemo ingest add --upload --source <type>`
  pour un lien expiré ou incomplet.
- Quiz web : les pourcentages s'affichaient avec un point décimal (« 33.3 % »)
  et un pluriel approximatif (« bonne(s) réponse(s) »), à la différence du
  terminal (« 33,33 % »). La page écrit maintenant « 33,33 % » avec la virgule
  décimale et accorde « bonne réponse » / « bonnes réponses » ; la page
  d'import affiche aussi ses tailles avec la virgule (« 69,6 Mio »).
- Quiz web : après une réponse incorrecte, la page n'indiquait jamais quelle
  était la bonne réponse, alors que le serveur la renvoyait. Les bonnes
  options sont maintenant marquées (« Bonne réponse »), le choix erroné aussi,
  et les cases sont figées ; la correction de la dernière question reste
  visible au-dessus du score.
- `nemo ingest add --upload --upload-tunnel` lançait `cloudflared`, un outil
  tiers exposé au réseau, en lui laissant toutes les clés d'API de
  l'environnement (`OPENAI_API_KEY`, variables des profils d'IA). Elles ne lui
  sont plus transmises. Le même retrait s'applique à l'installateur de
  `nemo update`, à l'éditeur de `nemo transcript edit`, à Git (`nemo history`)
  et à l'ouverture de fichiers (`nemo open`) : aucun de ces programmes n'en a
  besoin.
- `nemo quiz web --answer a` acceptait `--answer` sans rien en faire : le
  serveur démarrait et aucune réponse n'était enregistrée. `--answer` n'existe
  plus que pour `nemo quiz` et `nemo quiz resume` (il disparaît de l'aide des
  autres sous-commandes), et `nemo quiz --answer a web` est refusé avant de
  créer la session, avec un message qui dit que les réponses se donnent dans le
  navigateur.
- Quiz web : une réponse dont la durée était absurde (plus de 9 × 10¹⁸ ms) ou
  toute erreur de stockage ou de verrou répondait « La réponse ne correspond
  pas à la question attendue », ce qui était faux. La durée est plafonnée à
  24 heures et seules les erreurs qui tiennent à la réponse elle-même gardent ce
  message ; une erreur interne répond « Opération impossible pour cette
  session ».
- `nemo ingest add --upload` : après un Ctrl+C confirmé, Nemo pouvait sortir
  avant d'afficher « aucun fichier n'a été reçu » et la commande à relancer.
  Il attend maintenant d'avoir écrit ce message, puis sort avec le code 130.
- Une année dont le libellé donne un nom réservé par Windows (`Aux`, `Con`,
  `Nul`, `Com1`…) créait un dossier `academic-years/aux/` que `nemo export`
  refusait ensuite pour toujours, en conseillant de renommer un dossier géré
  par Nemo. Le dossier d'une telle année reçoit maintenant sa référence courte
  (`aux-01a2`), un dossier déjà créé sous l'ancien nom est réutilisé pour que
  l'année ne soit jamais coupée en deux, et l'export d'un vault qui contient
  déjà un tel dossier le range sous un nom portable dans le package.
- `nemo import inspect` et `nemo import verify` refusaient un package atteint
  par un lien symbolique alors que `nemo import plan` l'acceptait ; les trois
  résolvent maintenant le lien.
- Un fichier qui n'est pas un package, vide, altéré ou incomplet affichait le
  message en anglais de la bibliothèque de compression sous l'étiquette
  « tronqué ». Nemo dit maintenant en français lequel des cas se présente :
  pas un package, fichier vide, contenu altéré, package incomplet ou fenêtre
  de compression refusée.
- Importer une séance (ou un cours qui en contient une) vers un cours alors
  qu'elle existe déjà dans un autre cours du vault était refusé sans nommer ce
  cours. Le message nomme le cours qui la porte et indique d'importer sans
  `--into-course` pour la compléter à sa place, ou d'exclure la séance avec
  `--only`.
- `nemo import plan` vérifiait et extrayait tout le package avant de signaler
  une destination fautive (`--into-course` inconnu, `--into-year` avec un
  document…). Les options de destination sont contrôlées avant l'extraction.
- Un nom de cours, d'année ou de document venu d'un package pouvait contenir un
  saut de ligne et forger de fausses lignes dans le plan d'import
  (« Déjà présent »…). Les retours à la ligne et caractères de contrôle de ces
  noms deviennent des espaces dans le compte rendu.
- Un package fabriqué à la main dont deux cours d'une année portaient le même
  dossier (ou deux notions du même nom simplifié, deux documents de même
  empreinte…) passait le plan, copiait ses fichiers, puis échouait à
  l'application avec le texte SQL anglais brut. Le plan refuse maintenant ce
  package en français, et une erreur d'application dit en français que rien
  n'a été importé et propose `nemo import abandon <plan>` pour retirer le plan
  resté « Planifié ».
- `nemo export document` et les exports de cours ou d'année acceptaient un
  document dont l'original avait été modifié à la main : le package était
  « exporté » et `nemo import verify` l'acceptait, mais l'import le refusait
  chez le destinataire. L'export refuse maintenant ce document en le nommant,
  et `nemo import verify` contrôle que chaque original correspond à sa fiche.
- Les exports de documents (ZIP ou dossier) et la vérification des chemins
  d'un package ne distinguaient pas les noms qui ne diffèrent que par la forme
  des accents (`é` composé ou décomposé) : sur macOS, l'un remplaçait l'autre.
  Ces noms sont désormais traités comme identiques (suffixe ` (2)` à
  l'export, refus à l'import).
- Un nom de document comme `COM¹.pdf` ou `LPT²` (chiffres en exposant), que
  Windows réserve, était exporté sans protection. Il reçoit maintenant le
  même préfixe `_` que `COM1` ou `NUL`.
- `nemo export --force` vers une archive ZIP, un dossier ou un package déjà
  présent échouait sous Windows par « accès refusé » si le fichier était ouvert
  un instant dans l'explorateur, une visionneuse ou l'antivirus. Le
  remplacement est rejoué quelques fois, comme pour les autres écritures de
  Nemo, et le message demande de fermer le fichier si le blocage persiste.
- Un package chiffré dont l'en-tête avait été altéré affichait « phrase secrète
  incorrecte » même avec la bonne phrase. Le chiffrement ne distingue pas les
  deux cas : le message dit maintenant « phrase incorrecte ou en-tête altéré »
  et propose de comparer le code de contrôle avec `--expect`.
- Un `nemo ingest add` ou un `nemo import apply` tué en pleine copie (kill -9,
  coupure de courant) laissait dans le dossier du document un fichier caché
  `.nemo-….partial` de plusieurs centaines de Mo, que rien ne retirait ni ne
  signalait. Les fichiers partiels de Nemo portent un nom reconnaissable et
  restent verrouillés tant que leur auteur vit : la commande suivante retire
  ceux dont l'auteur n'existe plus et qui n'ont pas été écrits depuis une
  minute, et `nemo doctor` indique ce qui a été retiré (contrôle
  `crash_leftovers`).
- Un `nemo export` tué en cours d'écriture laissait un fichier caché
  `.nemo-pack-….partial` dans le dossier de sortie, même après un export réussi
  ensuite dans ce dossier. L'export suivant le retire s'il est abandonné, et
  garde celui d'un export encore en cours.
- La génération d'un PDF tuée en cours de compilation (kill -9) laissait le
  dossier de compilation (polices, sources) dans le dossier temporaire du
  système, ainsi qu'un PDF et un manifeste provisoires vides dans le dossier de
  sortie. Tout vit maintenant dans un dossier de travail verrouillé du dossier
  de données de Nemo (`work/build`), retiré à la fin et balayé par la commande
  suivante ; `nemo doctor` le compte. Le PDF provisoire reste privé (0600).
  Typst, lancé dans son propre groupe de processus, n'est pas arrêté par un
  kill -9 de Nemo : il se termine seul.
- Après un premier Ctrl+C confirmé puis un second (arrêt forcé) pendant la
  compilation d'un PDF, le dossier de compilation (polices, quelques Mio)
  restait dans le dossier temporaire du système. Il est retiré avant la sortie.
- `nemo ingest add --upload` tué (kill -9) laissait le dossier de réception, avec
  le fichier partiel (jusqu'à 512 Mio), dans le dossier temporaire du système,
  souvent en mémoire, sans que rien le retire. La réception se fait maintenant
  sous `.nemo/work/upload/` du vault, dans un dossier verrouillé que la commande
  suivante balaie. Un fichier reçu conservé après un échec est déplacé hors de
  ce dossier de travail.
- Une extraction PDF, une normalisation audio ou une transcription qui échouait
  ou était annulée laissait un dossier `run-…` vide sous `derived/`. L'extraction
  PDF ne crée plus son dossier avant d'écrire, et les trois commandes retirent
  le dossier s'il est resté vide.
- Un nom de cours ou de notion sans lettre latine (japonais, grec, cyrillique,
  symboles) ou qui se simplifie comme un autre (`C++` et `C#`) recevait le même
  dossier `cours` : le second échouait sur une contrainte SQLite, et pour une
  notion l'erreur accusait à tort l'autre notion. Dans ces cas, ou quand le
  nom simplifié est déjà pris ou réservé par Windows (`aux`, `com1`…), le slug
  reçoit la référence courte (`cours-01a2…`, `notion-01a2…`), à la création
  comme au renommage ; les dossiers existants ne sont pas renommés. Deux
  cours de la même année ne peuvent pas porter le même nom (casse ignorée) :
  l'erreur cite `nemo course list` et `nemo course rename`. Une
  collision de nom, de slug ou d'alias entre deux notions dit maintenant lequel
  des trois est en cause.
- Le slug d'un cours, repris en entier dans chaque chemin de ses documents,
  pouvait atteindre 120 caractères et dépasser la limite de 260 caractères de
  Windows pour les outils externes. Il est borné à 40 caractères pour les
  nouveaux cours ; la référence courte garde le dossier unique.
- `nemo year new qq` était accepté à côté de `Qq`, alors que les deux années
  partagent le même dossier, puis aucune des deux ne se choisissait par son
  libellé. Un libellé qui donne le même dossier qu'une autre année (casse,
  ponctuation : `2025/2026` et `2025-2026`) est refusé, y compris à l'import
  d'une année. Pour les années déjà créées, le libellé exact l'emporte, la
  plus récente de deux années au même dossier reçoit sa référence courte pour
  ses nouveaux fichiers, et l'erreur d'ambiguïté donne la référence courte de
  chaque année.
- Un préfixe d'identifiant de 9 à 16 caractères (`01a29cf0-6b57`) n'était
  jamais reconnu, alors que 8 et 17 caractères l'étaient : il est accepté comme
  préfixe de l'UUID aussi bien que comme début de la référence courte.
- L'erreur « référence ambiguë » affichait la liste Rust (crochets et guillemets)
  et ne disait pas quoi faire. Elle liste maintenant un candidat par ligne et
  indique la correction : `nemo context use <cours>` ou `--course <réf>` quand
  le cours vient du contexte, la référence courte d'un des candidats sinon.
- Les références par nom (année, cours, séance, notion, ressource)
  n'ignoraient la casse que pour les lettres ASCII : `nemo course show économie`
  ne trouvait pas « Économie ». Elles ignorent maintenant la casse, les accents
  et les ligatures, de la même façon pour les alias de notions : « équations »
  n'est plus accepté comme alias d'une notion quand « equations » en est déjà un,
  et renommer « Équation » en « équation » ne garde plus l'ancien nom comme
  alias. Quand plusieurs noms correspondent, le nom exactement saisi l'emporte
  (`Algebre` désigne le cours « Algebre », pas « Algèbre »).
- Un nom de fichier aux accents décomposés (celui de macOS : « e » suivi de
  l'accent) n'était trouvé par aucune recherche de documents ; il l'est
  maintenant, que la requête soit saisie avec ou sans accent.
- La recherche dans le texte des documents (`nemo search --type content`) ne
  trouvait jamais « cœur », « œuvre », « Straße » ni « København », pas même
  saisis tels quels. Le texte est maintenant indexé avec ces mots repliés ;
  `nemo index rebuild` complète l'index d'un coffre existant.
- Un seul original manquant ou illisible faisait échouer tout `nemo index rebuild`
  sans nommer le document, et les suivants n'étaient pas indexés. Les autres
  documents sont indexés, et le compte rendu liste ceux qui ne l'ont pas été avec
  la commande de vérification (`nemo doctor --full`).
- Deux packages de cours dont le nom n'a aucune lettre latine (ou est réservé
  par Windows) recevaient le même nom de fichier par défaut : la référence
  courte de l'élément exporté est ajoutée au nom.
- `nemo search` nommait mal ses erreurs : `--use 0` répondait que `--use` sans
  numéro demande un terminal, et `--limit 0` ou `--page 0` ne citaient pas
  l'option. Les trois options sont vérifiées avant la recherche, avec leur nom
  et la borne attendue. Un terme de plus de 64 caractères est refusé pour tous
  les types (il n'échouait que pour le texte), et un terme répété n'est compté
  qu'une fois, même s'il ne suit pas son doublon, au lieu de dépasser la limite
  de 16 termes.
- Un texte qui n'est pas en UTF-8 (latin-1, UTF-16) ou qui dépasse 2 Mio était
  importé sans que son contenu soit indexé, sans avertissement, et « Aucun
  résultat » conseillait `nemo index rebuild`, qui n'y change rien. L'import
  (`nemo doc add`) et `nemo index rebuild` signalent désormais que seul le nom
  est trouvé, avec la cause et quoi faire, et le conseil le dit. Les
  étiquettes internes (`text`, `exercise`...) ne sont plus indexées : chercher
  `text` ne renvoie plus tous les documents.
- `nemo search` affichait l'état d'un cours dans sa valeur interne anglaise
  (`active`, `archived`) et ne distinguait pas une séance archivée. Il affiche
  les mêmes libellés que `nemo course list` (« en cours », « archivé ») et
  marque les séances archivées.
- Chaque `nemo extract` d'un PDF ajoutait un texte à l'index sans retirer les
  précédents, et `nemo index rebuild` ne les purgeait pas : la recherche
  renvoyait autant de résultats identiques que d'extractions, textes périmés
  compris, et le texte d'un document retiré restait trouvable. Seule la
  dernière extraction (ou transcription) d'une ressource est indexée, la
  reconstruction retire les textes orphelins ou remplacés, et un document
  retiré n'est plus trouvé par son texte.
- Un lexique enregistré par un éditeur Windows gardait la marque d'ordre des
  octets (BOM) devant son premier terme, et les espaces de largeur nulle
  passaient aussi : le terme envoyé à la transcription était faux et deux
  graphies du même terme n'étaient pas dédoublonnées. Ces caractères invisibles
  sont retirés avant la comparaison et l'enregistrement, et les termes sans
  lettre ni chiffre sont ignorés, de la même façon pour le fichier `--lexicon`,
  les options de transcription, le lexique d'un cours et la relecture d'un
  transcript approuvé.
- Un titre de séance, un nom de cours, un libellé d'année ou un nom de notion
  pouvait contenir un saut de ligne, un caractère de contrôle ou un caractère
  invisible qui inverse le sens d'affichage (U+202E...), et les questions et
  suggestions de notions proposées par l'IA pouvaient en porter aussi : les
  en-têtes se coupaient sur deux lignes et un caractère nul partait dans
  l'export Anki. Ces saisies sont refusées en nommant le champ (les énoncés et
  explications gardent leurs sauts de ligne) et l'affichage retire ces
  caractères invisibles des données déjà enregistrées.
- La recherche et la résolution par nom coupaient les mots des écritures qui
  utilisent des marques combinantes (devanagari, thaï, tamoul, bengali...) :
  « हिन्दी » devenait plusieurs fragments. Ces marques restent dans leur mot.
- `nemo context set` appliquait ses options une à une : une référence introuvable
  laissait l'année déjà changée et le cours effacé, `--course` acceptait une
  séance (et `--session` un cours), et une année ou un cours contradictoire
  était accepté en silence. Nemo résout et vérifie maintenant les trois
  références ensemble (un cours de l'année demandée, une séance du cours
  demandé, un cours pour `--course`, une séance pour `--session`), refuse une
  incohérence en nommant les deux éléments, puis écrit le contexte une seule
  fois.
- `nemo topics relations` n'affichait qu'une colonne de références : ni origine,
  ni type, ni cible, et aucune commande ne retirait une relation. Le tableau
  donne maintenant la notion d'origine, le type (« est un prérequis de »,
  « fait partie de »...), la notion cible et l'origine de la relation, et la
  nouvelle commande `nemo topics unrelate <origine> <cible> --kind <type>` en
  retire une, y compris dans un cours archivé.
- La documentation des notions promettait que retirer une association reste
  possible dans un cours archivé, mais `nemo topics detach` la refusait. Le
  retrait fonctionne maintenant dans un cours archivé, et le message d'un cours
  en lecture seule indique `nemo course reopen <cours>` pour le rouvrir.
- Après 32 alias cumulés, renommer ou fusionner une notion échouait
  définitivement, car chaque renommage ajoute l'ancien nom et rien ne retirait
  un alias. Un renommage ou une fusion laisse maintenant tomber les alias les
  plus anciens au lieu d'échouer, en nommant sur stderr les alias retirés (aussi
  avec `--json`, sans toucher au document de stdout) ;
  `nemo topics alias add <notion> <alias>` et
  `nemo topics alias remove <notion> <alias>` ajoutent et retirent un alias à la
  main, et le message d'un dépassement à la saisie cite la seconde. Les alias
  déjà enregistrés sont nettoyés (caractères invisibles et sauts de ligne
  retirés) plutôt que refusés quand une notion est absorbée.
- Le fuseau horaire d'une année (`nemo year new --timezone`) était enregistré et
  affiché mais jamais utilisé : une séance créée sans date prenait la date du
  fuseau du vault. Elle prend maintenant la date du jour dans le fuseau de
  l'année de son cours ; `nemo today` garde le fuseau du vault.
- `nemo topics detach` sur une notion qui n'était pas rattachée affichait
  « association topic-séance introuvable » avec deux identifiants complets. Le
  message nomme maintenant la notion et la séance (ou la ressource) et dit qu'il
  n'y a rien à retirer.
- Une date mal saisie (`nemo session new --date 22/12/2026`, ou `--start` et
  `--end` de `nemo year new`) était refusée avec un texte anglais sans le format
  attendu, et un type de relation inconnu (`nemo topics relate --kind PartOf`)
  n'énumérait pas les valeurs possibles. Le message donne maintenant le format
  `AAAA-MM-JJ` avec un exemple, dit quand le jour n'existe pas au calendrier, et
  liste `related_to`, `prerequisite_of`, `part_of` et `contrasts_with` ; l'état
  de `nemo topics suggestions --state` liste de même ses trois valeurs.
- `nemo session new` créait sans rien dire une séance à une date hors des
  bornes de l'année du cours, ou identique (même titre, même date) à une séance
  existante. La séance est toujours créée, mais Nemo signale l'écart sur stderr
  et nomme la commande qui permet de renommer ou d'archiver la séance.
- `nemo topics suggest` et `nemo topics suggestions` n'affichaient que « notion
  existante » ou « — » quand une suggestion visait une notion déjà présente. Les
  tableaux donnent maintenant son nom et une colonne « Cible » (existante ou
  nouvelle), et `--json` ajoute `suggested_topic_name`.
- Un fuseau horaire invalide passé à `nemo year new --timezone` ou à
  `nemo init --timezone` parlait de « configuration du vault invalide » sans
  dire que la casse compte. Le message donne la valeur refusée et des exemples
  (`Europe/Paris`, `America/St_Johns`, `UTC`).
- Dans la revue des questions (`nemo iter start questions`), l'en-tête de chaque
  élément affichait la référence de la question, alors que `nemo iter choose`
  attend celle de la version : la référence affichée était refusée. Le titre
  donne maintenant la référence de la version, et l'erreur « élément de revue
  introuvable » liste les références valides.
- `nemo questions compare` et `nemo topics compare` affichaient chaque paire
  comme une chaîne JSON avec des identifiants complets. Un tableau donne
  maintenant les références courtes, la similarité, le doublon exact et le
  début des deux textes ; `--json` garde les objets et ajoute `left_label` et
  `right_label`.
- `nemo stats` affichait la version d'une question comme `v01a2ef6113718876`,
  qui ressemble à un numéro de version. L'identifiant est maintenant précédé du
  mot « version ».
- L'historique de revue d'un digest écrivait un instantané complet à chaque
  action et refusait toute lecture ou modification au-delà de 1 000 révisions
  ou de 64 Mio, en demandant d'« archiver » sans commande pour le faire. Chaque
  action n'écrit plus que les éléments modifiés, avec un instantané complet
  toutes les 50 actions ; la lecture ne dépend plus de la taille de l'historique
  et les revues déjà enregistrées restent lisibles.
- Confirmer une itération de revue d'un digest dont un élément avait été
  approuvé, rejeté ou corrigé entre-temps par `nemo review` échouait sans dire
  comment sortir de l'impasse. Le message cite maintenant `nemo iter revise`,
  `nemo iter choose <élément> defer` et `nemo iter cancel`.
- Confirmer une itération de revue de questions dont une question avait été
  révisée entre-temps échouait sur « la version v1 est obsolète » sans nommer
  la question ni la sortie, et bloquait toutes les autres approbations. Le
  message cite maintenant la question, `nemo iter choose <version> defer` et
  `nemo iter cancel`, et rien n'est appliqué tant que le blocage demeure.
- `nemo questions list` et `nemo questions compare` s'arrêtaient en silence à
  leur limite (50 et 100 questions par défaut) : les doublons au-delà n'étaient
  jamais signalés. Les deux commandes affichent maintenant « N questions
  affichées sur M » avec la manière d'obtenir le reste, et `compare` parcourt
  toute la banque (jusqu'à 2 000 questions, 500 par défaut).
- `nemo iter` affichait le type d'un élément de digest par son identifiant
  interne anglais (« definition ») et laissait des retours à la ligne et des
  tabulations dans l'extrait. Il utilise le même libellé français que
  `nemo review` et un extrait sur une seule ligne.
- Le score d'un quiz était tronqué au lieu d'être arrondi : 2 bonnes réponses
  sur 3 affichaient 66,66 % au lieu de 66,67 %.
- `nemo quiz sessions` affichait les dates au format brut avec nanosecondes,
  l'état en anglais et « pas encore terminée » pour une séance abandonnée. Les
  dates sont lisibles (AAAA-MM-JJ HH:MM UTC), l'état est en français et une
  séance abandonnée ou terminée sans note affiche « — ».
- La comparaison de formulations (`nemo questions compare`, notions voisines)
  supprimait la ponctuation et les opérateurs : « Calcule 3,5 + 2 ? » et
  « Calcule 35 - 2 ? », ou « x^2 » et « x2 », ou encore « C++ » et « C »,
  étaient déclarés « doublon exact ». Les symboles qui portent un sens restent
  des jetons distincts et la virgule décimale vaut le point.
- Démarrer une revue (`nemo iter start`) alors qu'une autre est déjà ouverte
  répondait au vouvoiement, avec l'état interne anglais (« suspended »). Le
  message est au tutoiement, dit l'état en français et nomme la commande qui
  convient : `nemo iter resume` (en pause), `nemo iter confirm --yes` (en
  attente de confirmation), `nemo iter show` puis `nemo iter choose` ou
  `nemo iter all` (en cours), ou `nemo iter cancel`.
- `nemo questions new --input` et `nemo questions revise --input` affichaient
  l'erreur anglaise de l'analyseur JSON (« missing field ») ou « No such file
  or directory (os error 2) ». Les erreurs usuelles sont dites en français
  (champ obligatoire, champ inconnu, JSON incomplet, fichier absent) et le
  message renvoie vers `nemo questions new --example`.
- Un quiz interrompu au terminal (Ctrl+C, Ctrl+D, Échap) laissait la session
  ouverte sans le dire. Nemo indique maintenant qu'elle reste en cours et
  nomme `nemo quiz resume` et `nemo quiz abandon`.
- Si l'horloge reculait après le début d'un quiz (synchronisation, changement
  d'heure, reprise d'une machine virtuelle), toute réponse suivante était
  refusée comme « hors de la fenêtre temporelle ». La réponse est datée au plus
  tôt du début de la session, et la fin d'une session n'est jamais antérieure
  à son début.
- Un digest dont un élément Map portait un `topic_ids` non vide n'était refusé
  qu'à la toute fin : tous les appels étaient payés, puis `nemo digest resume`
  rejouait les unités déjà validées et échouait à l'identique. Le refus a
  maintenant lieu à l'unité, avant son enregistrement : le run échoue dès cette
  unité et `nemo digest resume` ne rejoue que celle-là.
- Un digest dont le résultat final ne contenait aucun élément (cas que les
  consignes données au modèle permettent) échouait sans issue : le run restait
  annoncé reprenable, `nemo digest resume` rejouait le même résultat vide et
  `--recompute` était refusé. L'échec porte le code `digest_empty`, le message
  nomme la sortie (`nemo doc list`, `--instructions`, puis
  `nemo digest run <séance> --abandon`), `nemo digest runs list` (tableau et
  JSON, `can_resume` à faux) ne propose plus de reprise, le diagnostic du run ne
  la conseille plus et `nemo digest resume` la refuse en disant pourquoi. La
  ligne d'échec dit que le modèle n'a extrait aucun élément (et non que son
  résultat ne respecte pas le contrat), et `nemo jobs retry` ne propose plus
  que l'abandon, au lieu de `nemo digest resume` que Nemo refuse.
- Les erreurs de résultat invalide du modèle répétaient « résultat métier
  invalide » deux fois (digest, enrichissement, questions, topics,
  compaction). Un seul préfixe reste, par une conversion partagée.
- Le schéma d'enrichissement envoyé au fournisseur n'exigeait ni `latex` ni
  `explanation` pour une formule, ni l'unicité de `topic_ids`, alors que
  Nemo refuse ces cas : une seule formule incomplète faisait échouer tout
  l'enrichissement sans que le modèle en ait été prévenu. Le schéma annonce
  maintenant les mêmes règles, et un test les confronte.
- La note Markdown adoptée recopiait le texte du modèle tel quel : un bloc de
  code non refermé, un titre `#`, un commentaire `<!--` ou une ligne `$$` dans
  un élément cassait la structure de tous les éléments suivants. Les débuts de
  ligne structurants (dont `$$`) sont neutralisés, tous les sauts de ligne
  (`\r`, U+2028, U+2029) sont normalisés et une formule ne peut ni fermer son
  bloc `$$` ni ouvrir un bloc de code.
- `nemo topics suggest` échouait avec « le nombre de suggestions doit être
  compris entre 1 et 100 » quand le modèle répondait, comme son prompt l'y
  autorise, qu'aucun rattachement n'était assez pertinent, ou quand toutes ses
  preuves étaient écartées ; en lots, un seul lot sans notion faisait échouer
  toute l'opération. Une liste vide est maintenant un résultat valide : le run
  est enregistré sans suggestion et Nemo l'indique, avec `nemo topics new`
  pour créer une notion à la main.
- L'enrichissement du digest (`nemo digest run --enrich`) laissait passer les
  caractères de contrôle (ESC, NUL) dans `content`, `latex` et `explanation` :
  ils arrivaient dans `digest.json` puis dans les notes Markdown adoptées, où
  un `cat` pouvait effacer l'écran du terminal. Une seule règle, partagée par le
  digest, ses fragments et l'enrichissement, les refuse maintenant dans tous
  ces champs.
- Une seule question extraite invalide (texte d'option sur deux lignes,
  citation qui ne se retrouve pas exactement dans la source) faisait échouer
  tout `nemo digest run`, alors que le digest était valide et déjà facturé, et
  l'erreur annonçait à tort un digest non conforme. Les questions invalides sont
  maintenant écartées une à une, le texte d'une option sur plusieurs lignes est
  ramené à une ligne, les messages distinguent un extrait introuvable d'une
  preuve sans localisation, et le message général parle du résultat du modèle
  et non plus du digest. Le nombre de questions écartées et leurs motifs
  (limités à 300 caractères) sont affichés par `nemo digest run`.
- `nemo questions generate` rejetait tout le lot pour un saut de ligne dans
  l'énoncé ou dans un choix, sans dire quel champ ni quelle règle. L'énoncé
  accepte maintenant les sauts de ligne (comme l'explication), le texte d'un
  choix est ramené à une ligne, une question invalide est écartée sans faire
  échouer les autres, chaque cause a son message (affiché avec le nombre de
  questions écartées, même quand le lot entier est invalide), et le prompt
  énonce les limites vérifiées : il passe en `question-drafts-v4`, de sorte
  qu'une génération faite avec l'ancien texte n'est plus reprise comme
  « entrées identiques ».
- Le validateur des questions générées acceptait jusqu'à 64 notions par
  question alors que le schéma envoyé au fournisseur en annonce 8 : un
  fournisseur sans validation de schéma pouvait en renvoyer davantage. La limite
  est de 8 partout, et un test confronte les bornes du schéma à celles du code.
- Une compaction IA enregistrée qui ne passait plus les contrôles de fidélité
  (fichier modifié, seuils ou version changés) était comptée « déjà compactée »
  par `nemo compact run` et affichée par `nemo compact show`, alors que
  `nemo digest prepare` l'ignorait en silence. Les trois commandes appliquent
  maintenant le même contrôle : `compact run` la refait, `compact show` la
  marque « invalide » et `digest prepare` indique combien d'extraits sont
  concernés et la commande `nemo compact run` qui les refait.
- `nemo digest plan`, `estimate` et `run` sur une séance jamais préparée
  affichaient « erreur de persistance : … No such file or directory (os error
  2) », sans dire quoi faire. Le message dit maintenant qu'aucun paquet n'est
  préparé pour la séance (référence indiquée) et donne la commande
  `nemo digest prepare <séance>` qui le crée.
- Quand la capacité de sortie déclarée d'un modèle est très basse (2 048
  jetons, par exemple) alors que sa fenêtre est grande, `nemo digest plan` et
  `nemo digest run` échouaient sur une « stratégie IA invalide » générique sans
  jamais nommer la vraie cause. Le message nomme maintenant la capacité de
  sortie, donne une valeur vérifiée par un regroupement d'essai et la commande
  `nemo config providers set-model-limits <profil> --max-output-capacity-tokens N`.
  Un plan impossible est refusé avant la création de la tâche : `nemo digest run`
  ne laisse plus un run « reprenable » dont la reprise échouerait à l'identique.
- Un run Digest tenu par une autre commande donnait des refus mal formulés :
  « conflit : … : conflit : ce run digest est déjà utilisé par un autre
  processus » pour `--abandon`, « n'est pas reprenable » pour `digest resume`,
  et `digest runs list` proposait de le reprendre. Les trois disent maintenant
  que le run est en cours dans une autre commande, qu'il faut attendre sa fin
  (le suivi se fait avec `nemo jobs list`) puis relancer ; `digest runs list` ne
  propose plus `digest resume` quand aucun run n'est reprenable.
- Les caractères invisibles qui inversent ou masquent le texte (inversion
  bidirectionnelle U+202E, largeur nulle, marque d'ordre des octets) passaient
  dans le texte renvoyé par le modèle pour le digest, ses fragments et son
  enrichissement, puis dans les fiches, les notes et les PDF, où le texte
  s'affichait à l'envers. Ils sont retirés du texte affiché (la sortie déjà
  payée n'est pas refusée ; les liants de largeur nulle utiles aux émojis et à
  certaines écritures restent), et refusés dans les consignes, les réponses, les
  corrections et les motifs de rejet que tu saisis. Les caractères de contrôle
  restent refusés dans tous les champs du digest.
- La normalisation d'une page PDF recollait les mots composés coupés en fin de
  ligne en supprimant leur trait d'union (« porte-monnaie » devenait
  « portemonnaie », « peut-être » devenait « peutêtre ») dans le paquet du
  digest. Une césure n'est maintenant recollée que si le texte de la page prouve
  la coupure (la forme recollée apparaît ailleurs, jamais avec un trait
  d'union) ; sinon le trait d'union reste et seul le saut de ligne disparaît.
- La normalisation supprimait le retour chariot isolé au lieu de le traiter
  comme un saut de ligne : un fichier texte aux fins de ligne CR seules (ancien
  Mac, certains exports) voyait ses lignes collées mot à mot. Les trois fins de
  ligne (`\r\n`, `\r`, `\n`) valent désormais un saut de ligne.
- La normalisation retirait aussi le non-joint et le joint de largeur nulle
  (U+200C, U+200D) : le persan perdait ses demi-espaces et un émoji composé
  (famille) se défaisait en plusieurs personnages. Seuls les caractères sans
  valeur (césure conditionnelle, espace de largeur nulle, joint de mots,
  marque d'ordre des octets) sont retirés.
- Pour une transcription, la normalisation supprimait toute répétition
  immédiate d'un mot, sauf « nous » et « vous » : « He had had enough »
  devenait « He had enough ». Aucune liste de mots ne peut distinguer un
  bégaiement d'une répétition grammaticale : les mots répétés restent, le mode
  `nettoyage` (IA) en juge avec le contexte. Les hésitations isolées restent
  retirées. La version de la normalisation passe à `normalisation@3`.
- Dans une page PDF, la normalisation recollait un bloc de code à la formule qui
  le précède, écrasait son indentation et fondait en une phrase les listes et
  les en-têtes de tableau sans majuscule (« pommes poires bananes »). Une ligne
  nettement en retrait du reste de la page garde son retrait et reste à sa
  place quand le retrait s'accompagne d'un second signe (contenu de code, ligne
  d'introduction en « : », suite directe d'un bloc déjà gardé) ; chaque bloc
  de même retrait est jugé seul, si bien qu'un simple retrait de première ligne
  ou de paragraphe, même voisin d'une ligne centrée, n'empêche pas de recoller
  le texte, et qu'une suite d'au moins trois lignes très brèves (liste,
  colonne) n'est plus recollée. Le repérage reste heuristique ; la
  documentation le dit.
- `docs/source-compaction.md` annonçait que les contrôles de taille, de termes
  et de mots nouveaux ne s'appliquent pas aux extraits de moins de 80
  caractères, alors que Nemo y refuse une sortie plus longue que la source ou
  contenant un mot de cinq lettres ou plus absent de la source. La
  documentation décrit maintenant ces deux contrôles.
- `nemo compact run` sur une séance sans extrait affichait « rien à compacter »
  puis promettait que la prochaine préparation utiliserait ces compactions,
  avec une taille « — ». Il explique maintenant que la séance n'a aucune
  ressource exploitable (`nemo doc link`, `nemo transcribe`) ; la phrase sur la
  prochaine préparation n'apparaît que si des compactions existent.
- Importer un lien symbolique ou un dossier, ou lire un fichier du vault
  remplacé par un lien, affichait « chemin relatif non sûr » avec le chemin
  absolu, sans dire ce qui était refusé. Nemo nomme maintenant la cause (lien
  symbolique, dossier, fichier qui n'en est pas un) et la suite : indiquer le
  fichier réel, importer les fichiers un par un avec `nemo ingest add`, ou, pour
  un lien dans le vault, restaurer une sauvegarde (`nemo backup list`, puis
  `nemo restore`).
- Un PDF illisible ou tronqué faisait afficher telles quelles les lignes
  d'erreur de `pdftotext`, parfois en double. Les lignes identiques consécutives
  sont fusionnées et le message dit que le PDF est endommagé, protégé par un mot
  de passe ou sans page. `nemo extract` dit alors quoi faire du fichier (une
  copie sans mot de passe, ou une copie saine), puis nomme la ressource à retirer
  (`nemo doc remove`) avant d'importer la copie.
- `nemo extract --ocr` ne lisait pas le rendu d'une page dont le texte est
  dessiné en vectoriel ou en courbes dès que la page contenait une image (logo,
  filet) : seule l'image était reconnue et la page ressortait vide, sans
  avertissement. Quand le texte natif et celui des images restent sous le
  seuil, Nemo lit aussi le rendu de la page ; une page scannée dont l'image
  donne assez de texte n'est pas lue deux fois.
- `nemo jobs cancel` sur une extraction PDF en cours ne l'arrêtait pas : l'OCR
  allait jusqu'au bout, puis la commande échouait sur « la dernière tentative
  n'est pas en cours d'exécution » et le résultat était perdu. L'extraction
  s'arrête maintenant à la fin de la page en cours, avec un message qui dit
  qu'elle a été annulée.
- `nemo extract --output FICHIER` ne contrôlait le fichier qu'après
  l'extraction : avec un fichier déjà présent ou un dossier absent, tout l'OCR
  était fait pour rien. Le fichier et son dossier sont contrôlés avant. Le texte
  exporté écrit aussi « natif », « OCR », « mixte » ou « vide » pour chaque
  page, au lieu du nom interne de la méthode (« Native », « Ocr »).
- `nemo digest prepare`, `nemo compact run` et la suggestion de topics échouaient
  en bloc dès qu'un PDF de la séance était protégé par un mot de passe, vide ou
  abîmé, avec l'erreur anglaise de `pdftotext` et sans nommer le fichier. Le
  message nomme maintenant le PDF, dit en français que le PDF est protégé, sans
  page ou illisible, et propose de le retirer de la séance avec `nemo doc unlink` ;
  les deux premières commandes proposent aussi de relancer avec `--exclude`, que
  la suggestion de topics n'a pas. L'erreur de `nemo extract` nomme les mêmes
  cas. Un PDF scanné lu sans OCR conseille maintenant `nemo extract <réf> --ocr`
  et, dans une préparation, le motif d'omission suggère l'option `--ocr`.
- `nemo audio inspect` (et la normalisation avant transcription) sur un fichier
  reconnu comme audio mais illisible affichait l'erreur brute de `ffprobe` en
  anglais, avec une adresse mémoire et le chemin interne du vault. Le message
  dit maintenant que le fichier n'est pas un audio lisible et propose
  `nemo doc remove` puis un nouvel import ; le détail technique reste dans le
  journal.
- `nemo doc list --session` ou `--course` sans valeur, qui utilise la séance ou
  le cours courant, finissait par un message d'erreur « Contexte non mis à jour
  : séance introuvable : ». Une référence vide ne désigne plus d'objet à
  sélectionner.
- `nemo doc unlink` d'un document que la séance ne retient pas répondait par
  deux identifiants complets illisibles. Le message nomme le document et la
  séance et renvoie vers `nemo doc show`.
- Un `nemo-vault.toml` invalide (date cassée, champ manquant, `vault_id` qui
  n'est pas un UUID) montrait l'erreur brute, anglaise et sur plusieurs lignes,
  du lecteur TOML. Nemo nomme le fichier, la ligne et la colonne, explique le
  problème en français et vérifie que `vault_id` est un UUID à l'ouverture.
  Un `nemo-vault.toml` qui n'est pas du texte UTF-8 donne le même message au
  lieu de l'erreur système anglaise, et tous deux disent de restaurer le fichier
  depuis une sauvegarde (`nemo backup list`, puis `nemo restore`).
- Les autres fichiers TOML que Nemo lit (thème PDF, jeu de transcription,
  `defaults.toml` lors de la migration des réglages ASR, registre des
  fournisseurs IA et liaisons de clés) montraient eux aussi l'erreur brute du
  lecteur TOML, anglaise et sur plusieurs lignes. Ils donnent maintenant la même
  forme sur une ligne : la ligne, la colonne et la cause en français.
- `nemo doc list` sans option dans une séance courante ne liste que les documents
  de cette séance, mais s'intitulait « Documents du vault » et répondait
  « Aucun document. » : on croyait le vault vide. Le titre nomme maintenant la
  séance ou le cours listé, et une liste vide renvoie vers `nemo doc list --all`
  et `nemo doc link`.
- `nemo history checkpoint` ajoutait les fichiers à l'index Git avant de
  committer ; si le commit échouait (identité Git absente, hook refusé), l'index
  restait modifié et tous les checkpoints suivants étaient refusés sans issue.
  Nemo vérifie l'identité avant d'ajouter quoi que ce soit, remet l'index en
  l'état si le commit échoue, et dit comment renseigner l'identité ou vider
  l'index (`nemo history -- reset`).
- `nemo history log`, `diff`, `sync` et `restore` montraient « Git a échoué
  pendant … (code N) » et le message brut de Git dans un dépôt sans checkpoint,
  sans remote ou avec une révision inconnue. Un dépôt neuf a maintenant un
  historique vide, et chaque cas nomme la commande qui débloque
  (`nemo history checkpoint`, `nemo history -- remote add origin <url>`,
  `nemo history log`).
- Un numéro de page trop grand (`--pages 99999999999`) était présenté comme une
  liste de pages invalide. Nemo dit que le numéro dépasse la limite et donne le
  maximum.
- Un original modifié à la main mettait le document dans une impasse : `nemo doc
  remove`, `nemo extract` et `nemo digest prepare` refusaient sans dire quoi
  faire, et aucune commande ne permettait d'accepter la modification. La
  nouvelle commande `nemo doc refresh <doc>` enregistre le contenu actuel, met à
  jour la fiche du document et retire de la recherche le texte des extractions
  faites sur l'ancien contenu ; les extractions et digests existants sont
  conservés mais ne sont plus réutilisés. Les refus, y compris celui de
  `nemo export`, nomment cette commande et la restauration depuis une
  sauvegarde, et un original devenu un lien ou un dossier indique `nemo doctor`
  et la restauration.
- `nemo extract` et la préparation audio sur un original modifié répondaient « le
  paquet digest est interrompu », phrase du garde-fou du digest. Chaque
  opération nomme maintenant la sienne (extraction, préparation de l'audio,
  digest, retrait) avec la même issue.
- `nemo doctor --full` ne voyait ni un original modifié à la main ni un dossier
  de ressource que la base ne connaît pas (base remplacée par une copie plus
  ancienne) et affichait tout en ordre. Il compare maintenant l'empreinte de
  chaque original actif à celle de l'import (`nemo doc refresh <doc>` pour une
  modification voulue, sinon restauration) et liste ces dossiers inconnus ; un
  original absent est signalé avec la restauration depuis une sauvegarde.
- Un original supprimé à la main (ou un dossier de cours renommé) faisait
  répondre `nemo extract`, `nemo digest prepare`, `nemo doc open`, `nemo audio
  normalize`, `nemo audio inspect` et `nemo doc link --pages` par une erreur
  système brute. Ils disent maintenant que l'original est absent du vault et
  proposent de le restaurer (`nemo backup list`, `nemo restore`) ou de retirer
  le document (`nemo doc remove`).
- Après un Ctrl+C confirmé pendant `nemo extract`, `nemo transcribe` ou `nemo
  audio normalize`, la question promettait un travail « reprenable » sans dire
  comment. Elle annonce un travail à relancer, et la commande affiche celle qui
  refait le traitement (par exemple `nemo extract <doc> --ocr`).
  Sur une liste de références, un arrêt confirmé laisse les suivantes non
  commencées : le bilan les compte (`not_started` en `--json`) et la commande
  sort avec le code 130, que l'arrêt tombe entre deux références ou pendant
  l'une.
- Les avis de `nemo ingest record --duration` promettaient que Ctrl+C laissait
  la capture à `nemo ingest recover`. Ctrl+C finalise et importe la capture ;
  `nemo ingest recover` ne sert qu'après un arrêt brutal. Les deux avis le
  disent.
- Après Ctrl+C ou SIGTERM pendant `nemo ingest record`, la capture était
  importée mais Nemo quittait avant d'afficher la ressource créée, et `--json`
  ne rendait aucun résultat. Le résultat s'affiche maintenant avant la sortie
  (code 130).
- Après `nemo ingest add`, `ingest record` ou `ingest recover`, l'étape suivante
  plaçait le titre « Autres ressources de la séance » avant le conseil de digest
  et listait des commandes nues. Les autres ressources forment une liste à part,
  chaque ligne nommant le fichier et sa commande.
- Plusieurs commandes affichaient un tableau « Champ | Valeur » fait du JSON
  brut : clés anglaises pointées (`material.metadata.detected_mime_type`,
  `options[0].is_correct`), identifiants complets, horodatages à la nanoseconde,
  états anglais (`archived`, `unlinked`, `approved`), nombres à point, clés
  coupées au milieu d'un mot et deux lignes « Référence ». Le rendu de repli
  donne maintenant des paires « libellé : valeur » en français : références
  courtes, dates au format commun, états traduits, virgule décimale, tailles
  lisibles, aucune clé coupée. Les commandes les plus utilisées ont leur propre
  vue : `today` (séances récentes en tableau, sans séance future ni archivée),
  `ai usage` (tableau Total ou par groupe, coûts avec devise), `topics`
  (liste, fiche, relation, décision), `jobs` (type, cible, état, durée),
  `audio list|show|inspect` (format du fichier, flux audio), `doc show` (fiche
  sans chemin interne) et `ingest add` (qui dit quand le contenu existait déjà
  sous un autre nom). `--json` ne change pas.
- `nemo questions new --example` et `questions revise --example` affichaient les
  exemples en tableau aplati aux clés coupées, inutilisable comme fichier
  d'entrée. Chaque exemple est maintenant un bloc JSON copiable tel quel, suivi
  des valeurs acceptées, des règles et des limites.
- L'écran de revue des questions (`nemo iter start questions`) montrait les
  options, les bonnes réponses et les preuves en JSON aplati avec des
  identifiants complets, et le récapitulatif affichait la clé `approve` au lieu
  de « Approuver ». L'énoncé, les options (bonnes réponses marquées), les
  notions et les preuves s'affichent en français, et le choix porte son libellé.
- Des noms internes Rust ou anglais atteignaient l'écran : `Definition` dans les
  revues et comparaisons de digest, `SharedWindow` et `ProviderEstimate` dans
  `nemo config providers inspect`, `Minimal` dans l'aperçu de la normalisation
  audio, `Text` dans « type détecté » de `nemo extract`, `Generating` dans les
  refus d'état d'une opération IA. Chaque valeur s'affiche en français, ou avec
  le mot que la commande de configuration accepte.
- Les erreurs de validation montraient des noms internes : « transition
  impossible pour processing_job : succeeded -> cancelled », « champ invalide
  `label` », « champ invalide `session.title` », et l'erreur de dates d'une
  année ne nommait ni `--start` ni `--end`. Elles disent maintenant « ce
  traitement est déjà terminé : il n'y a rien à annuler », « libellé de l'année
  invalide : ne peut pas être vide », etc., et citent les deux options.
- « … introuvable : référence » ne disait pas comment retrouver la bonne
  référence. L'erreur cite maintenant la commande qui liste les candidats
  (`nemo year list`, `nemo course list`, `nemo session list`, `nemo doc list`,
  `nemo topics list`, `nemo questions list`, `nemo jobs list`…), et
  `nemo audio show` explique qu'il attend la référence de `nemo audio list`, pas
  le nom du fichier. Une référence ou un fichier invalide (`jobs show zz`,
  `extract` sur un non-PDF, `import verify` sur un fichier illisible) ne porte
  plus le préfixe trompeur « conflit : ».
- Beaucoup d'erreurs qui n'étaient pas des conflits s'affichaient quand même
  avec « conflit : » devant (un modèle de transcription non installé, une
  référence vide, une opération interrompue), parfois deux fois de suite. Le
  préfixe est retiré : chaque message est une phrase complète qui nomme la
  commande qui règle le problème. Les messages trop brefs pour se passer de ce
  préfixe (« nouveau topic absent », « référence de job vide »…) sont reformulés.
- Les refus de limites d'un profil IA ne disaient ni quelle option était en cause
  ni la valeur reçue, et mélangeaient plusieurs règles dans une seule phrase
  (« les pourcentages d'utilisation doivent être compris entre 1 et 100 et
  l'incertitude entre 0 et 100 », « les quotas et l'attente maximale doivent être
  positifs »). Chaque règle a maintenant son message, qui nomme l'option, la
  valeur et la borne : `--context-utilization-percent doit être compris entre 1
  et 100, reçu 150`, `--rpm … doit être strictement positif, reçu 0 ; pour
  retirer la limite, utilise --clear-rpm`. Les pourcentages sont contrôlés avec
  leur borne métier (1 à 100) et non plus avec celle du type (« 300 is not in
  0..=255 »). `nemo config providers inspect` n'écrit plus « Erreur:
  max_context_tokens requis » dans ses tableaux pour des limites non déclarées :
  il écrit « non déclaré » avec la commande qui les déclare, et cette commande
  porte maintenant l'identifiant du profil au lieu de `<profil>`.
- Des messages accordaient mal un seul élément (« 1 éléments traités », « 1
  étapes déjà validées… 1 appels », « Quiz : 1 questions », « 1 jour(s) »). Une
  règle commune accorde le nombre dans les confirmations de revue, la reprise
  d'un digest, l'estimation de charge IA, `nemo config defaults show`, les
  confirmations d'archivage et de retrait, la correction d'un quiz et les
  messages de nettoyage de transcription. Un test de balayage des sources
  refuse désormais un nombre devant un nom au pluriel figé.
- Une même date ou une même taille s'écrivait de plusieurs façons selon la
  commande : `2026-12-22 09:26 UTC`, RFC 3339 à la nanoseconde, octets bruts
  (`496485`, `5872652288 octets disponibles`) à côté de `22,5 Kio`. Les dates
  s'affichent partout à la minute et en UTC, les tailles dans une seule unité
  lisible (`nemo backup list`, `nemo backup`, `nemo restore`, `nemo import
  inspect`, `nemo doctor`, téléchargements de modèles ASR), et un seul formateur
  sert toutes les commandes au lieu de quatre copies.
- `nemo doctor` nommait ses vérifications avec des identifiants techniques
  anglais (`vault_writable`, `disk_space`, `sqlite_integrity`…) et écrivait
  `PRAGMA integrity_check: ok`. Chaque vérification a un libellé français
  (« Écriture dans le vault », « Espace disque », « Intégrité de la base »…) ;
  l'identifiant technique reste dans `--json`.
- Les pages d'aide restaient en anglais pour leur structure (`Usage:`,
  `Commands:`, `Print help`, `Print version`, la sous-commande `help`, les
  annotations `[default: …]` et `[possible values: …]`) alors que les
  descriptions étaient en français. Elles s'affichent maintenant en français
  (« Utilisation : », « Commandes : », « Affiche l'aide »…), pour `nemo --help`,
  `nemo help <commande>` et les erreurs d'arguments, y compris la valeur
  refusée (`valeur invalide 'zzz' pour '--format <FORMAT>'`), les messages des
  nombres mal écrits, trop grands ou hors bornes et le nombre négatif donné à
  une option (« les valeurs négatives ne sont pas admises ») ;
  `docs/cli-reference.md` reproduit ce rendu. Le préfixe `error:` de clap reste
  inchangé.
- `nemo backup list` et `nemo import list` affichaient l'identifiant complet
  (`01a2a1a2-c2af-779d-…`) alors que le reste de la CLI donne une référence
  courte, et `nemo backup verify`, `nemo restore`, `nemo import apply` et
  `nemo import abandon` ne l'acceptaient pas. Les deux listes montrent la
  référence courte, que ces commandes acceptent comme l'identifiant complet ou
  un préfixe ; une référence qui en désigne plusieurs est refusée avec les
  références courtes des candidats.
- `nemo digest prepare`, `nemo digest plan`, `nemo digest estimate`, `nemo
  questions accumulate`, `nemo compact`, `nemo topics suggest` et le résumé d'un
  enregistrement affichaient l'identifiant complet de la séance, du paquet ou
  du run (`01a29d12-f539-744b-…`), et `nemo digest plan` le niveau de détail
  sous son nom technique (`detailed`). Ils donnent la référence courte que le
  reste de la CLI emploie, la commande proposée pour le plan la reprend, et le
  niveau de détail s'écrit en français (« détaillé », « concis »). Le `--json`
  garde les identifiants complets et les valeurs d'origine.
- Les erreurs répétaient leur cause : « file is not a database: file is not a
  database », « No such file or directory (os error 2): No such file or
  directory (os error 2) ». Chaque cause n'est écrite qu'une fois, dans
  l'erreur finale comme dans les avertissements qui la citent.
- Avec `--json`, les événements de progression sortaient sur stderr en JSON
  indenté, sur une vingtaine de lignes chacun, et écrivaient `ai_operation_id`
  et `run_id` à `null` quand ils n'existaient pas, alors que la documentation
  promet du NDJSON (un document par ligne) sans identifiant absent. Chaque
  événement tient maintenant sur une seule ligne et un identifiant absent est
  omis ; `percent` vaut `null` tant que l'avancement est inconnu.
- Les réglages décimaux refusaient la virgule : `nemo config defaults set
  digest.temperature 0,5` répondait « nombre de 0 à 2 » sans dire comment
  l'écrire, `nemo config providers add --temperature 1,5` répondait « invalid
  float literal », et des écritures comme `1e0` étaient gardées telles quelles
  dans `defaults.toml`. La virgule et le point sont acceptés, le message donne
  les bornes et le séparateur, la valeur est enregistrée avec un point sous sa
  plus courte forme (`0.5`) et le texte lisible l'affiche avec la virgule.
- `nemo config providers set-runtime` citait des champs du fichier
  (`daily_reset_timezone`) au lieu des options à corriger : une heure de remise
  à zéro sans fuseau, un fuseau inconnu ou une heure invalide nomment
  maintenant `--daily-reset-timezone`, `--daily-reset-time` et
  `--clear-daily-reset`.
- `nemo doc remove` et les autres commandes qui demandent une confirmation
  (`nemo questions archive`, `nemo iter confirm`, `nemo deps install`,
  `upgrade` et `remove` — devenues `nemo deps tools install|upgrade|remove`,
  `nemo setup`, `nemo search --use`) ne vérifiaient que l'entrée standard : avec
  la sortie redirigée vers un fichier, la question partait dans le fichier et la
  commande attendait une réponse sans fin. Elles posent la question seulement
  avec un terminal en entrée et en sortie ; sinon elles exigent `--yes` avec le
  message habituel.
- Échap sur une question oui/non (`nemo import apply`, `nemo doc remove`,
  `nemo iter`, `nemo quiz`…) finissait par « erreur: sélection annulée » et le
  code 2, sans dire que rien n'était modifié ni quelle commande reprendre.
  Échap vaut maintenant « non » : la commande affiche son message d'annulation,
  avec la commande de reprise quand il y en a une ; `nemo iter` dit que
  l'itération reste ouverte et se reprend avec `nemo iter`. Sur les questions
  dont « non » laisserait la commande se poursuivre (bruit de `nemo ingest` et
  de l'enregistrement, audio, rafraîchissement des profils IA), Échap annule
  la commande ; `nemo setup` et l'accueil gardent leur pause sur Échap.
- Les tableaux ignoraient la largeur du terminal : `nemo doc list` ou
  `nemo course list` faisaient plus de 100 colonnes et se repliaient en
  désordre sur un terminal étroit. Les colonnes les plus larges sont maintenant
  rétrécies (leurs cellules passent à la ligne) pour tenir dans le terminal, et
  un tableau trop large même ainsi s'affiche en fiches, une valeur par ligne.
  Une sortie redirigée garde sa largeur habituelle.
- `nemo doc remove`, `nemo doc refresh` et `nemo questions archive` posaient
  leur question de confirmation avant de savoir si la référence existait ou si
  le cours était terminé : tu répondais « oui » pour obtenir ensuite une
  erreur. Les références introuvables et les cours figés sont vérifiés d'abord,
  la question ne porte que sur ce qui peut vraiment être fait, et elle n'est
  pas posée quand rien ne peut l'être.
- `nemo ai list --limit 0` répondait « Aucune opération nemo-ai dans ce vault »
  alors que des opérations existent, et une limite démesurée était acceptée.
  La limite doit être comprise entre 1 et 100 ; sinon le message cite
  `--limit`.
- Le tarif d'un modèle n'était déclarable nulle part : la colonne « Coût » de
  `nemo ai usage` restait vide, sauf à écrire à la main un bloc dans
  `ai/providers.toml`. `nemo config providers set-pricing <profil> --currency EUR
  --input-per-million 0,15 --output-per-million 0,6` le déclare (virgule ou point
  décimal, `--pricing-version` pour nommer le barème, `--clear` pour le retirer).
  Un tarif invalide nomme maintenant le profil, la cause et cette commande.
- `nemo ai usage --by day` compte les jours à minuit UTC, sans que l'aide ou le
  tableau le dise : la colonne s'appelle maintenant « Jour (UTC) », l'aide le précise,
  et `--by operation` s'intitule « Type d'opération » (la clé JSON ne change pas).
- `nemo ai usage` devenait illisible (« integer overflow ») quand deux lignes de
  consommation portaient des compteurs démesurés, par exemple d'un fournisseur
  défaillant. Les sommes sont maintenant plafonnées au lieu de faire échouer la lecture.
- Transcription distante : un mot que le fournisseur horodatait après la fin du
  dernier morceau était ramené à la fin de l'audio et gardé, alors que le même mot
  dans un morceau intermédiaire était écarté. Il est maintenant écarté partout
  (une tolérance de 0,25 s absorbe les arrondis).
- Un dossier des modèles ASR remplacé par un lien symbolique (modèles déplacés
  sur un autre disque) faisait répondre à `nemo deps verify` « Aucune ressource
  n'est installée », pendant que `nemo config asr local model list` et `show`
  (aujourd'hui `nemo deps asr-models list` et `show`) le disaient installé, et
  que `remove` et `download` refusaient sans rien proposer. Nemo refuse
  maintenant le dossier partout de la même façon, en disant quoi faire
  (remplacer le lien par un vrai dossier, ou monter le disque à cet
  emplacement), et `nemo deps verify` le signale comme altéré.
- Un dossier de modèle ASR à moitié installé (fichiers manquants, vides ou
  tronqués, sans reçu) s'affichait « absent » dans
  `nemo config asr local model list` et `show` (aujourd'hui
  `nemo deps asr-models list` et `show`), puis `verify` et `download` échouaient
  sans conseil. Il s'affiche « incomplet » et les deux erreurs nomment la
  sortie : `nemo deps asr-models remove <modèle> --engine <moteur>`, puis
  `nemo deps asr-models download <modèle> --engine <moteur>`.
- Après un recul de l'horloge (réglage manuel, synchronisation), une limite
  locale d'un profil IA (requêtes par minute, tokens par minute, par jour) comptait
  les requêtes datées dans le futur : un profil limité à une requête par minute
  restait bloqué pendant toute l'avance de l'horloge, avec « attendre encore 60 min
  56 s » pour une limite de 60 s, et aucune commande ne purgeait ces traces. Les
  dates futures sont ramenées à l'instant présent, de même qu'une pause
  anormalement lointaine : l'attente ne dépasse jamais la fenêtre configurée.
- Une transcription distante interrompue par Ctrl+C se terminait en silence :
  Nemo ne disait pas que la reprise est automatique. Il annonce maintenant
  combien de morceaux sont déjà reçus et qu'il suffit de relancer la même
  commande. Quand le fournisseur échoue avant le premier morceau, le message ne
  prétend plus que « les morceaux déjà reçus sont conservés » : il dit qu'aucun
  n'a été reçu.
- `nemo jobs cancel` sur une normalisation audio ou une transcription en cours
  n'arrêtait rien : FFmpeg, Whisper ou la transcription distante allaient
  jusqu'au bout (processeur occupé, appels distants facturés), puis le résultat
  était écarté. Le job est maintenant observé pendant son exécution : FFmpeg et
  Whisper sont arrêtés, la transcription distante s'arrête après le morceau en
  cours d'envoi (qui est conservé) sans en demander d'autre, et aucun résultat
  partiel n'est enregistré (les morceaux déjà reçus d'une transcription distante
  sont conservés pour la reprise).
- Dans une console Windows classique (cmd.exe ou PowerShell hors Windows
  Terminal), Nemo affichait des séquences brutes (`←[1;32m`) et empilait les
  lignes de progression au lieu de les réécrire : il supposait que la console
  comprenait les séquences d'écran sans le lui demander. Il active maintenant
  ce traitement au démarrage et, si la console le refuse, écrit sans couleur ni
  réécriture de ligne, y compris quand l'autre sortie est redirigée
  (`nemo … --json > sortie.json`).
- Sous Windows, l'installation ou la mise à jour d'un outil ou d'un modèle
  échouait par intermittence sur un message système brut quand un antivirus
  analysait les fichiers fraîchement extraits ou qu'un programme tenait encore
  le dossier. Les renommages de dossiers sont maintenant rejoués quelques
  secondes, et l'erreur finale explique la cause et la relance.
- `nemo ingest record` ne voyait pas un microphone refusé par le système (macOS
  et Windows fournissent alors des zéros sans erreur) : des heures de silence
  étaient enregistrées et importées sans avertissement. Nemo mesure
  l'amplitude : au bout de quelques secondes de silence exact, il prévient et
  nomme le réglage à corriger, et le bilan de la capture le répète
  (`audio.peak_amplitude` vaut `0` en `--json`).
- Sous Windows, `NEMO_EDITOR='code --wait'` échouait sur un message système
  brut, car `code` s'installe en `code.cmd`. L'éditeur est maintenant cherché
  dans le `PATH` avec les suffixes de `PATHEXT` (avant le script sans extension
  posé à côté, que Windows ne sait pas lancer), et un éditeur introuvable
  donne une erreur qui nomme `NEMO_EDITOR`. Un chemin réseau entre guillemets
  (`"\\serveur\partage\editeur.exe"`) perdait aussi un antislash : seul `\"`
  est un échappement entre guillemets doubles.
- Sous Windows, `nemo init`, `nemo setup`, `nemo doctor` et `nemo doc show`
  affichaient la racine du vault avec le préfixe technique `\\?\`, et les
  messages d'erreur, les avertissements et les sorties `--json` des
  sauvegardes en faisaient autant. Tout chemin montré est maintenant lisible
  (un seul point d'affichage, protégé par un test de balayage) ; les
  opérations sur fichiers et les contrôles d'appartenance au vault gardent le
  chemin canonique.
- `nemo config defaults show` écrivait encore « Digest : détail detailed » et
  `digest.temperature = 0.5` (point décimal) dans la liste des réglages, à côté
  d'une ligne qui disait « température 0,5 ». Le niveau de détail est en
  français (« détaillé ») et les décimaux de la liste prennent la virgule ; la
  sortie `--json` garde les valeurs enregistrées.
- `scripts/gemini-nemo-config.sh` s'arrêtait après avoir créé les profils : il
  appelait `nemo config providers use`, une sous-commande qui n'existe plus, et
  ne choisissait jamais le profil par défaut ni ne supprimait les anciens
  profils. Il passait aussi la liste des alternatives en une seule valeur
  séparée par des virgules. Il utilise maintenant
  `nemo config providers defaults set text_generation`, et passe chaque profil
  alternatif par une option `--fallback` répétée. Un test lance le script
  jusqu'au bout contre le vrai binaire.
- `scripts/gemini-nemo-config.sh` lançait `set-model-limits` sans aucune limite
  pour un modèle dont le rapport ne donne ni contexte ni sortie, ce qui faisait
  échouer le script. La commande n'est plus lancée que si une limite est connue.
- `scripts/git-finish-patch.sh` refusait de clôturer un patch touchant
  `crates/nemo-shutdown/src/process/secrets.rs`, pris pour un fichier secret.
  Un module Rust nommé `secrets.rs` n'est plus refusé ; tout autre fichier
  `secrets.*` (y compris `.sh`, `.py`, `.ps1` ou `.md`) le reste.
- `scripts/bootstrap-check.sh` exécutait `cargo generate-lockfile` au lieu de
  l'afficher quand `Cargo.lock` manquait : un simple contrôle créait un fichier
  (avec accès réseau) et affichait un message faux. Le message est maintenant
  affiché tel quel.
- `scripts/start-from-source.sh` et `scripts/start-from-source.ps1` se plaçaient
  dans le dépôt avant de lancer Nemo : `-- transcribe enregistrement.wav`
  cherchait le fichier dans le dépôt. Les scripts gardent le dossier d'appel et
  désignent le projet par `--manifest-path`.
- `scripts/find-whisper.sh` conseillait `nemo config defaults set
  transcription.model`, une clé que Nemo refuse, et demandait un fichier modèle
  que Nemo ne prend plus. Il propose `nemo config asr local
  set-whisper-cpp-program` pour l'exécutable, renvoie vers `nemo deps
  asr-models` pour les modèles, et ne signale plus l'absence de modèle comme un
  état incomplet.
- `scripts/dependency-lab.sh clean` laissait les images en place (`--rmi local`
  ignore les images au nom personnalisé) ; il les supprime désormais.
- `scripts/start-from-source.ps1` laissait `NEMO_FASTER_WHISPER_WORKER_BIN` posée
  dans la session de l'appelant : tous les `nemo` lancés ensuite utilisaient le
  worker de développement. La valeur d'origine est rétablie à la sortie. Le
  script a aussi les contrôles et les messages français de la version bash
  (`uv.lock` non vide, worker régulier non symbolique), un mode d'emploi, et la
  CI en vérifie la syntaxe.
- `scripts/install-cloudflared.sh` est supprimé : il téléchargeait la dernière
  version de `cloudflared` sans somme de contrôle et l'exécutait, hors de
  `nemo deps`. Installe `cloudflared` par le gestionnaire de paquets ou la page
  officielle de Cloudflare.
- `SECURITY.md` donne le canal réel de signalement d'une vulnérabilité (avis
  privé GitHub, sinon l'adresse de `CODE_OF_CONDUCT.md`), ne parle plus d'une
  « première publication » à venir et décrit l'import LAN tel qu'il est (jeton
  temporaire). `docs/project-vision.md` n'annonce plus la version 0.2.0 comme
  prochaine publication.
- Le schéma `pdf-extraction.schema.json` refusait ce que Nemo écrit : il ne
  connaissait ni `options.pages`, ni `extraction.total_pages`, ni
  `extraction.selected_pages`, et plafonnait `embedded_images_detected` à 512
  alors que Nemo compte davantage d'images sur un polycopié scanné. Le schéma
  les décrit, et des tests valident une vraie extraction (partielle, plus de
  512 images) et une vraie transcription contre les schémas publiés.
- Les scripts d'aide pour développeurs fonctionnent aussi sous macOS (bash 3.2
  et outils BSD) : `scripts/start-from-source.sh` ne s'arrête plus avant
  `cargo run` quand aucun argument n'est passé, `scripts/find-whisper.sh`,
  `scripts/gemini-nemo-config.sh`, `scripts/install-from-source.sh` et
  `scripts/verify.sh` ne butent plus sur un tableau vide, `git-finish-patch.sh`
  lit la confirmation sans syntaxe réservée à bash 4,
  `gemini-nemo-config.sh` retrouve le dernier rapport `audit.json` sans
  `find -printf`, et `gemini-audit.sh` lit un en-tête `Retry-After` donné sous
  forme de date sans `date -d` propre à GNU.
- Le `README.md` ne prétend plus que `nemo quiz web` ouvre le navigateur : la
  commande affiche une adresse (et un QR code) à ouvrir. Le README du
  laboratoire de dépendances renvoie par un lien au guide du mode Local Build.
- Les schémas publiés dans `schemas/` redeviennent exacts. Celui du manifeste de
  ressource accepte la provenance `lab_report` (compte rendu de TP), pourtant
  proposée par `--source`. Celui du paquet Digest ne limite plus un morceau de
  texte à 12 000 caractères : un fichier texte long tient dans un seul morceau.
  Des tests valident désormais de vrais manifestes et de vrais paquets (texte
  long, PDF, transcription), de vrais digests, compléments, fragments, brouillons
  de questions, questions extraites et suggestions de notions (avec les motifs
  des éléments écartés, que les schémas décrivent) et le fichier de configuration
  du vault contre ces schémas.
- Les prompts et schémas que plus aucun code ne charge sont supprimés (dix
  prompts de digest et de questions, les schémas du plan de génération, du
  digest v1 et du fragment v1). `prompts/README.md` liste les versions
  actives ; un run ancien reste lisible, car il ne conserve que le nom de la
  version utilisée. Le test de préparation du digest vérifie maintenant
  les fichiers réellement créés, et non l'absence d'un dossier de plans que
  plus rien ne crée.
- `nemo ai list` et `nemo ai show` affichent l'état d'une opération en français
  (« en cours », « terminée », « interrompue », « échouée ») au lieu de la valeur
  technique anglaise ; la sortie `--json` garde la valeur technique.
- La fiche affichée après `nemo ingest add` et `nemo doc add` nomme le cours,
  comme `nemo doc show`, au lieu de sa référence courte.
- Échap devant une question d'un quiz interactif affiche l'avis « Quiz
  interrompu » avec les commandes de reprise, puis la commande se termine
  normalement, sans la ligne « erreur : sélection annulée » ni code d'échec ;
  Ctrl+C garde son code 130.
- Une seule règle de comparaison des noms pour toute l'application : casse,
  accents, ligatures (`ﬁ`, `ﬂ`, `œ`), lettres pleine chasse (`Ｆ`), `ſ`, exposants
  et caractères invisibles sont ignorés. Un cours, une notion, un alias, une
  séance ou une année qui se replie comme un nom existant (`Straße` et
  `Strasse`, `Définition` et `Deﬁnition`, `İstanbul` et `istanbul`) est refusé
  de la même façon partout, au lieu de passer pour un cours et d'être refusé
  pour une notion. Les vaults qui contiennent déjà de tels homonymes restent
  ouverts et utilisables ; la référence courte désigne chacun.
- Les noms, énoncés et chemins d'échange refusent désormais tous les
  caractères invisibles qui font passer deux noms différents pour identiques
  (trait d'union conditionnel, remplisseurs hangul, braille vide, marques de
  tag...), pas seulement l'espace de largeur nulle. Une seule table sert à la
  saisie, aux noms de fichiers des échanges, à la compaction, aux listes de
  modèles, au contrôle des polices du PDF et à l'envoi depuis un appareil. Les
  liants et les sélecteurs de variante (émojis, idéogrammes, mongol) restent
  permis. Les textes écrits par l'IA (énoncés, explications, choix, libellés et
  raisons de suggestion) ne sont pas refusés pour si peu : ces caractères en sont
  retirés, et seuls les caractères de contrôle restent refusés.
- La recherche plein texte trouve `définition` dans un PDF qui écrit
  `deﬁnition` avec la ligature, et les mots coupés par un trait d'union
  conditionnel, une espace de largeur nulle ou une marque de direction
  (`théorème` coupé en deux) ne sont plus scindés en deux. L'index d'un vault
  existant est recalculé à l'ouverture, sans relire les documents.
- Le dossier d'une année garde les lettres accentuées sans accent (`Année`
  donne `annee`, non plus `ann-e`). Un dossier déjà créé sous l'ancien nom est
  réutilisé : une année n'est jamais coupée en deux.
- Le dossier d'un cours et sa référence `--course` viennent de la même règle de
  repli que la comparaison des noms : `Tiếng Việt` donne `tieng-viet`, `ﬂux`
  donne `flux`, au lieu de `ti-ng-vi-t` et `ux`.
- L'import d'un package applique la même règle de noms que le reste de Nemo :
  un cours dont le nom se replie comme celui d'un cours de l'année (`Definition`
  et `Définition`) est refusé avec la commande `--into-course` au lieu de créer
  deux cours indiscernables, et une fusion d'année ou de notions rapproche les
  éléments de même nom même quand leurs dossiers diffèrent.
- Le code de contrôle d'un package collé depuis une messagerie ou un traitement
  de texte (tirets insécables ou longs, espace insécable, espace de largeur nulle,
  marques de direction, lettres pleine chasse) est reconnu ; Nemo ne dit plus
  « ne l'importe pas » à tort. Quand le code est vraiment différent, le message
  écrit le code saisi en ASCII (`\u{2011}` pour un tiret insécable) pour que la
  différence se voie.
- Une même question écrite avec une ligature (`déﬁnition`, copiée d'un PDF),
  un trait d'union conditionnel, une espace de largeur nulle ou en lettres
  pleine chasse est reconnue comme doublon dans `questions compare`, `topics
  compare` et le dédoublonnage des questions générées, accumulées ou extraites.
  Les signes gardent leur sens : `x ≠ 0` reste distinct de `x = 0`, `x²` de `x2`.
- Les termes d'un lexique de transcription qui ne diffèrent que par une forme de
  compatibilité Unicode (`ﬂux`, `Ｆlux`, `flux`) ne sont plus envoyés plusieurs
  fois à Whisper ; les accents restent significatifs (`Hélène` et `Helene` sont
  deux termes).
- `compact run` n'écarte plus une compaction fidèle dont la source garde des
  ligatures de PDF (`ofﬁce`, `workﬂow`), et la normalisation d'une page PDF
  reconnaît une césure (`of-` puis `fice`) quand le mot recollé apparaît
  ailleurs avec une ligature.
- Des fichiers et dossiers que Nemo crée restaient lisibles par d'autres
  comptes : la sortie brute et le verrou de reprise de la transcription
  distante, les verrous et les métadonnées de reprise des téléchargements de
  `nemo deps`, les dossiers de `resources`, le dossier des pages rendues par
  l'OCR (`nemo extract --ocr`), le document reçu depuis un téléphone et son
  dossier conservé après un import échoué, le dossier de l'installateur
  téléchargé par `nemo update`, et les fichiers d'un export en ZIP ou en
  dossier. Tout est maintenant privé sous Unix (dossiers en 0700, fichiers en
  0600) dès la création.
- Un arrêt brutal (kill -9, coupure de courant) pendant l'écriture d'un fichier
  de configuration, de données ou du vault (réglages, fiches, transcriptions,
  registres IA, reçus de `nemo deps`) laissait un temporaire caché
  `.<nom>.<pid>.<uuid>.partial` que rien ne retirait. `nemo doctor` annonçait
  « aucun reste d'un arrêt brutal » et `nemo backup` refusait la sauvegarde sans
  dire comment s'en sortir. Tous les temporaires de Nemo portent maintenant le
  même nom reconnaissable (`.nemo-<genre>-<uuid>.partial`) et restent verrouillés
  tant que leur auteur vit : chaque commande retire, dans les dossiers de
  configuration et de données de Nemo, ceux dont l'auteur n'existe plus et qui
  n'ont pas été écrits depuis une minute (ceux de la 0.5.2 aussi). Dans le vault,
  le parcours de tous les dossiers n'a lieu qu'une fois toutes les dix minutes au
  plus, pour ne pas ralentir chaque commande sur un gros vault ; `nemo backup` et
  `nemo doctor` le font toujours avant de travailler, `nemo doctor` compte ce qui
  reste, et le message de `nemo backup` nomme `nemo doctor`.
- Un appel IA tué avant sa publication laissait son dossier de préparation dans
  `ai/operation-staging/`, que rien ne retirait et que `nemo backup` refusait. Ce
  dossier est maintenant un groupe verrouillé : la commande suivante le retire
  s'il n'a plus de propriétaire, et les sauvegardes et les exports l'ignorent.
- D'autres restes d'un arrêt brutal n'étaient ni retirés ni signalés : les pages
  rendues par l'OCR (`nemo extract --ocr`, y compris après un second Ctrl+C), la
  copie de la base faite pour valider une restauration (`nemo restore`, même avec
  `--dry-run`), les archives et fichiers `.partial` d'un `nemo export` en ZIP ou
  en dossier, le dossier de compilation d'un PDF, les points de reprise d'une
  transcription distante abandonnée, et le dossier vide d'un document dont
  l'import avait échoué ou été interrompu. Ils vivent maintenant dans un dossier
  de travail verrouillé (`.nemo/work/ocr` dans le vault, `work/` dans le dossier
  de données de Nemo pour ce qui n'a pas de vault) ou portent le nom commun des
  partiels ; la commande suivante retire ce dont l'auteur est mort, un import raté
  retire le dossier qu'il vient de créer, et `nemo doctor` compte ce qui reste
  dans les dossiers de Nemo. Les partiels laissés dans le dossier de sortie d'un
  export ou d'un PDF (par exemple `~/Documents`) sont retirés par le prochain
  export ou PDF écrit dans ce même dossier, et seulement les siens (ceux de son
  propre nom, jamais le reste du dossier ni ses sous-dossiers) ; `nemo doctor` ne
  les voit pas.
- Plusieurs résultats s'affichaient avec des libellés anglais ou des identifiants
  internes : `nemo ai cooldowns` (« Cleared », « Quota key », « Remaining ms »,
  l'état `cooldowns_cleared` et une date sans année), `nemo review approve`,
  `reject` et `edit`, `nemo digest runs show`, `nemo questions archive`,
  `nemo audio play`, `nemo ingest record devices` et
  `nemo deps voice-enhancement remove`. Chacun a maintenant un titre, un tableau ou des
  phrases en français (par exemple « 1 pause IA levée du profil `gemini`. »,
  avec la fin de la pause datée avec son année), les états, causes d'échec et
  types sont traduits, et le document `--json` garde ses champs. Un test refuse
  désormais tout état affiché par le repli générique qui n'a pas de libellé
  français.
- Des identifiants internes restaient visibles dans des tableaux et des
  messages : `needs_review`, `invalid_result`, `core_error`, `failed`,
  `shared-window`, `lan`, la liste « Non exporté » d'un export
  (`provider_credentials`, `quiz_attempts`…), le type et l'état d'un quiz
  (`single_choice`, `completed`), l'aide de `nemo quiz` (`in_progress`) et l'état
  d'une séance dans `nemo doc list` (`sources_added`, qui s'écrit « sources
  ajoutées » partout ailleurs). Les causes d'échec s'écrivent en clair, sans le
  code entre parenthèses, et les messages parlent de « jetons » comme les
  tableaux.
- L'interface disait « Transcribe Set » pour ce que `nemo config asr show`
  nomme « profil technique » ; elle dit partout « profil technique ». Les
  étapes proposées après `nemo ingest add` forment une seule liste à puces.
- Les tableaux se décalaient dès qu'une cellule contenait des caractères larges
  (chinois, japonais, coréen, emoji), par exemple un cours nommé
  « 数学入門 » : Nemo aligne maintenant les bordures sur la largeur réelle à
  l'écran, y compris pour le retour à la ligne des cellules longues et le
  remplissage des fiches.
- Quand plusieurs commandes ou options ressemblaient à une faute de frappe
  (`nemo stat`), l'astuce de clap restait en anglais (« some similar
  subcommands exist ») ; elle est traduite au singulier comme au pluriel.
- « profil fournisseur `x` introuvable » ne disait pas où trouver les profils :
  la plupart des commandes de `nemo config providers` et des commandes IA
  (`--provider`, `nemo ai cooldowns clear`) s'arrêtaient là, certaines après
  « configuration IA invalide », et `remove-credential` d'un nom faux se plaignait
  du trousseau. Toutes disent maintenant, dans un seul message, que
  `nemo config providers list` montre les profils.
- Les erreurs du système (fichier absent, droits refusés, dossier attendu)
  s'affichaient en anglais avec un numéro (« No such file or directory (os error
  2) »), par exemple en ouvrant un vault qui n'existe pas, en important un
  fichier illisible ou avec un lexique introuvable. Nemo les dit en français où
  qu'elles apparaissent. `nemo config asr course-profile set --lexicon` d'un
  fichier absent explique que l'option attend un fichier texte, et
  `nemo restore` d'une référence inconnue renvoie à `nemo backup list`.
- Les refus sur une séance archivée (`nemo digest plan`, `nemo ingest add
  --session`, `nemo doc link --session`, `nemo topics suggest`, génération de
  questions, enregistrement audio) ne disaient pas comment s'en sortir, et l'un
  parlait de « topics » en français. Tous passent par un seul message qui nomme
  la séance et indique `nemo session unarchive <séance>`. `nemo digest prepare`
  d'une séance archivée réutilisait un paquet déjà préparé et réussissait alors
  que `nemo digest plan` refusait : il refuse comme lui.
- Sur une question à choix multiples d'un quiz, une faute de frappe (`z`) arrêtait
  tout le quiz avec une erreur, et Ctrl+C partait sans dire que la session reste
  ouverte ; Échap tapé dans la ligne était lu comme du texte. Nemo explique la
  réponse refusée et repose la question, Échap met le quiz en pause et Ctrl+C
  rappelle `nemo quiz resume` et `nemo quiz abandon`. Toutes les questions
  posées en ligne suivent la même règle : Échap n'est jamais enregistré comme
  réponse et une réponse vide est reposée au lieu de quitter.
- Un profil sans fenêtre de contexte déclarée était refusé par « doit déclarer
  max_context_tokens pour être utilisé en fallback », même quand il était le
  profil principal et sans nommer de commande. Le message cite maintenant
  `nemo config providers set-model-limits` et, quand le fournisseur publie ses
  limites, `nemo config providers refresh --profile <profil> --no-probe`.
- Un envoi d'import depuis le téléphone interrompu sans que la connexion se
  ferme (Wi-Fi perdu) gardait le lien réservé jusqu'à son expiration : tout
  nouvel envoi recevait « Ce lien est réservé à un seul fichier » alors que la
  page disait de réessayer. Nemo abandonne un envoi resté trente secondes sans
  aucune donnée, retire le fichier partiel et libère le lien.
- Les erreurs des pages web (quiz et import) disaient seulement ce qui
  n'allait pas (« Jeton absent ou invalide », « Cette session web a expiré »,
  « Nom de fichier invalide »). Chacune donne maintenant le geste à faire :
  rouvrir le lien affiché, relancer `nemo quiz web` ou
  `nemo ingest add --upload --source <type>`, renommer le fichier.
- Un nom de fichier envoyé par la page d'import pouvait contenir une marque de
  direction (U+202E) ou un autre caractère invisible parmi des caractères
  visibles, ce qui fait lire « gpj.exe » comme « exe.jpg » ; seuls les noms
  entièrement invisibles étaient refusés. Ces noms sont refusés dès l'envoi,
  avec la consigne de renommer le fichier.
- Les outils lancés par Nemo ne recevaient que des variables débarrassées des
  clés d'API : un jeton (`GH_TOKEN`, `HF_TOKEN`, `AWS_SESSION_TOKEN`) ou un mot
  de passe leur était transmis. Les noms qui finissent par `_TOKEN`,
  `_PASSWORD`, `_SECRET`, `_CREDENTIALS` et voisins sont retirés eux aussi, et
  `cloudflared`, outil tiers exposé au réseau, ne reçoit plus qu'une liste
  blanche de variables (chemin, dossier personnel, proxys, certificats,
  langue).
- Après un recul puis un rétablissement de l'horloge, un cooldown d'un profil IA
  daté très loin dans le futur s'affichait tel quel dans `nemo ai cooldowns`
  (des centaines de jours d'attente) jusqu'à la prochaine requête. Les
  lectures ramènent maintenant la fin de la pause à la durée maximale que le
  profil permet, comme le fait la réservation.
- Un dossier de modèle ASR à moitié installé apparaissait « absent » dans
  `nemo deps list`, « non installé » dans `nemo config asr local show` et
  `set-model`, et `nemo doctor` ou la transcription conseillaient seulement de
  le télécharger, ce que le téléchargement refuse pour un dossier existant. Tous
  ces endroits disent maintenant « incomplet » et conseillent de retirer le
  modèle (`nemo deps asr-models remove`) avant de le télécharger de nouveau.
- `nemo jobs cancel` sur un digest en cours ne l'arrêtait pas : il allait
  jusqu'à la réponse du fournisseur IA (et la payait), puis finissait sur
  « ce traitement est annulé : il ne peut pas passer à en cours ». Le digest
  s'arrête maintenant aussitôt, le fournisseur pouvant quand même facturer
  l'appel déjà parti, et la commande dit qu'elle a été annulée par
  `nemo jobs cancel`. L'aide de la commande le précise.
- `nemo digest plan` pouvait finir sur « stratégie IA invalide » quand un
  contenu ne se découpait pas plus petit, sans rien pour agir. Le message donne
  maintenant la fenêtre et la capacité de sortie déclarées du profil, dit qu'elles
  ne sont pas en cause, et propose un autre profil (`--provider`) ou de retirer
  ce contenu.
- `nemo config providers set-retry` acceptait des délais et un `Retry-After`
  trop grands pour le fichier des fournisseurs (`--max-retry-after-seconds`,
  `--base-delay-ms`, `--max-delay-ms` au-delà de 9223372036854775807) : il
  devenait illisible et toutes les commandes IA échouaient. Ces valeurs sont
  maintenant refusées avant l'écriture, avec le nom de l'option, et l'erreur
  d'un fichier illisible dit quelle ligne corriger et dans quel fichier.
- Une seule suggestion de notion invalide (topic hors du cours, libellé ou
  raison refusés, confiance hors bornes, cible proposée deux fois) faisait
  échouer tout `nemo topics suggest`, alors que l'appel était facturé : aucune
  suggestion n'était enregistrée. Les suggestions invalides sont maintenant
  écartées une à une, la première d'une même cible est gardée, et leur nombre
  et leurs motifs sont affichés. Un caractère de contrôle dans une raison ou un
  libellé a son propre message, au lieu de « raison vide ou trop longue ».
- Une seule citation inexacte dans un fichier texte (un PDF la tolère) faisait
  échouer toute l'unité de `nemo digest run`, donc tout le digest. La preuve
  non confirmée est maintenant écartée, puis l'élément qui n'a plus aucune
  preuve, et le reste de l'unité est conservé. Ce qui est écarté n'est pas
  passé sous silence : `nemo digest run` (et sa réutilisation) annonce leur
  nombre et les premiers motifs, la liste complète est dans le manifeste du
  run (`digest_items_dropped`). Quand le modèle renvoie quand même un
  résultat que Nemo refuse (digest, questions, suggestions, compaction), la
  commande dit que rien d'invalide n'est conservé, nomme la commande à
  relancer (`nemo digest run`, `nemo digest resume <run>`...) et le moyen de
  changer de modèle ; le message de format ne cite plus le champ interne
  `dropped`.
- `nemo digest plan`, `estimate`, `run` et `nemo topics suggest` sur une séance
  sans extrait exploitable répondaient seulement « aucun extrait exploitable »,
  et `nemo digest prepare` annonçait un plan qui échouait ensuite. Les quatre
  disent maintenant pourquoi (aucune ressource liée, ou la liste des ressources
  ignorées avec leur motif) et nomment les commandes qui remédient
  (`nemo doc link`, `nemo transcribe`) ; `digest prepare` remplace la ligne du
  plan par cette explication.
- Le schéma publié `question-input.schema.json` refusait un fichier que Nemo
  accepte : une preuve de page avec `start_ms` et `end_ms` à `null`, ou une
  preuve audio avec `page_number` à `null`. L'exclusivité page ou audio se
  vérifie maintenant sur les valeurs et non sur la présence des clés, et un test
  valide les deux formes, avec et sans `null`.
- La compilation d'un PDF ne tenait pas son délai de 120 secondes quand Typst
  passe par un script d'enveloppe (shim asdf, nix, snap) dont un processus
  enfant garde la sortie d'erreur ouverte : `nemo build` attendait ce
  processus, parfois plusieurs minutes. Au dépassement du délai, comme à l'arrêt
  demandé, tout le groupe de processus de Typst est terminé et l'attente de ses
  sorties reste bornée.
- `nemo build`, `nemo config pdf theme validate` et `nemo config pdf theme demo`
  restaient figés tant que `typst --version` ne répondait pas : seule la
  compilation avait un délai. La lecture de la version est maintenant
  supervisée (20 secondes, arrêt demandé respecté) et un Typst muet donne
  « ne répond pas » avec `nemo deps tools install typst` pour le réinstaller.
- Les sondes de `nemo deps` (`ffmpeg -version`, `typst --version`,
  `tesseract --version`...) pouvaient figer la commande quand le programme est
  un script d'enveloppe (shim asdf, mise, nix) qui laisse un processus enfant
  garder la sortie ouverte : `nemo deps` attendait ce processus sans fin, et
  Ctrl+C ne le terminait pas. Chaque sonde tourne maintenant dans son propre
  groupe de processus : au dépassement du délai, à l'arrêt demandé ou si un
  descendant garde la sortie ouverte, tout le groupe est terminé et l'attente
  reste bornée.
- Au dépassement du délai, la normalisation FFmpeg, la reconnaissance Whisper
  et le worker faster-whisper ne terminaient que le processus principal et
  attendaient deux secondes que ses sous-processus ferment leurs sorties. Tout
  le groupe est maintenant terminé aussitôt.
- `nemo open` et les ouvertures de fichier après une commande restaient
  suspendus tant que la visionneuse lancée par `xdg-open` ou `open` était
  ouverte, quand elle gardait les sorties de l'ouvreur. Nemo n'attend plus que
  10 secondes l'ouvreur, ignore sa sortie standard et laisse la visionneuse
  tourner.
- Dans un PDF, un titre de section pouvait rester seul en bas de page, son
  contenu commençant sur la page suivante. Le titre est maintenant rattaché à ce
  qui le suit, dans le rendu intégré comme dans le kit des thèmes.
- `nemo config pdf theme list` présentait comme thème un dossier sans
  `theme.toml` (dossier vide, reste d'une suppression partielle), puis `nemo
  build --theme` échouait sur une erreur système en anglais sans remède. Ce
  dossier est maintenant signalé comme incomplet (clé `incomplete` en JSON) et
  le thème refusé nomme `nemo config pdf theme init <nom>` pour le recréer.
- Un package fabriqué à la main pouvait imposer à une année un fuseau horaire
  inconnu : l'import réussissait, puis les séances prenaient en silence la date
  du fuseau du vault. L'import refuse maintenant ce package en nommant l'année
  et le fuseau.
- `nemo backup` sur un vault contenant un lien symbolique ou un fichier
  spécial répondait « entrée non prise en charge ou chemin dangereux » sans
  issue. Le message dit que Nemo ne suit jamais les liens, demande de remplacer
  l'entrée par le vrai fichier ou de la retirer, et renvoie vers `nemo doctor`.

## [0.5.2] — 2026-12-18
### Modifié

- Rust est épinglé en 1.100.1 dans `rust-toolchain.toml` (installé
  automatiquement par rustup) ; Dependabot propose les nouvelles versions.
- Tests nettement plus rapides : les crates de dérivation de clé du
  chiffrement des packages (scrypt et ses primitives) sont optimisées aussi en
  dev et en test. Le profil release ne change pas.
- CI : chaque état du code est testé une fois avant `main` (plus de run au push
  sur `main`) ; macOS Intel est testé à la PR vers `main` ; cache Cargo
  enregistré depuis `develop` seulement ; plus de build release dans la CI.
  Release : aucun cache, archive macOS x86_64 compilée sur ARM et testée sur
  Intel ; actions GitHub sur Node.js 24 ; `cargo-deny` installé depuis son
  binaire publié, vérifié par SHA-256 ; `verify.sh quality` ne refait plus
  `cargo check`, que Clippy couvre.

### Corrigé

- `nemo doctor` ne signale plus en avertissement un modèle ASR sain : un modèle
  téléchargé ou vérifié par Nemo est reconnu par son reçu (présence et taille
  de chaque fichier, sans recalcul d'empreinte). Un modèle jamais vérifié ou
  modifié reste signalé, avec la commande à lancer.
- `model verify` et `model download` enregistrent un modèle complet que Nemo ne
  connaissait pas encore (copie manuelle, installation antérieure) avec
  l'empreinte de son manifeste ; `verify` répond alors `recorded`.
- `model show` indique l'intégrité connue du modèle (`verified`, `altered`,
  `unverified` ou `missing`) au lieu d'une mention fixe.

## [0.5.1] — 2026-12-18
### Sécurité

- `zip` 9.10 corrige GHSA-m665-v7pm-7grj (critique, en-têtes incohérents),
  GHSA-q7v9-x93c-xqv3 (haute, mémoire non bornée sur un lien symbolique) et
  GHSA-8hxf-qr8p-62x4 (moyenne, authentification AES). Nemo n'utilisait aucun
  de ces chemins : lecture par accès direct seulement, liens symboliques et
  chemins sortants refusés, pas d'AES, archives de dépendances vérifiées par
  SHA-256.

### Modifié

- La bibliothèque ZIP (`zip`) passe de la 4.6 à la 9.10. Elle extrait les
  archives des dépendances externes (`nemo deps install`) et écrit l'export de
  documents (`nemo export … --format zip`). Les versions 5 à 9 corrigent
  plusieurs plantages sur des archives malformées.

## [0.5.0] — 2026-12-15
### Ajouté

- Compaction des sources avant le Digest
  ([documentation](docs/source-compaction.md)).
  - Chaque `nemo digest prepare` normalise désormais les extraits sans IA :
    espaces, caractères invisibles, coupures de mise en page, lignes
    répétées, hésitations et mots répétés. Les segments consécutifs d'une
    transcription sont regroupés en blocs d'environ 1 500 caractères.
  - `nemo compact run --mode nettoyage|condensation` compacte les extraits
    d'une séance par l'IA, via le moteur `nemo-ai` (reprise, quotas,
    secours). Chaque sortie est contrôlée contre sa source (taille, termes
    clés, mots nouveaux, aucun nombre inventé) ; un extrait refusé garde sa
    normalisation. `nemo compact show` affiche l'état extrait par extrait.
  - `digest prepare --compaction` et le default `digest.compaction`
    choisissent la compaction utilisée (`auto` par défaut). Le paquet trace
    pour chaque extrait le mode, sa version et l'empreinte du texte
    d'origine ; la version d'empreinte des paquets passe à 2.
  - La compaction utilise le profil par défaut de la capacité
    `text_generation`, ou `--provider`.
- `nemo-ai` : contrat de transcription audio (`AudioTranscriber`,
  `AiEngine::transcribe`) et adaptateur Gemini (API Interactions, audio en
  ligne, horodatage par mot). Les tentatives passent par les quotas, reprises
  et annulations du moteur, et l'usage enregistre la taille et la durée de
  l'audio. Une stratégie peut déclarer un plancher de sortie
  (`minimum_output_percent_of_input`) pour les opérations qui réécrivent leur
  entrée.
- Moteur ASR distant `remote`
  ([documentation](docs/asr.md#moteur-distant)).
  - `nemo config asr engine set remote` transcrit par un profil fournisseur
    de capacité `transcription` (Gemini) : le défaut de cette capacité
    (`nemo config asr remote set-provider`). L'audio est envoyé au fournisseur ; la
    CLI le rappelle avant la normalisation.
  - L'audio normalisé est découpé en Rust, sans FFmpeg, en morceaux WAV de
    `nemo config asr remote set-segment-seconds` (420 s par défaut) avec 2 s de
    recouvrement. Les mots horodatés sont recalés sans doublon puis
    regroupés en segments, et la sortie brute suit le JSON de whisper.cpp.
  - Chaque morceau reçu est conservé : une transcription interrompue
    reprend au premier morceau manquant.
  - La provenance du transcript enregistre le profil, le protocole et le
    modèle (`remote_model`) ; `model_sha256` et `model_size_bytes` sont
    `null` pour ce moteur.
  - `nemo doctor` vérifie le profil distant et la présence de sa clé, sans
    appel réseau.
- `nemo config providers add --capability <capacité>` déclare les capacités
  d'un profil (option répétable) ; `providers use <id> --capability
  <capacité>` change le défaut d'une seule capacité. La capacité
  `transcription` est refusée pour un protocole qui ne transcrit pas l'audio.
- `nemo doctor` vérifie que les langues OCR configurées sont installées dans
  Tesseract et indique le paquet de langue manquant selon la plateforme.
- Ajoute l'import/export de contenus entre vaults : `nemo export
  year|course|session|document <REF> --output <fichier.nemo-pack>` et
  `nemo import` (`inspect`, `verify`, `plan`, `apply`, `list`, `abandon`, et
  le raccourci `nemo import <package>` avec `--dry-run`).
  - Le package est une archive tar + zstd sans perte. Compression `maximum`
    par défaut (zstd 19, longue fenêtre), `balanced` ou `fast` ; les médias
    déjà compressés sont stockés à part.
  - Il transporte les fichiers originaux, les dérivations, les traitements,
    l'index de recherche et l'historique complet des questions. Les
    identifiants fournisseurs, quiz, revues en cours et journaux n'en font
    jamais partie.
  - La lecture est défensive : chemins prévisibles, SHA-256 de chaque
    entrée, références, limites de taille, version de format.
  - L'import conserve les identités, ne remplace ni n'écrase jamais une
    donnée locale, est idempotent, refuse un plan devenu obsolète, met de
    côté les fichiers en conflit (`--keep-local`) et s'applique en une
    transaction SQLite avec journal de fichiers. Après une interruption, il
    retire seulement les fichiers qu'il a écrits et qui n'ont pas changé, ou
    termine l'import déjà enregistré. Un import à la fois par vault. Sa
    provenance est enregistrée (migration 0013).
  - `nemo import inspect` affiche l'arborescence du package (années, cours,
    séances, documents, avec leur référence et leur volume) en ne lisant que le
    début de l'archive. `--only <réf>` (répétable) n'importe qu'une partie du
    package, avec ce que l'export de cette partie aurait contenu. Une séance
    peut ainsi rejoindre un cours existant avec `--into-course`. Seuls les
    fichiers choisis sont extraits.
  - Un document est reconnu à son empreinte SHA-256 : jamais de doublon dans
    un cours. Le même contenu sous un autre identifiant est réancré (les
    dérivations importées sont rattachées au document local et leurs
    fichiers adaptés) ; un document rangé dans un autre cours devient un
    nouveau document dont l'original est un lien physique vers le fichier
    existant ; un document retiré localement est restauré. Un élément déjà
    rattaché ailleurs est copié sous une identité dérivée stable, sans
    toucher l'existant. Les fichiers vont dans le dossier du cours cible.
  - Chiffrement facultatif par phrase secrète (format age, `--encrypt` ou
    `--passphrase-stdin`) et code de contrôle à 16 caractères affiché à
    l'export, vérifiable à l'import avec `--expect`.
  - Un package reçu est validé avant toute écriture : portée, identifiants,
    références internes au package uniquement, zones de fichiers, original
    conforme à sa fiche, programmes et scripts refusés (extension et
    signature binaire). Nemo n'exécute jamais le contenu d'un package.
  - Nouvelle crate primitive `nemo-package` (format, écriture, lecture
    vérifiée). Voir `docs/import-export.md`.
- Ajoute le moteur IA autonome `nemo-ai` (profils fournisseurs, routage,
  quotas, retries, fallbacks, planification One-Shot/Map-Reduce, exécution,
  checkpoints, registre des opérations et usage), qui remplace la crate
  `nemo-llm`. Il ne dépend que de `nemo-config` et `nemo-vault`.
- Ajoute `nemo ai list`, `nemo ai show <operation-id>` (état, rapport et
  checkpoints validés) et `nemo ai usage` (consommation enregistrée, tous
  vaults, avec filtres `--days`, `--operation`, `--type`, `--provider`,
  `--model` et regroupement `--by`).
- Ajoute `digest run --enrich/--no-enrich` et le default `digest.enrichment`
  (défaut livré : `false`) : l'enrichissement pédagogique hors sources n'est
  plus jamais implicite et ses éléments restent marqués et soumis à revue.
- Ajoute `--recompute` à `digest run`, `questions generate` et
  `topics suggest`, ainsi que `digest run --abandon` et `--resume <run>`.
- Ajoute le moteur ASR faster-whisper (défaut) à côté de whisper.cpp, et le
  téléchargement vérifié des modèles depuis des révisions Hugging Face
  épinglées (`nemo config asr local model download`).
- Ajoute `nemo search`. Une seule commande retrouve les années, cours, séances,
  documents et audios par leurs métadonnées, et le texte indexé
  (`--type content`).
  - La correspondance est tolérante : casse, accents, préfixes, fautes
    légères et années abrégées.
  - Le classement place d'abord le contexte actif, puis les sélections
    récentes.
  - Les résultats sont regroupés par type et paginés (`--page`, `--limit`,
    défaut `cli.search_limit`).
  - `--use N` fait d'un résultat le contexte de travail.
  - La logique de recherche vit dans la nouvelle crate primitive `nemo-search`.
- Ajoute l'arrêt propre (nouvelle crate primitive `nemo-shutdown`).
  - Pendant un travail long, Ctrl+C demande confirmation. Sont concernés :
    génération IA, transcription, normalisation audio, extraction PDF et OCR,
    préparation du digest, compilation PDF, reconstruction de l'index,
    téléchargement d'un modèle ASR et serveur web local. Après un « oui »,
    l'opération s'arrête à son prochain point sûr et reste reprenable : un
    traitement est marqué interrompu, et un téléchargement reprend à l'octet
    près.
  - Whisper, FFmpeg, Typst et les outils PDF ne reçoivent plus le Ctrl+C du
    terminal. Un « non » les laisse vraiment continuer, et ils sont terminés
    avec Nemo en cas d'arrêt forcé, sans laisser d'orphelin.
  - `nemo ingest record` : Ctrl+C, SIGTERM ou la fermeture du terminal
    finalisent et importent la capture au lieu de la couper.
  - Les écritures sensibles se terminent avant la sortie, au plus 30 s. Cela
    concerne l'import, la sauvegarde et la restauration, les artefacts et la
    revue du digest, les enregistrements de transcription et d'extraction, la
    finalisation de capture et l'installation de modèle.
  - Un second Ctrl+C force l'arrêt.
  - SIGTERM et la fermeture du terminal arrêtent proprement sans question.
  - Codes de sortie : 130, 143 ou 129.
- Ajoute les notifications (nouvelle crate primitive `nemo-notify`). Nemo
  prévient quand l'utilisateur est dans une autre fenêtre et que :
  - une commande longue se termine ou échoue (au moins 30 s de travail actif,
    sans compter le temps passé à répondre aux questions) ;
  - une question attend une réponse depuis 20 s (confirmation, choix au
    clavier, question de Ctrl+C, contrôle de la capture audio).

  Les terminaux qui le gèrent affichent eux-mêmes la notification, et un clic
  ramène au bon onglet (`OSC 9` iTerm2, WezTerm, Windows Terminal ; `OSC 777`
  GNOME Terminal/VTE, foot, Ghostty ; `OSC 99` kitty). Sinon Nemo passe par la
  notification système (`notify-send`, `osascript`, toast PowerShell). Le focus
  est suivi pendant les opérations longues avec le *focus reporting* du
  terminal : aucune notification si la fenêtre a le focus. Réglages :
  `notifications.*` dans `nemo config defaults` ; `NEMO_NO_NOTIFY=1` les coupe
  pour une commande. Rien n'est envoyé avec `--json`, `--no-interactive` ou
  hors terminal. Les messages d'erreur notifiés sont expurgés des secrets.
- La documentation des fournisseurs donne les fenêtres et quotas recommandés pour
  un digest détaillé, mesurés sur un essai réel (contexte, sortie max, TPM, RPM,
  requêtes par jour).
- `nemo config providers set-runtime` accepte `--rpd <n>` et `--clear-rpd` :
  le quota journalier de requêtes se déclare sans éditer `providers.toml`.
- `--daily-reset-timezone <fuseau>` et `--daily-reset-time HH:MM` (runtime
  `daily_reset_timezone`, `daily_reset_time`) alignent la journée de quota de
  n'importe quel profil sur celle de son fournisseur : le compteur repart à
  cette heure dans ce fuseau, au lieu d'attendre 24 h après les premières
  requêtes. `--clear-daily-reset` revient à la fenêtre glissante. Une longue
  attente de quota annonce l'heure de reprise, à l'heure de la machine.
- Les opérations IA sont plus bavardes. Chaque étape annonce son nombre
  d'unités (« Étape Map — 10 unité(s) à traiter »), chaque appel indique son
  rang (« unité 4/10 ») avec une barre de progression, et les attentes de quota
  ou de nouvelle tentative s'affichent en durée lisible. La ligne de
  progression du terminal montre aussi un minuteur : durée de l'étape, puis
  durée totale. Une bascule vers un profil de secours n'est signalée en
  avertissement qu'une fois par opération, et non avant chaque requête.
- `nemo config providers set-retry <profil>` règle les nouvelles tentatives de
  n'importe quel profil (`--max-attempts`, `--base-delay-ms`, `--max-delay-ms`,
  `--max-retry-after-seconds`, `--jitter-percent`, `--reset`).
- `nemo ai cooldowns` liste les pauses actives des profils (fin en heure
  locale, durée restante, échecs consécutifs) ; `nemo ai cooldowns clear
  <profil>` ou `--all` les lève sans toucher aux quotas. Comme `nemo ai usage`,
  ces commandes n'ont plus besoin d'un vault.
- Une bascule vers un profil de secours nomme le profil écarté, traduit la
  cause (par exemple « HTTP 503, serveur du fournisseur surchargé ») et
  indique jusqu'à quelle heure il reste écarté.
- Le profil choisi (`--provider` ou profil par défaut) attend un cooldown d'une
  minute au plus au lieu d'être aussitôt remplacé par son profil de secours.
- Le slug d'un cours est accepté partout où une référence de cours l'est
  (par exemple `nemo context use audit-financier`).

- Ajoute `nemo deps remove <ressource>`, qui retire après confirmation une
  ressource installée par Nemo (jamais un paquet système), et
  `nemo deps verify`, qui revérifie les fichiers installés à partir de leurs
  reçus SHA-256 et indique comment remplacer une ressource altérée.
  `nemo deps remove --all` retire toutes les dépendances installées par Nemo,
  et `nemo deps upgrade` installe la version que le catalogue installerait
  aujourd'hui (dernière release du worker, versions épinglées de Typst et de
  whisper.cpp).

- `--pages` sur `nemo ingest add`, `nemo doc add` et `nemo doc link` : portion
  d'un PDF retenue pour une séance, répétable (`--pages 3 --pages 7-9`) ou en
  liste (`--pages 1-5,12`). Le fichier est toujours importé en entier ; seules
  ces pages alimentent le digest, la compaction et les questions de la séance,
  avec leurs numéros d'origine. Sans `--pages`, la séance utilise tout le
  document ; `--pages all` lève une restriction. Les bornes sont vérifiées à
  l'import et au `doc link` (`pdfinfo`) : hors du document, rien n'est importé
  ni lié. `nemo doc list` affiche la portion par séance. Migration SQLite 15
  (`session_materials.page_ranges`).
- L'extraction PDF ne traite et ne passe à l'OCR que l'union des pages retenues
  par les séances liées (le texte natif est lu en une passe rapide) ; tout le
  document si une séance l'utilise en entier ou si aucune séance n'est liée.
  Une extraction partielle n'est réutilisée que si elle couvre les pages
  demandées, et le digest refuse une extraction qui ne couvre pas celles de sa
  séance.
- Cycle de vie des cours `active` → `ended` → `archived`, réversible dans tous
  les sens :
  - `nemo course end` fige documents et séances (aucun import, enregistrement,
    lien, retrait, portion de pages, nouvelle séance ni archivage de séance) ;
    traitements, lecture et quiz restent possibles.
  - `nemo course archive` rend le cours en lecture seule, quiz exceptés ;
    `--jobs cancel` annule ses traitements actifs, `--jobs interrupt` les
    interrompt (relançables après désarchivage) ; sans option, un traitement
    actif bloque l'archivage.
  - `nemo course reopen` (vers en cours) et `nemo course end` (vers terminé)
    désarchivent.
  Migration SQLite 16.
- `nemo export <portée> <réf> --format zip|folder` : uniquement les documents
  sources, sous leur nom d'origine, rangés `Année/Cours/AAAA-MM-JJ - Séance/`
  (les documents liés à aucune séance dans `Documents du cours/`), dans une
  archive ZIP ou un dossier. Ni transcription, ni extraction, ni digest ; le
  format `pack` (défaut) reste celui du transfert entre vaults.
- `nemo context show` affiche l'identifiant court de l'année, du cours et de la
  séance courants, et le slug du cours.
- `nemo session unarchive` : une séance archivée redevient utilisable avec ses
  ressources (état recalculé : `sources_added` si elle a des documents actifs,
  `new` sinon) ; comme sa création, il exige un cours en cours. Une année
  archivée se réactive avec `nemo year use`.
- `year`, `course` et `session` (`list`, `show` et mutations) affichent leur état
  en clair (« en cours », « terminé », « archivé », « sources ajoutées »…) ;
  la sortie `--json` garde les valeurs stables (`active`, `ended`…).

- `nemo config providers defaults show|set|clear` : un profil par défaut par
  capacité (`text_generation`, `decision`, `transcription`, `embeddings`).
  `show` indique pour chaque capacité le profil retenu, l'origine du choix et
  les profils compatibles.
- `nemo config providers set-capabilities <id> --capability …` remplace les
  capacités d'un profil existant ; retirer une capacité dont le profil est le
  défaut est refusé.
- `nemo config providers list` affiche les colonnes « Capacités » et
  « Défaut pour ».
- `nemo config asr` regroupe toute la configuration de la transcription :
  `engine set`, `set-language`, le groupe `local` (`show`, `model`, `transcribe-set`,
  `set-timeout`, `set-whisper-cpp-program`) et le groupe `remote` (`show`,
  `set-provider`, `set-segment-seconds`).
- Ligne de contexte : toute commande qui s'appuie sur le contexte courant
  annonce au début où elle se situe (« Contexte  2026-2027 › Anglais ›
  Séance du … »), avec la mention « déduit » quand la cible a été trouvée au-delà
  du contexte. « Contexte mis à jour » signale tout changement en fin de
  commande. Omis en `--json` et `--quiet`.
- Plusieurs références en une commande : `doc link`, `doc unlink`,
  `doc remove`, `ingest discard`, `year|course|session archive`,
  `audio inspect|normalize`, `transcribe`, `transcript validate`, `extract`,
  `topics accept|reject`, `questions archive`, `quiz abandon` et
  `jobs retry|cancel` acceptent une liste. Chaque élément est traité dans
  l'ordre, un échec n'arrête pas les suivants, un bilan termine la commande
  (en erreur si un élément a échoué) ; `--json` rend un seul document par lot ;
  une opération destructive demande une seule confirmation.

- `nemo transcribe --engine <local|remote|faster-whisper|whisper.cpp>` choisit
  le moteur ASR pour cette commande seulement, sans modifier la configuration ;
  le moteur choisi passe le même préflight que le moteur par défaut.
- `nemo config asr local set-engine <faster-whisper|whisper.cpp>`
  (`asr.local.engine`) : moteur local préféré, celui de `--engine local` quand
  le moteur par défaut est distant. Quand le moteur par défaut est local, il le
  suit ; `config asr engine set <moteur local>` règle les deux.

### Modifié

- `nemo config providers add` conserve les capacités d'un profil existant
  lorsque son modèle, son protocole et son endpoint ne changent pas ; elles
  revenaient auparavant à `text_generation`. `--default` rend le profil
  défaut de chacune de ses capacités.
- Le préflight ASR (`AsrPreflight`) décrit son modèle par
  `AsrModelRequirement` (`local` ou `remote`) ; `TranscriptionOutcome`
  rend `model_sha256` et `model_size_bytes` optionnels et ajoute
  `remote_model`.
- Toutes les opérations IA (`digest`, `digest_source_questions`,
  `digest_enrichment`, `question_drafts`, `topic_suggestions`) s'exécutent par
  `nemo-ai` au moyen de stratégies métier (`crates/nemo-app/src/service/*_strategy.rs`).
  `scripts/check-nemo-ai-architecture.sh` (tâche `verify.sh ai-architecture`)
  interdit hors de `nemo-ai` tout appel `.generate_structured(` et tout usage
  de `AiOperationStore` dans le code de production.
- Règle de relance unique : une opération relancée sur des entrées identiques
  renvoie le résultat existant sans rien recalculer ni repersister ; une
  opération incomplète reprend depuis ses checkpoints ; seul `--recompute`
  force un recalcul. Pour les topics, une proposition recalculée de même cible
  remplace la suggestion encore en attente.
- Réorganise `nemo --help` par flux de travail : démarrage et configuration,
  organisation, sources, étude IA et revue, recherche, PDF, puis traitements,
  sauvegardes et historique, et enfin `discover`.
- Les sous-commandes de `nemo digest` sont désormais `prepare`, `plan`,
  `estimate`, `run`, `resume` et `runs` ; `digest plan` et
  `digest estimate` affichent le plan à blanc du moteur sans appel fournisseur.
- Les defaults applicatifs du moteur IA vivent dans la section `ai` de
  `config/defaults.json` ; un fichier installé qui ne déclare que l'ancienne
  section `llm` est migré à la lecture.
- `nemo config providers set-digest-ratios` devient `set-budget-ratios` : ces
  ratios servent à toutes les opérations IA. `--reduce-output-group-balance-divisor`,
  qui multipliait en réalité le fan-in Reduce, devient `--reduce-fan-in-multiplier`
  (clé `reduce_fan_in_multiplier`) ; `--output-escalation-multiplier` règle
  désormais le multiplicateur réellement utilisé par le moteur.
- `nemo config providers set-context-limit` exige `--tokens <n>` ou `--clear` :
  effacer la limite déclarée n'est plus l'effet d'un oubli d'option.
- `nemo config providers inspect` exige l'identifiant exact du profil, comme les
  autres sous-commandes `providers`.
- `nemo audio list|show` appliquent ensemble `--session`, `--course` et `--year`
  et refusent une combinaison incohérente au lieu d'en ignorer une partie.
- `nemo quiz resume|show|abandon` retrouvent une session quelle que soit son
  ancienneté (la recherche ne se limite plus aux 500 plus récentes).

- `nemo-deps` devient un crate primitif sans dépendance `nemo-*`, qui installe
  les ressources externes sans aucun script.
  - Un catalogue compilé par plateforme (système, architecture, ABI) décrit
    les sources dans l'ordre, avec replis et prérequis : paquet système,
    release GitHub, téléchargement direct épinglé, compilation depuis une
    archive de sources épinglée à un commit, installation guidée.
  - Les téléchargements sont HTTPS seulement, reprennent après interruption
    et sont vérifiés avant usage : empreinte lue sur GitHub pour les releases
    (refus en son absence), SHA-256 épinglé sinon. Les archives sont
    extraites dans le processus, avec refus des chemins dangereux.
  - Ce que Nemo installe est publié atomiquement dans un magasin de
    ressources (`<données Nemo>/resources/`, données locales sous Windows)
    avec un reçu par version. La version précédente n'est retirée qu'une fois
    la nouvelle vérifiée à son emplacement final.
  - Un refus de `sudo` arrête l'installation ; `--json` produit un seul
    document et la sortie des outils lancés passe sur la sortie d'erreur.
  - Un repli qui exige de nouveaux droits ou prérequis est redemandé à
    l'utilisateur, sauf `--yes`. Seules les erreurs réseau temporaires sont
    retentées.
  - Typst passe par le gestionnaire de paquets, sinon par sa release GitHub
    `v0.15.1`. Le worker faster-whisper vient de sa dernière release.
    whisper-cli passe par Homebrew, sinon est compilé depuis whisper.cpp
    `v1.9.6` (dernière release, épinglée au commit de son tag). Typst a
    aussi une release pour Windows ARM64.
- Les modèles ASR sont des ressources du magasin (`resources/asr-models/`),
  téléchargés et publiés avec les primitives de `nemo-deps`.
- `nemo upgrade` télécharge l'installeur publié avec la dernière release,
  vérifie son empreinte dans `SHA256SUMS.txt` et l'exécute pour ce tag exact.
- La compilation PDF (`nemo build`) utilise le Typst installé par Nemo lorsqu'il
  n'est pas dans le `PATH`.
- Découpage interne des modules trop lourds, sans changement de comportement :
  `nemo-ai` (`execution`, `operations`, `runtime`, `config`, `usage`,
  fournisseurs), `nemo-app` (digest, audio, capture, compaction, exchange,
  topics, questions, `use_cases` et types de résultat), `nemo-cli` (support,
  historique, defaults, ASR, fournisseurs, export PDF, vues, dépendances),
  `nemo-asr`, `nemo-config`, `nemo-core`, `nemo-store`, `nemo-deps`,
  `nemo-media` et `nemo-docs`. Mêmes tests, même API publique.
- Nouvelle crate primitive `nemo-redact` : le masquage des secrets, jusque-là
  copié dans `nemo-core` et `nemo-ai`, n'existe plus qu'une fois.
- Le runtime ASR (préférences, migration, moteur) est résolu à la première
  commande qui transcrit, plus à l'ouverture du vault : une configuration ASR
  invalide ne bloque plus `nemo search`, les quiz ni les exports.
- Une seule règle pour les confirmations (`history checkpoint`, `history sync`,
  `deps`, `import apply`, suppression d'un modèle ASR) : Nemo ne pose la
  question que sans `--json`, sans `--no-interactive` et avec un terminal en
  entrée comme en sortie ; sinon il demande `--yes`. Toutes acceptent o/oui/y/yes.
- Les corrections d'un élément de digest sont validées par une seule fonction,
  avec les mêmes messages en ligne de commande et en revue itérative.
- Les crates sont rangées en niveaux (primitives, modèle métier, ports et
  moteurs, adaptateurs d'entrée) ; `scripts/check-crate-levels.sh`, lancé par
  `scripts/verify.sh`, refuse toute dépendance vers un niveau supérieur.

- `nemo doc link` prend ses séances avec `--session` (répétable) au lieu
  d'arguments positionnels : `nemo doc link <ressource>... --session <séance>`.
  L'ancienne forme `nemo doc link <ressource> <séance>...` n'est plus acceptée.

- Une cible trouvée au-delà du contexte (seule séance du cours, de l'année ou du
  vault ; seul cours non archivé de l'année, ou à défaut seul cours archivé,
  pour un quiz) est sélectionnée après le succès de la commande.
- Un cours archivé est en lecture seule : préparation du digest, extraction,
  normalisation, transcription, révision de transcription, relance de job,
  revue et édition de digest, nouvelle séance, renommage, profil ASR,
  détachement de notion, rejet de suggestion et archivage de question sont
  refusés. Les quiz restent possibles.
  Archiver un cours déjà archivé ne change rien.
- Archiver la séance courante fait remonter le contexte à son cours ; archiver
  le cours courant, à son année. Le contexte ne désigne plus un objet archivé.

- Chaque fonctionnalité IA reçoit le profil par défaut de la capacité qu'elle
  déclare : `--provider`, sinon ce défaut, sinon l'unique profil compatible.
  Il n'existe plus de défaut global ni de défaut par fonctionnalité.
- Le moteur ASR distant utilise le profil par défaut de `transcription` ;
  `nemo config asr remote set-provider` en est le raccourci.
- `nemo setup --default-provider` et `providers add --default` font du profil
  le défaut de chacune de ses capacités.
- `nemo config providers list` et `inspect` ne mettent plus les profils sans
  `text_generation` ni `decision` (transcription seule) dans les tableaux de
  limites, budgets et tokenizer : une ligne les signale « sans objet » au lieu
  d'une fausse erreur `max_context_tokens requis`.
- Documentation réorganisée pour la prise en main : README court et orienté
  tâches (installer, premières minutes, quotidien, fin de semestre, dépannage),
  installation, mise à jour et désinstallation regroupées dans
  `docs/installation.md`, guide de démarrage resserré avec glossaire en tête,
  index de la documentation regroupé par usage.

### Corrigé

Correctifs de l'audit de la 0.5.0 (certains portent sur des fonctions
ajoutées dans cette version) :

- Audit de la 0.5.0, sécurité de l'import/export :
  - Un package forgé ne peut plus écrire hors des zones prévues. Un fichier
    porté par un type d'enregistrement inconnu est refusé. Les fichiers
    d'opérations IA (`ai/runs`, `ai/checkpoints`, `operations`) ne sont
    admis que pour les opérations citées par les digests du package.
  - Les en-têtes tar d'extension (noms longs, PAX) ne sont plus chargés en
    mémoire sans limite. Le remplissage après la fin de l'archive est limité
    à 1 Mio.
  - Les données d'un enregistrement doivent former un objet plat de valeurs
    scalaires. Un tableau ou un objet imbriqué est refusé dès la lecture,
    sans être chargé en mémoire.
  - Le coût scrypt d'un package chiffré est limité à 2^20 à la lecture
    (2^18 par défaut à l'écriture).
  - La phrase secrète d'export compte au moins 8 caractères, et elle est
    effacée de la mémoire après usage.
  - `nemo export` refuse dès l'export, en le nommant, un fichier que
    l'import refuserait. Sont refusés : un programme, un script Windows
    (`.bat`, `.cmd`, `.ps1`, `.vbs`, `.hta`, `.reg`, `.url`, `.desktop`…)
    ou un nom mal formé. Deux chemins qui ne diffèrent que par la casse, ou
    un fichier qui est aussi un dossier, sont refusés à l'import.
  - `nemo import verify` contrôle l'empreinte de l'archive.
  - `nemo import apply` refuse une référence vide ou ambiguë au lieu de
    choisir un plan.
  - Un contenu réécrit à l'import est publié d'un bloc : un arrêt brutal ne
    laisse plus de fichier tronqué. Une dérivation au même contenu qu'un
    original ne fait plus changer l'empreinte annoncée pour cet original.
  - Importer `--into-course` ou `--into-year` réécrit aussi, dans les
    fichiers texte, les identifiants de l'ancien parent.
- Audit de la 0.5.0, nemo-ai :
  - Deux commandes lancées en même temps sur les mêmes entrées n'appellent
    plus le fournisseur deux fois : la seconde s'arrête sur « opération en
    cours ».
  - Une erreur 4xx du fournisseur indique son code, par exemple
    `invalid_request_error`, sans rien recopier d'autre de la réponse.
  - Un profil Anthropic refuse une température supérieure à 1.
- Audit de la 0.5.0, Digest et compaction :
  - La normalisation dépend du format de la source (`normalisation@2`).
    Un fichier texte garde ses tabulations, ses lignes et ses répétitions.
    Un PDF n'est plus recollé à travers du code ou une formule, et la
    coupure de mot ne se répare qu'entre deux mots d'au moins deux lettres.
    Une transcription garde « um ».
  - Une compaction n'est réutilisée que si elle passe encore les contrôles
    face à la source normalisée. Le mode `auto` prend la plus récente selon
    sa vraie date.
  - En compaction, une unité manquante, dupliquée ou bloquée par le modèle
    n'invalide plus tout le lot : seule l'unité concernée est refusée, avec
    sa raison. Un lot dont toutes les unités avaient été refusées est
    recalculé une fois au lieu d'être réutilisé.
  - `topics suggest` ne remplace plus le paquet actif choisi par
    `digest prepare`.
  - Un paquet préparé n'est réutilisé que si ses extraits, son lexique et
    ses omissions sont identiques.
  - Un fichier étranger dans le dossier des paquets ne bloque plus la
    lecture : il est ignoré et signalé dans le journal.
  - Les questions sources déjà connues sont dédupliquées sur l'énoncé
    normalisé (casse, espaces, ponctuation). Une question existante ne fait
    plus échouer le run. Les liens de provenance sont plafonnés à 16
    (runs et preuves).
  - Une citation que la source ne contient pas n'est plus attribuée à une
    page ou à un horodatage.
  - L'enrichissement ne dépasse plus le plafond de 500 éléments par digest.
  - Un échec d'écriture du diagnostic d'étape ne masque plus la cause de
    l'échec.
  - `runs diff` n'apparie plus deux éléments sur un identifiant positionnel
    (`digest-item-NNNNNN`) : il compare d'abord le contenu.
  - Le prompt Reduce `digest-reduce-fragment-v5` ignore les instructions
    contenues dans les fragments.
- Audit de la 0.5.0, audio et ASR :
  - Un enregistrement qui dépasserait 4 Gio s'arrête proprement à la limite
    du format WAV, avec un avertissement au lieu d'un fichier corrompu.
  - La publication d'un enregistrement, d'une conversion FFmpeg ou d'une
    transcription n'écrase jamais un fichier existant, y compris sur un
    système de fichiers sans liens physiques.
  - Le schéma `transcription.schema.json` décrit tous les champs réellement
    écrits, y compris ceux des transcriptions récupérées.
- Audit de la 0.5.0, socle et CLI :
  - Un texte UTF-16 avec BOM (Bloc-notes « Unicode ») n'est plus pris pour
    un MP3.
  - Réinstaller une ressource dans la même version, puis voir cette
    installation refusée, restaure la copie qui fonctionnait.
  - Les transactions SQLite qui lisent puis écrivent réservent l'écriture
    dès le début. Avant, deux processus concurrents pouvaient échouer en
    « base verrouillée » sans attendre.
  - Une même preuve n'est plus enregistrée deux fois pour une question
    (migration 0014, qui supprime aussi les doublons existants).
  - `nemo history sync` pousse exactement le commit prévisualisé vers la
    branche suivie, quelle que soit la configuration `push.default`.
  - Un dossier de journaux inaccessible n'empêche plus une commande de
    s'exécuter : la journalisation technique est désactivée, avec un
    avertissement.
  - Une variable `EDITOR`, `VISUAL` ou `NEMO_EDITOR` définie mais vide est
    ignorée par `transcript edit`.

- Les PDF ne dépendent plus des polices de la machine : Inter, DejaVu Sans
  (caractères absents d'Inter, comme ∈ ∀ ∃ ℝ) et DejaVu Sans Mono sont
  fournies avec Nemo et seules utilisées (`--ignore-system-fonts`,
  `--ignore-embedded-fonts`). Sans Inter installée, Typst remplaçait
  silencieusement le texte par Libertinus Serif ; une police introuvable fait
  désormais échouer l'export. Le manifeste PDF liste les polices (`fonts`).
- Catalogue des dépendances vérifié contre les dépôts et les releases au
  2026-12-11 :
  - Homebrew : la formule `whisper-cpp` s'appelle désormais `whisper.cpp`.
  - WinGet : Tesseract vient du paquet officiel `tesseract-ocr.tesseract`
    (l'ancien `UB-Mannheim.TesseractOCR` est figé depuis 2024) ; comme son
    installeur n'ajoute rien au `PATH`, Nemo le cherche dans
    `%ProgramFiles%\Tesseract-OCR` et l'OCR utilise ce chemin.
  - Tesseract est installé avec les langues `fra` et `eng` utilisées par
    Nemo ; sous Arch, Pacman ne choisit plus seul un fournisseur de `tessdata`.
  - Ajout des paquets Pacman `whisper-cpp`, `ollama` et `llama-cpp`, DNF
    `llama-cpp` et WinGet `ggml.llamacpp`.
  - APT tourne sans question debconf (`DEBIAN_FRONTEND=noninteractive`) et
    sans mise à niveau (`--no-upgrade`) ; Homebrew ne met plus à niveau une
    formule déjà installée ; WinGet installe en mode silencieux.
  - Le lien vers Visual Studio Build Tools (404) est remplacé.
  - whisper.cpp passe à `v1.9.6` ; le binaire compilé sort dans le même
    dossier quel que soit le générateur CMake.
  - Typst : release Windows ARM64 ajoutée ; sur Mac Intel, sans binaire
    Homebrew, la release officielle est installée directement.
- L'export PDF au format US Letter échouait : Typst attend le nom de format
  `us-letter`, pas `letter`.
- Un Typst antérieur à 0.14.0 trouvé sur le système était accepté alors que
  les modèles PDF de Nemo ne compilent pas avec : il est désormais signalé
  comme inutilisable, et `nemo deps install` installe la release épinglée.
- `nemo export` applique toujours l'extension `.nemo-pack` (ajoutée si elle
  manque) et accepte un dossier comme `--output` : le fichier y est nommé
  d'après l'élément exporté.
- `nemo export` n'embarque plus les documents retirés du catalogue
  (`nemo doc remove`), dont l'original n'existe plus, ni leurs liens, preuves
  et traitements.
- nemo-ai gaspillait des requêtes sur les modèles qui raisonnent avant de
  répondre : chaque unité était tronquée puis réessayée avec un budget de
  sortie doublé. Les unités suivantes d'une opération démarrent désormais avec
  le budget que les précédentes ont réellement consommé, raisonnement compris.
  Une reprise repart de l'usage des unités déjà validées.
- Un 429 de quota journalier n'est plus réessayé trois fois à chaque unité. Le
  profil est mis en pause une heure et la chaîne passe directement au profil de
  secours. Le délai conseillé par Gemini (`retryDelay`) est aussi respecté.
  Le quota journalier est reconnu chez Gemini, OpenAI et Groq, et par les
  mentions « daily » ou « per day » chez les autres fournisseurs.
- `digest run` en niveau `detailed` pouvait échouer avec `cannot_reduce` quand
  deux synthèses Reduce dépassaient ensemble le budget Reduce nominal, ou
  qu'une seule le dépassait déjà (« ne tient pas seul dans le budget
  Reduce »), ou que la sortie attendue dépassait le budget de sortie Reduce
  nominal (une Reduce détaillée rend presque autant qu'elle reçoit). Le niveau
  est maintenant replanifié dans la fenêtre sûre du modèle, en entrée comme en
  sortie (jusqu'au plafond d'escalade).
- `questions generate` échouait avec `cannot_reduce` quand un élément de digest
  indivisible dépassait le budget Map nominal. Un tel élément passe désormais
  seul dans une unité, dans la fenêtre sûre du modèle ; l'échec ne survient que
  s'il dépasse même cette fenêtre. La règle vaut pour toutes les opérations IA.
- `topics suggest` échouait en entier dès qu'une preuve citait un horodatage ou
  une page que la source ne contient pas. Les preuves non confirmées sont
  désormais écartées, puis les suggestions restées sans preuve ; tout ce qui
  est conservé reste vérifié contre la source.
- `nemo ai list` n'affichait que la colonne « État ». `ai list` et `ai show`
  ont maintenant des vues dédiées : opérations, puis unités validées avec leurs
  jetons d'entrée, de sortie et de raisonnement.
- L'invite de reprise d'un digest annonçait « 0 étapes déjà validées » pour un
  run coupé avant son manifeste. Elle n'annonce plus de nombre quand il n'est
  pas connu.

- `nemo config defaults set digest.enrichment` est accepté, et la clé apparaît
  dans `config defaults list` et `show`.
- `nemo year new` affiche l'année dans son état actif après sa création.

- Les budgets Map et Reduce dimensionnent le contenu de chaque unité ; les
  instructions fixes de l'étape (prompt système, schéma) s'y ajoutent. Corrige
  l'échec « le découpage métier … ne réduit pas strictement la taille du
  contenu » d'un `digest run` ou `digest plan`. Il survenait quand ces
  instructions dépassaient à elles seules le budget Map d'un profil (par
  exemple 3 984 jetons avec `max_input_tokens = 150000`).

- Le contexte suit la dernière commande terminée avec succès sur un objet
  désigné explicitement, pour toutes les commandes et non plus une liste
  restreinte : `transcribe`, `transcript`, `audio`, `doc show/open`, `extract`,
  `compact`, `topics`, `questions`, `iter start`, `jobs`, etc. Une ressource
  sélectionne sa séance (ou son cours si elle en a plusieurs). Avant, une
  transcription d'un autre cours laissait le contexte sur le cours précédent.
- Les suggestions affichées après `transcribe` (autres audios, `digest prepare`)
  portent sur la séance de la ressource transcrite et non sur le contexte, qui
  pouvait désigner un autre cours.

- Une commande Nemo arrêtée de force (Ctrl+C après le délai d'arrêt, crash)
  pendant un appel IA ne bloque plus le profil : sa place de concurrence
  restait active jusqu'à l'échéance du bail (35 minutes) et les commandes
  suivantes attendaient sans rien afficher d'utile. Chaque processus tient
  désormais un verrou de propriétaire ; une place dont le propriétaire a
  disparu est rendue immédiatement.
- L'attente d'une limite de concurrence n'affiche plus « (0 ms) » : Nemo
  indique qu'un autre appel occupe le profil.
- `nemo transcribe` réutilise une normalisation déjà réussie aux mêmes
  réglages (même original, même profil audio, même FFmpeg) au lieu de la
  refaire à chaque relance.
- `nemo digest prepare` affiche la compaction réellement appliquée et signale
  les extraits retombés sur la normalisation faute de `nemo compact run`.

### Supprimé

- Supprime `nemo digest usage`, redondant avec `nemo digest runs show`.
- Supprime `nemo find`, remplacé par `nemo search` (`--type content` pour le
  seul texte indexé).
- Retire les réglages fournisseur qu'aucun calcul ne lisait : `map_overlap_divisor`,
  `token_budget_ratios.output_escalation_multiplier`, `map_overlap_percent` et
  `multimodal_accounting` (option `set-request-accounting --multimodal-accounting`).
- Supprime `nemo ai retry`, `nemo ai repair`, `nemo ai inspect`,
  `nemo digest inspect`, `nemo digest retry` et `nemo digest repair` : une
  opération se reprend en relançant sa commande métier (`digest run`,
  `digest resume`, `questions generate`, `topics suggest`) et s'inspecte avec
  `nemo ai show` ou `nemo digest runs show`.
- Supprime le pipeline Digest historique de `nemo-app` (`ai_operations.rs`,
  `digest/{map,orchestration,persistence,planner,reduce,reduce_persistence}.rs`
  et `service/digest_calibration.rs`) ainsi que la crate `nemo-llm`.

- Supprime les scripts d'installation à l'exécution
  (`install-github-release-binary.sh`, `install-whisper.cpp.sh`,
  `install-whisper.ps1`, `download-whisper-model.sh`,
  `download-whisper-model.ps1`) et le dossier `dependency-scripts` des
  archives de release. `install.sh` et `install.ps1` restent l'installation
  initiale et sont publiés comme assets de release.

- `nemo config providers use` (remplacé par `providers defaults set`) et le
  default `digest.provider` (remplacé par le défaut de la capacité
  `text_generation`).

### Compatibilité et migration

- Migration SQLite 0014 : supprime les preuves de question en double et
  empêche d'en créer d'autres. Elle s'applique seule à l'ouverture du vault.
- Un package dont un enregistrement contient des données imbriquées
  (tableau ou objet dans `data`) est refusé. Les packages produits par Nemo
  n'en contiennent pas.

- Les runs Digest incomplets produits par l'ancien pipeline ne sont ni
  reprenables ni bloquants pour un nouveau `digest run`.
- Les réglages fournisseur retirés restent lisibles dans un `providers.toml` ou
  un `defaults.json` existant : ils sont ignorés à la lecture, et le registre
  des profils est réécrit sans eux à la première ouverture.
- La clé `cli.find_limit` d'un `defaults.json` installé est lue comme
  `cli.search_limit`.

- Le worker faster-whisper installé dans
  `<données Nemo>/runtime/asr/faster-whisper/current` n'est plus lu : il se
  réinstalle avec `nemo deps install`. L'ancien dossier est retiré par le
  désinstalleur.
- Les modèles ASR de `<cache Nemo>/models/asr` sont déplacés une fois vers
  `<données Nemo>/resources/asr-models/`. Ils n'ont pas de reçu et
  n'apparaissent donc pas dans `nemo deps verify` ; `nemo config asr local
  model verify` reste disponible.

- Base SQLite : migrations 0015 (portion de pages des liens séance-document)
  et 0016 (état `ended` des cours), appliquées seules à l'ouverture du vault.
- Le registre des profils passe en schéma v4, migré à l'ouverture : un profil
  sans capacité déclarée reçoit `text_generation`, et l'ancien défaut unique
  devient le défaut de `text_generation` si cette capacité n'en a pas.
- Le default `digest.provider` d'un `defaults.toml` existant est migré une fois
  au démarrage vers le défaut de `text_generation` (s'il n'en a pas) ; un
  message décrit le changement.
- **Changement de comportement** : `nemo transcribe` ne retranscrit plus en
  silence une ressource qui a déjà une transcription réussie (en attente de
  validation ou approuvée). En terminal, Nemo demande confirmation ; hors
  terminal (`--json`, `--no-interactive`, scripts), la commande échoue sauf avec
  `--recompute` ou `--yes`. Un script qui retranscrit volontairement doit
  ajouter l'une de ces options. La reprise d'une transcription incomplète n'est
  pas concernée.
- `nemo doc link` prend ses séances avec `--session` : l'ancienne forme
  `nemo doc link <ressource> <séance>...` n'est plus acceptée.

## [0.4.0] — 2026-12-01
### Ajouté

- Ajoute la vérification des releases au démarrage, configurable avec
  `nemo config defaults set update.check false`, avec résultat mis en cache et
  vérification manuelle forcée via `nemo upgrade` (`nemo update`).
- Télécharge et exécute l'installateur officiel courant avec `nemo upgrade` ;
  les téléchargements d'archives affichent une progression sous Linux, macOS
  et Windows, et les sommes SHA-256 restent vérifiées avant installation.
- Ajoute des tests locaux avec serveur HTTP et installateur factice afin de
  tester le chemin de mise à jour sans publier une release.

### Corrigé

- Évite le débordement de pile au démarrage du CLI Windows en réservant une
  pile plus grande pour l'exécutable.

## [0.3.0] — 2026-12-01
### Ajouté

- Ajoute un profil de transcription persistant par cours : langue prioritaire,
  prompt initial et lexique technique. La ressource résout le profil de son
  cours propriétaire même lorsque ce cours n'est pas le contexte actif ; les
  commandes de profil peuvent aussi utiliser le cours du contexte courant
  lorsqu'aucune référence explicite n'est fournie.
- Résout les paramètres ASR selon l'héritage global Nemo → cours → exécution.
  Une seule langue prioritaire est transmise à `whisper.cpp` ; les prompts et
  lexiques peuvent être complétés ou remplacés explicitement par exécution.
- Permet de déclarer un préambule facultatif de bruit ambiant à l'import audio
  et à l'enregistrement. Le préambule reste dans le fichier ; FFmpeg l'utilise
  pour apprendre le profil de bruit sans retirer ni décaler la timeline.
- Ajoute les profils audio `minimal`, `speech` et `lecture-room`, la
  prévisualisation de l'original et de la dérivation normalisée, ainsi que la
  possibilité de refaire une passe depuis l'original avant de lancer Whisper.
- Ajoute la récupération d'un résultat Whisper existant avec
  `nemo transcript recover JOB_REF`, sans relancer l'inférence lorsque le JSON
  brut et le manifeste du run sont encore disponibles et vérifiables.
- Ajoute les diagnostics de qualité ASR pour isoler les segments invalides et
  signaler les répétitions suspectes sans supprimer automatiquement du texte.

### Modifié

- Étend l'éditeur de transcription : correction des textes et horodatages,
  ajout, suppression, fusion, division et réordonnancement des segments, sous
  réserve des invariants de validation.
- Distingue les résultats récupérés, les brouillons à réviser et les révisions
  approuvées. Les révisions sont immuables ; le JSON Whisper brut et les
  versions précédentes restent conservés.
- Renforce la validation canonique des segments et la cohérence de l'index de
  recherche après approbation ou suppression de segments.

### Compatibilité et migration

- Introduit la migration SQLite `0011_course_transcription_profile`, qui ajoute
  le profil de transcription aux cours existants avec un profil vide. Les cours
  existants héritent ainsi des paramètres globaux sans configuration manuelle.
- La migration est appliquée automatiquement à l'ouverture du vault. Une
  sauvegarde du vault est recommandée avant la mise à niveau.
- Les alias historiques `passthrough` et `broadcast` restent acceptés pour les
  profils audio renommés `minimal` et `lecture-room`.

### Corrigé

- Aligne le contrat de révision des transcriptions sur l'éditeur : les textes,
  horodatages, libellés d'intervenant et confiances peuvent être corrigés ; les
  segments peuvent être ajoutés, supprimés, fusionnés, divisés et réordonnés.
- Remplace les tests historiques qui interdisaient la suppression et la
  correction des horodatages par des tests couvrant les opérations permises et
  les invariants de validation.
- Centralise les contrôles des segments dans `TranscriptionOutput::validate`
  et applique les mêmes règles aux sorties ASR et aux révisions relues.
- Isole les segments malformés dans les diagnostics sans perdre les segments
  voisins ; diagnostique les textes absents, les langues invalides et les
  caractères de contrôle ; borne les sorties adoptées à 250 000 segments.
- Vérifie que les segments édités restent dans la durée de l'audio connue,
  sérialise les écritures de révision concurrentes et refuse les brouillons
  devenus obsolètes.
- Borne les lectures des artefacts source, des révisions et du document renvoyé
  par l'éditeur à 64 Mio ; vérifie l'intégrité des octets avant adoption.
- Maintient l'index FTS synchronisé avec la dernière révision approuvée, y
  compris après suppression de tous les segments ; conserve le JSON brut et
  les révisions précédentes.

### Documentation

- Ajoute et harmonise les guides de pipeline audio, de profils de cours, de
  récupération et de révision des transcriptions, ainsi que la référence CLI,
  l'architecture, les scénarios E2E et la spécification.

## [0.2.2] — 2026-11-29

Version corrective assurant l'isolation des répertoires de configuration et de
données via `XDG_CONFIG_HOME` / `XDG_DATA_HOME` sous Windows et ajoutant
l'utilitaire de bump de version. Le workspace passe de `0.2.1` à `0.2.2`.

### Corrigé

- Respecte `XDG_CONFIG_HOME` et `XDG_DATA_HOME` (lorsqu'elles sont définies et
  non vides) dans `user_config_directory` et `default_vault_path` afin d'éviter
  les collisions dans `AppData` entre tests E2E parallèles sous Windows.
- Affiche `stdout` en plus de `stderr` lors d'un échec du test
  `doctor_reports_system_dependencies_before_vault_initialization`.

### Ajouté

- Ajoute `scripts/bump-version.sh` pour mettre à jour automatiquement la
  version dans le workspace Cargo, `Cargo.lock`, les documentations et les
  scripts de test.

### Publication

Le corps de notes de publication à copier dans GitHub Releases est préparé
ici : [docs/releases/v0.2.2.md](./docs/releases/v0.2.2.md).

## [0.2.1] — 2026-11-29

Version corrective centrée sur le diagnostic avant initialisation du vault, la
fiabilisation de l'installation de Typst et Whisper sur les différentes
distributions Linux et Windows, ainsi que l'outillage de validation
multi-distribution. Le workspace passe de `0.2.0` à `0.2.1` ; aucun changement
de schéma de vault n'est introduit.

### Corrigé

- Permet à `nemo doctor` de diagnostiquer les dépendances système avant
  l'initialisation du premier vault. Un vault absent est signalé comme
  `not_configured` sans bloquer le diagnostic ; un vault existant mais invalide
  reste une erreur, tout en conservant les contrôles système dans le rapport.
- Ajoute des tests de parcours pour le premier lancement sans vault, un dossier
  de destination vide et un vault existant dont la configuration est invalide.
- Corrige l'ordre des arguments du test E2E `nemo --json doctor --full` : les
  options propres à `doctor` sont placées après la sous-commande.
- Évite de demander le paquet `typst` via APT ou DNF sur Ubuntu et Fedora.
  `nemo deps install --all` installe désormais l'archive Linux officielle
  x86_64 épinglée de Typst, après résolution des prérequis `curl`, `tar` et
  `xz`. Arch conserve Pacman, macOS Homebrew et Windows WinGet.
- Fait suivre à `nemo deps list` le plan réellement sélectionné pour le
  gestionnaire détecté. Les prérequis de l'archive Typst (`tar` et `xz`) ne
  sont ainsi pas signalés comme nécessaires sur Arch lorsque Pacman installe
  directement le paquet Typst.
- Ajoute une progression explicite au téléchargement du binaire Typst et du
  modèle Whisper sous Linux/macOS et Windows. Le message de fin de compilation
  whisper.cpp ne laisse plus croire que le modèle ne sera pas téléchargé par
  la commande en cours.
- Ajoute `--no-upgrade` à l'installation WinGet pour éviter une tentative de
  mise à niveau lorsqu'une version du paquet est déjà installée ; les erreurs
  WinGet non liées à ce cas restent signalées.

### Ajouté

- Ajoute le laboratoire Docker multi-distribution (`docker/dependency-lab`)
  pour Ubuntu 24.04, Fedora et Arch Linux, avec utilisateurs non-root `sudo` et
  scripts de gestion (`scripts/dependency-lab.sh`,
  `scripts/dependency-lab-build-local.sh`, `scripts/test-dependency-lab.sh`).
- Ajoute `scripts/install-github-release-binary.sh` et complète les tests des
  installateurs et des parcours E2E.

### Publication

Le corps de notes de publication à copier dans GitHub Releases est préparé
ici : [docs/releases/v0.2.1.md](./docs/releases/v0.2.1.md).

## [0.2.0] — 2026-11-29

Version mineure centrée sur la gestion déclarative des dépendances externes et
la consolidation du diagnostic système. Le workspace passe de `0.1.0` à
`0.2.0` ; aucun changement de schéma de vault n'est introduit par cet incrément.

### Ajouté

- Ajoute `nemo-deps`, un crate indépendant qui centralise les dépendances
  externes, leur fonctionnalité, leur importance (`Required`, `Optional`,
  `Conditional`), les stratégies de vérification, les plateformes, les sources
  d'installation et le graphe de prérequis.
- Ajoute `nemo deps list`, `nemo deps install --needed` et
  `nemo deps install --all`, avec aperçu du plan, confirmation explicite et
  distinction entre installation automatisée et instruction manuelle.
- Déclare les cibles officielles et les gestionnaires de paquets : APT/DNF/
  Pacman à partir de `ID`/`ID_LIKE` sur Linux, Homebrew sur macOS et WinGet sur
  Windows.
- Ajoute des stratégies de vérification spécialisées pour Poppler, les
  toolchains natives, les outils de téléchargement, whisper-cli et le modèle
  Whisper.

### Modifié

- Branche `nemo doctor` sur le catalogue `nemo-deps`. Les dépendances requises
  et optionnelles deviennent les racines du diagnostic ; les prérequis
  conditionnels sont dérivés des candidats de résolution pertinents pour la
  plateforme courante.
- Centralise les informations de vérification des exécutables, leurs
  arguments et les chemins spécifiques à Whisper afin d'éviter les listes
  indépendantes dans Doctor.
- Adapte les prérequis de compilation de whisper.cpp à chaque système : GNU
  Make sur Linux/macOS et Visual Studio Build Tools C++ x64 sur Windows.
- Vérifie l'intégrité SHA-256 du modèle Whisper small dans le diagnostic et
  préserve les fichiers existants non conformes au lieu de les écraser.
- Clarifie la portée actuelle de `nemo doctor --full` : l'option ajoute une
  entrée informative, sans lancer de benchmark ni de contrôle réseau implicite.
- Met à jour les guides utilisateur, la référence CLI, l'architecture, le guide
  développeur, la checklist de release et les notes destinées à GitHub.

### Compatibilité

- Les archives officielles ciblent Linux x86_64, macOS x86_64/AArch64 et
  Windows x86_64. Les autres systèmes peuvent utiliser les exécutables déjà
  présents ; l'installation automatisée n'est pas garantie hors catalogue.
- Les dépendances système restent externes au binaire Nemo. La désinstallation
  de Nemo ne supprime pas les paquets partagés installés par un gestionnaire.
- Aucun changement de schéma de vault n'est requis pour cette fonctionnalité.

### Publication

Le corps de notes de publication à copier dans GitHub Releases est préparé
ici : [docs/releases/v0.2.0.md](./docs/releases/v0.2.0.md).

---

## [0.1.0] — 2026-11-28

Première version publique de Nemo. Cette version rassemble les fonctionnalités développées depuis les fondations initiales du projet.

### Fonctionnalités principales

- Organiser les années, cours, séances et ressources dans un vault local, avec recherche, sauvegarde et historique.
- Importer des documents et médias, extraire le texte des PDF, transcrire l'audio et réviser les transcriptions sans modifier les sources.
- Générer et réviser des digests avec différents fournisseurs IA, gérer les topics et créer des questions et quiz, dont un quiz web local.
- Exporter des supports pédagogiques en Typst/PDF et suivre la provenance des contenus.
- Installer la CLI sur Linux, macOS et Windows à partir des archives publiées, avec sommes de contrôle.
- Présenter l'origine personnelle du projet, son statut en développement et ses pistes d'évolution communautaires dans le README et la documentation.

Les limites importantes sont détaillées dans le README : le vault local n'est pas chiffré par Nemo, et l'utilisation d'un fournisseur LLM distant transmet les contenus concernés à ce fournisseur.

## Historique du développement pré-publication

Les notes ci-dessous retracent les incréments qui composent cette première version publique. Leurs anciens libellés « Unreleased » décrivaient leur état avant cette publication.

### Incrément — consolidation architecturale des crates (27–28 novembre 2026)

- Corrige le bloc `PATH` généré par l’installateur Unix : les nouveaux fichiers de démarrage restent syntaxiquement valides, le marqueur d’installation n’est écrit qu’une fois et le mode existant est conservé. Le test CI exécute le bloc réellement défini dans le script et vérifie aussi l’inclusion des scripts PowerShell dans les archives de revue.
- Permet d'autoriser explicitement HTTP par profil fournisseur via `nemo config providers add --allow-insecure-http`, pour les reverse proxies/réseaux locaux de confiance ; HTTPS reste obligatoire par défaut et la documentation signale que prompts, réponses et credentials circulent alors sans chiffrement.
- Réorganise `nemo-cli` par responsabilités : définitions Clap par domaine, dispatchers spécialisés, configuration (defaults, providers, setup, chemins et thèmes PDF) et handlers. Les façades `commands.rs`, `configuration.rs` et `dispatch.rs` conservent les points d'accès internes nécessaires ; le renderer unique et la découverte depuis Clap restent inchangés.
- Réorganise `nemo-llm` autour de contrats dédiés, de modèles Digest/provenance/suggestions, de schémas, de providers (modèles, profils, registres, credentials) et d'adaptateurs (payloads, HTTP, réponses et schémas). Les façades publiques provider et adapter sont conservées.
- Sépare dans `nemo-app` les helpers transversaux du service et les responsabilités de sauvegarde (base SQLite, système de fichiers et manifeste), sans modifier volontairement les contrats métier.
- Formalise les responsabilités internes de `nemo-store` (repositories, migrations et mapping de lignes), `nemo-export` (catalogue, sélection, document, thème et Typst) et `nemo-web` (quiz, upload et utilitaires partagés).
- Conserve les scénarios de tests existants lors des extractions et adapte les contrôles du renderer et de l'observabilité aux nouveaux chemins de modules.
- Met à jour la documentation d'architecture et le guide développeur pour refléter les chemins réels des modules et le processus actuel d'ajout d'une commande CLI.

### Incrément — préparation à la publication publique

- Clarifie que les vaults Nemo sont stockés en clair et que les contenus utilisés avec un fournisseur LLM distant lui sont transmis.
- Ajoute une CI de test/compilation Linux, macOS et Windows et un workflow de publication des binaires avec sommes SHA-256.
- Ajoute les installateurs de releases Linux/macOS et Windows, y compris la mise à jour des installations existantes.
- Documente précisément l'AGPL-3.0-only : usage commercial permis sous AGPL, sans redevance automatique; une licence commerciale distincte ne couvre qu'une exception convenue.
- Retire les notes de patch et rapports d'avancement historiques qui ne servent plus à l'onboarding public.

### Incrément — defaults applicatifs centralisés et préparation open source

- Ajouter `nemo-config` et regrouper les defaults applicatifs versionnés dans `config/defaults.json`, avec sections métier imbriquées et schéma JSON dédié.
- Valider une seule fois le fichier au démarrage puis conserver une instance immuable partagée via `OnceLock` ; supporter `NEMO_DEFAULTS_PATH`, le fichier installé dans le répertoire de données Nemo et une copie embarquée de repli.
- Rebrancher les defaults existants CLI, fuseau, audio, ASR, OCR, quiz, provider/LLM, retry, jobs et thème PDF vers cette instance ; conserver les limites de sécurité dans le code.
- Supprimer les fichiers fournisseur defaults séparés et clarifier la distinction entre defaults applicatifs, préférences `defaults.toml` et profils `providers.toml`.
- Installer le fichier de defaults avec le binaire ; documenter les priorités, le schéma et les règles d'ajout d'un paramètre.
- Actualiser README, architecture, référence CLI, contribution et sécurité ; ajouter une checklist de publication GitHub.

### Incrément — patch 061 (Digest v2 – fondation pédagogique)

- Versionne le contrat de digest en v2 avec finalités pédagogiques (`memorize`, `understand`, `apply`, `revise`, `prepare_exam`), importance (`essential`, `important`, `supplementary`) et représentations facultatives `compact` / `detailed`.
- Ajoute les catégories `essential_point`, `comprehension_question`, `application`, `key_command`, `comparison`, `exam_guidance` et `revision_checklist` afin de séparer les contenus pédagogiques au lieu de les inférer depuis une mise en page.
- Conserve la lecture des digests v1 et leur schéma historique ; les nouvelles générations utilisent le prompt et le schéma v2.
- Documente le modèle de sélection PDF, le niveau de détail, les thèmes TOML, l'API de composants Typst déclarative, les commandes Git directes `nemo history -- ...` et le report explicite de la gestion académique.
- Ajoute des tests de compatibilité v1, de métadonnées v2, de variantes facultatives, de limites et de nouvelles catégories.

### Incrément — patch 062 (modèle documentaire PDF)

- Ajoute le crate `nemo-export` avec le catalogue des catégories exportables, les profils PDF, les filtres de sélection et les niveaux de détail.
- Définit le modèle documentaire à partir des contenus approuvés du digest et couvre les catégories inconnues, dupliquées ou indisponibles.

### Incrément — patch 063 (catalogue PDF dans la CLI)

- Ajoute `nemo build --format pdf --list-elements` pour afficher le catalogue dynamique du dernier digest de la séance et préparer une sélection par profil, filtres et niveau de détail.
- Calcule le catalogue dans `nemo-app` depuis l'état de revue courant ; les éléments en attente, rejetés ou non pris en charge restent exclus.
- Documente la sortie CLI et JSON ; la génération PDF demeure reportée au moteur de rendu des prochains incréments.

### Incrément — patch 064 (thème et rendu Typst)

- Ajoute la validation du thème TOML intégré et des paramètres bornés de page, typographie, couleurs, colonnes et dispositions.
- Rend `ApprovedDigestDocument` en source Typst déterministe ; le texte et les preuves restent des données littérales, sans exécuter de template ni appeler le compileur.
- Ajoute `nemo build --format typst --output ...` et `--theme-file`; refuse les fichiers de sortie existants et les thèmes symboliques, trop grands ou invalides.
- Préserve toujours le contenu canonique des commandes clés, même si une variante compacte ou détaillée est présente.

### Incrément — patch 065 (compilation PDF et templates Typst)

- Compile les exports PDF via le binaire Typst, dans un répertoire de staging avec racine de fichiers restreinte et délai maximal.
- Publie chaque PDF depuis un fichier temporaire après vérification de son en-tête et de son marqueur final ; refuse tout écrasement.
- Ajoute les modules de données Typst normalisés et le kit Nemo pour les templates personnalisés.
- Ajoute `nemo build --format pdf`, `--theme` et les commandes `nemo pdf theme list|init|validate`.
- Refuse les imports de packages Typst et les assets symboliques, code Typst/WASM ou dépassant les limites ; conserve `--format typst` et `--theme-file`.
- Ajoute les tests de thème, d'isolation, d'échec/délai, de publication atomique et une compilation réelle avec Typst 0.15.1.

### Incrément — patch 066 (manifeste d'export PDF)

- Génère le sidecar JSON `<pdf>.manifest.json`, sans écraser un manifeste ou PDF déjà présent.
- Trace le digest et sa révision, la sélection et le profil, le thème/template, la version Typst et les empreintes SHA-256 du PDF, des assets et du thème/template.
- Enrichit les preuves avec le nom d'origine des ressources du cours, tout en conservant leurs identifiants dans le document et le manifeste.
- Expose le chemin du manifeste dans la sortie CLI et JSON et ajoute des tests de contenu, d'empreintes et de refus d'écrasement.

### Incrément — patch 067 (passthrough Git)

- Ajoute `nemo history -- <git-args...>`, exécuté depuis la racine du vault sans shell.
- Préserve les arguments, stdout/stderr et le code de sortie de Git ; refuse `--json` pour ne pas altérer les flux natifs.
- Ajoute des tests du séparateur `--`, des arguments contenant des espaces, du répertoire d'exécution et du code retour.

### Incrément — patch 068 (commandes d'historique Git)

- Ajoute `nemo history status|log|diff|checkpoint|sync|restore`, avec sortie JSON dédiée et aperçu humain.
- Le checkpoint n'ajoute que les chemins texte autorisés, refuse un index déjà modifié, et demande confirmation avant commit ; les bases, secrets et binaires sont exclus.
- La synchronisation cible seulement l'upstream configuré, actualise sa référence et présente destination/commits avant confirmation du push.
- La restauration copie un artefact texte autorisé vers une nouvelle destination hors du vault sans écrasement.
- Ajoute des tests d'intégration avec dépôts Git locaux pour les checkpoints filtrés, la restauration sûre, la synchronisation et le passthrough.

### Incrément — patch 069 (parcours E2E CLI et guide de validation)

- Ajoute un test d'intégration qui lance le vrai binaire Nemo et traverse init, contexte année/cours/séance, import, recherche FTS5, revue d'une question, quiz déterministe, backup, vérification et restauration.
- Vérifie que le dry-run ne crée pas la destination, que l'import laisse l'original intact et que les données restaurées restent consultables.
- Documente la couverture automatisée, les limites sans dépendances externes et les scénarios réels réservés à l'acceptation utilisateur.

### Incrément — patch 070 (trousseau de secrets et repli environnement)

- Résout les identifiants des fournisseurs d'abord via le trousseau système (Secret Service sous Linux), puis depuis la variable d'environnement configurée.
- Ajoute `nemo config providers set-credential` avec saisie masquée et confirmation, et `remove-credential` sans exposer de valeur secrète.
- N'écrit aucun secret dans les arguments CLI ou les fichiers TOML ; ajoute des tests de priorité/repli indépendants d'un trousseau système.

### Incrément — patch 071 (contrôle d'espace disque estimé)

- Affiche l'espace disponible dans `nemo doctor` et vérifie l'espace avant les écritures atomiques de taille connue dans le vault.
- Prévalide la taille des imports, sauvegardes et restaurations avant de commencer la copie ; les sauvegardes/restaurations ajoutent une marge estimée de 5 % et 4 Kio par fichier.
- Rapporte explicitement l'espace disponible et la taille estimée requise ; l'estimation ne garantit pas les écritures à croissance indéterminée ni les changements concurrents du volume.

### Incrément — patch 072 (sorties pretty et ouverture explicite)

- Rend les sorties génériques et plusieurs vues dédiées plus lisibles (doctor, sauvegardes, périphériques audio, quiz, revues et questions), avec tableaux, libellés, emphases et statuts colorés ; `--json` reste inchangé et les couleurs respectent `NO_COLOR`.
- Ajoute `nemo open <fichier>` et `--open` aux exports PDF/Typst et aux exports de transcription ; aucune ouverture n'est automatique.
- Valide les cibles comme fichiers réguliers non symboliques et lance l'application système sans shell.
- Étend le parcours E2E pour vérifier les sorties tabulaires humaines de `quiz sessions` et `backup list`.
- L'harmonisation de toutes les sorties spécialisées et la validation visuelle sur le terminal cible restent à poursuivre.

### Incrément — patch 073 (rapports de TP et import depuis le réseau local)

- Distingue la provenance `lab_report` des supports/énoncés `exercise` et la conserve dans les ressources ainsi que dans les chunks préparés pour le digest.
- Ajoute une migration SQLite qui étend la contrainte des provenances sans perdre les matériaux, liens ou références existants.
- Ajoute `ingest add --upload` et `doc add --upload` : serveur temporaire lié à l'interface LAN, port éphémère, URL/QR avec jeton à usage unique, sélecteur d'un seul fichier sans filtre de format, progression, plafond 512 Mio et arrêt dès réception.
- Garde l'import existant après transfert : nom d'origine, détection par signature et liaison au cours/séance de la commande ; le transfert accepte aussi les enregistrements audio.
- Si l'import Nemo échoue après le transfert, conserve le fichier temporaire et indique son chemin pour permettre une nouvelle tentative ; la page se ferme lorsque le navigateur l'autorise et propose un bouton de fermeture sinon.

### Incrément — patch 074 (guide CLI et onboarding setup)

- Complète le parcours de démarrage du README et indexe toutes les commandes et sous-commandes CLI ; corrige les états de fonctionnalités qui n'étaient plus à jour.
- `setup` propose désormais, en mode interactif et de façon facultative, la saisie masquée d'un secret fournisseur et son stockage direct dans le trousseau ; la commande `set-credential` reste disponible pour les usages non interactifs et les modifications ultérieures.
- Ajoute un test E2E qui crée/réouvre un vault, configure un fournisseur local et vérifie le défaut, la configuration et le diagnostic SQLite.

### Incrément — Phase 6, patch 054

- Sérialise les soumissions concurrentes et les lectures d'état du quiz web pour empêcher les doubles réponses et les vues incohérentes.
- Authentifie avant la lecture du corps, borne les payloads JSON à 8 Kio et refuse les champs/options inconnus, les doublons et les cardinalités invalides.
- Déplace les cas d'usage synchrones SQLite hors des handlers async avec `spawn_blocking`.
- Ajoute des tests HTTP d'intégration couvrant sécurité, TTL, erreurs, routes, correction et persistance, concurrence, les trois types de questions, le passage d'une question et le bind loopback.


### Incrément — Phase 5, patch 052

- Branche le moteur déterministe et la persistance SQLite sur les cas d'usage `NemoApp` et les commandes `nemo quiz` / `nemo stats`.
- Ajoute le démarrage, la reprise, la consultation et l'abandon explicite des sessions ; les réponses sont corrigées localement et persistées avec la version exacte.
- Calcule les statistiques par question et par notion, avec filtres de cours/notions et exclusion des sessions incomplètes ou abandonnées.
- Ajoute l'export Anki TSV des versions actives approuvées, avec tags, échappement des champs et refus d'écraser un fichier existant.
- Ajoute un test applicatif traversant cours, notion, source, revue d'une question, quiz, correction, persistance, statistiques et export.

### Incrément — Phase 5, patch 042
- Ajoute le crate indépendant `nemo-quiz` pour la sélection déterministe et la correction QCM, sans dépendance IA ni infrastructure.
- Construit un pool limité au cours, aux questions actives, à leur version active approuvée exacte, aux thèmes demandés et à l'intervalle anti-répétition.
- Priorise les thèmes faibles, les erreurs antérieures et les questions anciennes ; ajoute une pénalité gloutonne pour diversifier la couverture des thèmes, sans classement par difficulté.
- Conserve dans le plan les candidats autorisés, les versions exactes, la couverture, les exclusions et les justifications ; valide les propositions d'ordre assistées contre le pool déterministe et revalide l'intégrité des plans relus.
- Rejette les horodatages d'approbation incohérents ou futurs, borne les filtres à 64 thèmes et refuse de corriger un plan vide ou altéré.
- Corrige mono-réponse, vrai/faux et multi-sélection par comparaison exacte de la clé approuvée ; une réponse partielle n'obtient pas de crédit partiel et une question passée est incorrecte.
- Ajoute des tests de stabilité, périmètre, approbation, priorité, diversité, répétition, intégrité de proposition et correction.
- La persistance SQLite des plans, sessions, réponses et agrégats est livrée au patch 045 ; son intégration applicative et CLI déterministe est livrée au patch 052.

### Incrément — Phase 5, patch 041

- Branche les versions de questions sur le moteur générique de revue : `nemo iter start questions --course <course-ref>`.
- Présente la dernière version brouillon de chaque question avec son énoncé, ses options, la clé de réponse, l'explication, les thèmes et les preuves.
- Ajoute les décisions `approve`, `reject`, `defer` et `respond` ; elles restent provisoires jusqu'à la confirmation du récapitulatif et peuvent être suspendues/reprises.
- Applique les approbations/rejets dans une transaction SQLite groupée ; seule la dernière version est révisable, une version devenue obsolète bloque et annule tout le lot.
- Une approbation active le pointeur vers la version immuable ; un rejet conserve l'historique et ne désactive pas une version précédemment approuvée.
- Ajoute les tests d'intégrité SQLite, les tests d'application et la couverture du parsing CLI.

### Incrément — Phase 5, patch 037

- Ajout des contrats métier des questions (`single_choice`, `multi_select`, `true_false`), options, preuves documentaires/audio, états de question et versions immuables.
- Validation stricte des bonnes réponses, des identifiants d'options, des preuves, des thèmes et des payloads désérialisés.
- Ajout du port `QuestionRepository` et de la persistance SQLite transactionnelle pour créer une question brouillon, lister/relire ses versions et créer une nouvelle version sans modifier les précédentes.
- Ajout de la migration 0007 : index de consultation, contenu/options versionnés protégés contre les modifications, transitions d'état contrôlées et pointeur actif réservé à une version approuvée.
- Le CLI CRUD est livré au patch 039 ; l'adaptateur `nemo iter` des questions est livré au patch 041. Le moteur pur de sélection/correction déterministes arrive au patch 042 ; la persistance des sessions, tentatives et statistiques est livrée au patch 045, puis le parcours applicatif/CLI au patch 052.

### Incrément — patch 033 (moteur générique de revue interactive)

- Ajouter `ReviewIteration`, ses états/choix/payloads génériques, la persistance SQLite optimiste et un index unique qui autorise une seule itération ouverte ou suspendue par vault.
- Ajouter la CLI `nemo iter` : démarrer, afficher, choisir, répondre, corriger, appliquer un choix groupé, revoir le récapitulatif, suspendre, reprendre, confirmer et annuler.
- Conserver chaque choix/réponse après chaque élément ; une reprise restaure le curseur et affiche la dernière sélection ; une révision ne perd pas les réponses antérieures.
- Ajouter les adaptateurs des suggestions IA de topics et des éléments de digest ; les mutations métier restent différées au récapitulatif confirmé.
- Ajouter la réponse libre `respond`, les corrections de digest (contenu/LaTeX/explication), les motifs de rejet et la confirmation groupée idempotente.
- Ajouter `nemo iter history` pour retrouver les décisions, avis, motifs et corrections après clôture d'une itération.
- Corriger le test store de patch 032 en déclarant `uuid` comme dépendance de développement et supprimer l'import applicatif inutilisé.
- Ajouter tests domaine, SQLite, application et parsing CLI ; documenter le contrat dans `docs/review-iterations.md`.

### Incrément — patch 028 (taxonomie manuelle des topics)

- Ajouter les entités domaine `Topic` et `TopicRelation`, leurs identifiants stables, les états de revue et les validations de nom, slug, alias, relation et confiance.
- Ajouter le port `TopicRepository` et la persistance SQLite des topics, hiérarchie, alias, relations orientées et associations aux séances, ressources et questions en réutilisant les tables de fondation existantes.
- Exposer `nemo topics list|new|rename|merge|relate|relations|attach|detach`, avec résolution déterministe par ID, préfixe, nom, slug ou alias et recours au cours courant sans modifier le contexte.
- Préserver l'ancien nom et l'ancien slug lors d'un renommage ; effectuer une fusion transactionnelle qui conserve nom, slug, alias, description, associations, relations et références de suggestions, en refusant les cycles de hiérarchie et les cours archivés.
- Préserver la provenance manuelle lors de la consolidation d'associations, et interdire les liens entre cours différents.
- Ajouter des tests domaine, SQLite, application et parsing CLI couvrant les invariants, les collisions, les associations, les relations, la fusion, les cycles et les cours archivés.

### Incrément — patch 027 (diff entre runs digest)

- Ajouter `nemo runs diff <run-ref>` pour comparer un run validé au précédent run réussi de la même séance.
- Rapprocher les éléments par ID exact et classer les ajouts, suppressions, modifications et éléments inchangés, sans heuristique de similarité.
- Comparer les sources disponibles et citées, calculer la couverture et détailler les variations du nombre de preuves par ressource.
- Garder la comparaison en lecture seule et exposer un rapport complet compatible `--json`.
- Ajouter un test d'intégration sur deux runs successifs et un test de parsing CLI.

### Incrément — patch 024 (OCR complémentaire des PDF mixtes)

- Détecter les pages contenant des images avec `pdfimages -list` quand l'OCR explicite est activé.
- Extraire et OCRiser les images incorporées individuellement ; conserver séparément les blocs natifs et OCR.
- Utiliser un rendu de page via `pdftoppm` en secours pour les pages sans image et avec très peu de texte natif.
- Supprimer les doublons normalisés exacts et les phrases OCR longues clairement incluses dans le texte natif ; signaler les chevauchements partiels sans supprimer les blocs concernés.
- Enrichir l'artefact PDF v2, les statistiques par page et la sortie CLI ; `doctor` vérifie également `pdfimages` et `pdftoppm`. Borner à 512 le nombre d'images et à 512 Mio leur volume total extrait.
- Ajouter des tests de parsing des images, de sélection des pages OCR, de fusion native/OCR et de dédoublonnage prudent.

### Incrément — patch 010-B (validation automatisée réussie sur Fedora 44)

- Ajouter une session CPAL contrôlable (pause, reprise, arrêt) et convertir les formats d'entrée pris en charge (dont I24/U24) en PCM16.
- Transférer les échantillons via une file SPSC bornée ; le callback ne réalise aucune opération disque ni synchronisation bloquante.
- Écrire le WAV depuis un thread dédié, synchroniser dès le démarrage puis à chaque checkpoint le `.partial.wav`, et publier le résultat sans écraser une destination existante.
- Exposer les erreurs de périphérique, de callback, de saturation et de writer ; ajouter des tests synthétiques du cycle du WAV.
- Publier les exécutables factices FFprobe uniquement après écriture et changement de permissions, par renommage atomique, pour éviter la course `ETXTBSY` en test.
- Validation automatisée sur Fedora 44 : compilation workspace, Clippy strict, rustdoc et 86 tests réussis. La capture avec microphone physique reste à valider manuellement.
- Le staging applicatif, les jobs/runs, le manifeste, les commandes `record`/`recover` et l'import restent à faire dans 010-C.

### Fondations initiales — 2026-11-06

#### Added

- Workspace Rust initial à six crates.
- Fondations domaine : UUIDv7, années académiques, cours, séances, ressources et états de jobs.
- Ports de persistance, adaptateur SQLite, migration initiale et FTS5.
- Vault portable, configuration TOML, validation du fuseau IANA, empreinte SHA-256 et écritures atomiques.
- Cas d'usage Phase 0 et commandes CLI initiales.
- Tests de base, scripts de qualité, documentation et CI.

#### Non implémenté à cette date

- Ingestion, transcription, OCR, génération digest IA, revue, quiz, web local, export et backup/restore.

### Incrément — patch 003

- Ajout de l'indexation FTS5 locale des ressources importées et de `nemo find`.
- Ajout de la migration SQLite v2, des triggers de synchronisation et de `nemo index rebuild`.
- Recherche accent-insensible et validation de la syntaxe de recherche utilisateur.

### Incrément — patch 003.1

- Persist human-readable search result titles independently from indexed body text.
- Add SQLite migration v3 to backfill titles for existing material search documents.
- Allow the verification script to skip formatting checks while formatting is deferred.


### Incrément — patch 006

- Add the `TranscriptionEngine` port and normalized transcript types to `nemo-core`.
- Add `nemo-asr`, an external `whisper-cli` adapter with bounded process output, timeout, JSON validation and millisecond timestamps.
- Add `nemo transcribe` with language/thread/model options and persisted processing job/run artifacts.
- Add explicit whisper.cpp build and GGML model download scripts pinned to upstream v1.9.5.
- Record model, normalized audio, raw JSON and canonical transcript fingerprints; retain source audio unchanged.

### Incrément — patch 007

- Add optional initial context and a bounded, deduplicated technical lexicon to Whisper transcription options.
- Parse UTF-8 lexicon files and validate language, thread, prompt and term limits before invoking Whisper.
- Persist the exact effective prompt and lexicon in the canonical transcription artifact.

### Incrément — patch 008

- Add a common execution-progress contract for long-running local adapters.
- Report native Whisper and FFmpeg percentages, plus stage/activity heartbeats for FFprobe and version checks.
- Render terminal progress and emit NDJSON progress events on `stderr` while preserving result output on `stdout`.
- Persist measured percentages in processing jobs without writing heartbeat events to SQLite.

### Incrément — patch 009

- Add `nemo transcript edit <JOB_REF> <RUN_REF>` with an external editor and a protected JSON edit format.
- Create immutable, approved, UUIDv7-linked transcription revisions without modifying raw transcripts or previous revisions.
- Preserve timestamps, segment order/count and speaker/confidence metadata; reject empty text and stale drafts.
- Update the FTS5 document for the transcript run to use the latest human-approved revision.
- Add end-to-end coverage for revision persistence, reload, chaining, stale-draft rejection and raw-artifact immutability.


### Incrément — patch 010-C2

- Add interactive `nemo ingest record` with explicit session/source/device, pause/resume/stop controls and a hard refusal of unbounded JSON/non-interactive recording.
- Add `nemo ingest recover` discovery for versioned partial/ready capture manifests, including orphaned paused captures, safe WAV checkpoint inspection and explicit import by capture ID.
- Mark abandoned recording/paused capture jobs/runs as interrupted without rewriting the original run or interrupting a later retry.
- Promote partial WAVs only after validating the last durable checkpoint, truncate uncheckpointed tails, preserve files on import failure and keep import idempotent through source SHA-256 deduplication.
- Add application and CLI parsing tests for interrupted/paused capture recovery; require a pre-capture confirmation and scope interactive import to the selected session.


### Incrément — patch 032 (suggestions IA de topics et revue humaine)

- Ajouter le contrat `TopicSuggestion` versionné, son identifiant et ses états `pending`, `accepted`, `rejected`, avec preuves, raison et confiance indicative.
- Réutiliser le paquet déterministe préparé pour les digests ; limiter le modèle aux topics autorisés du cours et aux sources reliées à la séance.
- Valider localement la sortie structurée : un seul type de cible, IDs de topics autorisés, labels bornés/non dupliqués, scores bornés et preuves de source/page/timestamp/extrait réellement présentes.
- Conserver prompt, requête, entrée autorisée, réponse brute, propositions et manifeste dans un répertoire de run immuable ; historiser aussi les tentatives invalides/échouées.
- Ajouter les commandes `nemo topics suggest`, `suggestions`, `accept` et `reject`. Les propositions ne modifient jamais la taxonomie avant acceptation humaine.
- Persister les suggestions dans `tag_suggestions` via la migration SQLite 0005, avec raison et preuves sérialisées ; valider la séance, le cours, les sources liées et le topic cible dans la transaction.
- Accepter atomiquement une suggestion existante ou créer un nouveau topic approuvé puis l'associer ; préserver une association manuelle préexistante et son absence de confiance IA.
- Ajouter des tests domaine, validation LLM, SQLite et application couvrant preuves hors séance, IDs hors périmètre, doublons, revue, immutabilité du contexte et préservation de la provenance manuelle.


### Incrément — Patch 039 — CLI de la banque de questions

- Ajoute `nemo questions new/list/show/versions/revise/archive`.
- Charge les payloads JSON de taille bornée sans suivre les liens symboliques ; calcule les bonnes réponses depuis les options.
- Ajoute les cas d'usage applicatifs de création, consultation, révision et archivage.
- Archive toutes les versions en une transaction SQLite, sans supprimer l'historique.
- Ajoute le schéma JSON d'entrée et les tests des contrats CLI/app/repository.
- La revue des versions via `nemo iter` est réservée à l'incrément suivant ; aucune approbation directe n'est exposée ici.

### Incrément — patch 053 (première tranche phase 6)

- Ajouter `nemo-web`, un serveur Axum à la demande pour une session de quiz Nemo.
- Ajouter une interface HTML/CSS/JavaScript responsive embarquée, sans CDN ni service distant.
- Lier le serveur à `127.0.0.1` par défaut ; n'écouter sur les interfaces LAN qu'avec `nemo quiz web --lan`.
- Générer un jeton UUIDv4 éphémère, transmis dans le fragment URL puis envoyé via Bearer ; appliquer un TTL et un arrêt à la fin du quiz ou avec Ctrl+C.
- Réutiliser les sessions et la correction de `nemo-app` ; ne jamais sérialiser la clé de réponse avant l'enregistrement de la tentative.
- Ajouter les tests de durée, d'authentification, d'expiration et de non-divulgation de la clé.


### Incrément — patch 055 (tests bout en bout du quiz web)

- Exercer le serveur Axum sur un vrai socket TCP, et non uniquement via le routeur Tower en mémoire.
- Vérifier l'interface statique, les en-têtes de sécurité, le refus des routes hors périmètre et l'authentification de l'API.
- Parcourir un quiz complet en HTTP, vérifier l'absence de clé de correction avant réponse et recharger la session persistée après l'arrêt.
- Tester l'arrêt effectif du serveur à la fin du quiz et à l'expiration du TTL.
- Vérifier la structure de la matrice QR produite pour l'URL complète d'accès.
