# Fournisseurs IA, un par un

Nemo n'impose aucun fournisseur. Six types sont pris en charge : Gemini,
Anthropic, OpenAI, les services compatibles OpenAI, Ollama et llama.cpp. Cette
page dit, pour chacun, comment obtenir l'accès, ce que Nemo découvre seul, ce
qu'il te reste à renseigner, et ce que coûte une vérification. L'architecture,
les budgets et le format du registre sont décrits dans
[Fournisseurs IA](./llm-providers.md).

## Ce qui vaut pour tous

- **Le plus simple** : `nemo setup --section ai`. Chaque étape affiche la commande
  qui fait la même chose à la main.
- **La clé** n'est jamais écrite dans un fichier ni passée en argument : elle va
  dans le trousseau du système (saisie masquée) ou reste dans une variable
  d'environnement dont Nemo ne garde que le nom. Elle n'est jamais affichée.
- **Pas de catalogue** : Nemo lit ce que le fournisseur publie sur ses modèles.
  Ce qui n'est pas publié reste inconnu ; seul un test le confirme.
- **Aucun envoi automatique** : un test vers un fournisseur distant annonce son
  coût et attend ton accord. Sur un serveur local, il ne coûte rien.
- **Tes réglages restent les tiens** : `nemo config providers refresh`, lancé à la
  demande, complète ce qui est vide et ne remplace jamais une valeur choisie à la
  main.
- **`nemo doctor`** vérifie, sans rien envoyer, qu'une clé est lisible, que la
  fenêtre de contexte et la sortie maximale sont connues, quel profil sert chaque
  capacité, et si les quotas du compte sont renseignés.

Les mêmes étapes à la main, ici avec Gemini :

```bash
nemo config providers connections add google --kind gemini
nemo config providers connections set-credential google          # saisie masquée, rangée dans le trousseau
nemo config providers models --connection google                 # modèles visibles avec ta clé, gratuit
nemo config providers test --connection google --model <modèle>  # coût annoncé avant l'envoi
nemo config providers add gemini-main --connection google --model <modèle> --default
nemo config providers refresh --profile gemini-main --no-probe   # fenêtre et sortie publiées
nemo config providers set-runtime gemini-main --rpm N --tpm N --rpd N
nemo doctor
```

## En un coup d'œil

| Type | Accès | Nemo lit seul | À renseigner | Un test coûte |
|---|---|---|---|---|
| `gemini` | clé Google AI Studio, niveau gratuit | modèles, fenêtre, sortie, capacités | quotas | une requête du quota journalier |
| `anthropic` | clé payante | modèles, fenêtre, sortie, capacités, arrêt annoncé | quotas, recommandés | une requête facturée |
| `openai` | clé payante | identifiants seulement | fenêtre et sortie, quotas recommandés | une requête facturée |
| `openai-compatible` | adresse, clé selon le service | selon le service | ce que le service ne publie pas, quotas | selon le service |
| `ollama` | serveur local | modèles installés, fenêtre maximale, capacités | la fenêtre à utiliser, selon ta mémoire | rien |
| `llama-cpp` | serveur local | modèle servi, fenêtre servie | rien quand le serveur publie sa fenêtre | rien |

