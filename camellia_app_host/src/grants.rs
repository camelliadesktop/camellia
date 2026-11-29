// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7: an app's grants, routed to it when it is created
//! (documentation/p7_permissions.md §6). The store decides what is granted
//! (`camellia.apps.Grants`); this builds the dynamic offers and carries them
//! to element_manager in its reserved annotation (Camellia's patch,
//! `third_party_patches/element-manager-dynamic-offers.patch`).

use anyhow::{Context, Error};
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_element as felement;
use fidl_fuchsia_io as fio;

/// The patch's annotation key.
const NAMESPACE: &str = "element_manager";
const KEY: &str = "dynamic_offers";

/// The user layer's files service, sibling of `#elements`, whose
/// `user_root` holds the granted folders.
const FILES_SERVICE: &str = "camellia_files_service";
const USER_ROOT: &str = "user_root";

/// The dynamic offers `granted` makes (camellia_apps::permissions): a
/// folder from the files service, read-only or read-write; a platform
/// protocol or directory from the user layer's parent. Unknown names are
/// skipped; each capability is offered once.
pub fn offers(granted: &[String]) -> Vec<fdecl::Offer> {
    use camellia_apps::permissions::Grant;
    let parent = || Some(fdecl::Ref::Parent(fdecl::ParentRef {}));
    camellia_apps::permissions::grants_of(granted)
        .into_iter()
        .map(|g| match g {
            Grant::Folder { subdir, target, writable } => {
                fdecl::Offer::Directory(fdecl::OfferDirectory {
                    source: Some(fdecl::Ref::Child(fdecl::ChildRef {
                        name: FILES_SERVICE.to_string(),
                        collection: None,
                    })),
                    source_name: Some(USER_ROOT.to_string()),
                    target_name: Some(target.to_string()),
                    rights: Some(if *writable { fio::RW_STAR_DIR } else { fio::R_STAR_DIR }),
                    subdir: Some(subdir.to_string()),
                    dependency_type: Some(fdecl::DependencyType::Strong),
                    availability: Some(fdecl::Availability::Required),
                    ..Default::default()
                })
            }
            Grant::Protocol(name) => fdecl::Offer::Protocol(fdecl::OfferProtocol {
                source: parent(),
                source_name: Some(name.to_string()),
                target_name: Some(name.to_string()),
                dependency_type: Some(fdecl::DependencyType::Strong),
                availability: Some(fdecl::Availability::Required),
                ..Default::default()
            }),
            Grant::Directory(name) => fdecl::Offer::Directory(fdecl::OfferDirectory {
                source: parent(),
                source_name: Some(name.to_string()),
                target_name: Some(name.to_string()),
                rights: Some(fio::R_STAR_DIR),
                dependency_type: Some(fdecl::DependencyType::Strong),
                availability: Some(fdecl::Availability::Required),
                ..Default::default()
            }),
        })
        .collect()
}

/// The annotation carrying `offers` to element_manager.
pub fn annotation(offers: Vec<fdecl::Offer>) -> Result<felement::Annotation, Error> {
    let bytes = fidl::persist(&fdecl::Component { offers: Some(offers), ..Default::default() })
        .context("persisting the offers")?;
    let vmo = zx::Vmo::create(bytes.len() as u64).context("creating the VMO")?;
    vmo.write(&bytes, 0).context("writing the VMO")?;
    Ok(felement::Annotation {
        key: felement::AnnotationKey { namespace: NAMESPACE.to_string(), value: KEY.to_string() },
        value: felement::AnnotationValue::Buffer(fidl_fuchsia_mem::Buffer {
            vmo,
            size: bytes.len() as u64,
        }),
    })
}

/// Removes any grants annotation from a proposal the app host forwards
/// (`ffx session add`): only the app host grants. True if one was removed.
pub fn strip(spec: &mut felement::Spec) -> bool {
    let Some(annotations) = spec.annotations.as_mut() else { return false };
    let before = annotations.len();
    annotations.retain(|a| !(a.key.namespace == NAMESPACE && a.key.value == KEY));
    annotations.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_grant_is_a_read_only_folder_from_the_files_service() {
        let offers = offers(&["files.videos".to_string(), "camera".to_string()]);
        assert_eq!(offers.len(), 1, "unknown names are never offered");
        let fdecl::Offer::Directory(d) = &offers[0] else { panic!("a directory") };
        assert_eq!(
            d.source,
            Some(fdecl::Ref::Child(fdecl::ChildRef {
                name: FILES_SERVICE.into(),
                collection: None
            }))
        );
        assert_eq!(d.source_name.as_deref(), Some("user_root"));
        assert_eq!(d.target_name.as_deref(), Some("media_videos"));
        assert_eq!(d.subdir.as_deref(), Some("files/Videos"));
        assert_eq!(d.rights, Some(fio::R_STAR_DIR));
        assert_eq!(d.target, None, "a dynamic offer names no target");
    }

    #[test]
    fn write_is_read_write_and_network_comes_from_the_parent() {
        let offers = offers(&["files.music.write".to_string(), "network".to_string()]);
        assert_eq!(offers.len(), 5);
        let fdecl::Offer::Directory(music) = &offers[0] else { panic!("a directory") };
        assert_eq!(music.rights, Some(fio::RW_STAR_DIR));
        let fdecl::Offer::Protocol(socket) = &offers[1] else { panic!("a protocol") };
        assert_eq!(socket.source, Some(fdecl::Ref::Parent(fdecl::ParentRef {})));
        assert_eq!(socket.source_name.as_deref(), Some("fuchsia.posix.socket.Provider"));
        assert_eq!(socket.target, None);
        let fdecl::Offer::Protocol(ifaces) = &offers[3] else { panic!("a protocol") };
        assert_eq!(ifaces.source, Some(fdecl::Ref::Parent(fdecl::ParentRef {})));
        assert_eq!(ifaces.source_name.as_deref(), Some("fuchsia.net.interfaces.State"));
        assert_eq!(ifaces.target, None);
        let fdecl::Offer::Directory(certs) = &offers[4] else { panic!("a directory") };
        assert_eq!(certs.source_name.as_deref(), Some("root-ssl-certificates"));
        assert_eq!(certs.rights, Some(fio::R_STAR_DIR));
    }

    #[fuchsia::test]
    fn the_annotation_round_trips() {
        let sent = offers(&["files.music".to_string()]);
        let a = annotation(sent.clone()).unwrap();
        let felement::AnnotationValue::Buffer(buffer) = a.value else { panic!("a buffer") };
        let mut bytes = vec![0; buffer.size as usize];
        buffer.vmo.read(&mut bytes, 0).unwrap();
        let decl: fdecl::Component = fidl::unpersist(&bytes).unwrap();
        assert_eq!(decl.offers, Some(sent));
    }

    #[fuchsia::test]
    fn a_forwarded_proposal_loses_its_grants() {
        let text = |ns: &str, k: &str| felement::Annotation {
            key: felement::AnnotationKey { namespace: ns.into(), value: k.into() },
            value: felement::AnnotationValue::Text("x".into()),
        };
        let mut spec = felement::Spec {
            annotations: Some(vec![
                text("camellia", "title"),
                annotation(offers(&["files.music".into()])).unwrap(),
            ]),
            ..Default::default()
        };
        assert!(strip(&mut spec));
        assert_eq!(spec.annotations.as_ref().unwrap().len(), 1);
        assert!(!strip(&mut spec));
    }
}
