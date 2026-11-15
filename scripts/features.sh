#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Tests de bout en bout des fonctions de gestion de fenêtres, pilotés par le
# client de test (waystep-testclient) qui journalise ce que le compositeur
# lui envoie. Mêmes dépendances que smoke.sh.
# Usage : scripts/features.sh [chemin/vers/waystep]   (journaux dans $OUT, défaut ./smoke-out)
#
# Repères (fenêtre hôte 1280×800 en 0,0, scale 1) : la première fenêtre
# s'ouvre en cascade avec son contenu en (48,70), la deuxième en (80,102).
#
# Méthode de test. Waystep est lancé en mode imbriqué : son backend winit
# l'ouvre comme une fenêtre de 1280×800 dans un serveur X virtuel (Xvfb),
# préparé par lib.sh. Il n'y a ni écran ni périphérique réel :
# - les gestes de l'utilisateur sont simulés par xdotool (touches, clics,
#   glisser), que le serveur X transmet à la fenêtre de Waystep ;
# - les applications sont des instances du client de test : chacune peint
#   sa surface d'une couleur unie (--color) et écrit dans
#   $OUT/client-NOM.log chaque événement Wayland reçu (configure avec la
#   taille et les états, focus clavier, touches, clics, menus).
#   `expect_line` attend une ligne, `expect_no_line` vérifie son absence ;
# - l'écran est vérifié par des captures (`shot`, image de tout l'écran X)
#   et la lecture de pixels précis (`pixel`, `check`, `expect_fg`,
#   `expect_bg`) : comme chaque client a sa couleur, la couleur d'un point
#   dit quelle fenêtre ou quel élément s'y trouve ;
# - quand une position dépend de la police ou de la mise en page (fenêtre
#   GTK des préférences, menu importé), les libellés sont repérés par OCR
#   (`find_word`, tesseract) et les boutons par leur couleur (ImageMagick) ;
# - certains effets internes se lisent dans le journal de Waystep
#   ($OUT/waystep-NOM.log, niveau debug) ou dans state.kdl.
# Les protocoles de l'écosystème sont testés avec leurs outils habituels
# quand ils sont installés (swayidle, grim, wlrctl, wlr-randr, Xwayland,
# xeyes) ; sinon la section affiche « skip » et est sautée.
#
# Chaque section démarre son propre Waystep (`start`) avec une configuration
# écrite à la volée, et l'arrête par Ctrl+Alt+Q (`stop`). L'option
# `-c true` remplace le terminal lancé au démarrage par la commande `true` :
# le bureau est vide au départ. Les échecs (FAIL) mettent `fail` à 1, qui
# devient le code de sortie du script.
set -u

. "$(dirname "$0")/lib.sh"

# Configuration minimale commune à plusieurs sections : placement en
# cascade, seul raccourci Ctrl+Alt+Q (utilisé par `stop`).
cat > "$OUT/features.kdl" <<'EOF'
terminal "foot"
placement "cascade"
binds {
    "Ctrl+Alt+Q" { quit; }
}
EOF

# Couleurs attendues dans les captures, au format de `pixel`. LCD_RED est le
# rouge 0xd04040 du client de test (menus, lanceur, verrouillage) ; GREEN et
# BLUE correspondent aux couleurs 3a7d44 et 3060c8 passées par --color.
LCD_RED="srgb(208,64,64)"
GREEN="srgb(58,125,68)"
BLUE="srgb(48,96,200)"

# --- Menus des clients (popups xdg avec grab) --------------------------------
# Avec --popup, le client de test ouvre sur clic gauche un menu de 120×80 au
# point cliqué. On vérifie le grab : clavier dirigé vers le menu, fermeture
# par un clic ailleurs (bureau, dock, autre fenêtre), clic dans le menu
# transmis sans le fermer. $BG est la couleur du fond uni par défaut.
echo "== Menus (popup grabs)"
start "$OUT/features.kdl" -c true
BG="srgb(84,89,110)"
client menu window --popup --color 3a7d44
expect_line "fenêtre de test configurée" menu "^configure "
sleep 1

# Ouverture : clic en (100,100), dans la fenêtre ; le menu s'étend vers le
# bas et la droite du clic, d'où le rouge en (150,150).
click 100 100
expect_line "un clic ouvre le menu" menu "^popup-configure"
shot 30-menu-ouvert
check "le menu est affiché au point cliqué" "$LCD_RED" "$(pixel 30-menu-ouvert 150 150)"
expect_line "le clavier passe au menu" menu "^keyboard-enter popup"
xdotool key --clearmodifiers x
expect_line "les touches vont au menu" menu "^key x"

# Clic sur le bureau : le menu se ferme et la fenêtre verte réapparaît.
click 900 600
expect_line "un clic sur le bureau ferme le menu" menu "^popup-done"
shot 31-menu-ferme
check "le menu a disparu" "$GREEN" "$(pixel 31-menu-ferme 150 150)"

# Journal vidé avant de rouvrir le menu, pour ne pas prendre les lignes du
# premier passage pour la réponse attendue (même usage plus bas).
: >"$OUT/client-menu.log"
click 100 100
expect_line "le menu se rouvre" menu "^popup-configure"
click 150 150
expect_line "un clic dans le menu lui parvient" menu "^popup-click"
expect_no_line "… sans le fermer" menu "^popup-done"

# Clic sur le dock (tuile du logo) : le menu se ferme aussi.
click 1248 32
expect_line "un clic sur le dock ferme le menu" menu "^popup-done"

# Deuxième fenêtre, écartée par Alt+glisser, puis menu de la première.
client other window --color 3060c8
expect_line "deuxième fenêtre configurée" other "^configure "
sleep 1
# B s'ouvre en cascade par-dessus A ; Alt+glisser la décale de +620,+300,
# si bien que (900,600) tombe sur B et (100,100) sur A.
xdotool keydown alt; drag 200 200 820 500; xdotool keyup alt
: >"$OUT/client-menu.log"
: >"$OUT/client-other.log"
click 100 100
expect_line "menu rouvert pour le test multi-fenêtres" menu "^popup-configure"
click 900 600
expect_line "un clic sur une autre fenêtre ferme le menu" menu "^popup-done"
expect_line "… et donne le focus à cette fenêtre" other "^keyboard-enter main"
stop

# --- Placement, maximisation, plein écran, ancrage aux bords -----------------
# layout.kdl n'a pas de `placement` : placement intelligent par défaut
# (première place libre). Chaque état est vérifié deux fois : par la ligne
# `configure L H maximized=… fullscreen=… tiled=…` que reçoit le client, et
# par les pixels de la capture (fenêtre bleue là où on l'attend, dock non
# recouvert).
echo "== Placement, maximisation, plein écran"
cat > "$OUT/layout.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+M" { maximize; }
    "Ctrl+Alt+F" { fullscreen; }
    "Ctrl+Alt+Right" { snap "right"; }
    "Ctrl+Alt+R" { restore; }
}
EOF
# Zone utile : 1280 − une colonne de dock (64) = 1216 × 800 ; titre 22, barre 8.
# not_blue : « bleu » si le pixel a la couleur de B, « autre » sinon ; sert
# à vérifier qu'un point n'est pas recouvert par B.
not_blue() { [ "$(pixel "$1" "$2" "$3")" = "$BLUE" ] && echo bleu || echo autre; }
start "$OUT/layout.kdl" -c true
client a window --color 3a7d44
expect_line "fenêtre A configurée" a "^configure "
sleep 1
client b window --color 3060c8
expect_line "fenêtre B configurée" b "^configure "
sleep 1
shot 40-placement
check "placement intelligent : A dans le coin de la zone utile" "$GREEN" "$(pixel 40-placement 10 40)"
check "placement intelligent : B à droite de A, sans chevauchement" "$BLUE" "$(pixel 40-placement 310 40)"

# Ctrl+Alt+M bascule la maximisation de la fenêtre focalisée (B, la
# dernière ouverte) : 1216×770, soit la zone utile moins la barre de titre
# (22) et la barre du bas (8).
xdotool key --clearmodifiers ctrl+alt+m
expect_line "maximiser : la zone utile moins le cadre" b "^configure 1216 770 maximized=true"
sleep 1
shot 41-maximise
check "maximiser : la fenêtre couvre la zone utile" "$BLUE" "$(pixel 41-maximise 5 30)"
check "maximiser : … jusqu'au bas de la zone" "$BLUE" "$(pixel 41-maximise 1210 790)"
check "maximiser : le dock n'est pas recouvert" autre "$(not_blue 41-maximise 1248 32)"

xdotool key --clearmodifiers ctrl+alt+m
expect_line "restaurer : taille d'origine" b "^configure 300 200 maximized=false"
sleep 1
shot 42-restaure
check "restaurer : A de nouveau visible" "$GREEN" "$(pixel 42-restaure 10 40)"
check "restaurer : B à sa place" "$BLUE" "$(pixel 42-restaure 310 40)"

