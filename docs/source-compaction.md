# Compaction des sources

Une séance peut produire beaucoup de texte : une heure de cours enregistrée
donne environ 60 000 caractères de transcription, avec ses hésitations, ses
répétitions et ses apartés. La compaction réduit ce texte avant le Digest, pour
qu'il tienne dans moins de requêtes et coûte moins cher au Digest, sans perdre
ce qu'il enseigne. La compaction elle-même a un coût : voir « Coût de la
compaction » plus bas.

Elle a trois modes.

| Mode | IA | Ce qui est retiré | Ce qui est gardé |
|---|---|---|---|
| `normalisation` | non | caractères invisibles sans valeur (césure conditionnelle, espace de largeur nulle ; les liants U+200C et U+200D restent) et lignes vides multiples ; fins de ligne `\r` ramenées à un saut de ligne ; selon le format, voir ci-dessous | tous les autres mots, dans leur ordre |
| `nettoyage` | oui | en plus : faux départs, remplissage, apartés sans rapport avec le cours, restes d'en-têtes et de pieds de page | toutes les phrases de contenu, avec leurs mots |
| `condensation` | oui | en plus : la redondance (reformulations d'une même idée, exemples répétés, transitions creuses) | tous les faits, définitions, formules, nombres, unités, noms, sigles, conditions, exceptions et exemples distincts |

La normalisation ne touche qu'à ce qui est sûr pour chaque format :

- transcription : espaces multiples, hésitations isolées (la liste vient du
  réglage `transcript.hesitations`, livrée avec « euh », « heu », « hum »,
  « hmm », « mmh », « uh » et « erm » ; `nemo config defaults add
  transcript.hesitations <mot>…` et `remove` la modifient, une liste vide ne
  retire rien), en-têtes répétés à la suite ; les mots répétés restent
  (« had had », « nous nous » sont corrects), le mode `nettoyage` en juge avec
  le contexte ;
- page PDF : espaces multiples, lignes coupées par la mise en page, en-têtes
  répétés à la suite ; une césure n'est recollée que si le texte de la page
  prouve la coupure (la forme recollée apparaît ailleurs, jamais avec un trait
  d'union), sinon le trait d'union reste (« peut-être », « week-end ») ; une
  ligne de code ou de formule (signe `=`, accolade, bloc de lignes nettement
  en retrait du reste de la page, de même retrait, qui contient du code ou qui
  est introduit par une ligne en « : », ainsi que le bloc qui le suit
  directement) n'est pas recollée et garde son retrait ; un simple retrait de
  première ligne ou de paragraphe, même voisin d'une ligne centrée, est
  ignoré ; une suite d'au moins trois lignes très brèves (liste, colonne de
  tableau) reste ligne à ligne, et une ligne courte répétée (tableau,
  chiffres) est gardée ; ce repérage est heuristique : un bloc de code sans
  retrait ni signe reconnaissable peut être recollé au texte voisin ;
- fichier texte : espaces en fin de ligne seulement ; lignes, indentation et
  tabulations restent telles quelles (code, tableaux, formules).

La normalisation s'applique à chaque `nemo digest prepare`, sans rien demander.
Le nettoyage et la condensation passent par un fournisseur IA : on les lance
explicitement avec `nemo compact run`, une fois par séance. Relancez ensuite
`nemo digest prepare` : `nemo digest run` utilise le paquet actif tel qu'il a
été préparé, sans le refaire.

Les preuves d'un extrait compacté par l'IA citent le texte compacté : une
citation exacte d'un fichier texte est exacte par rapport à ce texte.

## Utilisation

```bash
nemo compact run --mode nettoyage          # séance du contexte courant
nemo compact run "Séance 3" --mode condensation --provider gemini-main
nemo compact show                          # état extrait par extrait, sans IA (peut extraire les PDF)
nemo digest prepare                        # utilise les compactions disponibles
nemo digest run
```

`nemo compact run` et `nemo compact show` acceptent les mêmes options que
`nemo digest prepare` pour choisir les extraits : `--ocr`/`--no-ocr`,
`--ocr-languages` et `--exclude`. Utilisez les mêmes valeurs des deux côtés :
une compaction est attachée au texte exact d'un extrait, et un extrait obtenu
avec d'autres options (par exemple avec l'OCR) est un autre texte.

## Coût de la compaction

