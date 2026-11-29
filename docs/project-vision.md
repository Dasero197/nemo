# Origine et vision du projet

## Pourquoi Nemo existe

J'ai créé Nemo pour répondre à un besoin personnel. Après avoir arrêté mes études en 2019, je les reprends cette année et je voulais un outil pour organiser mes cours et mon travail, conserver mes ressources et suivre mes progrès de façon claire.

Le projet n'avait pas été conçu pour être public. En avançant, j'ai pensé qu'il pouvait être utile à d'autres personnes qui souhaitent mieux organiser leurs études ; j'ai donc décidé de le partager avec la communauté.

## Statut actuel

Nemo est un projet personnel, jeune et en développement. Ce n'est pas aujourd'hui un produit commercial ni un service hébergé. Le projet peut comporter des imperfections, ses fonctionnalités sont susceptibles d'évoluer et les idées décrites ici ne constituent pas des engagements de réalisation ou de calendrier.

La CLI est l'interface disponible aujourd'hui. Les fonctionnalités existantes, leurs prérequis et leurs limites sont détaillés dans le [README](../README.md) et les guides de cette documentation.

## Pistes pour la suite

Ces pistes sont des possibilités à explorer selon les besoins, le temps disponible et les contributions de la communauté :

- **Une interface graphique complète**, en complément de la CLI, afin que chacun puisse choisir son mode d'utilisation sans abandonner les utilisateurs qui préfèrent le terminal.
- **La synchronisation entre appareils**, par exemple pour retrouver ses données sur plusieurs machines, avec une attention particulière à la confidentialité, au contrôle des données et aux conflits.
- **Un écosystème plus abouti**, notamment autour de l'installation, de la documentation, des intégrations et du partage de contributions.
- **Des améliorations continues** de la fiabilité, de l'accessibilité et des outils d'organisation et de suivi pédagogique.

Ce ne sont pas des fonctionnalités déjà disponibles. Elles ne sont ni planifiées à une date précise ni garanties ; les retours d'usage aideront à déterminer les priorités.

## Versionnage et évolutions

La version du workspace est déclarée dans le `Cargo.toml` à la racine du dépôt. Les changements en cours sont consignés dans le [CHANGELOG](../CHANGELOG.md) et les versions publiées sont disponibles dans les [GitHub Releases](https://github.com/Dasero197/nemo/releases).

Le workspace est préparé en version `0.2.0`, après la première version publique `0.1.0` et avant une éventuelle version `1.0`. La publication de `0.2.0` intervient après la validation des plateformes et la création du tag correspondant. À ce stade, des évolutions incompatibles peuvent survenir ; le changelog et les notes de publication servent à signaler les changements importants. Une entrée `Unreleased` décrit le travail en cours et ne signifie pas qu'une nouvelle version a été publiée.

## Participer

Les retours, propositions et contributions sont les bienvenus. Pour contribuer au code, consulter le [guide de contribution](../CONTRIBUTING.md) ; pour commencer à utiliser l'outil, consulter le [guide de démarrage](./getting-started.md). Comme il s'agit d'un projet personnel, les réponses et le rythme de développement peuvent varier.