# Plein écran : toute la sortie (1280×800), sans décoration et par-dessus
# le dock ; un clic à l'emplacement du dock va alors à la fenêtre.
xdotool key --clearmodifiers ctrl+alt+f
expect_line "plein écran : toute la sortie" b "^configure 1280 800 maximized=false fullscreen=true"
sleep 1
shot 43-plein-ecran
check "plein écran : pas de barre de titre" "$BLUE" "$(pixel 43-plein-ecran 5 5)"
check "plein écran : le dock est recouvert" "$BLUE" "$(pixel 43-plein-ecran 1248 32)"
: >"$OUT/client-b.log"
click 1248 32
expect_line "plein écran : un clic sur l'ancien dock va à la fenêtre" b "^click "

xdotool key --clearmodifiers ctrl+alt+f
expect_line "sortir du plein écran" b "^configure 300 200 maximized=false fullscreen=false"
sleep 1
shot 44-fenetre
check "le dock réapparaît au premier plan" autre "$(not_blue 44-fenetre 1248 32)"
check "B revient à sa place" "$BLUE" "$(pixel 44-fenetre 310 40)"

# Ancrage aux bords : B (titre en y 0–22, x 300–600) tirée contre le bord
# gauche occupe la moitié gauche de la zone utile (608 × 800, cadre compris).
: >"$OUT/client-b.log"
drag 450 11 0 400
expect_line "bord gauche : moitié gauche, bords tuilés" b "^configure 608 770 maximized=false .* tiled=L-TB"
sleep 1
shot 45-ancree-gauche
# (y 700 : le bas gauche est occupé par l'appicon de l'application.)
check "… la fenêtre couvre la moitié gauche" "$BLUE" "$(pixel 45-ancree-gauche 5 700)"
check "… et pas au-delà" autre "$(not_blue 45-ancree-gauche 700 400)"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+Right
expect_line "raccourci snap right : moitié droite" b "^configure 608 770 maximized=false .* tiled=-RTB"
sleep 1
shot 46-ancree-droite
check "… la fenêtre couvre la moitié droite" "$BLUE" "$(pixel 46-ancree-droite 1210 790)"
check "… le dock n'est pas recouvert" autre "$(not_blue 46-ancree-droite 1248 32)"
# Saisie à 48 % de la largeur : la fenêtre (300 px) reprend sa taille sous le
# pointeur, contenu en (556,311) après le déplacement.
: >"$OUT/client-b.log"
drag 900 11 700 300
expect_line "déplacer une fenêtre ancrée : taille libre rendue" b "^configure 300 200 maximized=false .* tiled=----"
sleep 1
shot 47-detachee
check "… sous le pointeur" "$BLUE" "$(pixel 47-detachee 700 400)"
: >"$OUT/client-b.log"
# Glisser au coin haut droit : quart de la zone utile (608×370, cadre
# déduit). Ctrl+Alt+R rend ensuite la taille libre et la place d'avant.
drag 700 300 1279 5
expect_line "coin haut droit : quart d'écran" b "^configure 608 370 maximized=false .* tiled=-RT-"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+r
expect_line "restore : taille libre" b "^configure 300 200 maximized=false .* tiled=----"
sleep 1
shot 48-restauree
check "… à sa place d'avant l'ancrage" "$BLUE" "$(pixel 48-restauree 700 400)"
: >"$OUT/client-b.log"
# Glisser contre le bord haut maximise la fenêtre ; Ctrl+Alt+M la restaure.
drag 700 300 600 0
expect_line "bord haut : maximisée" b "^configure 1216 770 maximized=true"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+m
expect_line "… et restaurée" b "^configure 300 200 maximized=false"
sleep 1

# États demandés par le client avant son premier affichage (--maximize,
# --fullscreen) : le premier configure doit déjà les appliquer.
client c window --maximize --color d04040
expect_line "maximisée dès l'ouverture" c "^configure 1216 770 maximized=true"
client d window --fullscreen --color d04040
expect_line "plein écran dès l'ouverture" d "^configure 1280 800 maximized=false fullscreen=true"
stop

# --- wlr-layer-shell ---------------------------------------------------------
# Surfaces de bureau fournies par des clients (barres, fonds d'écran,
# lanceurs), rangées par couche (background, bottom, puis les fenêtres,
# top, overlay) et ancrées aux bords. La zone exclusive d'une barre réduit
# la zone utile : le dock descend, les fenêtres se placent et se
# maximisent en dessous ; seul le plein écran la recouvre.
echo "== wlr-layer-shell"
# Barre top exclusive de 30 en haut, fond d'écran en background.
YELLOW="srgb(192,192,64)"
WALL="srgb(80,48,96)"
# neither : « autre » si le pixel n'a aucune des deux couleurs données,
# sinon la couleur trouvée (affichée dans le message d'échec).
neither() { local p; p=$(pixel "$1" "$2" "$3"); [ "$p" != "$4" ] && [ "$p" != "$5" ] && echo autre || echo "$p"; }
start "$OUT/layout.kdl" -c true
client wall layer --layer background --anchor top,bottom,left,right --color 503060
expect_line "fond d'écran : toute la sortie" wall "^layer-configure 1280 800"
client bar layer --layer top --anchor top,left,right --size 0x30 --exclusive 30 --color c0c040 --popup
expect_line "barre : toute la largeur" bar "^layer-configure 1280 30"
sleep 1
shot 50-layers
check "la barre est affichée en haut" "$YELLOW" "$(pixel 50-layers 600 10)"
check "le fond d'écran remplace le fond uni" "$WALL" "$(pixel 50-layers 900 600)"
check "la barre passe devant l'ancienne place du dock" "$YELLOW" "$(pixel 50-layers 1248 10)"
check "le dock descend sous la barre" autre "$(neither 50-layers 1248 62 "$YELLOW" "$WALL")"

# Fenêtre ordinaire avec la barre en place : placement, maximisation et
# plein écran tiennent compte de la zone exclusive.
client w window --color 3060c8
expect_line "fenêtre configurée" w "^configure "
sleep 1
shot 51-fenetre-sous-barre
check "placement sous la barre (contenu en y 52)" "$BLUE" "$(pixel 51-fenetre-sous-barre 10 60)"
check "… barre de titre en y 30–52" autre "$(neither 51-fenetre-sous-barre 10 40 "$BLUE" "$YELLOW")"
xdotool key --clearmodifiers ctrl+alt+m
expect_line "maximiser : zone utile moins la barre exclusive" w "^configure 1216 740 maximized=true"
xdotool key --clearmodifiers ctrl+alt+f
expect_line "plein écran malgré la barre" w "^configure 1280 800 maximized=false fullscreen=true"
sleep 1
shot 52-plein-ecran
check "le plein écran recouvre la barre top" "$BLUE" "$(pixel 52-plein-ecran 600 10)"
xdotool key --clearmodifiers ctrl+alt+f
expect_line "sortie du plein écran : de nouveau maximisée" w "^configure 1216 740 maximized=true fullscreen=false"
sleep 1
# La barre a été lancée avec --popup : ses menus se comportent comme ceux
# d'une fenêtre (popup rattachée à la surface layer-shell).
click 600 10
expect_line "un clic sur la barre lui parvient" bar "^click "
expect_line "… et y ouvre un menu" bar "^popup-configure"
sleep 1
shot 52b-menu-barre
check "le menu de la barre s'affiche sous le clic, par-dessus la fenêtre" "$LCD_RED" "$(pixel 52b-menu-barre 650 50)"
click 300 600
expect_line "un clic ailleurs ferme le menu de la barre" bar "^popup-done"

# Lanceur en overlay avec clavier exclusif : sans ancrage il est centré ; il
# garde le clavier même si l'on clique sur une fenêtre, jusqu'à sa
# disparition (processus tué).
: >"$OUT/client-w.log"
client launcher layer --layer overlay --size 400x200 --keyboard exclusive --color d04040
expect_line "lanceur configuré à sa taille" launcher "^layer-configure 400 200"
expect_line "le lanceur prend le clavier" launcher "^keyboard-enter main"
expect_line "… que la fenêtre perd" w "^keyboard-leave"
sleep 1
shot 53-lanceur
check "lanceur centré, au-dessus de tout" "$LCD_RED" "$(pixel 53-lanceur 640 400)"
xdotool key --clearmodifiers x
expect_line "les touches vont au lanceur" launcher "^key x"
click 100 600
expect_no_line "un clic sur la fenêtre ne lui rend pas le clavier" w "^keyboard-enter"
kill "$CLIENT_launcher"
expect_line "lanceur fermé : la fenêtre retrouve le clavier" w "^keyboard-enter main"
stop

# --- Menus de Waystep --------------------------------------------------------
# Les menus dessinés par Waystep lui-même : menu racine (clic droit sur le
# bureau), sous-menu Applications construit d'après les fichiers .desktop,
# menu de fenêtre (clic droit sur la barre de titre), liste des fenêtres
# (clic du milieu), navigation au clavier. XDG_DATA_HOME et XDG_DATA_DIRS
# pointent vers un dossier de test : le menu Applications ne contient
# qu'une entrée connue, qui lance le client de test.
echo "== Menus de Waystep"
# Applications : uniquement celles du dossier de test.
APPS="$OUT/apps"
mkdir -p "$APPS/applications"
TC=$(realpath "$TESTCLIENT")
cat > "$APPS/applications/waystep-test.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Appli de test
Exec=sh -c "exec $TC window --title \\\\"Appli de test\\\\" --color 3a7d44 >>$OUT/client-app.log 2>&1" %U
Categories=Utility;
EOF
: >"$OUT/client-app.log"
cat > "$OUT/menu.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
}
EOF
# Couleurs des menus : entrées grises, entrée en évidence blanche, titres
# noirs.
WIDGET="srgb(174,170,174)"
WHITE="srgb(255,255,255)"
XDG_DATA_HOME="$APPS" XDG_DATA_DIRS="$APPS" start "$OUT/menu.kdl" -c true

