// Copyright 2026 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/graph/thread_priority.h"

#include <fuchsia/scheduler/cpp/fidl.h>
#include <lib/fdio/directory.h>
#include <lib/syslog/cpp/macros.h>

namespace media_player {
namespace {

constexpr char kServicePathPrefix[] = "/svc/";
constexpr char kRoleName[] = "fuchsia.media.video.decode";

}  // namespace

// static
zx_status_t ThreadPriority::SetToHigh(zx::thread* thread) {
  zx::channel server_channel, client_channel;
  zx_status_t status = zx::channel::create(0u, &server_channel, &client_channel);
  if (status != ZX_OK) {
    FX_PLOGS(ERROR, status) << "Failed to create a channel pair";
    return status;
  }

  status = fdio_service_connect(
      (std::string(kServicePathPrefix) + fuchsia::scheduler::RoleManager::Name_).c_str(),
      server_channel.release());
  if (status != ZX_OK) {
    FX_PLOGS(ERROR, status) << "Failed to connect to fuchsia.scheduler.RoleManager";
    return status;
  }

  fuchsia::scheduler::RoleManager_SyncProxy provider(std::move(client_channel));

  zx::thread target_thread;
  if (thread) {
    status = thread->duplicate(ZX_RIGHT_SAME_RIGHTS, &target_thread);
  } else {
    status = zx::thread::self()->duplicate(ZX_RIGHT_SAME_RIGHTS, &target_thread);
  }
  if (status != ZX_OK) {
    FX_PLOGS(ERROR, status) << "Failed to duplicate thread handle";
    return status;
  }

  fuchsia::scheduler::RoleTarget target;
  target.set_thread(std::move(target_thread));

  fuchsia::scheduler::RoleName role_name;
  role_name.role = kRoleName;

  fuchsia::scheduler::RoleManagerSetRoleRequest request;
  request.set_target(std::move(target));
  request.set_role(std::move(role_name));

  fuchsia::scheduler::RoleManager_SetRole_Result result;
  status = provider.SetRole(std::move(request), &result);

  if (status != ZX_OK) {
    FX_PLOGS(WARNING, status)
        << "Failed to call fuchsia.scheduler.RoleManager::SetRole (normal in tests)";
    return status;
  }

  if (result.is_err()) {
    FX_PLOGS(WARNING, result.err()) << "fuchsia.scheduler.RoleManager::SetRole returned error";
    return result.err();
  }

  return ZX_OK;
}

}  // namespace media_player
