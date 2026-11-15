#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Test fumée de bout en bout : Waystep imbriqué dans un Xvfb, rendu llvmpipe.
# Dépendances : Xvfb, xdotool, foot, xwd, ImageMagick (convert).
# Usage : scripts/smoke.sh [chemin/vers/waystep]   (captures dans $OUT, défaut ./smoke-out)
#
# Les coordonnées supposent la fenêtre hôte en (0,0), 1280×800, et la taille
# par défaut de foot (700×500 pt).
#
# Méthode : lib.sh démarre un serveur X virtuel et y lance Waystep comme une
# fenêtre ordinaire. xdotool joue les gestes de l'utilisateur (raccourcis,
# clics, glisser) ; après chaque geste, une capture d'écran est prise et on
# lit la couleur de quelques pixels choisis : couleur de fond = rien n'est
# affiché à cet endroit, autre couleur = quelque chose y est dessiné. Le
# terminal foot sert de vraie application ; on compte ses processus pour
# vérifier ouverture et fermeture.
set -u

. "$(dirname "$0")/lib.sh"

# Deux configurations : scale1.kdl (échelle 1) avec un lanceur foot et les
# dix dock-apps fournies, puis scale2.kdl, identique mais avec la sortie
# « winit » (la fenêtre hôte) à l'échelle 2, obtenue par sed.
cat > "$OUT/scale1.kdl" <<'EOF'
terminal "foot"
placement "cascade"
binds {
    "Ctrl+Alt+T" { terminal; }
    "Ctrl+Alt+W" { close; }
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "foot"
    dockapp "waystep-clock"
    dockapp "waystep-date"
    dockapp "waystep-cpu"
    dockapp "waystep-mem"
    dockapp "waystep-load"
    dockapp "waystep-disk" "/"
    dockapp "waystep-net"
    dockapp "waystep-battery"
    dockapp "waystep-temp"
    dockapp "waystep-binclock"
}
EOF
sed 's/^terminal "foot"$/terminal "foot"\noutput "winit" { scale 2.0; }/' "$OUT/scale1.kdl" > "$OUT/scale2.kdl"

# --- Échelle 1 ---------------------------------------------------------------
# Démarrage : un terminal est ouvert d'office (option `terminal`). La couleur
# de fond de référence ($BG) est relevée dans une zone vide, en bas à
# gauche du bureau. Le dock occupe la colonne x 1216–1280, en tuiles de
# 64 px : logo (y 0–64), Clip (64–128), lanceur foot (128–192), puis les
# dock-apps. Leur « écran » LCD sombre a la couleur srgb(24,28,34).
echo "== Scale 1"
start "$OUT/scale1.kdl"
check "terminal au démarrage" 1 "$(count_foot)"
shot 01-demarrage
BG=$(pixel 01-demarrage 1000 700)
expect_fg "dock : tuile d'en-tête" 01-demarrage 1248 32
expect_fg "dock : Clip sous l'en-tête" 01-demarrage 1248 96
expect_fg "dock : tuile du lanceur" 01-demarrage 1248 160
expect_fg "barre de titre décorée par Waystep" 01-demarrage 400 59
check "dock-app horloge : écran affiché dans la 4e tuile" "srgb(24,28,34)" "$(pixel 01-demarrage 1226 204)"
check "les 10 dock-apps sont connectées" 10 "$(grep -c 'dock-app connectée' "$OUT/waystep-scale1.log")"
# Tuiles 3 à 12 (après le logo, le Clip et le lanceur), dans l'ordre de la
# configuration quel que soit l'ordre de connexion : seule l'éphéméride (tuile 4)
# a un bandeau rouge. 12 tuiles par colonne : la 13e ouvre une colonne à gauche.
LCD="srgb(24,28,34)"
for i in 3 5 6 7 8 9 10 11; do
    check "dock-app en tuile $i : écran affiché" "$LCD" "$(pixel 01-demarrage 1224 $((64 * i + 8)))"
done
check "dock-app en tuile 12 : deuxième colonne" "$LCD" "$(pixel 01-demarrage 1160 8)"
check "ordre du dock : l'éphéméride est en tuile 4" "srgb(196,58,48)" "$(pixel 01-demarrage 1224 264)"
# Un clic sur l'éphéméride (dock-app « date ») lui est transmis : elle
# remplace son bandeau rouge par la grille du mois, d'où l'écran LCD au
# point qui était rouge.
click 1248 288
shot 01b-clic-dockapp
check "clic transmis à la dock-app (grille du mois)" "$LCD" "$(pixel 01b-clic-dockapp 1224 264)"

# Raccourcis : Ctrl+Alt+T ouvre un second terminal, Ctrl+Alt+W ferme la
# fenêtre focalisée. On vérifie aussi que le processus fermé a été récolté
# (pas de zombie) et que le focus revient à l'autre fenêtre : une barre de
# titre focalisée est noire.
xdotool key --clearmodifiers ctrl+alt+t; sleep 4
check "Ctrl+Alt+T ouvre un terminal" 2 "$(count_foot)"
shot 02-deux-terminaux
xdotool key --clearmodifiers ctrl+alt+w; sleep 2
check "Ctrl+Alt+W ferme la fenêtre focalisée" 1 "$(count_foot)"
check "aucun processus zombie" 0 "$(count_zombies)"
shot 02b-apres-fermeture
check "le focus passe à la fenêtre restante (titre noir)" "srgb(0,0,0)" "$(pixel 02b-apres-fermeture 150 59)"