# Menu racine (largeur minimale 120) : titre centré sous le pointeur en
# (600,400) → x 540–660, titre y 389–411, entrées de 20 : Terminal (421),
# Applications (441), Fenêtres (461), Bureaux (481), Réglages (501), Session (521).
xdotool mousemove 600 400 click 3; sleep 1
shot 60-menu-racine
check "clic droit sur le bureau : menu racine (titre)" "srgb(0,0,0)" "$(pixel 60-menu-racine 600 395)"
check "… entrées grises" "$WIDGET" "$(pixel 60-menu-racine 630 421)"
xdotool mousemove 630 441; sleep 1
shot 61-sous-menu
check "survol : entrée en évidence" "$WHITE" "$(pixel 61-sous-menu 630 441)"
check "survol : sous-menu Applications ouvert à droite" "srgb(0,0,0)" "$(pixel 61-sous-menu 775 412)"
# Applications → Accessoires (catégorie Utility du .desktop) → « Appli de
# test » : le clic lance le client de test, qui écrit dans client-app.log.
xdotool mousemove 700 441; sleep 1
shot 62-categorie
check "catégorie Accessoires : ses applications" "srgb(0,0,0)" "$(pixel 62-categorie 895 412)"
xdotool mousemove 800 441; sleep 0.5
click 800 441
expect_line "clic sur une application : elle est lancée" app "^configure "
shot 63-menu-ferme
check "le menu se ferme" "$BG" "$(pixel 63-menu-ferme 600 395)"

# Menu de fenêtre : la fenêtre (300×200) est en (0,22), titre y 0–22 ; le
# menu, gardé dans l'écran, a son titre en y 0–22. Entrées : Maximiser (32), Plein écran (52), Miniaturiser (72), Enrouler (92),
# Déplacer vers (112), Ancrer (132), Options (152), Garder dans le dock (172),
# Fermer (192), Tuer l'application (212).
xdotool mousemove 150 11 click 3; sleep 1
click 150 32
expect_line "menu de fenêtre : Maximiser" app "^configure 1216 770 maximized=true"
xdotool mousemove 150 11 click 3; sleep 1
click 150 32
expect_line "menu de fenêtre : Restaurer" app "^configure 300 200 maximized=false"
sleep 1
xdotool mousemove 150 11 click 3; sleep 1
click 150 72
shot 64-miniaturisee
check "menu de fenêtre : Miniaturiser" "$BG" "$(pixel 64-miniaturisee 10 40)"

# Liste des fenêtres (clic du milieu) : une entrée, la fenêtre miniaturisée.
xdotool mousemove 600 400 click 2; sleep 1
shot 65-liste
check "clic du milieu : liste des fenêtres" "$WIDGET" "$(pixel 65-liste 690 421)"
click 600 421
shot 66-restauree
check "liste des fenêtres : la fenêtre est restaurée" "$GREEN" "$(pixel 66-restauree 10 40)"

# Un clic hors du menu le ferme sans atteindre la fenêtre.
: >"$OUT/client-app.log"
xdotool mousemove 600 400 click 3; sleep 1
click 100 100
expect_no_line "un clic hors du menu ne va pas à la fenêtre" app "^click "
shot 67-ferme-par-clic
check "… mais ferme le menu" "$BG" "$(pixel 67-ferme-par-clic 600 395)"

# Clavier : ↓ ↓ → ouvre Applications, Échap ferme tout.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 900 700; sleep 0.5
xdotool key Down Down Right; sleep 1
shot 68-clavier
check "clavier : ↓ ↓ → ouvre le sous-menu" "srgb(0,0,0)" "$(pixel 68-clavier 775 412)"
check "… sa première entrée en évidence" "$WHITE" "$(pixel 68-clavier 750 441)"
xdotool key Escape; sleep 1
shot 69-echap
check "Échap ferme les menus" "$BG" "$(pixel 69-echap 775 412)"
expect_no_line "les touches du menu ne vont pas à la fenêtre" app "^key "

# « Tuer l'application » (dernière entrée) coupe la connexion du client :
# celui-ci le constate par une erreur de protocole.
xdotool mousemove 150 11 click 3; sleep 1
click 150 212
expect_line "menu de fenêtre : Tuer l'application" app "^protocol-error"
sleep 1
shot 69b-tuee
check "… et sa fenêtre disparaît" "$BG" "$(pixel 69b-tuee 10 40)"

# Session → Quitter Waystep.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 630 521; sleep 1
click 700 521
sleep 2
if kill -0 "$WS" 2>/dev/null; then ko "Session → Quitter Waystep"; kill "$WS"; else ok "Session → Quitter Waystep"; fi
WS=""

# --- Bureaux virtuels et Clip ------------------------------------------------
# Trois bureaux nommés. On change de bureau par raccourci, par les flèches
# du Clip (tuile sous le logo du dock), par la liste des fenêtres et par le
# menu des bureaux ; les fenêtres d'un bureau caché sont masquées et
# désactivées. On envoie aussi une fenêtre sur un autre bureau, par
# raccourci et par le menu de fenêtre.
echo "== Bureaux virtuels et Clip"
cat > "$OUT/ws.kdl" <<'EOF'
terminal "foot"
workspaces "Un" "Deux" "Trois"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+1" { workspace 1; }
    "Ctrl+Alt+2" { workspace 2; }
    "Ctrl+Alt+Shift+3" { move-to-workspace 3; }
}
EOF
# Clip : tuile 1 du dock, (1216,64)–(1280,128) ; flèche « suivant » en haut à
# droite, « précédent » en bas à gauche. La couleur suit le thème (noir du
# thème NeXT par défaut).
ARROW="srgb(0,0,0)"
start "$OUT/ws.kdl" -c true
shot 70-clip
check "Clip : flèche vers le bureau suivant" "$ARROW" "$(pixel 70-clip 1274 68)"
check "Clip : flèche vers le bureau précédent" "$ARROW" "$(pixel 70-clip 1220 124)"
# A sur le bureau 1 ; au passage au bureau 2, A est masquée et désactivée,
# et B s'ouvre à la place libre (le même coin que A).
client a window --color 3a7d44
expect_line "fenêtre A sur le bureau 1" a "^configure "
sleep 1
: >"$OUT/client-a.log"
xdotool key --clearmodifiers ctrl+alt+2
expect_line "bureau 2 : A n'est plus active" a "activated=false"
shot 71-bureau2
check "bureau 2 : A n'est plus affichée" "$BG" "$(pixel 71-bureau2 10 40)"
client b window --color 3060c8
expect_line "fenêtre B sur le bureau 2" b "^configure "
sleep 1
shot 72-b
check "B prend la place libre du bureau 2" "$BLUE" "$(pixel 72-b 10 40)"
: >"$OUT/client-a.log"
xdotool key --clearmodifiers ctrl+alt+1
expect_line "retour au bureau 1 : A retrouve le clavier" a "^keyboard-enter main"
shot 73-bureau1
check "bureau 1 : A de nouveau affichée, B cachée" "$GREEN" "$(pixel 73-bureau1 10 40)"
# Flèches du Clip : suivant (bureau 2, B visible), puis précédent (bureau 1,
# A visible).
click 1274 68
shot 74-clip-suivant
check "flèche du Clip : bureau suivant" "$BLUE" "$(pixel 74-clip-suivant 10 40)"
click 1220 124
shot 75-clip-precedent
check "flèche du Clip : bureau précédent" "$GREEN" "$(pixel 75-clip-precedent 10 40)"

# Ctrl+Alt+Shift+3 envoie A (focalisée) sur le bureau 3 : elle disparaît du
# bureau 1.
xdotool key --clearmodifiers ctrl+alt+shift+3
sleep 1
shot 76-deplacee
check "envoyer A sur le bureau 3" "$BG" "$(pixel 76-deplacee 10 40)"
# Liste des fenêtres : B (Deux) en 421, A (Trois) en 441.
: >"$OUT/client-a.log"
xdotool mousemove 600 400 click 2; sleep 1
click 600 441
expect_line "liste des fenêtres : A, sur un autre bureau, reprend le clavier" a "^keyboard-enter main"
shot 77-liste
check "… on passe sur son bureau" "$GREEN" "$(pixel 77-liste 10 40)"

# Clic droit sur le Clip : menu des bureaux (gardé dans l'écran, x 1160–1280,
# titre y 85–107) : Un (117), Deux (137), • Trois (157).
xdotool mousemove 1248 96 click 3; sleep 1
click 1200 117
shot 78-menu-bureaux
check "menu des bureaux : bureau 1 (vide)" "$BG" "$(pixel 78-menu-bureaux 10 40)"

