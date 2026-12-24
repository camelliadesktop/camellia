# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

store = Store
disk-low = Disque presque plein
disk-low-body = Il reste { $left }. Supprimez les applications ou les fichiers inutiles dans Paramètres > Applications ou dans Fichiers.
disk-full = Disque plein
disk-full-body = Il ne reste que { $left }{"\u00A0"}: impossible d’installer ou de mettre à jour des applications. Supprimez les applications ou les fichiers inutiles dans Paramètres > Applications ou dans Fichiers.
apps-open = Certaines applications ne se sont pas fermées
apps-open-body = Enregistrez-y votre travail, puis choisissez «{"\u00A0"}Redémarrer quand même{"\u00A0"}». Tout ce qui n’est pas enregistré sera perdu.
restart-anyway = Redémarrer quand même
restart-to-update = Redémarrer pour mettre à jour
restart-to-update-body = Une mise à jour de Camellia est prête. Redémarrez pour terminer son installation.
restart-now = Redémarrer maintenant
later = Plus tard
app-updated = { $app } a été mise à jour
app-updated-body = { $app } s’ouvrira dans sa nouvelle version la prochaine fois.
apps-updated = { $count ->
        [one] { $count } application a été mise à jour
       *[other] { $count } applications ont été mises à jour
    }
apps-updated-body = { $apps } et { $last }. Elles s’ouvriront dans leur nouvelle version la prochaine fois.
