# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Spróbuj ponownie za { $count ->
        [one] { $count } sekundę
        [few] { $count } sekundy
       *[other] { $count } sekund
    }.
wait-minutes = Spróbuj ponownie za { $count ->
        [one] { $count } minutę
        [few] { $count } minuty
       *[other] { $count } minut
    }.
power-failed = Nie udało się uruchomić ponownie ani wyłączyć komputera.
accounts-unavailable = Konta są niedostępne. Spróbuj ponownie za chwilę.
same-again = To samo hasło jeszcze raz
continue = Dalej
passphrases-differ = Hasła się różnią.
passphrase-good = Dobre hasło.
checking = Sprawdzanie...
setup-title = Witamy w Camellia
setup-body = Utwórz konto administratora tego komputera.
your-name = Twoje imię
passphrase-new = Hasło (co najmniej 12 znaków)
recovery-key-title = Twój klucz odzyskiwania
recovery-key-body = Jeśli zapomnisz hasła, ten klucz to jedyny sposób na odzyskanie plików. Zapisz go i przechowuj w bezpiecznym miejscu. Jest pokazywany tylko raz.
recovery-key-saved = Klucz zapisany
log-in-manually = Zaloguj się ręcznie
choose-account = Wybierz konto
passphrase = Hasło
other-account = Inne konto
forgot-passphrase = Nie pamiętasz hasła?
recover-body = Wpisz klucz odzyskiwania i wybierz nowe hasło.
recovery-key = Klucz odzyskiwania
new-passphrase = Nowe hasło
back = Wstecz
first-title = Witaj, { $name }
first-body = Wybierz własne hasło. Otrzymane hasło przestanie działać, a na ekranie pojawi się Twój klucz odzyskiwania.
first-passphrase = Twoje hasło (co najmniej 12 znaków)
locked = Ten komputer jest zablokowany.
shut-down-question = Wyłączyć teraz?
cancel = Anuluj
restart = Uruchom ponownie
shut-down = Wyłącz