# Menu de fenêtre au clavier : ↓×5 = Déplacer vers, → puis Entrée = « Un ».
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
xdotool mousemove 150 11 click 3; sleep 1
xdotool mousemove 600 700; sleep 0.5
xdotool key Down Down Down Down Down Right Return; sleep 1
shot 79-deplacer-vers
check "menu de fenêtre → Déplacer vers → Un" "$BG" "$(pixel 79-deplacer-vers 10 40)"
xdotool key --clearmodifiers ctrl+alt+1; sleep 1
shot 79b-arrivee
check "… B est sur le bureau 1" "$BLUE" "$(pixel 79b-arrivee 10 40)"
stop

# --- Verrouillage (ext-session-lock) et inactivité (ext-idle-notify) ---------
# Le client de test en mode `lock` joue le rôle d'un écran de verrouillage
# (comme swaylock). Pendant le verrou, seule sa surface est affichée et
# elle reçoit toutes les entrées ; les raccourcis de Waystep sont inactifs.
echo "== Verrouillage et inactivité"
start "$OUT/features.kdl" -c true
client a window --color 3a7d44
expect_line "fenêtre de test configurée" a "^configure "
sleep 1
: >"$OUT/client-a.log"
client lk lock --color d04040
expect_line "verrouillage confirmé (locked)" lk "^locked"
expect_line "surface de verrouillage à la taille de l'écran" lk "^lock-configure 1280 800"
expect_line "… qui reçoit le clavier" lk "^keyboard-enter main"
sleep 1
shot 80-verrouille
check "seule la surface de verrouillage est affichée" "$LCD_RED" "$(pixel 80-verrouille 100 100)"
check "… dock compris" "$LCD_RED" "$(pixel 80-verrouille 1248 32)"
xdotool key --clearmodifiers x
expect_line "les touches vont au verrouillage" lk "^key x"
expect_no_line "… et pas à la fenêtre" a "^key "
click 10 40
expect_line "les clics aussi" lk "^click "
xdotool key --clearmodifiers ctrl+alt+q; sleep 2
check "les raccourcis sont inactifs (Ctrl+Alt+Q ne quitte pas)" vivant "$(kill -0 "$WS" 2>/dev/null && echo vivant || echo mort)"
xdotool key --clearmodifiers u
expect_line "déverrouillage" lk "^unlocked"
expect_line "la fenêtre retrouve le clavier" a "^keyboard-enter main"
sleep 1
shot 81-deverrouille
check "le bureau réapparaît" "$GREEN" "$(pixel 81-deverrouille 100 100)"

# Client de verrouillage tué sans déverrouiller : la session reste
# verrouillée, écran masqué (fond uni, sans les fenêtres), et un nouveau
# client peut reprendre le verrou puis déverrouiller.
client lk2 lock --color d04040
expect_line "second verrouillage" lk2 "^lock-configure"
sleep 1
kill -9 "$CLIENT_lk2"; sleep 1
shot 82-client-mort
check "client de verrouillage tué : l'écran reste masqué" "$BG" "$(pixel 82-client-mort 100 100)"
client lk3 lock --color d04040
expect_line "un nouveau client peut reprendre le verrouillage" lk3 "^locked"
expect_line "… et recevoir le clavier" lk3 "^keyboard-enter main"
xdotool key --clearmodifiers u
expect_line "… puis déverrouiller" lk3 "^unlocked"
sleep 1
shot 83-repris
check "le bureau réapparaît après reprise" "$GREEN" "$(pixel 83-repris 100 100)"

# swayidle (s'il est installé) s'abonne aux notifications d'inactivité :
# « idle » après 2 s sans entrée, « resume » au premier mouvement de souris.
if command -v swayidle >/dev/null; then
    : >"$OUT/swayidle.log"
    WAYLAND_DISPLAY=$(socket) swayidle -w timeout 2 "echo idle >>$OUT/swayidle.log" \
        resume "echo resume >>$OUT/swayidle.log" >/dev/null 2>&1 &
    SWAYIDLE=$!
    sleep 4
    check "swayidle : inactivité signalée" idle "$(head -1 "$OUT/swayidle.log")"
    xdotool mousemove 300 300 mousemove 310 310; sleep 1
    check "swayidle : reprise à la première entrée" resume "$(sed -n 2p "$OUT/swayidle.log")"
    kill "$SWAYIDLE" 2>/dev/null
else
    echo "skip swayidle absent"
fi
stop

# --- Captures d'écran (wlr-screencopy) avec grim ----------------------------
# La capture de grim est comparée à celle du serveur X rognée à la fenêtre
# de Waystep : aucun pixel ne doit différer de plus de 2 %. Puis capture
# d'une zone (-g) et refus de toute capture pendant le verrouillage, pour
# qu'un écran verrouillé ne puisse pas être lu.
echo "== Captures d'écran (wlr-screencopy)"
if command -v grim >/dev/null; then
    start "$OUT/features.kdl" -c true
    client a window --color 3a7d44
    expect_line "fenêtre de test configurée" a "^configure "
    sleep 1
    shot 90-ecran
    convert "$OUT/90-ecran.png" -crop 1280x800+0+0 +repage "$OUT/90-ecran-sortie.png"
    if WAYLAND_DISPLAY=$(socket) grim "$OUT/90-grim.png" 2>"$OUT/grim.log"; then
        ok "grim : capture de la sortie"
        diff=$(compare -metric AE -fuzz 2% "$OUT/90-ecran-sortie.png" "$OUT/90-grim.png" null: 2>&1)
        check "grim : identique à l'écran" 0 "${diff%% *}"
    else
        ko "grim : capture de la sortie ($(cat "$OUT/grim.log"))"
    fi
    if WAYLAND_DISPLAY=$(socket) grim -g "60,80 100x50" "$OUT/91-grim-zone.png" 2>>"$OUT/grim.log"; then
        check "grim -g : taille de la zone" "100x50" "$(identify -format %wx%h "$OUT/91-grim-zone.png")"
        check "grim -g : contenu de la zone" "$GREEN" "$(convert "$OUT/91-grim-zone.png" -format "%[pixel:p{10,10}]" info:)"
    else
        ko "grim -g : capture d'une zone ($(cat "$OUT/grim.log"))"
    fi
    client lk lock --color d04040
    expect_line "session verrouillée" lk "^locked"
    if WAYLAND_DISPLAY=$(socket) grim "$OUT/92-grim-verrou.png" 2>/dev/null; then
        ko "aucune capture pendant le verrouillage"
    else
        ok "aucune capture pendant le verrouillage"
    fi
    xdotool key --clearmodifiers u
    expect_line "déverrouillage" lk "^unlocked"
    stop
else
    echo "skip grim absent"
fi

# --- Barres des tâches (wlr-foreign-toplevel-management) avec wlrctl --------
# Un client externe liste les fenêtres et agit dessus : activer,
# miniaturiser, maximiser, fermer (y compris une fenêtre miniaturisée).
# Chaque action est vérifiée par le journal du client visé ou à l'écran.
echo "== Barres des tâches (wlr-foreign-toplevel-management)"
if command -v wlrctl >/dev/null; then
    start "$OUT/features.kdl" -c true
    client a window --title alpha --color 3a7d44
    expect_line "fenêtre alpha" a "^configure "
    sleep 1
    client b window --title beta --color 3060c8
    expect_line "fenêtre beta" b "^configure "
    sleep 1
    W="env WAYLAND_DISPLAY=$(socket) wlrctl toplevel"
    check "liste des fenêtres" 2 "$($W list 2>/dev/null | grep -cE ': (alpha|beta)$')"
    : >"$OUT/client-a.log"
    $W focus title:alpha
    expect_line "activer : alpha reçoit le clavier" a "^keyboard-enter main"
    # beta seule en (370,290) : alpha (48,70)–(348,270), beta (80,102)–(380,302).
    $W minimize title:beta; sleep 1
    shot 95-minimise
    check "miniaturiser : beta disparaît" "$BG" "$(pixel 95-minimise 370 290)"
    expect_fg "… et devient une appicon" 95-minimise 32 768
    $W maximize title:alpha
    expect_line "maximiser alpha" a "^configure 1216 770 maximized=true"
    $W close title:beta
    expect_line "fermer beta (miniaturisée)" b "^close"
    stop
else
    echo "skip wlrctl absent"
fi

# --- Réglage des écrans (wlr-output-management) avec wlr-randr --------------
# La sortie imbriquée s'appelle « winit ». On change l'échelle (vérifiée par
# ce qu'annonce wlr-randr et à l'écran : tuile du dock à 128 px), on
# vérifie qu'un mode non proposé est refusé, puis on revient à l'échelle 1.
echo "== Réglage des écrans (wlr-output-management)"
if command -v wlr-randr >/dev/null; then
    start "$OUT/features.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    check "wlr-randr : la sortie est listée" 1 "$($R 2>/dev/null | grep -c '^winit')"
    if $R --output winit --scale 2 2>/dev/null; then ok "wlr-randr --scale 2 accepté"; else ko "wlr-randr --scale 2 accepté"; fi
    sleep 2
    check "… l'échelle est annoncée" "Scale: 2.000000" "$($R | grep -o 'Scale: [0-9.]*')"
    shot 96-scale2
    expect_fg "… et appliquée (tuile du dock à 128 px)" 96-scale2 1180 60
    if $R --output winit --mode 800x600 2>/dev/null; then ko "mode que l'écran ne propose pas : refusé"; else ok "mode que l'écran ne propose pas : refusé"; fi
    $R --output winit --scale 1 2>/dev/null
    sleep 1
    check "retour à l'échelle 1" "Scale: 1.000000" "$($R | grep -o 'Scale: [0-9.]*')"
    stop
