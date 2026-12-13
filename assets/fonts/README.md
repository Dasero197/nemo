# Polices intégrées aux PDF

Nemo compile les PDF avec ces seules polices (et celles du dossier `assets/`
d'un thème) : Typst est lancé avec `--ignore-system-fonts` et
`--ignore-embedded-fonts`, pour qu'un document donne le même PDF sur toutes
les machines. Les fichiers sont intégrés au binaire par `nemo-export`.

| Famille | Rôle | Fichiers | Source | Licence |
|---|---|---|---|---|
| Inter 4.1 | Texte et titres du thème par défaut | `inter/Inter-{Regular,Italic,Medium,MediumItalic,Bold,BoldItalic}.ttf` (dossier `extras/ttf` de l'archive) | https://github.com/rsms/inter/releases/tag/v4.1, `Inter-4.1.zip` (SHA-256 `9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`) | SIL Open Font License 1.1 (`inter/LICENSE.txt`) |
| DejaVu Sans 2.37 | Complément pour les caractères absents d'Inter (symboles mathématiques ∈ ∀ ∃ ℝ ⊂ ∪…) | `dejavu/DejaVuSans.ttf`, `dejavu/DejaVuSans-Bold.ttf` | https://github.com/dejavu-fonts/dejavu-fonts/releases/tag/version_2_37, `dejavu-fonts-ttf-2.37.zip` (SHA-256 `7576310b219e04159d35ff61dd4a4ec4cdba4f35c00e002a136f00e96a908b0a`) | Licence Bitstream Vera, modifications DejaVu dans le domaine public (`dejavu/LICENSE`) |
| DejaVu Sans Mono 2.37 | Blocs de code et formules LaTeX affichées telles quelles | `dejavu/DejaVuSansMono.ttf`, `dejavu/DejaVuSansMono-Bold.ttf` | idem | idem |

Les archives de release contiennent ces licences dans `licenses/fonts/`.
