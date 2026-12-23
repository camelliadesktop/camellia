# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Försök igen om { $count ->
        [one] { $count } sekund
       *[other] { $count } sekunder
    }.
wait-minutes = Försök igen om { $count ->
        [one] { $count } minut
       *[other] { $count } minuter
    }.
power-failed = Datorn kunde inte startas om eller stängas av.
accounts-unavailable = Kontona är inte tillgängliga. Försök igen om en stund.
same-again = Samma lösenfras igen
continue = Fortsätt
passphrases-differ = Lösenfraserna är olika.
passphrase-good = En bra lösenfras.
checking = Kontrollerar...
setup-title = Välkommen till Camellia
setup-body = Skapa administratörskontot för den här datorn.
your-name = Ditt namn
passphrase-new = Lösenfras (minst 12 tecken)
recovery-key-title = Din återställningsnyckel
recovery-key-body = Om du glömmer din lösenfras är den här nyckeln enda vägen tillbaka till dina filer. Skriv ner den och förvara den säkert. Den visas bara en gång.
recovery-key-saved = Jag har sparat den
log-in-manually = Logga in manuellt
choose-account = Välj ett konto
passphrase = Lösenfras
other-account = Annat konto
forgot-passphrase = Glömt lösenfrasen?
recover-body = Ange din återställningsnyckel och välj en ny lösenfras.
recovery-key = Återställningsnyckel
new-passphrase = Ny lösenfras
back = Tillbaka
first-title = Välkommen, { $name }
first-body = Välj en egen lösenfras. Den du fick slutar fungera, och du får se din återställningsnyckel.
first-passphrase = Din lösenfras (minst 12 tecken)
locked = Den här datorn är låst.
shut-down-question = Stänga av nu?
cancel = Avbryt
restart = Starta om
shut-down = Stäng av