else
    echo "skip wlr-randr absent"
fi

# --- XWayland et dock-apps Window Maker --------------------------------------
# Waystep lance XWayland pour les applications X11 ; le numéro d'affichage X
# est lu dans son journal, après retrait des codes de couleur ANSI. On
# vérifie : une dock-app X11 (wmclock) rangée dans sa tuile, une fenêtre X11
# (xeyes) décorée par Waystep et fermée par son bouton, et la saisie clavier
# transmise à l'application X11 focalisée (xev). `terminal "true"` : aucun
# terminal au démarrage.
echo "== XWayland et dock-apps Window Maker"
if command -v Xwayland >/dev/null && command -v xeyes >/dev/null; then
    cat > "$OUT/x11.kdl" <<'K'
terminal "true"
placement "cascade"
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    dockapp "wmclock"
}
K
    start "$OUT/x11.kdl"
    XLOG="$OUT/waystep-x11.log"
    XDISP=$(sed 's/\x1b\[[0-9;]*m//g' "$XLOG" | grep -o "XWayland prêt display_number=[0-9]*" | grep -o "[0-9]*$")
    check "XWayland démarré" 1 "$([ -n "$XDISP" ] && echo 1 || echo 0)"
    if command -v wmclock >/dev/null; then
        check "dock-app X11 (wmclock) rangée selon la configuration" 1 \
            "$(sed 's/\x1b\[[0-9;]*m//g' "$XLOG" | grep -c 'dock-app X11 connectée app_id=WMClock slot=0')"
        shot 97-wmclock
        check "… affichée dans sa tuile (sous le Clip)" "srgb(0,0,0)" "$(pixel 97-wmclock 1218 188)"
    else
        echo "skip wmclock absent"
    fi
    # xeyes s'ouvre en cascade (contenu en 48,70) ; sa largeur W, lue par
    # xwininfo, situe la barre de titre et ses boutons.
    DISPLAY=":$XDISP" xeyes >/dev/null 2>&1 &
    XEYES=$!
    sleep 3
    W=$(DISPLAY=":$XDISP" xwininfo -name xeyes 2>/dev/null | awk '/Width:/ {print $2}')
    shot 98-xeyes
    # Titre focalisé noir ; on vise le bord droit du texte, entre titre et boutons.
    check "fenêtre X11 décorée par Waystep (titre focalisé noir)" "srgb(0,0,0)" "$(pixel 98-xeyes $((48 + W - 30)) 52)"
    expect_fg "… avec son contenu" 98-xeyes 90 100
    if command -v wlrctl >/dev/null; then
        check "… et listée pour les barres des tâches" 1 \
            "$(env WAYLAND_DISPLAY=$(socket) wlrctl toplevel list 2>/dev/null | grep -c 'XEyes')"
    fi
    # Bouton fermer : bord droit de la barre de titre.
    click $((48 + W - 11)) 59
    sleep 1
    check "bouton fermer : xeyes se termine" mort "$(kill -0 $XEYES 2>/dev/null && echo vivant || echo mort)"
    # xev affiche les événements clavier reçus : a puis b doivent y figurer
    # (uniq fusionne les lignes d'appui et de relâchement d'une même touche).
    if command -v xev >/dev/null; then
        DISPLAY=":$XDISP" xev -event keyboard >"$OUT/xev.log" 2>&1 &
        XEV=$!
        sleep 3
        xdotool key --clearmodifiers a b; sleep 1
        check "le clavier atteint l'application X11 qui a le focus" "a b" \
            "$(grep -o 'keysym 0x6[12], [ab]' "$OUT/xev.log" | awk '{print $3}' | uniq | xargs)"
        kill $XEV 2>/dev/null
    fi
    stop
else
    echo "skip Xwayland ou xeyes absent"
fi

# --- Menus plus hauts que l'écran (défilement) -------------------------------
# Un menu de 60 entrées, écrit par une boucle dans long.kdl, ne tient pas
# dans 800 px : il est tronqué avec des flèches de défilement. Chaque entrée
# écrit son numéro dans menu-choix.log, ce qui prouve quelle entrée a
# réellement été activée après défilement (survol de la flèche, molette).
echo "== Menus plus hauts que l'écran (défilement)"
{
    echo 'terminal "foot"'
    echo 'binds { "Ctrl+Alt+Q" { quit; }; }'
    echo 'menu "Long" {'
    for i in $(seq 0 59); do
        echo "    item \"Entrée $i\" { spawn \"sh\" \"-c\" \"echo $i >>$OUT/menu-choix.log\"; }"
    done
    echo '}'
} > "$OUT/long.kdl"
: >"$OUT/menu-choix.log"
start "$OUT/long.kdl" -c true
# 60 entrées, écran de 800 : 38 rangées (titre 22 + 38 × 20 = 782) ; le menu,
# remonté pour tenir dans l'écran, a son titre en y 18–40 : rangée r centrée
# en y = 50 + 20 r, flèche du bas en rangée 37 (y 790).
xdotool mousemove 600 400 click 3; sleep 1
shot 99-menu-long
check "menu tronqué à l'écran : flèche du bas" "srgb(0,0,0)" "$(pixel 99-menu-long 600 790)"
check "… pas de flèche du haut au départ" "$WIDGET" "$(pixel 99-menu-long 600 50)"
xdotool mousemove 600 790; sleep 3
xdotool mousemove 600 400; sleep 0.5
shot 99b-menu-bas
check "survol de la flèche : défilement jusqu'en bas (flèche du haut)" "srgb(0,0,0)" "$(pixel 99b-menu-bas 600 50)"
check "… plus de flèche du bas" "$WIDGET" "$(pixel 99b-menu-bas 650 790)"
# Après défilement complet, la rangée 1 (y 70), sous la flèche du haut,
# montre l'entrée 23 : les entrées 23 à 59 occupent les rangées 1 à 37.
click 600 70
sleep 1
check "l'entrée cliquée est celle affichée (23)" 23 "$(tail -1 "$OUT/menu-choix.log")"
xdotool mousemove 600 400 click 3; sleep 1
# (Sous Xvfb, winit reçoit parfois deux événements par cran : on vérifie
# l'aller-retour plutôt qu'un nombre exact d'entrées.)
for i in $(seq 1 5); do xdotool click 5; done; sleep 0.5
shot 99c-molette
check "molette vers le bas : le menu défile (flèche du haut)" "srgb(0,0,0)" "$(pixel 99c-molette 600 50)"
# 12 crans vers le haut, plus que les 5 descendus : retour au début, la
# rangée 0 (y 50) montre de nouveau l'entrée 0.
for i in $(seq 1 12); do xdotool click 4; done; sleep 0.5
click 600 50
sleep 1
check "molette vers le haut : retour à la première entrée" 0 "$(tail -1 "$OUT/menu-choix.log")"
stop

# --- Écrans : rotation (portrait) et résolution ------------------------------
# Rotation de la sortie par wlr-randr, puis par la configuration
# (output { transform }). Tournée de 90°, la sortie a un espace logique de
# 800×1280 ; on le vérifie par la position du dock, par l'entrée souris (le
# menu doit s'ouvrir sous le pointeur) et par la taille d'une capture grim.
# Puis changement de résolution (mode personnalisé 1024×768) : à droite de
# la sortie, la fenêtre hôte reste noire.
echo "== Écrans : rotation (portrait) et résolution"
if command -v wlr-randr >/dev/null; then
    start "$OUT/features.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    if $R --output winit --transform 90 2>/dev/null; then ok "rotation de 90° acceptée"; else ko "rotation de 90° acceptée"; fi
    sleep 2
    check "… annoncée" "Transform: 90" "$($R | grep -o 'Transform: [0-9a-z-]*')"
    shot 100-portrait
    # Espace logique 800×1280 affiché tourné : le haut logique est à droite de
    # la fenêtre, le logo du dock (coin haut droit logique) en bas à droite.
    expect_fg "portrait : logo du dock en bas à droite de la fenêtre" 100-portrait 1248 768
    expect_bg "portrait : plus de dock en haut à droite" 100-portrait 1248 32
    xdotool mousemove 300 300 click 3; sleep 1
    shot 101-portrait-menu
    check "portrait : le menu s'ouvre sous le pointeur (entrée souris tournée)" "srgb(0,0,0)" "$(pixel 101-portrait-menu 300 345)"
    xdotool key Escape; sleep 0.5
    if command -v grim >/dev/null; then
        WAYLAND_DISPLAY=$(socket) grim "$OUT/102-grim-portrait.png" 2>/dev/null
        check "grim : capture en portrait" "800x1280" "$(identify -format %wx%h "$OUT/102-grim-portrait.png" 2>/dev/null)"
    fi
    if $R --output winit --custom-mode 1024x768 2>/dev/null; then ok "résolution 1024×768 acceptée"; else ko "résolution 1024×768 acceptée"; fi
    sleep 2
    check "… appliquée" 1 "$($R | grep -c '1024x768 px.*current')"
    shot 103-1024
    check "… la sortie fait 1024 de large" "srgb(0,0,0)" "$(pixel 103-1024 1100 400)"
    $R --output winit --transform normal --custom-mode 1280x800 2>/dev/null
    sleep 2
    shot 104-retour
    expect_fg "retour en paysage : dock en haut à droite" 104-retour 1248 32
    stop

    # Rotation de 270° écrite dans la configuration, ajoutée par sed après la
    # ligne `placement`.
    sed 's/^placement "cascade"$/placement "cascade"\noutput "winit" { transform "270"; }/' "$OUT/features.kdl" > "$OUT/portrait.kdl"
    start "$OUT/portrait.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    check "rotation dans la configuration (output { transform })" "Transform: 270" "$($R | grep -o 'Transform: [0-9a-z-]*')"
    shot 105-portrait-270
    # 270° : le haut logique est à gauche, le logo du dock en haut à gauche.
    expect_fg "270° : logo du dock en haut à gauche de la fenêtre" 105-portrait-270 32 32
    stop
