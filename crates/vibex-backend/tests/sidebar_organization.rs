//! The arrangement a shell reads and writes when it owns the runtime itself.
//!
//! A client with no Desktop attached persists the tree it was handed, and the
//! revision it echoes with its next change is the one the answer carried. That
//! makes the answer's revision load-bearing: if it is the revision from before
//! the change, the next change is refused as stale and the reader has to press
//! the same key twice — every time.
#![cfg(feature = "native")]

use std::sync::Arc;

use vibex_backend::{NativeBackend, SidebarBackend};
use vibex_core::{RemoteSidebarOrganizationMutation, RemoteSidebarOrganizationSnapshot};
use vibex_desktop_model::{SidebarFolderUiState, SidebarOrganizationView, UiStateStore};
use vibex_desktop_runtime::{DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};

fn folder_collapse(collapsed: bool) -> RemoteSidebarOrganizationMutation {
    RemoteSidebarOrganizationMutation::SetFolderCollapsed {
        folder_id: "folder-1".to_string(),
        collapsed,
    }
}

fn store_with_folder(runtime: &DesktopRuntime) -> UiStateStore {
    // An arrangement with something to fold: one folder, placed by hand the way
    // a Desktop drag would place it.
    let store = UiStateStore::new(runtime.ui_state_path());
    let mut ui_state = store.load_read_only().expect("a readable home").state;
    ui_state.sidebar.organization.folders.insert(
        "folder-1".to_string(),
        SidebarFolderUiState {
            name: "archive".to_string(),
            project_id: Some("project_test".to_string()),
            workspace_id: None,
            auto_archive_after_days: None,
        },
    );
    ui_state.sidebar.organization.placements.push(
        vibex_desktop_model::SidebarOrganizationPlacement {
            item: vibex_desktop_model::SidebarOrganizationItem::Folder("folder-1".to_string()),
            parent_folder_id: None,
        },
    );
    store.save(&ui_state).expect("the arrangement persists");
    store
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_is_answered_with_the_revision_the_next_one_is_checked_against() {
    let root = tempfile::tempdir().expect("a temp home");
    let runtime = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(root.path()))
        .await
        .expect("an isolated runtime starts");
    let backend = Arc::new(NativeBackend::new(runtime.clone()));
    store_with_folder(&runtime);

    let first: RemoteSidebarOrganizationSnapshot = backend
        .sidebar_organization()
        .await
        .expect("the arrangement is readable");

    // The key the reader pressed first: fold the folder.
    let answered = backend
        .mutate_sidebar_organization(folder_collapse(true), Some(first.revision))
        .await
        .expect("the first change is against the tree just read");
    let view = SidebarOrganizationView::from_remote(&answered);
    assert!(
        view.organization.collapsed_folder_ids.contains("folder-1"),
        "the change did not land in the answer"
    );
    // The fingerprint is the content, so folding a folder has to move it. A
    // client that echoes a revision from before its own change is refused as
    // stale — which is the "press twice" this test exists for.
    assert_ne!(
        view.revision, first.revision,
        "the answer carried the revision from before the change"
    );

    // What the client echoes next: the revision from that answer.
    let second = backend
        .mutate_sidebar_organization(folder_collapse(false), Some(view.revision))
        .await;
    assert!(
        second.is_ok(),
        "the answer carried a revision the next change was refused against: {:?}",
        second.err().map(|error| error.message)
    );
    let reopened =
        SidebarOrganizationView::from_remote(&second.expect("the second change was accepted"));
    assert!(
        !reopened
            .organization
            .collapsed_folder_ids
            .contains("folder-1"),
        "the second change did not land"
    );

    // And the check is not vacuous: another change moves the tree again, and
    // the revision from the tree before it is refused rather than applied to
    // something the reader was not looking at.
    let renamed = backend
        .mutate_sidebar_organization(
            RemoteSidebarOrganizationMutation::RenameFolder {
                folder_id: "folder-1".to_string(),
                name: "archive-2".to_string(),
            },
            Some(reopened.revision),
        )
        .await
        .expect("renaming the folder is legal");
    assert_eq!(
        SidebarOrganizationView::from_remote(&renamed)
            .organization
            .folders
            .get("folder-1")
            .map(|folder| folder.name.as_str()),
        Some("archive-2")
    );
    let stale = backend
        .mutate_sidebar_organization(folder_collapse(true), Some(view.revision))
        .await;
    assert!(stale.is_err(), "a revision from an older tree was accepted");
    runtime.shutdown().await.expect("the runtime shuts down");
}

