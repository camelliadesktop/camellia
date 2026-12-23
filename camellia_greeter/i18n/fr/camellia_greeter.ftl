# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Réessayez dans { $count ->
        [one] { $count } seconde
       *[other] { $count } secondes
    }.
wait-minutes = Réessayez dans { $count ->
        [one] { $count } minute
       *[other] { $count } minutes
    }.
power-failed = L’ordinateur n’a pas pu redémarrer ou s’éteindre.
accounts-unavailable = Les comptes ne sont pas disponibles. Réessayez dans un instant.
same-again = La même phrase secrète, encore une fois
continue = Continuer
passphrases-differ = Les phrases secrètes sont différentes.
passphrase-good = Bonne phrase secrète.
checking = Vérification...
setup-title = Bienvenue dans Camellia
setup-body = Créez le compte administrateur de cet ordinateur.
your-name = Votre nom
passphrase-new = Phrase secrète (12 caractères ou plus)
recovery-key-title = Votre clé de récupération
recovery-key-body = Si vous oubliez votre phrase secrète, cette clé est le seul moyen de retrouver vos fichiers. Notez-la et gardez-la en lieu sûr. Elle n’est affichée qu’une fois.
recovery-key-saved = Je l’ai enregistrée
log-in-manually = Se connecter manuellement
choose-account = Choisissez un compte
passphrase = Phrase secrète
other-account = Autre compte
forgot-passphrase = Phrase secrète oubliée{"\u00A0"}?
recover-body = Saisissez votre clé de récupération et choisissez une nouvelle phrase secrète.
recovery-key = Clé de récupération
new-passphrase = Nouvelle phrase secrète
back = Retour
first-title = Bienvenue, { $name }
first-body = Choisissez votre propre phrase secrète. Celle que l’on vous a donnée ne fonctionnera plus, et votre clé de récupération s’affichera.
first-passphrase = Votre phrase secrète (12 caractères ou plus)
locked = Cet ordinateur est verrouillé.
shut-down-question = Éteindre maintenant{"\u00A0"}?
cancel = Annuler
restart = Redémarrer
shut-down = Éteindre
