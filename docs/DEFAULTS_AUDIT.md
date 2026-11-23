# Audit des valeurs par défaut

Cet audit accompagne la centralisation introduite avec `nemo-config`. Il décrit les valeurs de comportement initial qui ont été déplacées dans `config/defaults.json` ainsi que les constantes volontairement conservées dans le code. Le terme « default » ne doit pas être confondu avec toute constante Rust ou toute implémentation du trait `Default`.

## Valeurs applicatives centralisées

| Domaine | Valeurs centralisées | Principaux consommateurs |
|---|---|---|
| Application | Fuseau horaire initial d'un nouveau vault | `nemo-app`, `nemo-vault` |
| CLI | Limites de listes et options initiales pour les formats, profils et modes | `nemo-cli` |
| Préférences initiales | Valeurs proposées à `nemo config defaults` | `nemo-cli`, `nemo-llm` |
| Audio | Noms de FFmpeg/FFprobe, délais d'inspection et de normalisation, fréquence d'échantillonnage, canaux et preset | `nemo-media`, `nemo-core` |
| Transcription | Exécutable Whisper, langue, nombre de threads et timeout | `nemo-asr`, `nemo-core` |
| Extraction documentaire | Activation initiale de l'OCR et langues Tesseract | `nemo-docs` |
| Quiz web | TTL de session et TTL d'import depuis un appareil | `nemo-web` |
| Quiz | Nombre de questions et délai de répétition | `nemo-quiz`, `nemo-cli` |
| LLM | Endpoints par famille de fournisseurs, génération, runtime, tokenizer, comptage, estimation de sortie, contrat modèle, budgets digest et retry | `nemo-llm`, `nemo-cli` |
| PDF | Thème initial complet : format/orientation, marges, typographie, palette et mise en page des éléments | `nemo-export`, `nemo-cli` |
| Jobs | Nombre initial de tentatives pour un nouveau job | `nemo-app`, `nemo-domain` |

Les cinq anciens fichiers `provider-*-defaults.json` ont été fusionnés dans la section `llm` de `config/defaults.json`. Les valeurs de paramètres existant dans plusieurs couches sont maintenant lues depuis le même objet global immuable, au lieu de maintenir plusieurs sources de defaults parallèles.

Les sources Typst livrées par Nemo ne sont pas des préférences numériques : elles sont conservées comme ressources de distribution dans `templates/default.typ` et `templates/nemo-kit.typ`, puis incluses à la compilation. Cela retire les gros blocs de texte du code Rust tout en gardant ces ressources versionnées avec l'application.

## Constantes conservées volontairement

Les catégories suivantes ne sont pas des defaults produit et ne doivent pas être converties automatiquement en options de configuration :

- **Plafonds de sécurité et de ressources** : tailles maximales de fichiers, payloads et réponses, nombres maximaux d'éléments, délais/plafonds de retry, limites d'entrées réseau ou d'archives. Un fichier de configuration ne doit pas pouvoir lever ces plafonds.
- **Contrats et formats persistés** : versions de schémas, versions de prompts et d'algorithmes, identifiants de moteur, noms de fichiers internes, clés de trousseau, protocoles HTTP et marqueurs de compatibilité. Ces valeurs sont des contrats de données ou d'interopérabilité.
- **Valeurs de présentation non paramétrables** : libellés d'éléments documentaires, catégories, suffixes, préfixes de prompt, chaînes de diagnostic et symboles d'interface. Elles font partie du produit ou de son protocole, pas de sa configuration initiale.
- **État vide et initialisation technique** : `HashMap`/`Vec` vides, registres sans profil, caches sans entrée, compteurs, gestionnaires runtime et structures d'accumulation. Leur `Default` représente un état neutre, pas une préférence de l'application.
- **Compatibilité des données historiques** : valeurs `serde(default)` utilisées lorsqu'un ancien document persistant ne possède pas encore un champ. Elles permettent de lire les anciens formats et ne remplacent pas la valeur par défaut d'une nouvelle opération.
- **Fixtures et tests** : données fixes nécessaires à la reproductibilité des tests. Elles restent dans les modules de test et ne sont pas exposées comme réglages de production.

Exemples importants : les plafonds `MAX_*`, les versions `*_SCHEMA_VERSION`, les constantes de protocole et les tailles maximales de réponse restent dans leur module propriétaire. Les valeurs de repli de compatibilité comme `AudioEnhancementPreset::Passthrough` doivent rester documentées comme telles. La limitation de certaines options réseau à une activation explicite reste un invariant de sécurité, pas un choix activable via les defaults globaux.

## Règle pour les prochains changements

Lorsqu'une nouvelle fonctionnalité introduit une valeur qui détermine le comportement initial et qu'un utilisateur ou un mainteneur pourrait raisonnablement vouloir la modifier sans changer le code, elle doit être ajoutée à `config/defaults.json`, typée et validée dans `crates/nemo-config`, puis consommée via `nemo_config::defaults()`. Si la valeur est une borne de sécurité, un contrat versionné, un état vide ou une fixture, elle reste dans le code avec une justification claire.

L'audit est un état de référence pour cette révision. Toute nouvelle valeur par défaut introduite après cette révision doit être ajoutée au fichier central ou explicitement classée dans l'une des catégories conservées ci-dessus.