// Unix permits atomically swapping a symlink while the runtime holds open
// database handles. Switching `database` from the real directory to a regular
// file blocks new connections without any TOCTOU window where a background
// startup task could recreate the directory via `create_dir_all`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn collapsing_sidebar_headings_does_not_query_sessions() {
    use vibex_core::RemoteSidebarOrganizationMutation as Mutation;

    let root = tempfile::tempdir().expect("a temp home");
    let real_database_dir = root.path().join("database-real");
    let blocker_file = root.path().join("database-blocker");
    let database_link = root.path().join("database");
    let swap_link = root.path().join("database-swap");
    std::fs::create_dir_all(&real_database_dir).unwrap();
    std::fs::write(&blocker_file, b"block new database connections").unwrap();
    std::os::unix::fs::symlink(&real_database_dir, &database_link).unwrap();

    let mut config = DesktopRuntimeConfig::isolated_test(root.path());
    config.database_path = database_link.join("vibex.db");
    let runtime = DesktopRuntime::start(config)
        .await
        .expect("an isolated runtime starts");
    let backend = NativeBackend::new(runtime.clone());
    let store = store_with_folder(&runtime);
    let mut ui_state = store.load_read_only().expect("a readable home").state;
    ui_state.sidebar.organization.groups.insert(
        "group-1".to_string(),
        vibex_desktop_model::SessionGroupUiState::new(
            "group",
            "project_test",
            "workspace_test",
            vec!["session_test".to_string()],
        ),
    );
    store.save(&ui_state).expect("the group persists");
    let mut snapshot = backend.sidebar_organization().await.unwrap();

    std::os::unix::fs::symlink(&blocker_file, &swap_link).unwrap();
    std::fs::rename(&swap_link, &database_link).unwrap();
    let database_error = runtime.agent().list_sessions(false).await.unwrap_err();

    for collapsed in [true, false] {
        for mutation in [
            folder_collapse(collapsed),
            Mutation::SetProjectCollapsed {
                project_id: "project_test".to_string(),
                collapsed,
            },
            Mutation::SetWorkspaceCollapsed {
                workspace_id: "workspace_test".to_string(),
                collapsed,
            },
            Mutation::SetGroupCollapsed {
                group_id: "group-1".to_string(),
                collapsed,
            },
        ] {
            let previous_revision = snapshot.revision;
            snapshot = backend
                .mutate_sidebar_organization(mutation, Some(previous_revision))
                .await
                .expect("folding must not read the session database");
            assert_eq!(snapshot, backend.sidebar_organization().await.unwrap());
        }
        for ids in [
            &snapshot.collapsed_folder_ids,
            &snapshot.collapsed_project_ids,
            &snapshot.collapsed_workspace_ids,
            &snapshot.collapsed_group_ids,
        ] {
            assert_eq!(ids.len(), usize::from(collapsed));
        }
    }

    // A fast fold still validates its target; session mutations still need
    // the authoritative membership lookup.
    let rejected = backend
        .mutate_sidebar_organization(
            Mutation::SetFolderCollapsed {
                folder_id: "missing-folder".to_string(),
                collapsed: true,
            },
            Some(snapshot.revision),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "remote_sidebar_organization_rejected");
    let pin_error = backend
        .mutate_sidebar_organization(
            Mutation::SetSessionPinned {
                session_id: "session_test".to_string(),
                pinned: true,
            },
            Some(snapshot.revision),
        )
        .await
        .unwrap_err();
    assert_eq!(pin_error.code, database_error.code);

    std::os::unix::fs::symlink(&real_database_dir, &swap_link).unwrap();
    std::fs::rename(&swap_link, &database_link).unwrap();
    runtime.shutdown().await.expect("the runtime shuts down");
}
