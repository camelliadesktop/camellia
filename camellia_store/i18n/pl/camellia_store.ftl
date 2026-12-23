# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

store = Sklep
disk-low = Dysk prawie pełny
disk-low-body = Pozostało { $left }. Usuń niepotrzebne aplikacje lub pliki w Ustawienia > Aplikacje albo w Plikach.
disk-full = Dysk pełny
disk-full-body = Pozostało tylko { $left }: nie można instalować ani aktualizować aplikacji. Usuń niepotrzebne aplikacje lub pliki w Ustawienia > Aplikacje albo w Plikach.
apps-open = Niektóre aplikacje się nie zamknęły
apps-open-body = Zapisz w nich swoją pracę, a potem wybierz „Uruchom ponownie mimo to”. Wszystko, co niezapisane, zostanie utracone.
restart-anyway = Uruchom ponownie mimo to
restart-to-update = Uruchom ponownie, aby zaktualizować
restart-to-update-body = Aktualizacja Camellia jest gotowa. Uruchom ponownie, aby dokończyć instalację.
restart-now = Uruchom ponownie teraz
later = Później
app-updated = Zaktualizowano: { $app }
app-updated-body = { $app } otworzy się następnym razem w nowej wersji.
apps-updated = { $count ->
        [one] Zaktualizowano { $count } aplikację
        [few] Zaktualizowano { $count } aplikacje
       *[other] Zaktualizowano { $count } aplikacji
    }
apps-updated-body = { $apps } i { $last }. Następnym razem otworzą się w nowej wersji.
