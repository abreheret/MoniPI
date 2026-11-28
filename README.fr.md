# MoniPI

Moniteur léger pour une Raspberry Pi qui sert de serveur à la maison : statistiques du système et de chaque
service (CPU, mémoire, disque, réseau, états), gardées longtemps dans une base SQLite et affichées sur une page
web avec des graphiques en direct. Écrit en Rust, il utilise environ 6 Mo de RAM. Sur ma Pi, il surveille Plex, qBittorrent derrière un VPN, et deux
de mes projets, [JukePI](https://github.com/abreheret/JukePI) et [PhotoPI](https://github.com/abreheret/PhotoPI) (voir [Projets liés](#projets-liés)).

[English version](README.md)

**Où en est le projet** : utilisé tous les jours sur ma Pi : le collecteur, la page web, le démarrage et l'arrêt
des services depuis la page, et les mesures des applications (lectures Plex, débits des torrents, tunnel VPN, âge
de la dernière sauvegarde).

## La page web

`http://<pi>:8090/`, ouverte sur le réseau local. Consulter ne demande rien ; démarrer ou arrêter un service
demande le mot de passe (voir plus bas). Elle répond aux questions dans l'ordre où on se les pose :

1. **Est-ce que tout va bien ?** Un bandeau en haut : « Tout va bien », ou chaque problème (service arrêté, disque
   disparu, tunnel coupé, chaleur, sous-tension, sauvegarde trop vieille) avec un lien vers la page qui l'explique.
2. **Que se passe-t-il en ce moment ?** Les lectures Plex (quoi, qui, sur quel appareil, transcodé ou non), les
   débits des torrents, la sortie du VPN, la dernière sauvegarde, le ventilateur.
3. **Qui consomme quoi ?** Le processeur et la mémoire répartis par service, en barre et en chiffres.
4. **Que s'est-il passé ?** Les graphiques sur n'importe quelle période, et les événements.

![Vue d'ensemble : bandeau, tuiles, en ce moment, qui consomme, services par thème, disques, événements](docs/screenshots/overview.png)

<table>
<tr>
<td><img src="docs/screenshots/system.png" alt="Page Système : processeur empilé par service, puis le total, par cœur, la charge"></td>
<td><img src="docs/screenshots/service-qbittorrent.png" alt="Un service : en marche ou non, CPU, mémoire, disque, ce que dit le programme, avec ses événements en repères"></td>
</tr>
<tr>
<td><img src="docs/screenshots/disks.png" alt="Page Disques : lectures et écritures empilées par service, puis chaque disque"></td>
<td><img src="docs/screenshots/services.png" alt="Page Services : CPU et mémoire moyens par service, tableau regroupé par thème"></td>
</tr>
<tr>
<td><img src="docs/screenshots/network.png" alt="Page Réseau : débit et volume de la carte réseau, des torrents et du tunnel VPN"></td>
<td><img src="docs/screenshots/events.png" alt="Page Événements : regroupés par jour, avec une recherche et un filtre par type"></td>
</tr>
<tr>
<td><img src="docs/screenshots/overview-light.png" alt="Vue d'ensemble en thème clair"></td>
<td align="center"><img src="docs/screenshots/mobile.png" width="260" alt="Vue d'ensemble sur un téléphone"></td>
</tr>
</table>

*Captures faites après cinq heures d'historique, période « Tout ».*

Comment la lire :

- **Une couleur par service, partout.** Le bleu, c'est la Pi elle-même (son processeur, sa mémoire, sa
  température…). Les 7 premiers services de la configuration ont chacun leur couleur, la même sur les cartes, dans
  les graphiques et dans les répartitions ; les autres, et ce qui n'appartient à aucun service, sont en gris
  (l'infobulle les détaille).
- **Des graphiques qui travaillent ensemble.** Survoler un graphique trace le même instant sur tous les autres de la
  page. Glisser sur un graphique zoome toute la page sur ce moment (Échap ou ✕ pour revenir). Les relances, les
  conteneurs recréés, les démarrages et les actions apparaissent en traits verticaux ; leur texte s'affiche sous le
  pointeur.
- **La période** (de 1 h à tout l'historique) s'applique à tous les graphiques de la page ; `?range=<secondes>`
  dans l'adresse la fixe. Jusqu'à 6 heures, les graphiques montrent les mesures toutes les 10 s et suivent chaque
  nouvelle mesure ; au-delà, ils lisent les points à la minute, à l'heure ou au jour.
- Chaque graphique a un bouton **« Tableau »** qui montre ses valeurs en tableau. Les services sont **regroupés**
  par thème (`group` dans la configuration). Les événements sont regroupés par jour, avec une recherche. Le
  **thème** suit le système ou se choisit en haut (auto, clair, sombre ; `?theme=` dans l'adresse). La page marche
  sur téléphone.

Les graphiques utilisent [Apache ECharts](https://echarts.apache.org), intégré au binaire (`web/vendor`). L'API
JSON derrière la page : `/api/meta`, `/api/now`, `/api/series?keys=a,b&from=&to=&points=` (ou `&step=`),
`/api/events?from=&to=&subjects=&limit=`, et `/api/live` (server-sent events, un par mesure).

## Démarrer et arrêter les services

Consulter la page ne demande rien. Démarrer, arrêter ou redémarrer un service demande le mot de passe, et
seulement pour les services marqués `control = true` dans la configuration. Choisis le mot de passe sur la Pi
(demandé deux fois, masqué ; 6 caractères au moins) :

```bash
sudo monipi --config /etc/monipi/config.toml set-password
```

Son hash argon2 va dans `/etc/monipi/secrets.env` (lisible par root seulement, transmis par systemd), et MoniPI
redémarre. Sans lui, la page reste en lecture seule. Ensuite, « Se connecter » apparaît en haut, et la page de
chaque service a ses boutons ; arrêter et redémarrer demandent confirmation, chaque action est notée dans les
événements.

Trois verrous : le cookie de session (HttpOnly, SameSite=Strict, 30 jours, oublié au redémarrage ; 5 mots de
passe faux bloquent la connexion une minute), la liste `control` de la configuration, et une règle polkit qui
ne laisse l'utilisateur `monipi` démarrer, arrêter et redémarrer que les unités listées (exemple à copier dans `/etc/polkit-1/rules.d/` : [`deploy/50-monipi.rules`](deploy/50-monipi.rules)).
Activer ou désactiver un service au démarrage n'est pas possible depuis la page. La page est en HTTP simple : sur
le réseau local, le mot de passe passe en clair, comme pour la plupart des appareils de la maison.

## Comment il garde les données

- Les 6 dernières heures de mesures toutes les 10 s restent en mémoire (`live_hours`), pour le direct.
- Les mesures sont résumées par minute en mémoire : un point par mesure et par minute (moyenne, mini, maxi). Les
  minutes terminées sont écrites 5 par 5 (`write_every_minutes`), en une seule transaction. Un arrêt normal écrit
  tout ; un plantage perd au plus ces minutes-là.
- Les points à la minute sont gardés 90 jours (`keep_minutes_days`), les points à l'heure et au jour pour toujours.
- Les points sont rangés par (heure, mesure) : les minutes s'ajoutent en fin de table. Avec l'écriture groupée,
  une page de la base est écrite une fois pleine, au lieu d'être réécrite chaque minute : la carte SD est ménagée.
- La base est sur la carte SD (`/var/lib/monipi`), exprès : le moniteur doit continuer à tourner quand un disque
  USB décroche, pour le montrer.

## Ce qu'il coûte

Mesuré sur une Raspberry Pi 4 avec 12 services : 0,12 % d'un cœur, environ 6 Mo de RAM, environ 20 Mo écrits
par jour sur la carte SD (la Pi y écrit déjà environ 700 Mo par jour).

MoniPI lit `/proc`, `/sys` et les fichiers des cgroups, ce qui ne coûte presque rien. Deux sources coûtent
cher sur une Raspberry Pi 4 :

- lister les conteneurs Docker coûte environ 90 ms de CPU au démon : MoniPI ne le demande que quand le cgroup
  d'un conteneur apparaît ou disparaît ;
- `systemctl show` coûte environ 95 ms (dont 38 ms dans systemd) : MoniPI le demande une fois par minute, ou
  tout de suite quand le cgroup d'une unité change.

## Installer

Sur l'ordinateur (il faut `zig`, `cargo-zigbuild` et la cible `aarch64-unknown-linux-gnu`) :

```bash
PI=pi@raspberrypi.local ./deploy/deploy.sh
```

Le script compile, installe `/usr/local/bin/monipi` et l'unité systemd, crée l'utilisateur système `monipi`
(groupes `adm` pour le journal et `docker` pour la liste des conteneurs), et installe `/etc/monipi/config.toml`
depuis [`config.example.toml`](config.example.toml) si la Pi n'en a pas encore. Modifie ensuite ce fichier :
disques, interfaces réseau, services.

La mémoire par service a besoin du cgroup mémoire du kernel, que Raspberry Pi OS désactive : ajoute
`cgroup_memory=1 cgroup_enable=memory` à la fin de la ligne de `/boot/firmware/cmdline.txt`, puis redémarre.
Sans lui, MoniPI enregistre tout sauf la mémoire des services.

## Commandes

```bash
monipi check     # vérifie la configuration et affiche une mesure, n'écrit rien
monipi status    # taille de la base, dernière minute de chaque mesure, derniers événements
monipi run       # ce que lance le service : mesure et sert la page web
```

`--config FICHIER` (ou `MONIPI_CONFIG`) choisit un autre fichier de configuration.

## Sécurité

MoniPI tourne sous son propre utilisateur système, sans être root, dans un bac à sable systemd (système en
lecture seule, pas d'accès à `/home`). Le groupe `docker` donne beaucoup de pouvoir (il peut lancer des
conteneurs en root) : MoniPI n'envoie que des requêtes `GET` fixes sur le socket. Ses secrets (le hash du mot de
passe, et le jeton Plex quand il lit les lectures Plex) viennent de `/etc/monipi/secrets.env`, lisible par root
seulement et transmis par systemd ; ce dépôt n'en contient aucun.

## Projets liés

Deux des services des captures et de `config.example.toml` sont aussi mes projets, publics eux aussi :

- [JukePI](https://github.com/abreheret/JukePI) : serveur de musique auto-hébergé, avec une télécommande Android qui pilote un
  ampli Denon HEOS ou joue hors ligne sur le téléphone. Surveillé ici sous `jukepi` (son service et le temps de
  réponse de son API) et `import-albums` (son import des albums téléchargés par qBittorrent).
- [PhotoPI](https://github.com/abreheret/PhotoPI) : serveur de sauvegarde de photos et vidéos compatible avec l'application
  mobile Immich, avec [son application Android](https://github.com/abreheret/immich) (une version modifiée de celle d'Immich).
  Surveillé ici sous `photopi` (son service et le temps de réponse de son API).

## Licence

MIT
