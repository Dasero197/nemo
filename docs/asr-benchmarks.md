# Benchmarks ASR — mesures de référence et limites

Ce document conserve les mesures locales consignées dans le cahier technique
ASR. Elles constituent une référence historique pour orienter les essais, pas
une promesse de performance pour une autre machine. Elles ne mesurent pas la
qualité sémantique des transcriptions.

## Environnement de référence

- Processeur : Intel Core i5-8250U, 4 cœurs / 8 threads logiques.
- Mémoire : environ 30,7 GiB de RAM.
- Système : Linux x86-64.
- Modèle : Small multilingue.
- Paramètres communs : 4 threads, beam size 5, contexte précédent désactivé.
- faster-whisper : CPU INT8, températures de fallback `0.0, 0.2, 0.4, 0.6`.
- whisper.cpp : modèle GGML quantifié Q5_1.
- Mesure : temps et pic RAM cumulés sur trois échantillons locaux.

## Résultats historiques

| Moteur | Temps cumulé | RAM maximale observée | Usage de référence |
|---|---:|---:|---|
| faster-whisper | 381,8 s | environ 1 326 MiB | Priorité au débit |
| whisper.cpp | 807,3 s | environ 870 MiB | Priorité à la mémoire |
| OpenAI Whisper PyTorch | 2 083,3 s | environ 1 991 MiB | Benchmark uniquement, non livré |

Sur ce jeu d'essai, faster-whisper a été environ 2,11 fois plus rapide que
whisper.cpp, avec un pic mémoire supérieur. Ce résultat ne peut pas être
extrapolé à d'autres CPU, modèles, quantifications, systèmes ou fichiers.

## Profil audio v2, VAD et replis courts (décembre 2026)

Même machine, faster-whisper 1.2.1 (CTranslate2 4.9.2, INT8) par le worker
Nemo 0.1.0, whisper-cli 1.9.6, 4 threads sauf mention. Jeu d'essai : cinq
extraits de 3 min d'un cours enregistré en salle (voix lointaine, bruit de
salle, pauses, brouhaha) et deux notes personnelles dictées (4,5 min), langue
et prompt du cours. Une mesure par extrait ; les temps incluent la
normalisation FFmpeg.

| Configuration | Cours en salle (15 min) | Notes claires (4,5 min) |
|---|---:|---:|
| Medium, profil `lecture-room` v1, set 0.5.2 | 1 101 s (0,82x) | 138 s (1,95x) |
| Medium, profil `lecture-room` v2, set `standard` actuel | 325 s (2,77x) | 90 s (2,98x) |
| Small, profil `speech` v1, set 0.5.2 | 599 s (1,50x) | 56 s (4,82x) |
| Small, profil `lecture-room` v2, set `standard` actuel | 139 s (6,48x) | 35 s (7,65x) |
| whisper.cpp small Q5_1, profil `speech` v1, set 0.5.2 corrigé | 507 s (1,78x) | 107 s (2,51x) |
| whisper.cpp small Q5_1, profil `lecture-room` v2, set `standard` actuel | 306 s (2,95x) | 91 s (2,95x) |

- La normalisation FFmpeg des sept extraits passe de 64 à 82 s (chaînes v1 à
  48 kHz stéréo, `loudnorm` en deux passes) à 6,5 s (chaînes v2 à 16 kHz mono).
- Medium : les échos du prompt passent de 11 à 1, les segments répétés de 7
  à 0, et les génériques de fin de vidéo inventés sur des silences, relevés à
  la relecture, de 2 à 0 : le VAD ne soumet plus ces silences à Whisper. Nemo
  ne filtre aucune phrase par liste.
- 8 threads sur ce processeur à 4 cœurs physiques ralentissent medium : 0,70x
  et 0,79x au lieu de 1,22x et 1,60x sur les deux mêmes extraits.
- Seuil VAD 0,35 au lieu de 0,5 (small) : 5,27x au lieu de 6,48x sur les cours
  en salle, sans gain mesurable.
- Seul le seuil du VAD a été mesuré. Ses durées reprennent les défauts des
  moteurs sans comparaison sur ce jeu d'essai : parole d'au moins 250 ms
  (défaut de whisper-cli 1.9.6), marge de 400 ms (défaut de faster-whisper
  1.2.1), coupure après 1 000 ms de silence, entre les défauts des deux moteurs
  (100 ms pour whisper-cli, 2 000 ms pour faster-whisper), et aucune durée
  maximale de passage.
- `beam_size = 2` n'accélère pas davantage que les replis courts et ajoute des
  phrases parasites ; `hallucination_silence_threshold = 2` ralentit à 3,23x
  sans gain mesurable. Ni l'un ni l'autre n'entre dans `standard`.
- Sur l'audio brut ou la chaîne v1, Silero VAD ne détecte aucune parole dans le
  premier extrait (voix lointaine dans le bruit) ; après la chaîne v2 il en
  détecte environ 56 s. La réduction de bruit à 16 kHz conditionne donc l'usage
  du VAD sur ce type d'enregistrement.

