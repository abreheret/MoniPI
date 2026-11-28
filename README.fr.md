# MoniPI

Moniteur léger pour une Raspberry Pi qui sert de serveur à la maison : statistiques du système et de chaque
service (CPU, mémoire, disque, réseau, états), gardées longtemps dans une base SQLite et affichées sur une page
web avec des graphiques en direct. Écrit en Rust, il utilise environ 6 Mo de RAM.

[English version](README.md)

**Où en est le projet** : le collecteur (phase 1), la page web (phase 2) et le démarrage ou l'arrêt des services
depuis la page (phase 3) fonctionnent. Viendront ensuite les mesures des applications, comme les lectures Plex
ou les débits des torrents (phase 4).

## La page web

![Vue d'ensemble : tuiles, alertes, disques, services, événements](docs/screenshots/overview.png)

<table>
<tr>
<td><img src="docs/screenshots/system.png" alt="Page Système : processeur empilé par service, processeur avec sa bande mini-maxi, par cœur, charge, attente disque"></td>
<td><img src="docs/screenshots/services.png" alt="Page Services : CPU et mémoire moyens par service, tableau avec temps en marche et mini-courbe"></td>
</tr>
<tr>
<td><img src="docs/screenshots/service-qbittorrent.png" alt="Un service : en marche ou non, CPU, mémoire, disque, événements"></td>
<td><img src="docs/screenshots/disks.png" alt="Page Disques : lectures et écritures empilées par service, puis chaque disque"></td>
</tr>
<tr>
<td><img src="docs/screenshots/network.png" alt="Page Réseau : débit et volume par interface et pour le tunnel VPN"></td>
<td><img src="docs/screenshots/overview-light.png" alt="Vue d'ensemble en thème clair"></td>
</tr>
</table>

*Captures faites après quatre heures d'historique, période « Tout ». La page Système commence par le processeur
empilé par service, la page Disques par les lectures et écritures par service. Le thème clair suit le système, ou
`?theme=light` dans l'adresse.*


`http://<pi>:8090/`, ouverte sur le réseau local, en lecture seule, sans mot de passe. Les pages :

- **Vue d'ensemble** : processeur, mémoire, température, réseau, durée depuis le démarrage, alertes (service
  arrêté, disque disparu, sous-tension, chaleur, disque presque plein), disques, une carte par service, derniers
  événements. Mise à jour en direct.
- **Système** : processeur (total avec sa bande mini-maxi, par cœur), charge, attente disque, mémoire, swap,
  température, fréquence, sous-tension, et une année de moyennes par jour en calendrier.
- **Disques** : place utilisée (avec une projection de la date où le disque sera plein), lectures et écritures,
  temps occupé, monté ou non.
- **Réseau** : débit par interface et par réseau de conteneur (le tunnel VPN), volume par heure, jour ou semaine.
- **Services** : CPU et mémoire moyens et maximum de chaque service sur la période, temps en marche, une page
  par service.
- **Événements** : tous les événements de la période, filtrables par type.

La période choisie (de 1 h à tout l'historique) s'applique à tous les graphiques ; `?range=<secondes>` dans
l'adresse la fixe. Jusqu'à 6 heures, ils montrent
les mesures toutes les 10 s et suivent chaque nouvelle mesure ; au-delà, ils lisent les points à la minute, à
l'heure ou au jour. Chaque graphique a un tableau de ses valeurs. Les thèmes clair et sombre suivent le système.
Les graphiques utilisent [Apache ECharts](https://echarts.apache.org), intégré au binaire (`web/vendor`).

L'API JSON derrière : `/api/meta`, `/api/now`, `/api/series?keys=a,b&from=&to=&points=` (ou `&step=`),
`/api/events?from=&to=&subjects=&limit=`, et `/api/live` (server-sent events, un par mesure).

## Ce qu'il mesure

Toutes les 10 secondes :

| Domaine | Valeurs |
|---|---|
| Système | CPU (total et par cœur), attente disque, charge, mémoire, cache, swap, température, fréquence, sous-tension |
| Réseau | octets/s reçus et envoyés, par interface |
| Disques | monté ou non, place utilisée et libre, lectures et écritures en octets/s, temps occupé |
| Services | en marche ou non, CPU (% d'un cœur), mémoire occupée (sans le cache de fichiers), lectures et écritures disque, et trafic réseau des conteneurs qui ont leur propre réseau (pour un conteneur VPN : le trafic du tunnel) |
| Applications | lectures et transcodages Plex, et ce que chacun regarde (son API) ; débits de qBittorrent ; le tunnel VPN, son adresse publique et son pays, ses reconnexions (journal du conteneur VPN) ; vérifications HTTP une fois par minute (répond ou non, temps de réponse) ; âge d'un fichier (le témoin d'une sauvegarde) |
| Événements | démarrages de la Pi, services qui démarrent, s'arrêtent ou sont relancés par systemd, conteneurs lancés ou arrêtés, disques montés ou disparus |

Un service, c'est une unité systemd, plus les conteneurs Docker qu'elle lance s'il y en a : une unité
`docker compose` ne fait que lancer, ses programmes tournent dans les conteneurs. La liste exacte des mesures et
de leurs unités est en tête de [`src/collector.rs`](src/collector.rs).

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
ne laisse l'utilisateur `monipi` démarrer, arrêter et redémarrer que les unités listées (exemple dans PiConfig).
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
conteneurs en root) : MoniPI n'envoie que des requêtes `GET` fixes sur le socket. Il ne contient aucun secret.

## Licence

MIT
