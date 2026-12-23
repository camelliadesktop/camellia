// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! M1 (documentation/m1_system_monitor.md §5.7): the store's free-space
//! check. It reads `QueryFilesystem` on the logged-in account's volume
//! (its `UserState.store` directory: Fxfs answers a volume without a limit
//! with the disk's totals, and a limited one with its own), or on the
//! store's own `/data` with nobody logged in; on the update timer and
//! before each install, update and system update. The levels and the
//! words are `space.rs`'s.

use super::*;
use crate::apps_service::USER_STATE;
use crate::space::{self, Level};
use camellia_l10n::fl;
use fidl_camellia_notifications as fnotify;

/// The store's own data, read with nobody logged in.
const DATA: &str = "/data";

/// What the check keeps between readings.
pub(crate) struct DiskSpace {
    pub level: Cell<Level>,
    /// The level the user was last told of (`space::told_after`): behind
    /// `level` while a notification is owed.
    told: Cell<Level>,
    /// The notification it last posted, while one is up.
    notice: Cell<Option<u32>>,
    /// One check (or reset) at a time: each awaits between reading and
    /// recording the notice, and a reset in between would miss it.
    checking: Mutex<()>,
    /// `SimulateFreeSpace`'s reading, for tests.
    pub simulated: Cell<Option<u64>>,
    /// One connection for every notification: only the connection that
    /// posted one may close it.
    notifier: RefCell<Option<fnotify::NotifierProxy>>,
    free_bytes: fuchsia_inspect::UintProperty,
    total_bytes: fuchsia_inspect::UintProperty,
    level_inspect: fuchsia_inspect::StringProperty,
    _node: fuchsia_inspect::Node,
}

impl DiskSpace {
    pub fn new(root: &fuchsia_inspect::Node) -> Self {
        let node = root.create_child("disk_space");
        DiskSpace {
            level: Cell::new(Level::Ok),
            told: Cell::new(Level::Ok),
            notice: Cell::new(None),
            checking: Mutex::new(()),
            simulated: Cell::new(None),
            notifier: RefCell::new(None),
            free_bytes: node.create_uint("free_bytes", 0),
            total_bytes: node.create_uint("total_bytes", 0),
            level_inspect: node.create_string("level", Level::Ok.name()),
            _node: node,
        }
    }

    fn notifier(&self) -> Result<fnotify::NotifierProxy, Error> {
        if let Some(n) = self.notifier.borrow().as_ref() {
            return Ok(n.clone());
        }
        let n = connect_to_protocol::<fnotify::NotifierMarker>()?;
        *self.notifier.borrow_mut() = Some(n.clone());
        Ok(n)
    }

    /// After the connection failed (the notifications service restarted):
    /// the next notification goes on a new one, and the notice posted on
    /// the old one is no longer this store's to replace or close.
    fn forget_notifier(&self) {
        *self.notifier.borrow_mut() = None;
        self.notice.set(None);
    }
}

/// `(total, free)` of the filesystem behind `path`.
async fn query(path: &str) -> Result<(u64, u64), Error> {
    let dir = fuchsia_fs::directory::open_in_namespace(path, fio::PERM_READABLE)?;
    let (status, info) = dir.query_filesystem().await.context("QueryFilesystem")?;
    zx::Status::ok(status).with_context(|| format!("QueryFilesystem on {path}"))?;
    let info = info.ok_or_else(|| anyhow::anyhow!("QueryFilesystem on {path}: no answer"))?;
    Ok((info.total_bytes, info.total_bytes.saturating_sub(info.used_bytes)))
}

impl Store {
    /// The real `(total, free)`: the account's volume, else `/data`.
    async fn read_disk_space(&self) -> Result<(u64, u64), Error> {
        if self.current_account().is_some() {
            match query(USER_STATE).await {
                Ok(reading) => return Ok(reading),
                Err(e) => log::warn!("M1: the account's volume: {e:#}; reading {DATA}"),
            }
        }
        query(DATA).await
    }

