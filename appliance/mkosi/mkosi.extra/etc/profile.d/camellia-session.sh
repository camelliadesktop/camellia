# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

# H0d (decision 7): the `camellia` user's login on tty1 starts a bare Xorg
# with only the launcher; no window manager, so AEMU's window has no
# decorations. -nocursor: Camellia draws its own pointer. First, when the
# machine is offline, the console asks for a network (nmtui). When X ends
# because the stick is full (the launcher's marker), the console says so and
# offers to power off; otherwise (the launcher gave up) it is left at a shell.
if [ "$(id -un)" = camellia ] && [ "$(tty)" = /dev/tty1 ] && [ -z "$DISPLAY" ]; then
  camellia-network-prompt
  startx /usr/lib/camellia/xsession -- -nocursor -nolisten tcp
  if [ -f "${XDG_RUNTIME_DIR:-/tmp}/camellia/disk-full" ]; then
    clear
    cat <<'END'

  Camellia has stopped: the USB stick is full.

  Camellia keeps its accounts and files in a disk image on this stick, and
  that image could not grow any further. Camellia was paused when the stick
  filled and has been closed; what it saved before then is kept, but work
  from the last moments may be lost.

  Restarting will fill the stick again. To keep going, write the appliance
  image to a larger stick: 16 GB or more is recommended (32 GB leaves
  Camellia all the room it can use). Writing a stick erases what is on it.
  Try Camellia, in the boot menu, still works on this stick.

END
    printf '  Press Enter to turn the computer off. '
    read -r _
    systemctl poweroff
  fi
  echo "Camellia stopped; its log: journalctl -t camellia-launch"
fi
