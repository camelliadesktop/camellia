// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §5.4: whose a component is, from its moniker alone.

/// The session's moniker under session_manager.
pub const SESSION: &str = "core/session-manager/session:session";

/// The user layer (U4), created at login.
const USER_LAYER: &str = "core/session-manager/session:session/user:session/";

/// The user layer's collections that hold applications, each child named by
/// its app id (P1a; F8: an app's applet in `#applets` carries its app's id).
pub const APP_COLLECTIONS: [&str; 3] = ["elements", "files_app", "applets"];

/// Whose a component is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// A Camellia application (or a component it started), by app id.
    App(String),
    /// The desktop: the shell, its services, the user layer's own services.
    Session,
    /// Everything else: the platform.
    System,
}

impl Class {
    pub fn app_id(&self) -> Option<&str> {
        match self {
            Class::App(id) => Some(id),
            _ => None,
        }
    }
}

/// The class of `moniker` (`a/b:c/...`, with or without a leading `/`).
///
/// A child of an app's component (the browser's web engine) is that app's.
/// The id is the child's name as the app host gave it, every instance of an
/// app under the app's own (New Window); the app host's
/// `camellia.apps.AppControl` validates it again before acting on it.
pub fn classify(moniker: &str) -> Class {
    let moniker = moniker.strip_prefix('/').unwrap_or(moniker);
    if let Some(rest) = moniker.strip_prefix(USER_LAYER) {
        let child = rest.split('/').next().unwrap_or_default();
        if let Some((collection, name)) = child.split_once(':')
            && APP_COLLECTIONS.contains(&collection)
            && !name.is_empty()
        {
            return Class::App(camellia_apps::app_of(name).to_string());
        }
        return Class::Session;
    }
    match moniker.strip_prefix(SESSION) {
        Some("") => Class::Session,
        Some(rest) if rest.starts_with('/') => Class::Session,
        _ => Class::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Monikers as memory_monitor2 reported them on FEMU (m1 §10, M0.1).
    #[test]
    fn apps_by_their_collection_and_child_name() {
        assert_eq!(
            classify(
                "core/session-manager/session:session/user:session/\
                 elements:org.camelliadesktop.CosmicHello"
            ),
            Class::App("org.camelliadesktop.CosmicHello".into())
        );
        assert_eq!(
            classify(
                "/core/session-manager/session:session/user:session/\
                 files_app:org.camelliadesktop.Files"
            ),
            Class::App("org.camelliadesktop.Files".into())
        );
        assert_eq!(
            classify(
                "core/session-manager/session:session/user:session/\
                 files_app:org.camelliadesktop.Files.2"
            ),
            Class::App("org.camelliadesktop.Files".into())
        );
        // An applet shares its app's id; a child of an app is the app's.
        assert_eq!(
            classify(
                "core/session-manager/session:session/user:session/\
                 applets:org.camelliadesktop.TestApplet"
            )
            .app_id(),
            Some("org.camelliadesktop.TestApplet")
        );
        assert_eq!(
            classify(
                "core/session-manager/session:session/user:session/\
                 elements:org.camelliadesktop.Browser/web_engine:1"
            )
            .app_id(),
            Some("org.camelliadesktop.Browser")
        );
    }

    #[test]
    fn the_desktop_is_the_session_and_the_rest_the_system() {
        for session in [
            "core/session-manager/session:session",
            "core/session-manager/session:session/camellia_wm",
            "core/session-manager/session:session/camellia_wm/monitor:monitor",
            "core/session-manager/session:session/user:session",
            "core/session-manager/session:session/user:session/element_manager",
            "core/session-manager/session:session/user:session/camellia_files_service",
        ] {
            assert_eq!(classify(session), Class::Session, "{session}");
        }
        for system in [
            "core/session-manager",
            "core/session-manager/session:sessionx",
            "core/memory_monitor2",
            "bootstrap/fshost/fxfs",
            "",
            // A collection that is not an app collection, and an empty name.
            "core/elements:org.camelliadesktop.CosmicHello",
        ] {
            assert_eq!(classify(system), Class::System, "{system}");
        }
        assert_eq!(
            classify("core/session-manager/session:session/user:session/elements:"),
            Class::Session
        );
    }
}
