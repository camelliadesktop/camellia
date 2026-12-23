# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

# The notifications of the store service. "Store" is who sends them.
store = Store
disk-low = Disk almost full
disk-low-body = { $left } left. Remove apps or files you do not need in Settings > Apps or Files.
disk-full = Disk full
disk-full-body = Only { $left } left: apps cannot be installed or updated. Remove apps or files you do not need in Settings > Apps or Files.
apps-open = Some apps did not close
apps-open-body = Save your work in them, then choose Restart anyway. Anything still unsaved is lost.
restart-anyway = Restart anyway
restart-to-update = Restart to update
restart-to-update-body = A Camellia update is ready. Restart to finish installing it.
restart-now = Restart now
later = Later
app-updated = { $app } was updated
app-updated-body = { $app } opens in its new version next time.
apps-updated = { $count ->
        [one] { $count } app was updated
       *[other] { $count } apps were updated
    }
apps-updated-body = { $apps } and { $last }. They open in their new version next time.
