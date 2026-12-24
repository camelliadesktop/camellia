// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7: the permissions an app can declare, the single authoring point
//! (documentation/p7_permissions.md §4, p7b_apps_and_grants.md §1). A
//! permission is one or more capabilities routed to one app instance when it
//! starts, as dynamic offers.

/// One capability a permission routes to the app.
#[derive(Debug, PartialEq, Eq)]
pub enum Grant {
    /// A folder of the user's files (`files/Music`), from the files
    /// service's `user_root`, as the directory `target` the app uses.
    Folder { subdir: &'static str, target: &'static str, writable: bool },
    /// A platform protocol, from the user layer's parent, same name.
    Protocol(&'static str),
    /// A platform directory, read-only, from the user layer's parent.
    Directory(&'static str),
}

/// One permission: its name in `app.ron`, what the user is shown, and what
/// it routes.
#[derive(Debug, PartialEq, Eq)]
pub struct Permission {
    pub name: &'static str,
    /// "Read your Music": shown in the Store and in Settings.
    pub title: &'static str,
    pub grants: &'static [Grant],
}

/// W3a: not a permission but a declaration: an app whose `app.ron` says
/// `render: "gpu"` or `"cpu+gpu"` is granted this without being asked
/// (camellia_store adds it to the app's grants), and no other app has the
/// Vulkan loader. Not in [`ALL`], so no `app.ron` can declare it as a
/// permission and no Store or Settings page shows it.
pub const RENDER_GPU: &str = "render.gpu";

const VULKAN: [Grant; 1] = [Grant::Protocol("fuchsia.vulkan.loader.Loader")];

/// Grants that come from a declaration rather than consent.
const DECLARED: &[Permission] =
    &[Permission { name: RENDER_GPU, title: "Draw with the graphics processor", grants: &VULKAN }];

/// The permission that lets an app use the network. `app.ron`'s
/// `privacy.network` must agree with declaring it.
pub const NETWORK: &str = "network";

/// F8: the consent to show the app's applet in the panel. Grants no
/// capability: the app host refuses `EmbedApplet` without it.
pub const PANEL_APPLET: &str = "panel.applet";

/// BR1: running web pages in an embedded web engine
/// (documentation/br1_camellia_browser.md §4). Executable memory for the
/// engine's JavaScript (the security policy also names the one app it may
/// reach), and pointer injection into the page the app embeds (only into
/// views below its own).
pub const WEB_CONTENT: &str = "web.content";

const fn folder(subdir: &'static str, target: &'static str, writable: bool) -> [Grant; 1] {
    [Grant::Folder { subdir, target, writable }]
}

const MUSIC: [Grant; 1] = folder("files/Music", "media_music", false);
const MUSIC_RW: [Grant; 1] = folder("files/Music", "media_music", true);
const PICTURES: [Grant; 1] = folder("files/Pictures", "media_pictures", false);
const PICTURES_RW: [Grant; 1] = folder("files/Pictures", "media_pictures", true);
const VIDEOS: [Grant; 1] = folder("files/Videos", "media_videos", false);
const VIDEOS_RW: [Grant; 1] = folder("files/Videos", "media_videos", true);
const WEB: [Grant; 8] = [
    Grant::Protocol("fuchsia.buildinfo.Provider"),
    Grant::Protocol("fuchsia.device.NameProvider"),
    Grant::Protocol("fuchsia.kernel.VmexResource"),
    Grant::Protocol("fuchsia.memorypressure.Provider"),
    Grant::Protocol("fuchsia.process.Launcher"),
    Grant::Protocol("fuchsia.scheduler.RoleManager"),
    Grant::Protocol("fuchsia.ui.pointerinjector.Registry"),
    Grant::Protocol("fuchsia.web.ContextProvider"),
];
const NET: [Grant; 4] = [
    Grant::Protocol("fuchsia.posix.socket.Provider"),
    Grant::Protocol("fuchsia.net.name.Lookup"),
    Grant::Protocol("fuchsia.net.interfaces.State"),
    Grant::Directory("root-ssl-certificates"),
];

/// Every permission there is. A name not here is refused by `app.ron`
/// validation and never granted.
pub const ALL: &[Permission] = &[
    Permission { name: "files.music", title: "Read your Music", grants: &MUSIC },
    Permission {
        name: "files.music.write",
        title: "Read and change your Music",
        grants: &MUSIC_RW,
    },
    Permission { name: "files.pictures", title: "Read your Pictures", grants: &PICTURES },
    Permission {
        name: "files.pictures.write",
        title: "Read and change your Pictures",
        grants: &PICTURES_RW,
    },
    Permission { name: "files.videos", title: "Read your Videos", grants: &VIDEOS },
    Permission {
        name: "files.videos.write",
        title: "Read and change your Videos",
        grants: &VIDEOS_RW,
    },
    Permission { name: NETWORK, title: "Connect to the internet", grants: &NET },
    Permission { name: PANEL_APPLET, title: "Show an applet in the panel", grants: &[] },
    Permission { name: WEB_CONTENT, title: "Show web pages and run their code", grants: &WEB },
];

/// The permission called `name`.
pub fn get(name: &str) -> Option<&'static Permission> {
    ALL.iter().find(|p| p.name == name)
}

/// The capabilities `granted` routes, each once: a folder granted both read
/// and read-write is offered read-write (two offers of one name would make
/// the app's creation fail).
pub fn grants_of(granted: &[String]) -> Vec<&'static Grant> {
    let mut out: Vec<&'static Grant> = Vec::new();
    let lookup = |n: &String| get(n).or_else(|| DECLARED.iter().find(|p| p.name == n.as_str()));
    for g in granted.iter().filter_map(lookup).flat_map(|p| p.grants.iter()) {
        match g {
            Grant::Folder { target, writable, .. } => {
                match out
                    .iter()
                    .position(|o| matches!(o, Grant::Folder { target: t, .. } if t == target))
                {
                    Some(i) => {
                        if *writable {
                            out[i] = g;
                        }
                    }
                    None => out.push(g),
                }
            }
            other => {
                if !out.contains(&other) {
                    out.push(other);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEDIA_READ: &str = include_str!("../../camellia_files_service/meta/media_read.shard.cml");
    const MEDIA_WRITE: &str =
        include_str!("../../camellia_files_service/meta/media_write.shard.cml");

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn render_gpu_routes_the_vulkan_loader_and_is_no_permission() {
        assert_eq!(get(RENDER_GPU), None, "never a consent permission");
        assert_eq!(
            grants_of(&names(&[RENDER_GPU, "network"]))[0],
            &Grant::Protocol("fuchsia.vulkan.loader.Loader")
        );
        assert_eq!(grants_of(&names(&[RENDER_GPU, RENDER_GPU])).len(), 1);
    }

    #[test]
    fn names_are_unique_and_found() {
        for p in ALL {
            assert_eq!(get(p.name), Some(p));
            assert_eq!(ALL.iter().filter(|q| q.name == p.name).count(), 1);
            // F8: `panel.applet` is consent alone (the app host checks it);
            // every other permission routes something.
            assert_eq!(p.grants.is_empty(), p.name == PANEL_APPLET, "{}", p.name);
        }
        assert_eq!(get("media.read"), None);
    }

    #[test]
    fn every_folder_is_one_apps_use_with_the_right_rights() {
        for p in ALL {
            for g in p.grants {
                if let Grant::Folder { subdir, target, writable } = g {
                    let decl = format!("directory: \"{target}\"");
                    assert!(MEDIA_READ.contains(&decl) && MEDIA_WRITE.contains(&decl), "{target}");
                    assert!(subdir.starts_with("files/") && !subdir.contains(".."));
                    assert_eq!(*writable, p.name.ends_with(".write"), "{}", p.name);
                }
            }
        }
        assert!(MEDIA_WRITE.contains("rw*") && !MEDIA_READ.contains("rw*"));
    }

    #[test]
    fn web_content_grants_web_engine_and_page_input_only() {
        let web_grants = grants_of(&names(&[WEB_CONTENT]));
        assert_eq!(
            web_grants,
            vec![
                &Grant::Protocol("fuchsia.buildinfo.Provider"),
                &Grant::Protocol("fuchsia.device.NameProvider"),
                &Grant::Protocol("fuchsia.kernel.VmexResource"),
                &Grant::Protocol("fuchsia.memorypressure.Provider"),
                &Grant::Protocol("fuchsia.process.Launcher"),
                &Grant::Protocol("fuchsia.scheduler.RoleManager"),
                &Grant::Protocol("fuchsia.ui.pointerinjector.Registry"),
                &Grant::Protocol("fuchsia.web.ContextProvider"),
            ]
        );
        // Nothing else routes any web.content capability.
        for p in ALL.iter().filter(|p| p.name != WEB_CONTENT) {
            for g in p.grants {
                assert!(!web_grants.contains(&g), "{} grants {:?}", p.name, g);
            }
        }
    }

    #[test]
    fn write_wins_over_read_and_nothing_is_offered_twice() {
        let g = grants_of(&names(&[
            "files.music",
            "files.music.write",
            "files.videos",
            "network",
            "network",
        ]));
        assert_eq!(
            g,
            vec![
                &Grant::Folder { subdir: "files/Music", target: "media_music", writable: true },
                &Grant::Folder { subdir: "files/Videos", target: "media_videos", writable: false },
                &Grant::Protocol("fuchsia.posix.socket.Provider"),
                &Grant::Protocol("fuchsia.net.name.Lookup"),
                &Grant::Protocol("fuchsia.net.interfaces.State"),
                &Grant::Directory("root-ssl-certificates"),
            ]
        );
        assert!(grants_of(&names(&["nope"])).is_empty());
    }

    /// P7c: a folder declared `.write` is used read-write, one declared read
    /// is used read-only: each bundled app's `app.ron` against its manifest's
    /// media shard (a read-write use of a read-only grant would not route).
    #[test]
    fn every_bundled_app_uses_its_folders_as_it_declares_them() {
        let apps = [
            (
                include_str!("../../camellia_browser/app.ron"),
                include_str!("../../camellia_browser/meta/camellia_browser.shard.cml"),
            ),
            (
                include_str!("../../camellia_browser/gpu_app.ron"),
                include_str!("../../camellia_browser/meta/camellia_browser_gpu.cml"),
            ),
            (
                include_str!("../../camellia_calculator/app.ron"),
                include_str!("../../camellia_calculator/meta/camellia_calculator.cml"),
            ),
            (
                include_str!("../../camellia_edit/app.ron"),
                include_str!("../../camellia_edit/meta/camellia_edit.cml"),
            ),
            (
                include_str!("../../camellia_files/app.ron"),
                include_str!("../../camellia_files/meta/camellia_files.cml"),
            ),
            (
                include_str!("../../camellia_play/app.ron"),
                include_str!("../../camellia_play/meta/camellia_play.cml"),
            ),
            (
                include_str!("../../cosmic_gallery_app/app.ron"),
                include_str!("../../cosmic_gallery_app/meta/cosmic_gallery_app.cml"),
            ),
            (
                include_str!("../../cosmic_gallery_app/gpu_app.ron"),
                include_str!("../../cosmic_gallery_app/meta/cosmic_gallery_gpu_app.cml"),
            ),
            (
                include_str!("../../cosmic_hello_app/app.ron"),
                include_str!("../../cosmic_hello_app/meta/cosmic_hello_app.cml"),
            ),
            (
                include_str!("../../cosmic_multi_window_app/app.ron"),
                include_str!("../../cosmic_multi_window_app/meta/cosmic_multi_window_app.cml"),
            ),
            (
                include_str!("../../cosmic_multi_window_app/gpu_app.ron"),
                include_str!("../../cosmic_multi_window_app/meta/cosmic_multi_window_gpu_app.cml"),
            ),
            (
                include_str!("../../hello_world_app/app.ron"),
                include_str!("../../hello_world_app/meta/hello_world_app.cml"),
            ),
        ];
        for (app_ron, cml) in apps {
            let m = crate::metadata::parse_metadata(app_ron).unwrap();
            // W3a: an app uses the Vulkan loader exactly when it declares a
            // GPU render backend, which is what routes it the loader.
            let uses_vulkan_shard = cml.contains("vulkan/client.shard.cml")
                || cml.contains("context_provider_create_with_vulkan.shard.cml");
            assert_eq!(uses_vulkan_shard, m.uses_gpu(), "{}: render vs Vulkan use", m.id);
            let writes = m
                .permissions
                .iter()
                .any(|p| p.name.starts_with("files.") && p.name.ends_with(".write"));
            assert_eq!(
                cml.contains("media_write.shard.cml"),
                writes,
                "{}: media_write.shard.cml",
                m.id
            );
            if writes {
                assert!(
                    !cml.contains("/user_files.shard.cml"),
                    "{}: read-only media uses as well",
                    m.id
                );
            }
        }
    }
}
