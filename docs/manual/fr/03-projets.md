# Projets

## Ce que contient un projet

Un projet est un dossier qui contient :

- le fichier `.strada`, qui décrit la chanson ;
- un dossier `Audio` : les enregistrements et les fichiers importés y sont copiés ;
- un dossier `Models` : captures d'amplis et réponses impulsionnelles ;
- un dossier `Versions` : les enregistrements précédents ;
- un cache des images de formes d'onde, refait s'il manque.

Fichier › Nouveau projet, Ouvrir, Enregistrer ([[Ctrl+S]]) et *Enregistrer sous*. AudioStrada
enregistre aussi tout seul ; après un plantage, il propose de récupérer le travail non
enregistré au démarrage suivant, en disant il y a combien de temps il a été sauvegardé :
*Récupérer* l'ouvre, *Abandonner* le supprime, et fermer la fenêtre le garde pour la fois
suivante.

## Modèles

Un modèle est un projet prêt à servir : ses pistes, effets, routage, entrées, couleurs, tempo et
réglages, sans rien d'enregistré.

- Fichier › *Nouveau projet à partir d'un modèle…* liste ceux d'AudioStrada (enregistrement d'un
  groupe, voix sur un instrumental, mastering) et les vôtres. *L'utiliser pour chaque nouveau
  projet* fait du modèle choisi le départ de chaque nouveau projet, onglet et session ; choisissez
  *Projet vide* ou décochez la case pour revenir en arrière.
- Fichier › *Enregistrer comme modèle…* garde le projet ouvert sous un nom. Les enregistrements,
  le MIDI, l'automation, les repères et les instantanés de mixage n'en font pas partie.
  Enregistrer sous un nom existant remplace le modèle. Les fichiers des effets (captures d'amplis,
  réponses impulsionnelles) sont copiés avec lui.
- Sélectionnez des pistes, puis Piste › *Enregistrer les pistes sélectionnées comme modèle…* pour
  ne garder qu'elles : effets, envois, routage, entrées et couleurs. Un bus est enregistré avec
  les pistes qu'il contient.
- Piste › Ajouter › *Ajouter des pistes à partir d'un modèle…* les ajoute à n'importe quel projet,
  sous la piste sélectionnée. Les bus qu'elles utilisent sont ceux du projet qui portent les mêmes
  noms ; ceux qui manquent sont ajoutés, avec leurs effets.

## Annulation et versions

Tout s'annule ([[Ctrl+Z]]) et se rétablit ([[Ctrl+Shift+Z]] ou [[Ctrl+Y]]), autant d'étapes
que la session en contient.

Chaque enregistrement garde le fichier qu'il remplace dans le dossier `Versions` du projet (les
30 derniers). Fichier › *Versions du projet…* les liste, avec leur âge, leur nombre de pistes et
leur durée : cliquez sur l'une, puis *Restaurer* (ou double-cliquez dessus). Restaurer est une
seule étape, que [[Ctrl+Z]] annule.

## Importer de l'audio

Fichier › Importer de l'audio ([[Ctrl+I]]) ou déposez des fichiers sur la timeline. Chaque
fichier a sa piste, à son nom : le plus rapide pour amener une série de stems. Un fichier stéréo
donne une piste stéréo.

AudioStrada lit le WAV, l'AIFF, le CAF, le FLAC, l'ALAC, le MP3, le MP2, l'AAC (`.m4a`,
`.aac`), l'Ogg Vorbis, et l'audio des fichiers MP4, MOV, MKV et WebM.

Un fichier garde sa fréquence d'échantillonnage : si elle n'est pas celle de l'interface audio, il
est converti pendant la lecture et l'original est gardé ; changer plus tard la fréquence de
l'interface ne fait donc rien perdre. Un message le dit après l'import. Pour le premier audio d'un
projet, il propose de passer l'interface à la fréquence de la plus grande partie de cet audio, en
durée (à égalité avec celle de l'interface, elle ne change pas). Si l'interface refuse cette
fréquence, AudioStrada essaie sa moitié, puis revient à celle d'avant. La fréquence est la même
pour tous les projets. Avec JACK et WASAPI, elle se règle hors d'AudioStrada : rien n'est
proposé. L'Inspecteur montre la fréquence du fichier d'un clip.

Le **Navigateur** ([[Alt+3]]) liste les fichiers audio de vos dossiers, avec un filtre. Avec
*Lire à la sélection* coché, sélectionner un fichier le joue. Glissez un fichier sur la
timeline, ou double-cliquez dessus pour l'ajouter sur une nouvelle piste.

![Le Navigateur](img/browser.webp)

## Tout garder ensemble

- Fichier › *Rassembler les médias dans le dossier du projet* copie dans le projet les fichiers
  qu'il utilise ailleurs (audio, captures d'amplis, réponses impulsionnelles) : le dossier
  contient alors tout.
- Fichier › *Archiver le projet…* emballe le projet et tous ses fichiers dans un seul fichier
  `.tar.gz`, à envoyer ou garder, sans changer le projet.

## Projets d'autres logiciels

Fichier › Importer › *Ouvrir un projet d'un autre logiciel…* (ou *Ouvrir un projet*, en
choisissant le fichier) lit un DAWproject (`.dawproject`, écrit par Bitwig Studio, Studio One,
Cubase et d'autres) ou un projet Reaper (`.rpp`). AudioStrada en fait un projet à lui, dans un
nouveau dossier à côté du fichier, et l'ouvre : pistes et dossiers (en bus), clips audio et
MIDI, fondus, volume, panoramique, mute, solo, envois, automation du volume et du panoramique,
tempo, mesure et marqueurs.

- Les plugins reviennent s'ils sont installés ici. Leurs réglages les suivent depuis un
  DAWproject ; depuis Reaper, ils repartent de leurs valeurs par défaut.
- Les effets propres à l'autre logiciel (son égaliseur, sa réverbe…) sont laissés de côté, sauf
  l'égaliseur, le compresseur, le gate et le limiteur d'un DAWproject, qui deviennent
  Strada-EQ, Strada-Comp, Strada-Gate et Strada-Limit. Un message dit ce qui a été laissé.

Fichier › Exporter › *Exporter en DAWproject…* écrit le projet pour un autre logiciel, avec ses
fichiers audio et les réglages des plugins. Les effets d'AudioStrada restent dehors : aucun
autre logiciel ne les a.

## Fichiers MIDI

Fichier › *Importer un fichier MIDI* ([[Ctrl+Alt+I]]) place le fichier à la tête de lecture
sur la piste instrument sélectionnée, toutes ses parties dans un clip ; sans piste instrument
sélectionnée, il crée une piste par partie. Un fichier MIDI glissé sur la timeline arrive de
même, là où il est déposé. Fichier › *Exporter un fichier MIDI* écrit la piste sélectionnée, ou
toutes.