else
    echo "skip wlr-randr absent"
fi

# --- Préférences (waystep-prefs) ---------------------------------------------
# waystep-prefs a deux faces : une ligne de commande (`set`, `list`) et une
# interface GTK4. Elles parlent à Waystep par son canal de commande (socket
# Unix waystep-wayland-N.sock dans XDG_RUNTIME_DIR) et écrivent dans le
# fichier de configuration.
echo "== Préférences (waystep-prefs)"
PREFS="$(dirname "$BIN")/waystep-prefs"
if [ -x "$PREFS" ]; then
    cp "$OUT/features.kdl" "$OUT/prefs.kdl"
    start "$OUT/prefs.kdl" -c true
    P="env WAYLAND_DISPLAY=$(socket) $PREFS"
    client a window --color 3a7d44
    expect_line "fenêtre de test" a "^configure "
    sleep 1

    # Ligne de commande : enregistre dans le fichier et applique aussitôt.
    # Canal de commande : des pairs muets ou lents ne figent pas Waystep.
    SOCK="$XDG_RUNTIME_DIR/waystep-$(socket).sock"
    # Six pairs se connectent, envoient un message incomplet (sans fin de
    # ligne) et se taisent 4 s ; `waystep msg version` doit répondre quand
    # même, en moins de 0,5 s.
    MUTES=""
    for _ in 1 2 3 4 5 6; do
        python3 -c 'import socket,sys,time; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.send(b"rel"); time.sleep(4)' "$SOCK" &
        MUTES="$MUTES $!"
    done
    sleep 0.5
    T0=$(date +%s%N)
    VERSION=$(WAYLAND_DISPLAY=$(socket) "$BIN" msg version 2>&1)
    T1=$(date +%s%N)
    check "canal de commande : réponse malgré six pairs muets" ok "$(echo "$VERSION" | grep -q . && echo ok || echo "$VERSION")"
    check "… sans attente (moins de 0,5 s)" ok "$([ $(( (T1 - T0) / 1000000 )) -lt 500 ] && echo ok || echo "$(( (T1 - T0) / 1000000 )) ms")"
    kill $MUTES 2>/dev/null
    # `set` : chaque réglage est écrit dans prefs.kdl puis appliqué sans
    # redémarrer ; une valeur invalide est refusée (code de retour non nul).
    $P set keyboard.layout fr >/dev/null
    check "set keyboard.layout : écrit dans la configuration" 1 "$(grep -c 'layout fr' "$OUT/prefs.kdl")"
    : >"$OUT/client-a.log"
    xdotool key --clearmodifiers q
    expect_line "… et appliqué à chaud (q en AZERTY donne a)" a "^key a"
    $P set keyboard.layout us >/dev/null
    $P set workspaces Alpha Beta >/dev/null
    check "set workspaces" 1 "$(grep -c 'workspaces Alpha Beta' "$OUT/prefs.kdl")"
    $P set output.winit.transform 270 >/dev/null
    check "set output.<nom>.transform : rotation appliquée" "rotation 270" "$($P list outputs | head -1 | cut -f4)"
    $P set output.winit.transform normal >/dev/null
    check "les commentaires du fichier sont gardés" 1 "$(grep -c '^binds' "$OUT/prefs.kdl")"
    if $P set placement partout 2>/dev/null; then ko "valeur invalide refusée"; else ok "valeur invalide refusée"; fi

    # Interface : seule fenêtre ouverte, placée comme la première de la cascade.
    kill "$CLIENT_a" 2>/dev/null; sleep 1
    WAYLAND_DISPLAY=$(socket) GSK_RENDERER=cairo \
        "$PREFS" >"$OUT/prefs-gui.log" 2>&1 &
    PREFS_PID=$!
    sleep 8
    shot 110-prefs
    check "la fenêtre des préférences s'ouvre" vivant "$(kill -0 $PREFS_PID 2>/dev/null && echo vivant || echo mort)"
    # Écrans : la mise en page varie (police, décorations) ; on repère les
    # libellés par OCR et le bouton « Appliquer » par sa couleur d'accent.
    ACCENT="srgb(53,132,228)"
    BTN=$(convert "$OUT/110-prefs.png" -fill black +opaque "$ACCENT" -fill white -opaque "$ACCENT" \
        -trim -format "%w %h %X %Y" info: 2>/dev/null | tr -d '+')
    read -r BW BH BX BY <<<"$BTN"
    read -r OX OY <<<"$(find_word "$OUT/110-prefs.png" Orientation)"
    echo "     (Appliquer ${BW}x${BH} en ${BX},${BY} ; Orientation en ${OX:-?},${OY:-?})"
    # rotate_portrait : ouvre la liste Orientation, choisit Portrait (tous deux
    # repérés par OCR), éloigne le pointeur, puis clique au centre du bouton
    # Appliquer.
    rotate_portrait() {
        click "${OX:-0}" "${OY:-0}"; sleep 1
        shot 111-prefs-orientation
        read -r PX PY <<<"$(find_word "$OUT/111-prefs-orientation.png" Portrait)"
        click "${PX:-0}" "${PY:-0}"; sleep 1
        xdotool mousemove 700 600; sleep 0.3
        click $((BX + BW / 2)) $((BY + BH / 2)); sleep 2
    }
    # Sans réponse à la demande de confirmation, la rotation est annulée au
    # bout de 15 s (attente de 16 s) ; Tab puis Entrée choisit « Garder », et la
    # rotation est alors conservée et enregistrée.
    rotate_portrait
    check "écrans : orientation appliquée tout de suite" "rotation 90" "$($P list outputs | head -1 | cut -f4)"
    sleep 16
    check "… et rétablie faute de confirmation" "rotation normal" "$($P list outputs | head -1 | cut -f4)"
    rotate_portrait
    xdotool key Tab Return; sleep 2
    check "« Garder » : orientation conservée" "rotation 90" "$($P list outputs | head -1 | cut -f4)"
    check "… et enregistrée" 1 "$(grep -c 'transform "90"' "$OUT/prefs.kdl")"
    check "l'application n'a pas planté" vivant "$(kill -0 $PREFS_PID 2>/dev/null && echo vivant || echo mort)"
    kill $PREFS_PID 2>/dev/null
    stop
else
    echo "skip waystep-prefs absent"
fi