Ces mesures n'ont pas de transcription de référence : elles comptent des
défauts visibles, pas un WER. Sur la voix lointaine du professeur, toutes les
configurations restent peu fidèles ; le gain porte sur le temps et sur le texte
inventé, pas sur l'intelligibilité.

## Débruitage neuronal avant l'ASR (décembre 2026)

Mêmes extraits, small et set `standard` actuel. Chaque débruiteur remplace la
réduction de bruit `afftdn` du profil v2 ; la conversion en 16 kHz mono, le
passe-bande et le limiteur restent. Candidats : RNNoise par le filtre FFmpeg
`arnndn` (modèles `sh` et `bd` de `richardpl/arnndn-models`), GTCRN
(`gtcrn_simple.onnx`) par sherpa-onnx 2.0.4, DeepFilterNet3 par `deep-filter`
0.5.6. Les variantes douces réinjectent la moitié du signal d'origine ou
limitent l'atténuation à 6 dB. Le temps total inclut le débruitage. L'écart au
medium compare les mots de chaque transcription à celle du medium v2 : ce
n'est pas un WER, le medium se trompe lui aussi.

| Cours en salle (15 min) | Débruitage | Vitesse totale | Mots | Écart au medium |
|---|---:|---:|---:|---:|
| `afftdn`, profil `lecture-room` v2 (actuel) | inclus | 6,48x | 1 063 | 70 % |
| RNNoise `sh` | 14 s | 3,07x | 646 | 83 % |
| RNNoise `bd` | 13 s | 5,08x | 535 | 84 % |
| GTCRN | 78 s | 3,06x | 819 | 91 % |
| DeepFilterNet3 | 145 s | 2,42x | 901 | 132 % |
| DeepFilterNet3, atténuation 18 dB | 171 s | 2,33x | 1 374 | 128 % |
| RNNoise `sh`, moitié d'original | 14 s | 5,56x | 1 114 | 78 % |
| GTCRN, moitié d'original | 79 s | 3,57x | 1 059 | 81 % |
| DeepFilterNet3, atténuation 6 dB | 144 s | 2,78x | 1 058 | 80 % |

- Les débruiteurs à pleine force produisent des défauts que la chaîne `afftdn`
  ne produit pas sur ces extraits : passages en chinois et en cyrillique,
  génériques de sous-titrage inventés, boucles sur un mot du lexique (« SGBD,
  SGBD, … »), et jusqu'à la moitié des mots perdus.
- Les variantes douces évitent ces défauts, mais aucune ne se rapproche du
  medium davantage que la chaîne actuelle, et toutes ralentissent la
  transcription.
- Sur les notes claires, l'écart au medium reste entre 14 et 24 % pour toutes
  les variantes : le débruitage n'apporte rien et coûte jusqu'à 38 s.

Nemo est livré sans débruiteur neuronal par défaut. Whisper est entraîné sur
de l'audio bruité ; les artefacts du débruitage le gênent davantage que le
bruit de salle. Sur la voix lointaine du professeur, le levier mesuré reste la
taille du modèle : medium transcrit des passages entiers que small et tous
les débruiteurs perdent. RNNoise et DeepFilterNet3 sont disponibles pour une
commande (`--voice-enhancement rnnoise` ou `deep-filter`) ou comme défaut choisi
par l'utilisateur (`nemo config audio`), avec les réglages doux mesurés ici
(RNNoise `sh` à moitié d'original, DeepFilterNet3 limité à 6 dB), pour les
audios de qualité moyenne où l'écoute le justifie ; voir
[transcription-quality-pipeline.md](transcription-quality-pipeline.md).

## Limites de qualité

Le laboratoire initial a relevé des répétitions, mais n'a pas calculé de WER,
CER, taux d'omission ou métrique d'alignement vérifiée par référence humaine.
Les chiffres ci-dessus ne démontrent donc pas que les moteurs ont la même
précision. Aucun classement de qualité ne doit être déduit du temps ou de la RAM.

## Protocole de qualification à reproduire

Pour publier une comparaison actualisée :

1. Utiliser les mêmes fichiers audio de référence, dont une transcription de
   référence relue par un humain et horodatée.
2. Consigner la provenance et les SHA-256 des fichiers audio, modèles, bundles
   et exécutables, ainsi que leurs versions exactes.
3. Comparer les options fonctionnellement équivalentes, sans supposer qu'un
   paramètre porte le même nom ou le même sens dans les deux moteurs.
4. Exécuter plusieurs répétitions à froid et à chaud ; séparer le chargement du
   modèle du temps d'inférence et préciser le cache utilisé.
5. Mesurer temps mural, temps CPU, pic RSS, débit audio/temps réel, WER/CER et
   erreurs d'horodatage ; publier le nombre d'échantillons et la dispersion.
6. Répéter sur chacune des plateformes officiellement supportées, avec un
   matériel et un runtime précisément identifiés.
7. Conserver les résultats bruts et les scripts de mesure avec la release.

Les trois lignes de référence ci-dessus ne remplacent pas cette campagne. Le
worker faster-whisper et les manifestes de modèles n'étant pas encore qualifiés
comme releases automatisées dans le dépôt Nemo, aucune performance multiplateforme
n'est actuellement revendiquée.
