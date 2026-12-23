# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

title = System Monitor
resources = Resources
apps = Apps
processes = Processes
not-available = Not available on this system: { $what }. This build does not give the System Monitor that information.
source-kernel = CPU and memory totals
source-tasks = CPU per component
source-attribution = memory per component
source-inspect = presents, graphics memory, disk and network
source-pressure = memory pressure

quit = Quit
force-quit-ask = Force Quit…
force-quit = Force Quit
cancel = Cancel
ok = OK
name = Name
cpu = CPU
memory = Memory
graphics = Graphics
presents = Presents/s
reading = Reading…
no-apps = No apps are running.
apps-note = Memory is each app's share of what its own processes use. Graphics is the buffers sysmem holds for it, and Presents/s how often its windows present a new picture. A web view's engine is a system component, listed under System on the Processes page. Quit asks the app to close, as its close button does.

quit-app = Quit app
search = Search
sort-by = Sort by
group-apps = Your apps
group-session = Session
group-system = System
processes-note = Each component's memory is its share of what it uses; its CPU is all its processes' together, as a share of the whole machine. Select a component to see its processes.

core = Core { $number }
apps-services = Apps and services
caches = Reclaimable caches
kernel = Kernel
compressed = Compressed
other = Other
memory-used = { $used } of { $total } used ({ $percent })
memory-pressure = Memory pressure:
disk = Disk
apps-system = Apps and system
system-data = System data
you = You
other-accounts = Other accounts
disk-free = { $free } free of { $total }
activity = Activity: { $reads } reads, { $writes } writes
activity-unknown = Activity: –
app-sizes = App sizes: Settings > Apps
network = Network

force-quit-question = Force Quit { $app }?
force-quit-body = { $app } ends now. Any unsaved work in it is lost.
declined = { $app } did not quit
declined-body = { $app } may have unsaved work, or may not be responding. Force Quit ends it now, and any unsaved work is lost.
quit-failed = Could not quit { $app }
force-quit-failed = Could not force quit { $app }
error-logged-out = Nobody is logged in.
error-failed = It could not be ended.
