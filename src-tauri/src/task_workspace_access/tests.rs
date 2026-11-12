use super::*;

struct Fixture {
    db: crate::db::Db,
    root: std::path::PathBuf,
    source: String,
    target: String,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("ccgui-task-access-{}", uuid::Uuid::new_v4()));
        let source = root.join("source").to_string_lossy().into_owned();
        let target = root.join("target").to_string_lossy().into_owned();
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let db = crate::db::Db::open_in_memory().unwrap();
        for (id, path) in [("source", &source), ("target", &target)] {
            db.0.lock()
                .execute(
                    "INSERT INTO workspaces(id,path,name) VALUES(?1,?2,?1)",
                    params![id, path],
                )
                .unwrap();
        }
        Self {
            db,
            root,
            source,
            target,
        }
    }
    fn request(&self) -> GrantRequest {
        GrantRequest {
            parent_workspace_id: "source".into(),
            target_workspace_id: "target".into(),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn external_targets_require_an_exact_directional_grant_and_revocation_keeps_records_separate() {
    let f = Fixture::new();
    let conn = f.db.0.lock();
    assert!(authorize(&conn, &[], &f.source, &f.target).is_err());
    let value = prepare(&conn, &[], &f.request()).unwrap();
    assert!(
        load(&conn).unwrap().is_empty(),
        "preparing/confirmation cancellation grants nothing"
    );
    commit(&conn, &[], &value).unwrap();
    assert!(authorize(&conn, &[], &f.source, &f.target).is_ok());
    assert!(authorize(&conn, &[], &f.target, &f.source).is_err());
    assert_eq!(catalog(&conn, &[]).unwrap().grants.len(), 1);
    let again = prepare(&conn, &[], &f.request()).unwrap();
    commit(&conn, &[], &again).unwrap();
    assert_eq!(
        load(&conn).unwrap().len(),
        1,
        "repeated explicit grant keeps one pair"
    );
    conn.execute("DELETE FROM plugin_kv WHERE plugin_id=?1", [NAMESPACE])
        .unwrap();
    assert!(authorize(&conn, &[], &f.source, &f.target).is_err());
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM workspaces", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn reference_members_and_registered_descendants_cannot_be_granted() {
    let f = Fixture::new();
    let mut conn = f.db.0.lock();
    crate::workspace_projects::save_inner(
        &mut conn,
        crate::workspace_projects::ProjectInput {
            id: None,
            name: "fixture".into(),
            default_path: f.source.clone(),
            members: vec![
                crate::workspace_projects::ProjectMemberInput {
                    id: "dev".into(),
                    path: f.source.clone(),
                    label: "dev".into(),
                    role: crate::workspace_projects::MemberRole::Development,
                },
                crate::workspace_projects::ProjectMemberInput {
                    id: "ref".into(),
                    path: f.target.clone(),
                    label: "reference".into(),
                    role: crate::workspace_projects::MemberRole::Reference,
                },
            ],
        },
        None,
    )
    .unwrap();
    assert!(prepare(&conn, &[], &f.request()).is_err());
    assert_eq!(
        catalog(&conn, &[])
            .unwrap()
            .workspaces
            .iter()
            .find(|w| w.id == "target")
            .unwrap()
            .target_reason
            .as_deref(),
        Some("reference")
    );
    let nested = std::path::Path::new(&f.target).join("nested");
    std::fs::create_dir(&nested).unwrap();
    conn.execute(
        "INSERT INTO workspaces(id,path,name) VALUES('nested',?1,'nested')",
        [nested.to_string_lossy().as_ref()],
    )
    .unwrap();
    assert!(prepare(
        &conn,
        &[],
        &GrantRequest {
            parent_workspace_id: "source".into(),
            target_workspace_id: "nested".into()
        }
    )
    .is_err());
}

#[test]
fn every_use_rechecks_registration_archive_remote_and_missing_directory() {
    let f = Fixture::new();
    let conn = f.db.0.lock();
    grant_for_test(&conn, "source", "target").unwrap();
    for archived in [vec!["source".into()], vec!["target".into()]] {
        assert!(authorize(&conn, &archived, &f.source, &f.target).is_err());
    }
    for meta in [
        r#"{"remote":{}}"#,
        r#"{"wsl":{}}"#,
        "invalid",
        "[]",
        "42",
        "null",
        r#""text""#,
    ] {
        conn.execute("UPDATE workspaces SET meta=?1 WHERE id='target'", [meta])
            .unwrap();
        assert!(authorize(&conn, &[], &f.source, &f.target).is_err());
    }
    conn.execute("UPDATE workspaces SET meta=NULL WHERE id='target'", [])
        .unwrap();
    std::fs::remove_dir(&f.target).unwrap();
    assert!(authorize(&conn, &[], &f.source, &f.target).is_err());
    std::fs::create_dir(&f.target).unwrap();
    conn.execute("DELETE FROM workspaces WHERE id='target'", [])
        .unwrap();
    assert_eq!(
        catalog(&conn, &[]).unwrap().grants[0].reason.as_deref(),
        Some("unregistered")
    );
    assert!(authorize(&conn, &[], &f.source, &f.target).is_err());
}

#[test]
fn confirmation_is_bound_to_the_previously_shown_paths_and_identities() {
    let f = Fixture::new();
    let conn = f.db.0.lock();
    let prepared = prepare(&conn, &[], &f.request()).unwrap();
    let other = f.root.join("other");
    std::fs::create_dir(&other).unwrap();
    conn.execute(
        "UPDATE workspaces SET path=?1 WHERE id='target'",
        [other.to_string_lossy().as_ref()],
    )
    .unwrap();
    assert!(commit(&conn, &[], &prepared).is_err());
    assert!(load(&conn).unwrap().is_empty());
    assert!(prepare(
        &conn,
        &[],
        &GrantRequest {
            parent_workspace_id: "source".into(),
            target_workspace_id: "source".into()
        }
    )
    .is_err());
    assert!(prepare(
        &conn,
        &[],
        &GrantRequest {
            parent_workspace_id: "source".into(),
            target_workspace_id: "not-registered".into()
        }
    )
    .is_err());
}

#[test]
fn malformed_grants_fail_closed_and_canonical_identity_is_never_sent_as_mutable_ui_state() {
    let f = Fixture::new();
    let conn = f.db.0.lock();
    grant_for_test(&conn, "source", "target").unwrap();
    let json = serde_json::to_value(catalog(&conn, &[]).unwrap()).unwrap();
    assert!(json["workspaces"][0].get("identity").is_none());
    assert!(json["grants"][0].get("parentIdentity").is_none());
    conn.execute(
        "UPDATE plugin_kv SET value='{}' WHERE plugin_id=?1",
        [NAMESPACE],
    )
    .unwrap();
    assert!(authorize(&conn, &[], &f.source, &f.target).is_err());
    assert!(serde_json::from_value::<GrantRequest>(serde_json::json!({"parentWorkspaceId":"source","targetWorkspaceId":"target","approved":true})).is_err());
}
