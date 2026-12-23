# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Probeer het over { $count ->
        [one] { $count } seconde
       *[other] { $count } seconden
    } opnieuw.
wait-minutes = Probeer het over { $count ->
        [one] { $count } minuut
       *[other] { $count } minuten
    } opnieuw.
power-failed = De computer kon niet opnieuw opstarten of afsluiten.
accounts-unavailable = Accounts zijn niet beschikbaar. Probeer het zo opnieuw.
same-again = Nogmaals dezelfde wachtwoordzin
continue = Doorgaan
passphrases-differ = De wachtwoordzinnen verschillen.
passphrase-good = Een goede wachtwoordzin.
checking = Controleren...
setup-title = Welkom bij Camellia
setup-body = Maak het beheerdersaccount voor deze computer aan.
your-name = Uw naam
passphrase-new = Wachtwoordzin (minstens 12 tekens)
recovery-key-title = Uw herstelsleutel
recovery-key-body = Als u uw wachtwoordzin vergeet, is deze sleutel de enige weg terug naar uw bestanden. Schrijf hem op en bewaar hem op een veilige plek. Hij wordt één keer getoond.
recovery-key-saved = Ik heb hem bewaard
log-in-manually = Handmatig inloggen
choose-account = Kies een account
passphrase = Wachtwoordzin
other-account = Ander account
forgot-passphrase = Wachtwoordzin vergeten?
recover-body = Voer uw herstelsleutel in en kies een nieuwe wachtwoordzin.
recovery-key = Herstelsleutel
new-passphrase = Nieuwe wachtwoordzin
back = Terug
first-title = Welkom, { $name }
first-body = Kies uw eigen wachtwoordzin. De wachtwoordzin die u hebt gekregen werkt dan niet meer, en u krijgt uw herstelsleutel te zien.
first-passphrase = Uw wachtwoordzin (minstens 12 tekens)
locked = Deze computer is vergrendeld.
shut-down-question = Nu afsluiten?
cancel = Annuleren
restart = Opnieuw opstarten
shut-down = Afsluiten