# --- Dock interactif et state.kdl --------------------------------------------
# Modifications du dock à la souris (ancrer une appicon, réordonner,
# retirer une tuile) et leur persistance : Waystep les écrit dans state.kdl,
# à côté de la configuration, qui prime au redémarrage sur le bloc dock de
# dock.kdl (KEEP_STATE=1 empêche `start` de l'effacer).
echo "== Dock interactif et state.kdl"
cat >"$OUT/dock.kdl" <<'EOF'
terminal "foot"
workspaces "Un" "Deux"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+N" { miniaturize; }
    "Ctrl+Alt+2" { workspace 2; }
}
dock {
    launcher "foot"
}
EOF
STATE="$OUT/state.kdl"
# Programmes des lanceurs de state.kdl, dans l'ordre, sans chemin.
launchers() {
    grep '^ *launcher ' "$STATE" 2>/dev/null | awk '{print $2}' | tr -d '"' | sed 's#.*/##' | tr '\n' ' ' | sed 's/ $//'
}
start "$OUT/dock.kdl" -c true
# Tuiles du dock (x 1216–1280) : logo 0–64, Clip 64–128, foot 128–192.
client a window --color 3060c8
wait_line a "^configure" 5 >/dev/null; sleep 1
# Ctrl+Alt+N miniaturise la fenêtre : son appicon apparaît en bas à gauche,
# puis on la glisse sur le dock.
xdotool key --clearmodifiers ctrl+alt+n; sleep 1.5
shot 120-appicon
expect_fg "dock : appicon de la fenêtre miniaturisée" 120-appicon 32 768
# Appicon lâchée sous foot (moitié basse de la tuile foot) : ancrée en 3e.
drag 32 768 1248 180
check "appicon glissée sur le dock : ancrée dans state.kdl" 1 "$(grep -c 'launcher .*waystep-testclient.*app-id=.\?waystep-testclient' "$STATE" 2>/dev/null)"
check "… après foot" "foot waystep-testclient" "$(launchers)"
sleep 1
shot 121-ancree
expect_fg "… une tuile de plus dans le dock" 121-ancree 1248 224
check "… avec le témoin « lancée »" "srgb(20,20,20)" "$(pixel 121-ancree 1222 250)"
check "foot n'a pas de témoin (pas lancé)" autre "$( [ "$(pixel 121-ancree 1222 186)" = "srgb(20,20,20)" ] && echo témoin || echo autre)"
# Réordonner : foot lâché sous la tuile du client de test.
drag 1248 160 1248 245
check "glisser une tuile : ordre changé" "waystep-testclient foot" "$(launchers)"
# Bureau courant retenu.
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
check "bureau courant retenu" 1 "$(grep -c '^workspace 1' "$STATE")"
stop
# Redémarrage : le dock et le bureau de state.kdl priment sur waystep.kdl.
KEEP_STATE=1 start "$OUT/dock.kdl" -c true
shot 122-redemarre
expect_fg "redémarrage : deux lanceurs, d'après state.kdl" 122-redemarre 1248 224
check "redémarrage : bureau « Deux » rétabli" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-dock.log" | grep -c 'bureau index=1 name=Deux')"
# Tuile lâchée hors du dock : retirée.
drag 1248 160 600 400
check "tuile lâchée hors du dock : retirée" "foot" "$(launchers)"
# Clic droit → « Retirer du dock » (3e entrée, après Lancer et Nouveau tiroir).
xdotool mousemove 1248 160 click 3; sleep 1
shot 124-menu-tuile
click 1190 221
check "menu de tuile : Retirer du dock" "" "$(launchers)"
# Fenêtre : « Garder dans le dock » depuis le menu de fenêtre.
client b window --color 3060c8
wait_line b "^configure" 5 >/dev/null; sleep 1
shot 125-fenetre
# Position de B : dans la capture (dock exclu), on isole le bleu de B ;
# -trim en donne le coin haut gauche du contenu, la barre de titre est donc
# 11 px au-dessus.
read -r WX WY <<<"$(convert "$OUT/125-fenetre.png" -crop 1216x800+0+0 -fill black +opaque "$BLUE" -fill white -opaque "$BLUE" -trim -format "%X %Y" info: | tr -d '+')"
xdotool mousemove $((WX + 60)) $((WY - 11)) click 3; sleep 1
shot 126-menu-fenetre
# « Garder dans le dock » : 8e entrée (20 px chacune sous le titre).
click $((WX + 60)) $((WY - 11 + 161))
check "menu de fenêtre : Garder dans le dock" 1 "$(grep -c 'waystep-testclient' "$STATE")"
stop

# --- Thèmes ------------------------------------------------------------------
# Chacun des 8 thèmes intégrés est choisi dans le menu racine, au clavier.
# On vérifie qu'il est écrit dans la configuration et, pour trois d'entre
# eux, la couleur de la barre de titre active. `balloons #false` coupe les
# bulles d'aide, qui pourraient recouvrir les points mesurés.
echo "== Thèmes : choix dans le menu, appliqué aussitôt"
cat >"$OUT/themes.kdl" <<'KDL'
terminal "foot"
placement "cascade"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "foot"
}
KDL
start "$OUT/themes.kdl" -c true
client th window --color 3a7d44
wait_line th "^keyboard-enter" 5 >/dev/null; sleep 1
# Menu racine au clavier : Réglages (5e) → Thèmes (1re) → n-ième thème.
pick_theme() {
    xdotool mousemove 900 400 click 3; sleep 0.8
    xdotool key Down Down Down Down Down Right; sleep 0.4
    xdotool key Right; sleep 0.4
    for _ in $(seq 2 "$1"); do xdotool key Down; done
    sleep 0.3
    xdotool key Return; sleep 1
}
# n : rang du thème dans le sous-menu Thèmes, dans l'ordre de la boucle ;
# les captures 161 à 168 servent aux vérifications de couleur.
n=0
for t in next brushed-metal fedora debian ubuntu mint manjaro arch; do
    n=$((n + 1))
    pick_theme $n
    shot "16$n-theme-$t"
    check "thème $t : retenu dans la configuration" 1 "$(grep -cE "^theme \"?$t\"?$" "$OUT/themes.kdl")"
done
# Barre de titre active (contenu en 48,70 : titre y 48–70) aux couleurs du thème.
check "Ubuntu : barre de titre aubergine" "srgb(94,39,80)" "$(pixel 165-theme-ubuntu 80 59)"
check "Arch : barre de titre bleu Arch" "srgb(23,147,209)" "$(pixel 168-theme-arch 80 59)"
check "NeXT : barre de titre noire" "srgb(0,0,0)" "$(pixel 161-theme-next 80 59)"
# Le thème coché dans le menu suit le choix.
xdotool mousemove 900 400 click 3; sleep 0.8
xdotool key Down Down Down Down Down Right; sleep 0.4
xdotool key Right; sleep 0.6
shot 169-menu-themes
xdotool key Escape; sleep 0.5
stop

# --- Focus : Alt-Tab, survol, coins actifs, appicons d'application ----------
# Mode de focus « sloppy » (la fenêtre survolée prend le focus et le garde
# quand le pointeur passe sur le bureau), sélecteur Alt-Tab, menu de
# l'appicon d'application (Cacher), coin actif en bas à gauche qui passe au
# bureau suivant après 200 ms. Le changement de bureau se lit dans le
# journal de Waystep.
echo "== Focus : Alt-Tab, survol, coins actifs, appicons d'application"
cat >"$OUT/focus.kdl" <<'KDL'
terminal "foot"
placement "cascade"
workspaces "Un" "Deux"
balloons #false
focus-mode "sloppy"
hot-corners {
    delay 200
    bottom-left { workspace-next; }
}
binds {
    "Ctrl+Alt+Q" { quit; }
    "Alt+Tab" { focus-next; }
}
KDL
start "$OUT/focus.kdl" -c true
client fa window --color 3a7d44
wait_line fa "^configure" 5 >/dev/null; sleep 1
client fb window --color 3060c8
wait_line fb "^keyboard-enter" 5 >/dev/null; sleep 1
# Pointeur hors des fenêtres, puis Alt-Tab : la précédente reprend le focus.
xdotool mousemove 900 600; sleep 0.5
: >"$OUT/client-fa.log"
xdotool keydown alt key Tab; sleep 0.8
shot 150-selecteur
expect_fg "Alt-Tab : sélecteur affiché au centre" 150-selecteur 608 400
xdotool keyup alt; sleep 1
expect_line "relâcher Alt : la fenêtre choisie prend le focus" fa "^keyboard-enter"
# Focus au survol : B (contenu 80–380 × 102–302, A passée devant jusqu’à 348,270) survolée.
: >"$OUT/client-fb.log"
xdotool mousemove 370 290; sleep 1
expect_line "survol : la fenêtre sous le pointeur prend le focus" fb "^keyboard-enter"
# Appicon d'application (une seule application : waystep-testclient).
xdotool mousemove 32 700; sleep 0.3
xdotool mousemove 32 768 click 3; sleep 1
shot 151-menu-appli
# Menu gardé dans l’écran (y 678–800) : Lancer (710), Cacher (730).
click 32 728
shot 152-cachee
check "« Cacher » : les fenêtres de l'application disparaissent" "$BG" "$(pixel 152-cachee 370 290)"
dclick 32 768
shot 153-montree
check "double-clic sur l'appicon : l'application revient" "$BLUE" "$(pixel 153-montree 370 290)"
# Coin actif en bas à gauche : bureau suivant.
xdotool mousemove 0 799; sleep 1
check "coin actif : bureau suivant" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-focus.log" | grep -c 'bureau index=1 name=Deux')"
xdotool mousemove 600 400; sleep 0.5
stop