Une fenêtre affichée `≤ N` par `nemo config providers models` est un maximum
(celle de l'entraînement du modèle), pas la fenêtre qu'un serveur local utilise :
`refresh` ne l'écrit jamais dans un profil.

## Gemini (Google AI Studio)

**Accès.** Une clé gratuite se crée sur <https://aistudio.google.com/apikey> avec
un compte Google ; dans `nemo setup --section ai`, le choix « Je n'ai pas de clé »
détaille les étapes. Le niveau gratuit limite les requêtes par minute et par jour.
Lis ses conditions : Google y précise l'usage qu'il peut faire des contenus
envoyés.

**Ce que Nemo lit seul.** Les modèles que ta clé voit, avec leur fenêtre de
contexte, leur sortie maximale et leurs capacités (génération, embeddings). La
liste ne dit pas quels modèles transcrivent l'audio : seul un test le confirme.

**À renseigner.** Les quotas : Gemini ne les donne pas dans ses réponses.
Relève RPM, TPM et RPD sur <https://aistudio.google.com/usage?tab=rate-limit>,
puis `nemo config providers set-runtime <profil> --rpm N --tpm N --rpd N`. Sans
eux, Nemo ne peut pas espacer ses requêtes. Un test qui tombe sur un quota
épuisé en cite la valeur ; `refresh`, quand il teste, la propose.

**Un test** consomme une requête du quota journalier du modèle testé. Nemo sait
tester la génération, la décision, les embeddings et la transcription (une
seconde de silence).

**Transcription distante.** Gemini est le seul type que le moteur ASR `remote`
sait utiliser. Il faut un profil doté de la capacité `transcription`, puis
`nemo config asr remote set-provider <profil>` et `nemo config asr engine set
remote`. `nemo setup --section transcription` le propose dès qu'un profil Gemini
existe, et lui ajoute la capacité `transcription` s'il ne l'a pas encore. Voir le
[guide ASR](./asr.md).

## Anthropic (Claude)

**Accès.** Une clé se crée sur <https://platform.claude.com/settings/keys> ;
l'usage de l'API est facturé.

**Ce que Nemo lit seul.** Les modèles, avec leur fenêtre, leur sortie maximale,
leurs capacités et leur cycle de vie (arrêt annoncé, retrait).

**À renseigner.** Rien d'obligatoire, mais les quotas sont recommandés : sans
eux, Nemo ne peut pas espacer ses requêtes, et `nemo doctor` le signale en
information. Les limites par minute arrivent dans les en-têtes de chaque
réponse : un test les affiche et `refresh` les propose. Les limites de ton compte
sont sur <https://platform.claude.com/usage/limits>.

**Un test** est une requête facturée de quelques dizaines de tokens ; un modèle
qui raisonne peut en produire jusqu'à 2 048 en sortie. Nemo teste la génération
et la décision ; cette API ne fournit ni embeddings ni transcription.

## OpenAI

**Accès.** Une clé se crée sur <https://platform.openai.com/api-keys> ; l'usage
de l'API est facturé.

**Ce que Nemo lit seul.** Les identifiants des modèles, rien de plus.

**À renseigner.** La fenêtre de contexte et la sortie maximale, d'après la
documentation du modèle : `nemo config providers set-model-limits <profil>
--max-context-tokens N --max-output-capacity-tokens N`. Sans elles, le moteur IA
refuse le profil, et `nemo doctor` le signale. Les limites par minute arrivent
dans les en-têtes : un test les affiche et `refresh` les propose. Les limites de
ton compte sont sur <https://platform.openai.com/settings/organization/limits> ;
`nemo doctor` signale en information des quotas non renseignés.

**Un test** est une requête facturée de quelques dizaines de tokens ; un modèle
qui raisonne peut en produire jusqu'à 2 048 en sortie. Nemo teste la génération,
la décision et les embeddings.

## Services compatibles OpenAI

OpenRouter, une passerelle d'entreprise, un serveur maison : tout service qui
parle l'API OpenAI.

**Accès.** L'adresse du service (par exemple `https://openrouter.ai/api/v1`) et,
s'il en demande une, sa clé : `nemo setup` pose la question. Une adresse en
`http://` est acceptée sur la machine locale. Sur le réseau local, `nemo setup`
demande confirmation ; pour un serveur public, il refuse et affiche la commande
`nemo config providers connections add` avec `--allow-insecure-http`. Cette
commande et `nemo config providers add` exigent `--allow-insecure-http` pour
toute adresse `http://` distante.

**Ce que Nemo lit seul.** Selon le service. Nemo reconnaît les champs les plus
répandus de sa liste de modèles (fenêtre, sortie, capacités, tarif) ; un tarif
nul est affiché comme gratuit. La liste exacte des champs est dans
[Fournisseurs IA](./llm-providers.md#découvrir-et-tester-les-modèles).

**À renseigner.** Ce que la liste ne publie pas, avec `set-model-limits`. Les
en-têtes de quota de ces services n'ont pas de fenêtre commune (minute ou jour,
selon le service) : Nemo les affiche sans jamais les reporter. Relève les
limites dans la documentation du service, puis `set-runtime`.

**Un test** est gratuit, décompté d'un quota ou facturé, selon le service : Nemo
annonce ce doute avant l'envoi. Il teste la génération, la décision et les
embeddings.

## Ollama

**Accès.** Ollama installé et lancé (`http://127.0.0.1:11434` par défaut), avec
au moins un modèle téléchargé par Ollama (`ollama pull <modèle>`). Aucune clé.

**Ce que Nemo lit seul.** Les modèles installés, puis la fenêtre maximale
(celle de l'entraînement) et les capacités de chacun.

**À renseigner.** La fenêtre à utiliser. Nemo l'envoie à Ollama avec chaque
requête (`num_ctx`), et Ollama réserve la mémoire de toute la fenêtre : 8 192
convient à la plupart des machines ; 32 768 demande nettement plus de mémoire ;
le maximum du modèle est rarement possible. Ces tailles viennent de
`ai.ollama.context_window_presets` dans `config/defaults.json`. `nemo setup` pose
la question ; à la main, `nemo config providers set-model-limits <profil>
--max-context-tokens N --max-output-capacity-tokens N`. La sortie maximale prend
la même valeur : un serveur local génère jusqu'à remplir sa fenêtre.

Une fenêtre plus grande que ces tailles se confirme : `nemo setup` et
`set-context-limit <profil> --tokens N` le demandent (`--yes` hors terminal), et
`nemo doctor` avertit tant qu'elle ne l'est pas. Il affiche aussi le `num_ctx`
envoyé pour chaque profil Ollama.

**Un test** ne coûte rien et `nemo setup` le lance sans demander. Le premier
appel charge le modèle en mémoire et peut prendre du temps. Nemo teste la
génération, la décision et les embeddings. Rien ne quitte ta machine tant que
le serveur tourne dessus ; sur un autre ordinateur du réseau, le texte y transite
(en clair en HTTP).

## llama.cpp

**Accès.** `llama-server` lancé (`http://127.0.0.1:8080` par défaut). Aucune clé.

**Ce que Nemo lit seul.** Le modèle servi et, quand le serveur n'en sert qu'un,
la fenêtre réellement servie (option `-c`), plus juste que celle de
l'entraînement.

**À renseigner.** Rien d'obligatoire quand le serveur publie sa fenêtre : Nemo
l'utilise aussi comme sortie maximale, puisqu'un serveur local génère jusqu'à
remplir sa fenêtre. Sinon, `nemo setup` demande la valeur de `-c` ; à la main,
`set-model-limits` avec cette valeur pour les deux limites.

**Un test** ne coûte rien et `nemo setup` le lance sans demander. Nemo teste la
génération, la décision et les embeddings. Rien ne quitte ta machine tant que
le serveur tourne dessus ; sur un autre ordinateur du réseau, le texte y transite
(en clair en HTTP).

## Ce que `nemo doctor` vérifie

`nemo doctor` lit la configuration et le trousseau, sans contacter aucun
fournisseur :

| Contrôle | Ce qu'il dit |
|---|---|
| `ai_providers` | aucun fournisseur configuré, ou registre illisible |
| `ai_defaults` | le profil qu'utilisera chaque capacité ; une capacité ambiguë (plusieurs profils, aucun défaut) ou l'absence de profil de génération |
| `ai_connection_<id>` | la clé d'une connexion : trousseau, variable, ou absente avec la commande qui l'enregistre |
| `ai_profile_<id>` | la clé d'un profil sans connexion (ou la variable qu'il déclare, même pour un service où la clé est facultative), la fenêtre et la sortie maximale avec la commande qui convient à son fournisseur, les quotas non renseignés avec la page du fournisseur |
| `ai_credential_bindings` | les clés qui ont pu rester dans le trousseau sans profil ni connexion, ou liées à une ancienne adresse et pas encore retirées, chacune avec la commande qui la retire |

Un problème de fournisseur est un avertissement, jamais une erreur bloquante :
Nemo fonctionne sans IA. Pour vérifier qu'un modèle répond vraiment, lance
`nemo config providers test <profil>`, qui annonce son coût avant l'envoi.
