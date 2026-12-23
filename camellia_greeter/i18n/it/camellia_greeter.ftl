# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Riprova tra { $count ->
        [one] { $count } secondo
       *[other] { $count } secondi
    }.
wait-minutes = Riprova tra { $count ->
        [one] { $count } minuto
       *[other] { $count } minuti
    }.
power-failed = Non è stato possibile riavviare o spegnere il computer.
accounts-unavailable = Gli account non sono disponibili. Riprova tra poco.
same-again = Di nuovo la stessa passphrase
continue = Continua
passphrases-differ = Le passphrase sono diverse.
passphrase-good = Una buona passphrase.
checking = Controllo...
setup-title = Ti diamo il benvenuto in Camellia
setup-body = Crea l’account amministratore di questo computer.
your-name = Il tuo nome
passphrase-new = Passphrase (almeno 12 caratteri)
recovery-key-title = La tua chiave di recupero
recovery-key-body = Se dimentichi la passphrase, questa chiave è l’unico modo per riavere i tuoi file. Scrivila e conservala in un posto sicuro. Viene mostrata una sola volta.
recovery-key-saved = L’ho salvata
log-in-manually = Accedi manualmente
choose-account = Scegli un account
passphrase = Passphrase
other-account = Altro account
forgot-passphrase = Passphrase dimenticata?
recover-body = Inserisci la chiave di recupero e scegli una nuova passphrase.
recovery-key = Chiave di recupero
new-passphrase = Nuova passphrase
back = Indietro
first-title = Ciao, { $name }
first-body = Scegli la tua passphrase. Quella che hai ricevuto non funzionerà più e vedrai la tua chiave di recupero.
first-passphrase = La tua passphrase (almeno 12 caratteri)
locked = Questo computer è bloccato.
shut-down-question = Spegnere ora?
cancel = Annulla
restart = Riavvia
shut-down = Spegni