# --- Clip et tiroirs ---------------------------------------------------------
# Le Clip retient des icônes propres à chaque bureau ; un double-clic les
# replie. Un tiroir est une tuile du dock qui s'ouvre en rangée d'icônes
# vers la gauche. Chaque changement est vérifié à l'écran et dans state.kdl
# (bloc `clip`, nœud `drawer`).
echo "== Clip et tiroirs"
cat >"$OUT/rows.kdl" <<'KDL'
terminal "foot"
workspaces "Un" "Deux"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+1" { workspace 1; }
    "Ctrl+Alt+2" { workspace 2; }
}
dock {
    launcher "foot"
}
KDL
STATE="$OUT/state.kdl"
start "$OUT/rows.kdl" -c true
client r window --color 3060c8
wait_line r "^configure" 5 >/dev/null; sleep 1
shot 130-appli
expect_fg "appicon d'application lancée sans tuile" 130-appli 32 768
# Appicon d'application lâchée sur le Clip : retenue par le Clip du bureau.
drag 32 768 1248 96
check "appicon glissée sur le Clip : retenue dans state.kdl" 1 "$(sed -n '/^clip/,/^}/p' "$STATE" | grep -c 'waystep-testclient')"
shot 131-clip
expect_fg "… icône à gauche du Clip" 131-clip 1184 96
expect_bg "… plus d'appicon en bas de l'écran" 131-clip 32 768
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
shot 132-bureau2
expect_bg "Clip d'un autre bureau : vide" 132-bureau2 1184 96
xdotool key --clearmodifiers ctrl+alt+1; sleep 1
dclick 1248 96
shot 133-replie
expect_bg "double-clic sur le Clip : icônes repliées" 133-replie 1184 96
check "… retenu dans state.kdl" 1 "$(grep -c '^clip collapsed=#true' "$STATE")"
dclick 1248 96
shot 134-deplie
expect_fg "… et dépliées" 134-deplie 1184 96
drag 1184 96 600 400
check "icône lâchée hors du Clip : retirée" 0 "$(sed -n '/^clip/,/^}/p' "$STATE" | grep -c 'waystep-testclient')"
# Tiroir : menu de la tuile foot → « Nouveau tiroir » (2e entrée).
xdotool mousemove 1248 160 click 3; sleep 1
click 1190 201
check "nouveau tiroir dans state.kdl" 1 "$(grep -c 'drawer ' "$STATE")"
shot 135-tiroir
expect_fg "… tuile du tiroir après foot" 135-tiroir 1248 224
drag 32 768 1248 224
check "appicon glissée dans le tiroir ouvert" 1 "$(sed -n '/drawer /,/}/p' "$STATE" | grep -c 'waystep-testclient')"
shot 136-tiroir-plein
expect_fg "… icône dans le tiroir" 136-tiroir-plein 1184 224
click 1248 224
shot 137-ferme
expect_bg "clic sur le tiroir : refermé" 137-ferme 1184 224
click 1248 224
shot 138-ouvert
expect_fg "… et rouvert" 138-ouvert 1184 224
stop

# --- Bords : attraction et changement de bureau ------------------------------
# Une fenêtre déplacée près d'un bord d'écran s'y colle (attraction). Poussée
# contre le bord droit plus longtemps que `edge-workspace-delay` (300 ms),
# elle passe au bureau suivant avec le pointeur.
echo "== Bords : attraction et changement de bureau"
cat >"$OUT/edges.kdl" <<'KDL'
terminal "foot"
placement "cascade"
workspaces "Un" "Deux"
balloons #false
edge-workspace-delay 300
binds {
    "Ctrl+Alt+Q" { quit; }
}
KDL
start "$OUT/edges.kdl" -c true
client e window --color 3060c8
wait_line e "^configure" 5 >/dev/null; sleep 1
# Contenu en (48,70) : glissé de 43 pt vers la gauche, bord à 5 pt de
# l'écran → collé au bord (attraction de 10 pt par défaut).
xdotool keydown alt; drag 200 200 157 200; xdotool keyup alt
shot 140-attraction
check "attraction : la fenêtre se colle au bord gauche" "$BLUE" "$(pixel 140-attraction 1 200)"
# Poussée contre le bord droit : bureau suivant, la fenêtre suit.
xdotool keydown alt mousemove 200 200 mousedown 1 mousemove 700 200 mousemove 1279 200; sleep 1.2
xdotool mouseup 1 keyup alt; sleep 1
check "fenêtre poussée au bord droit : bureau « Deux »" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-edges.log" | grep -c 'bureau index=1 name=Deux')"
shot 141-bureau2
check "… la fenêtre suit sur le nouveau bureau" "$BLUE" "$(pixel 141-bureau2 900 400)"
stop

# --- Import Window Maker (waystep import-wmaker) -----------------------------
# On fabrique un dossier GNUstep/Defaults avec les trois fichiers que lit
# l'import, au format « property list » de GNUstep : WindowMaker
# (préférences et raccourcis), WMRootMenu (menu racine), WMState (dock et
# bureaux). L'import doit fusionner ces réglages dans import.kdl en gardant
# ses commentaires, sauvegarder l'ancien fichier, écrire le dock dans
# state.kdl et signaler ce qu'il ne sait pas convertir (RootMenuKey).
echo "== Import Window Maker (waystep import-wmaker)"
GS="$OUT/GNUstep/Defaults"
rm -rf "$OUT/GNUstep"; mkdir -p "$GS"
cat >"$GS/WindowMaker" <<'EOF'
{
  WindowPlacement = center;
  NextWorkspaceKey = "Mod1+Control+Right";
  Workspace2Key = "Mod1+2";
  RootMenuKey = F12;
}
EOF
cat >"$GS/WMRootMenu" <<'EOF'
("Mon menu",
  ("Terminal X", EXEC, "foot -T 'mon terminal'"),
  ("Bureaux", WORKSPACE_MENU),
  ("Session", ("Quitter", EXIT)))
EOF
cat >"$GS/WMState" <<'EOF'
{
  Dock = {
    Applications = (
      { Command = "#wprefs#"; Name = Logo.WMDock; Position = "0,0"; Lock = Yes; },
      { Command = foot; Name = foot.foot; Position = "0,2"; },
      { Command = "waystep-testclient window --color 3060c8"; Name = waystep-testclient.waystep-testclient; Position = "0,1"; }
    );
  };
  Workspaces = ( { Name = "Travail"; }, { Name = "Web"; } );
}
EOF
printf 'terminal "foot"\n// à garder\nbinds {\n    "Ctrl+Alt+Q" { quit; }\n}\n' >"$OUT/import.kdl"
rm -f "$OUT/state.kdl" "$OUT/import.kdl.avant-import"
IMPORT=$("$BIN" import-wmaker --config "$OUT/import.kdl" "$GS" 2>&1)
check "import-wmaker : réussi" 0 $?
check "… configuration valide" ok "$("$BIN" --config "$OUT/import.kdl" --check-config >/dev/null 2>&1 && echo ok)"
check "… sauvegarde de l'ancienne" 1 "$(ls "$OUT/import.kdl.avant-import" 2>/dev/null | wc -l)"
check "… commentaires et raccourcis gardés" 2 "$(grep -c '// à garder\|Ctrl+Alt+Q' "$OUT/import.kdl")"
check "… raccourcis repris" 2 "$(grep -c 'Alt+Ctrl+Right\|Alt+2' "$OUT/import.kdl")"
check "… placement, bureaux, menu" 3 "$(grep -c '^placement center\|^workspaces Travail Web\|^menu "Mon menu"' "$OUT/import.kdl")"
check "… dock dans state.kdl, dans l'ordre" "waystep-testclient foot" "$(STATE="$OUT/state.kdl"; grep '^ *launcher ' "$STATE" | awk '{print $2}' | tr -d '"' | tr '\n' ' ' | sed 's/ $//')"
check "… ce qui manque est signalé" 1 "$(echo "$IMPORT" | grep -c 'RootMenuKey')"
# Session réelle avec le résultat : deux lanceurs au dock (foot et le client
# de test ; le logo n'est pas un lanceur) et le menu racine importé, reconnu
# par OCR (« Mon menu »).
KEEP_STATE=1 start "$OUT/import.kdl" -c true
shot 130-import
expect_fg "session avec l'import : deux lanceurs au dock" 130-import 1248 224
expect_bg "… pas de troisième" 130-import 1248 288
xdotool mousemove 600 400 click 3; sleep 1
shot 131-import-menu
check "… menu racine importé" ok "$(find_word "$OUT/131-import-menu.png" Mon | grep -q . && echo ok)"
xdotool key Escape; sleep 0.5
stop

# --- Applications isolées (wp-security-context-v1) ---------------------------
# Le client de test liste les globales Wayland visibles, une fois connecté
# normalement (`globals`), une fois à travers un contexte de sécurité
# (`sandbox`, comme Flatpak). Les 8 protocoles sensibles doivent être
# visibles du premier et cachés au second, qui garde les protocoles
# ordinaires (xdg_wm_base).
echo "== Applications isolées (wp-security-context-v1)"
start "$OUT/dock.kdl" -c true
NORMAL=$(WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" globals)
SANDBOXED=$(WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" sandbox)
SENSITIVE='ext_session_lock_manager_v1|zwlr_screencopy_manager_v1|zwlr_output_manager_v1|zwlr_layer_shell_v1|zwlr_foreign_toplevel_manager_v1|ext_foreign_toplevel_list_v1|waystep_dockapp_manager_v1|wp_security_context_manager_v1'
check "client ordinaire : protocoles sensibles visibles" 8 "$(echo "$NORMAL" | grep -cE "global ($SENSITIVE)$")"
check "client isolé : connecté par le bac à sable" ok "$(echo "$SANDBOXED" | grep -q 'global xdg_wm_base' && echo ok || echo "$SANDBOXED" | head -3)"
check "… aucun protocole sensible visible" 0 "$(echo "$SANDBOXED" | grep -cE "global ($SENSITIVE)$")"
stop

exit $fail
