# MoniPI

Moniteur léger pour une Raspberry Pi qui sert de serveur à la maison : statistiques du système et de chaque
service (CPU, mémoire, disque, réseau, états), gardées longtemps dans une base SQLite. Écrit en Rust, il
utilise environ 4 Mo de RAM.

[English version](README.md)

**Où en est le projet** : le collecteur fonctionne (phase 1). Viendront ensuite la page web avec ses graphiques
(phase 2), le démarrage et l'arrêt des services depuis cette page (phase 3), puis les mesures des applications,
comme les lectures Plex ou les débits des torrents (phase 4).

## Ce qu'il mesure

Toutes les 10 secondes :

| Domaine | Valeurs |
|---|---|
| Système | CPU (total et par cœur), attente disque, charge, mémoire, cache, swap, température, fréquence, sous-tension |
| Réseau | octets/s reçus et envoyés, par interface |
| Disques | monté ou non, place utilisée et libre, lectures et écritures en octets/s, temps occupé |
| Services | en marche ou non, CPU (% d'un cœur), mémoire, lectures et écritures disque, et trafic réseau des conteneurs qui ont leur propre réseau (pour un conteneur VPN : le trafic du tunnel) |
| Événements | démarrages de la Pi, services qui démarrent, s'arrêtent ou sont relancés par systemd, conteneurs lancés ou arrêtés, disques montés ou disparus |

Un service, c'est une unité systemd, plus les conteneurs Docker qu'elle lance s'il y en a : une unité
`docker compose` ne fait que lancer, ses programmes tournent dans les conteneurs. La liste exacte des mesures et
de leurs unités est en tête de [`src/collector.rs`](src/collector.rs).

## Comment il garde les données

- Les mesures sont résumées par minute en mémoire : un point par mesure et par minute (moyenne, mini, maxi). Les
  minutes terminées sont écrites 5 par 5 (`write_every_minutes`), en une seule transaction. Un arrêt normal écrit
  tout ; un plantage perd au plus ces minutes-là.
- Les points à la minute sont gardés 90 jours (`keep_minutes_days`), les points à l'heure pour toujours.
- Les points sont rangés par (heure, mesure) : les minutes s'ajoutent en fin de table. Avec l'écriture groupée,
  une page de la base est écrite une fois pleine, au lieu d'être réécrite chaque minute : la carte SD est ménagée.
- La base est sur la carte SD (`/var/lib/monipi`), exprès : le moniteur doit continuer à tourner quand un disque
  USB décroche, pour le montrer.

## Ce qu'il coûte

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
monipi run       # ce que lance le service
```

`--config FICHIER` (ou `MONIPI_CONFIG`) choisit un autre fichier de configuration.

## Sécurité

MoniPI tourne sous son propre utilisateur système, sans être root, dans un bac à sable systemd (système en
lecture seule, pas d'accès à `/home`). Le groupe `docker` donne beaucoup de pouvoir (il peut lancer des
conteneurs en root) : MoniPI n'envoie que des requêtes `GET` fixes sur le socket. Il ne contient aucun secret.

## Licence

MIT
