# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

store = Store
disk-low = Datenträger fast voll
disk-low-body = Noch { $left } frei. Entfernen Sie Apps oder Dateien, die Sie nicht brauchen, unter Einstellungen > Apps oder in Dateien.
disk-full = Datenträger voll
disk-full-body = Nur noch { $left } frei: Apps können nicht installiert oder aktualisiert werden. Entfernen Sie Apps oder Dateien, die Sie nicht brauchen, unter Einstellungen > Apps oder in Dateien.
apps-open = Einige Apps wurden nicht geschlossen
apps-open-body = Speichern Sie dort Ihre Arbeit und wählen Sie dann „Trotzdem neu starten“. Alles, was nicht gespeichert ist, geht verloren.
restart-anyway = Trotzdem neu starten
restart-to-update = Neustart für Update
restart-to-update-body = Ein Camellia-Update ist bereit. Starten Sie neu, um die Installation abzuschließen.
restart-now = Jetzt neu starten
later = Später
app-updated = { $app } wurde aktualisiert
app-updated-body = { $app } öffnet sich beim nächsten Mal in der neuen Version.
apps-updated = { $count ->
        [one] { $count } App wurde aktualisiert
       *[other] { $count } Apps wurden aktualisiert
    }
apps-updated-body = { $apps } und { $last }. Sie öffnen sich beim nächsten Mal in der neuen Version.