`nemo compact run` ne demande aucune confirmation et n'a ni plan ni estimation :
`nemo digest plan` et `nemo digest estimate` ne s'appliquent pas à la
compaction. Le nettoyage et la condensation recopient l'entrée : le budget de
sortie d'une unité, qui dépend de la fenêtre du modèle, borne donc sa taille, et
le nombre d'appels en découle. Pour 120 Ko de source (environ 34 000 jetons),
une séance fait de l'ordre de 130 appels avec une fenêtre de 65 536 jetons
(environ 300 jetons de source par appel), 250 avec 32 768, et jusqu'à 480 avec
une petite fenêtre ; 480 Ko en font environ quatre fois plus. La compaction n'est donc rentable que si le Digest qui suit en
économise davantage : préfère un modèle à grande fenêtre ou peu cher, et vérifie
d'abord la taille de la séance avec `nemo compact show`. Une exécution
interrompue reprend sans refaire les appels déjà payés.

Un extrait déjà compacté dans le mode demandé n'est pas recompacté.
`--recompute` les refait tous. Un extrait refusé par les contrôles de fidélité
garde sa normalisation ; une nouvelle exécution le soumet de nouveau au modèle.
Il en va de même d'une compaction enregistrée qui ne passe plus ces contrôles
(fichier modifié, seuils ou version changés) : `compact show` la marque
« invalide », `compact run` la refait sans `--recompute`, et `digest prepare`
l'ignore en indiquant combien d'extraits sont concernés.
Un lot que le modèle refuse, ou une unité absente de sa réponse, n'empêche pas
d'enregistrer les autres extraits : le motif du refus est affiché.

Une opération interrompue (Ctrl+C) ou échouée reprend là où elle s'était
arrêtée : elle passe par le moteur `nemo-ai` comme les autres fonctionnalités
IA (quotas, reprises, fournisseurs de secours, `nemo ai list`). La commande de
reprise affichée reprend les options qui déterminent l'opération (`--provider`,
`--model`, `--exclude`, options OCR, `--recompute`) : une autre valeur vise une
autre opération et repart de zéro. Avec `--recompute`, la relance reprend
l'opération incomplète de mêmes entrées ; une fois terminée, un nouveau
`--recompute` crée une nouvelle opération.

## Choix de la compaction au moment du Digest

`nemo digest prepare --compaction <valeur>`, ou le default
`digest.compaction` :

- `auto` (défaut) : pour chaque extrait, la compaction IA la plus récente
  (nettoyage ou condensation), sinon la normalisation ;
- `normalisation` : jamais de compaction IA ;
- `nettoyage` ou `condensation` : ce mode quand l'extrait en a un, sinon la
  normalisation.

Le paquet préparé indique pour chaque extrait la compaction utilisée, sa
version et l'empreinte SHA-256 du texte d'origine. Changer de compaction
change l'empreinte du paquet : `nemo digest run` produit alors un nouveau run
au lieu de réutiliser le précédent.

Dans le paquet, les segments consécutifs d'une transcription approuvée sont
regroupés en blocs d'environ 1 500 caractères, chacun avec sa plage
temporelle. Les preuves du Digest citent ces plages.

## Fournisseur

Les modes IA déclarent la capacité `text_generation` : sans `--provider`, ils
utilisent le profil par défaut de cette capacité
(`nemo config providers defaults set text_generation <profil>`). Un modèle
rapide et peu coûteux suffit souvent pour le nettoyage ; choisis-le pour une
exécution avec `--provider` :

```bash
nemo compact run --mode nettoyage --provider ollama-local
nemo compact run --mode condensation            # profil par défaut de text_generation
```

## Contrôles

Nemo ne fait pas confiance au texte rendu par le modèle. Chaque extrait
compacté est comparé à sa source :

| Contrôle | `nettoyage` | `condensation` |
|---|---|---|
| Taille par rapport à la source | 50 % à 110 % | 10 % à 90 % |
| Termes clés de la source conservés (mots longs, sigles, mots contenant des chiffres) | au moins 90 % | au moins 60 % |
| Mots de la sortie absents de la source | au plus 15 % | au plus 35 % |
| Nombre absent de la source | refusé | refusé |

Les extraits de moins de 80 caractères n'ont ni bornes de taille ni seuil de
termes conservés, mais deux contrôles plus stricts les remplacent : la sortie ne
peut pas être plus longue que la source, et elle ne peut contenir aucun mot de
cinq lettres ou plus absent de la source. Le contrôle des nombres s'applique
toujours. Un extrait refusé n'est pas enregistré : il garde sa normalisation,
et `nemo compact run` affiche le motif.

Ces contrôles détectent un ajout ou une perte grossière ; ils ne garantissent
pas qu'une nuance n'a pas disparu. Le Digest produit à partir de sources
compactées se relit comme tout autre Digest.

## Fichiers

Chaque compaction est un fichier JSON du vault :
`.nemo/compactions/<mode>/<sha256 du texte d'origine>.json`. Il contient le
texte compacté, la provenance de l'extrait (ressource, révision, page ou plage
temporelle), les mesures des contrôles, l'opération `nemo-ai`, le type de
fournisseur et le modèle. Supprimer ce fichier fait revenir l'extrait à sa
normalisation.
