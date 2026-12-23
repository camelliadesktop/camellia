# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

store = Store
disk-low = Disco quasi pieno
disk-low-body = Restano { $left }. Rimuovi app o file che non ti servono in Impostazioni > App o in File.
disk-full = Disco pieno
disk-full-body = Restano solo { $left }: non è possibile installare o aggiornare app. Rimuovi app o file che non ti servono in Impostazioni > App o in File.
apps-open = Alcune app non si sono chiuse
apps-open-body = Salva il tuo lavoro, poi scegli “Riavvia comunque”. Tutto ciò che non è salvato va perso.
restart-anyway = Riavvia comunque
restart-to-update = Riavvia per aggiornare
restart-to-update-body = È pronto un aggiornamento di Camellia. Riavvia per completare l’installazione.
restart-now = Riavvia ora
later = Più tardi
app-updated = { $app } è stata aggiornata
app-updated-body = { $app } si aprirà nella nuova versione la prossima volta.
apps-updated = { $count ->
        [one] { $count } app è stata aggiornata
       *[other] { $count } app sono state aggiornate
    }
apps-updated-body = { $apps } e { $last }. Si apriranno nella nuova versione la prossima volta.
