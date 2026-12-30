# Automation

L'automation fait bouger une commande dans le temps : une montée de volume, un balayage de
filtre, un send qui s'ouvre sur le refrain.

## Pistes d'automation

Le bouton **A** de l'en-tête d'une piste liste ce qui peut bouger : volume, panoramique, muet,
sends, et chaque paramètre de ses effets, avec un point devant ce qui a déjà une courbe. En
choisir un ouvre l'éditeur d'automation, une grande fenêtre au-dessus de la timeline avec la
forme d'onde derrière la courbe ; les pistes sélectionnées y sont l'une sous l'autre.

*Pistes d'automation sous la piste*, dans le même menu, garde les courbes sous les yeux dans la
timeline, où **+** en ajoute une ; cliquez dessus pour la dessiner dans l'éditeur. Un VCA a une
piste de volume, qui bouge toutes les pistes qu'il contrôle.

Les outils de l'éditeur sont dans sa barre :

- **Crayon** ([[P]]) : cliquez pour poser un point, glissez pour dessiner à main levée : le tracé
  remplace les points qu'il recouvre. Glissez un point pour le déplacer, [[Alt]]+glissez un
  segment pour le monter ou le descendre avec ses deux points.
- **Sélection** ([[S]]) : cliquez sur un point pour le sélectionner, [[Shift]]+clic pour l'ajouter
  à la sélection, glissez un rectangle autour de plusieurs. Glissez la sélection ou un segment
  pour les déplacer ; avant le premier point et après le dernier, la ligne plate déplace ce
  point. [[Alt]]+glisser sur un segment le courbe : vers le haut, la courbe se bombe vers le
  haut ; ramenée au milieu, elle redevient droite.
- **Gomme** ([[E]]) : cliquez sur un point, ou glissez sur plusieurs, pour les supprimer.
- **Zoom** ([[Z]]) : glissez sur une plage pour en remplir la vue, cliquez pour zoomer,
  [[Alt]]+clic pour dézoomer.

Avec le crayon et la sélection :

- Un point part de l'endroit où vous l'avez saisi, sans sauter sous le pointeur. Tenez [[Shift]]
  pour le déplacer dix fois plus finement (sans grille ni aimant), et [[Ctrl]] pour ne changer
  que sa valeur, sans toucher à sa position dans le temps.
- Une valeur déplacée est attirée par la ligne pointillée de la valeur réglée, par 0 dB (ou le
  centre pour le panoramique) et par les valeurs des points voisins, pour que les lignes plates
  restent plates ; une ligne pointillée de la couleur de la piste montre l'aimantation. Les temps
  s'aimantent à la grille, aux clips et aux marqueurs comme les clips.
- [[Suppr]] efface les points sélectionnés, [[Alt]]+clic le point cliqué.
- Double-cliquez sur un point pour saisir sa valeur : « -3.5 », « -3.5 dB », « L 20 », « 2.4 kHz ».
- Clic droit sur un point pour la forme de la courbe jusqu'au suivant (linéaire, douce ou en
  escalier), pour tous les points sélectionnés. Clic droit ailleurs pour sélectionner ou
  supprimer tous les points.
- Les courbes de volume suivent l'échelle du fader, plus fine autour de 0 dB.

Affichage › *Piste master dans la timeline* montre le master en haut, sous la règle. Son volume
est sa ligne principale, plus haute qu'une piste d'automation (un fondu en fin de
morceau) ; son **+** ajoute une piste d'automation pour un paramètre de ses effets. Ces lignes se
dessinent sur place, sans outils : cliquez pour ajouter un point, glissez un point, ou un segment
avec ses deux points, [[Alt]]+glissez un segment pour le courber, [[Ctrl]]+glissez pour dessiner à
main levée, [[Shift]]+glissez pour sélectionner des points. Au survol, la ligne indique ce que
ferait un clic ou un glisser à cet endroit ; son bord bas l'agrandit. Son mode d'automation est
sur sa tranche dans le mixer (Read par défaut). Ses **M** et **Mono** sont ceux de sa tranche. Un
clic droit sur son nom le masque, dans l'espace vide sous les en-têtes de piste le réaffiche ; la
même option est dans Préférences › Apparence.

## Modes

Le bouton de mode à côté du panoramique (**Read**, **Touch**...) décide de l'effet d'une commande qu'on bouge :

| Mode | Comportement |
|---|---|
| **Off** | les courbes sont ignorées |
| **Read** | les courbes jouent |
| **Touch** | écrit tant que vous bougez une commande, revient à la courbe quand vous la lâchez |
| **Latch** | écrit tant que vous bougez une commande, garde la dernière valeur jusqu'à l'arrêt |
| **Write** | enregistre toutes les commandes pendant la lecture |
| **Trim** | décale la courbe existante |

Quand vous tenez une commande automatisée en Read, elle suit votre main ; elle rend la main à la
courbe quand vous la lâchez.