    /// One check: read, move the level, and notify (or withdraw the
    /// notification) on a crossing.
    pub(crate) async fn check_disk_space(&self) -> Result<fapps::DiskSpace, Error> {
        let space = &self.disk_space;
        let _one_at_a_time = space.checking.lock().await;
        let (total, real_free) = self.read_disk_space().await?;
        let free = space.simulated.get().unwrap_or(real_free);
        let previous = space.level.get();
        let level = space::next(previous, free, total);
        space.level.set(level);
        space.free_bytes.set(free);
        space.total_bytes.set(total);
        space.level_inspect.set(level.name());
        if level != previous {
            log::info!(
                "M1: disk space {} -> {} ({} MiB free of {})",
                previous.name(),
                level.name(),
                free >> 20,
                total >> 20
            );
        }
        let told = space.told.get();
        let mut sent = false;
        if let Some((summary, body)) = space::notification(told, level, free) {
            match self.notify_disk_space(summary, body, level).await {
                Ok(()) => sent = true,
                Err(e) => log::warn!("M1: notifying low disk space (again next check): {e:#}"),
            }
        } else if level == Level::Ok {
            self.withdraw_disk_space_notice().await;
        }
        space.told.set(space::told_after(told, level, sent));
        Ok(fapps::DiskSpace {
            total_bytes: total,
            free_bytes: free,
            level: match level {
                Level::Ok => fapps::DiskSpaceLevel::Ok,
                Level::Low => fapps::DiskSpaceLevel::Low,
                Level::Critical => fapps::DiskSpaceLevel::Critical,
            },
            simulated: space.simulated.get().is_some(),
        })
    }

    async fn notify_disk_space(
        &self,
        summary: String,
        body: String,
        level: Level,
    ) -> Result<(), Error> {
        let notification = |replaces_id| fnotify::Notification {
            summary: Some(summary.clone()),
            body: Some(body.clone()),
            app_name: Some(fl!("store")),
            app_icon: Some("drive-harddisk-symbolic".into()),
            urgency: Some(if level == Level::Critical {
                fnotify::Urgency::Critical
            } else {
                fnotify::Urgency::Normal
            }),
            replaces_id,
            ..Default::default()
        };
        let space = &self.disk_space;
        let answer = match space.notifier()?.notify(&notification(space.notice.get())).await {
            Ok(answer) => answer,
            // The connection is gone: once more, on a new one.
            Err(e) => {
                log::warn!("M1: the notifications connection failed ({e:?}); reconnecting");
                space.forget_notifier();
                match space.notifier()?.notify(&notification(None)).await {
                    Ok(answer) => answer,
                    Err(e) => {
                        space.forget_notifier();
                        return Err(e).context("Notify");
                    }
                }
            }
        };
        let id = answer.map_err(|e| anyhow::anyhow!("Notify: {e:?}"))?;
        space.notice.set(Some(id));
        Ok(())
    }

    /// Takes down the last notification, if one is up.
    async fn withdraw_disk_space_notice(&self) {
        let Some(id) = self.disk_space.notice.take() else { return };
        match self.disk_space.notifier() {
            Ok(notifier) => {
                if let Err(e) = notifier.close(id).await {
                    log::warn!("M1: withdrawing the disk space notification: {e:?}");
                    self.disk_space.forget_notifier();
                }
            }
            Err(e) => log::warn!("M1: withdrawing the disk space notification: {e:#}"),
        }
    }

    /// At an account change: the next check starts from ok for the new
    /// account (whose volume it now reads), and tells it once if low.
    pub(crate) async fn reset_disk_space(&self) {
        let _one_at_a_time = self.disk_space.checking.lock().await;
        self.disk_space.level.set(Level::Ok);
        self.disk_space.told.set(Level::Ok);
        self.disk_space.level_inspect.set(Level::Ok.name());
        self.withdraw_disk_space_notice().await;
    }

    /// The timer's check, logged.
    pub(crate) async fn check_disk_space_logged(&self) {
        if let Err(e) = self.check_disk_space().await {
            log::warn!("M1: checking free space: {e:#}");
        }
    }

    /// Before fetching anything: refused (`NO_SPACE`) below critical. A
    /// reading that fails lets the install go on (logged): it is a warning,
    /// not a lock.
    pub(crate) async fn refuse_if_disk_full(&self) -> Result<(), fapps::InstallError> {
        match self.check_disk_space().await {
            Ok(s) if space::refuses(s.free_bytes, s.total_bytes) => {
                log::warn!("M1: refused: {} MiB free", s.free_bytes >> 20);
                Err(fapps::InstallError::NoSpace)
            }
            Ok(_) => Ok(()),
            Err(e) => {
                log::warn!("M1: free space unknown ({e:#}); installing anyway");
                Ok(())
            }
        }
    }
}