# Déplacements : Alt+glisser n'importe où dans la fenêtre, puis glisser par
# la barre de titre. Chaque fois, l'ancienne position doit être redevenue du
# fond et la nouvelle être occupée.
# Fenêtre restante : contenu (48,70) 700×500, titre y 48–70.
xdotool keydown alt; drag 300 300 600 500; xdotool keyup alt
shot 03-alt-glisser
expect_bg "Alt+glisser : ancienne position libérée" 03-alt-glisser 60 60
expect_fg "Alt+glisser : nouvelle position" 03-alt-glisser 360 260

# Contenu (348,270). Glisser la barre de titre de −200,−100 → contenu (148,170).
drag 698 259 498 159
shot 04-glisser-titre
expect_fg "glisser la barre de titre : nouvelle position" 04-glisser-titre 160 159
expect_bg "glisser la barre de titre : ancienne position libérée" 04-glisser-titre 1000 259

# Enrouler (shade) : un double-clic sur le titre ne laisse que la barre de
# titre ; un second double-clic rend le contenu.
dclick 500 159
shot 05-shade
expect_bg "double-clic sur le titre : fenêtre enroulée" 05-shade 500 400
expect_fg "double-clic sur le titre : barre de titre conservée" 05-shade 500 159
dclick 500 159
shot 06-unshade
expect_fg "second double-clic : fenêtre déroulée" 06-unshade 500 400

# Miniaturiser : le bouton à gauche de la barre de titre masque la fenêtre
# et crée une appicon en bas à gauche de l'écran ; un double-clic sur
# l'appicon restaure la fenêtre et retire l'appicon.
click 159 159
shot 07-miniaturise
expect_bg "miniaturiser : fenêtre masquée" 07-miniaturise 500 400
expect_fg "miniaturiser : appicon en bas à gauche" 07-miniaturise 32 768
dclick 32 768
shot 08-restaure
expect_fg "double-clic sur l'appicon : fenêtre restaurée" 08-restaure 500 400
expect_bg "double-clic sur l'appicon : appicon retirée" 08-restaure 32 768

# Redimensionnement : on glisse la poignée d'angle de la barre du bas ; une
# zone vide avant le geste doit être couverte après.
# Poignée droite de la barre de redimensionnement (y 670–678, x 820–848) : +100,+100.
expect_bg "avant redimensionnement : zone libre" 08-restaure 900 720
drag 835 674 935 774
sleep 1
shot 09-redimensionne
expect_fg "redimensionner par la poignée d'angle" 09-redimensionne 900 720

# Lanceur du dock : le nombre de processus foot prouve qu'une instance est
# (ou n'est pas) lancée. Le menu de tuile s'ouvre au clic droit ; « Lancer »
# est sa première entrée.
# Double-clic sur le lanceur d'une application lancée : elle passe devant
# (comme dans Window Maker), pas de deuxième instance ; « Lancer » en ouvre une.
dclick 1248 160
sleep 2
check "double-clic sur un lanceur dont l'application tourne : pas de 2e instance" 1 "$(count_foot)"
xdotool mousemove 1248 160 click 3; sleep 1
click 1190 181
sleep 2
check "menu de tuile : Lancer ouvre une autre instance" 2 "$(count_foot)"
shot 10-lanceur
# Nouvelle fenêtre en cascade : titre (80,80)–(780,102), bouton fermer x 758–780.
click 769 91
sleep 1
check "bouton fermer de la barre de titre" 1 "$(count_foot)"
shot 11-fermer
stop

# --- Échelle 2 ---------------------------------------------------------------
# Même configuration, sortie à l'échelle 2 : les tailles logiques (pt)
# doublent en pixels. On vérifie que fenêtre, dock et dock-apps sont rendus
# à 2× et que le dock, moins haut en points, passe sur plusieurs colonnes.
echo "== Scale 2"
start "$OUT/scale2.kdl"
shot 20-scale2
# Zone utile 448×400 pt (trois colonnes de dock) : foot (700×500 pt) n'y tient
# pas et se cale dans le coin, contenu en (0,22) pt → (0,44) px ; titre y 0–44 px.
check "scale 2 : barre de titre focalisée (noire)" "srgb(0,0,0)" "$(pixel 20-scale2 400 22)"
expect_fg "scale 2 : contenu de la fenêtre à 2×" 20-scale2 600 600
expect_fg "scale 2 : tuile du dock à 128 px" 20-scale2 1180 60
check "scale 2 : horloge rendue à 2× (écran en 1172,408)" "srgb(24,28,34)" "$(pixel 20-scale2 1172 408)"
# 400 pt de haut = 6 tuiles par colonne : la 7e tuile ouvre une colonne à gauche.
check "scale 2 : le dock passe sur une deuxième colonne" "srgb(24,28,34)" "$(pixel 20-scale2 1044 20)"
stop

exit $fail
