# Laboratoire de dépendances — build local

Ce guide décrit le mode `local` du laboratoire Docker. Il permet de compiler
Nemo une seule fois depuis le dépôt courant, puis de tester exactement ce build
dans des conteneurs Ubuntu, Fedora et Arch neufs, sans télécharger une release
GitHub et sans installer Rust dans les conteneurs de test.

## Prérequis

- Docker Engine ou Docker Desktop ;
- Docker Compose v2 (`docker compose`) ;
- le dépôt Nemo complet, avec `Cargo.toml`, `Cargo.lock` et `rust-toolchain.toml` ;
- une connexion Internet pour télécharger l'image builder, Rust et les crates.

Le build local vise `linux/amd64` et utilise Ubuntu 24.04 comme environnement de
compilation de référence. Il est destiné aux trois environnements Linux x86_64
du laboratoire. Il ne remplace pas les builds natifs macOS et Windows de la CI.

## Compiler une seule fois

Depuis la racine du dépôt :

```bash
./scripts/dependency-lab.sh local-build
```

Cette commande :

1. construit une image builder Ubuntu 24.04 ;
2. monte le dépôt local dans le builder ;
3. compile `nemo-cli` en mode release avec `--locked` ;
4. réutilise les volumes Docker persistants pour les caches Cargo et Rustup ;
5. assemble un bundle comprenant le binaire, `config/defaults.json`, les scripts
   de support Whisper et les métadonnées du build ;
6. calcule une somme SHA-256 du bundle.

Les modifications locales non commitées sont prises en compte, puisqu'elles
sont présentes dans le dépôt monté au moment de la compilation.

Le résultat est placé sous :

```text
target/dependency-lab/local-build/
```

Le bundle peut être réutilisé tant que le code source et les ressources embarquées
n'ont pas changé. Après une modification, relancer `local-build` pour produire
un nouveau bundle.

## Démarrer les trois environnements

Compiler et démarrer les trois distributions en une commande :

```bash
./scripts/dependency-lab.sh local
```

Ou séparer les opérations :

```bash
./scripts/dependency-lab.sh local-build
./scripts/dependency-lab.sh local-start ubuntu fedora arch
```

`local-start` vérifie la somme SHA-256, construit les images du laboratoire si
nécessaire, crée des conteneurs neufs, transfère le bundle et installe Nemo sous
l'utilisateur non privilégié `nemo-test`.

Les conteneurs locaux sont distincts des conteneurs persistants des commandes
`start` et `shell`. Ils ne montent pas le dépôt hôte et ne réutilisent aucun
volume de données : les installations de dépendances effectuées pendant un test
ne contaminent donc pas le prochain cycle.

## Ouvrir les terminaux

Ouvrir un terminal par distribution, dans trois terminaux hôte distincts :

```bash
./scripts/dependency-lab.sh local-shell ubuntu
./scripts/dependency-lab.sh local-shell fedora
./scripts/dependency-lab.sh local-shell arch
```

Nemo est déjà installé et accessible dans le `PATH` :

```bash
nemo --version
nemo doctor
nemo deps list
nemo deps install --needed
nemo deps install --all
```

Les images préinstallent uniquement les bibliothèques runtime nécessaires au
chargement du binaire Nemo (ALSA et D-Bus) et les outils de bootstrap. Les
dépendances fonctionnelles que `nemo-deps` doit détecter et installer restent
absentes au premier démarrage : Git, CMake, Make, compilateurs, FFmpeg, Poppler,
Tesseract, Typst, Ollama et whisper.cpp. Les modèles ASR ne sont pas installés par le laboratoire : leur téléchargement Nemo reste bloqué tant que les manifestes ne sont pas qualifiés.

## Cycle de vie

Afficher le bundle et les conteneurs du mode local :

```bash
./scripts/dependency-lab.sh local-status
```

Supprimer les conteneurs locaux tout en conservant le bundle, pour recommencer
sans recompiler :

```bash
./scripts/dependency-lab.sh local-stop
./scripts/dependency-lab.sh local-start
```

Supprimer les conteneurs et le bundle local (les caches Docker/Cargo/Rustup sont
conservés) :

```bash
./scripts/dependency-lab.sh local-clean
```

Le mode `fresh` reste le bon choix pour tester l'installation publique depuis
GitHub. Le mode persistant (`start` / `shell`) sert aux essais successifs qui
nécessitent de conserver l'état. Le mode `local` sert aux tests répétables du
code en cours de développement.

## Limites

Ces conteneurs valident les gestionnaires de paquets, la résolution Linux, les
scripts, les permissions et les bibliothèques partagées. Ils ne reproduisent pas
une session desktop complète : pas de systemd utilisateur, de périphérique
audio réel, de GPU ni de session graphique. Ces scénarios restent à tester sur
VM ou machine native.
