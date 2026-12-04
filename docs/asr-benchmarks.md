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
