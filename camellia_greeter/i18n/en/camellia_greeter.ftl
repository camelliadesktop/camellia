# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Try again in { $count ->
        [one] { $count } second
       *[other] { $count } seconds
    }.
wait-minutes = Try again in { $count ->
        [one] { $count } minute
       *[other] { $count } minutes
    }.
power-failed = The computer could not restart or shut down.
accounts-unavailable = Accounts are not available. Try again shortly.
same-again = The same passphrase again
continue = Continue
passphrases-differ = The passphrases differ.
passphrase-good = A good passphrase.
checking = Checking...

setup-title = Welcome to Camellia
setup-body = Create the administrator account for this computer.
your-name = Your name
passphrase-new = Passphrase (12 characters or more)

recovery-key-title = Your recovery key
recovery-key-body = If you forget your passphrase, this key is the only way back into your files. Write it down and keep it somewhere safe. It is shown once.
recovery-key-saved = I have saved it
log-in-manually = Log in manually

choose-account = Choose an account
passphrase = Passphrase
other-account = Other account
forgot-passphrase = Forgot passphrase?
recover-body = Enter your recovery key and choose a new passphrase.
recovery-key = Recovery key
new-passphrase = New passphrase
back = Back

first-title = Welcome, { $name }
first-body = Choose your own passphrase. The one you were given stops working, and you will be shown your recovery key.
first-passphrase = Your passphrase (12 characters or more)
locked = This computer is locked.

shut-down-question = Shut down now?
cancel = Cancel
restart = Restart
shut-down = Shut Down
