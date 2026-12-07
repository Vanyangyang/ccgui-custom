use super::*;
use std::fs;

struct Scene {
    db: Db,
    root: PathBuf,
    caller: Caller,
}

impl Scene {
    fn new(engine: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("ccgui-role-fixture-{}", uuid::Uuid::new_v4()));
        let db = Db::open_in_memory().unwrap();
        crate::leader::ensure_schema(&db).unwrap();
        for (index, relative) in [
            "",
            "plan",
            "game",
            "creative/images",
            "creative/sound",
            "research",
            "research/ego-colab",
        ]
        .iter()
        .enumerate()
        {
            let path = if relative.is_empty() {
                root.clone()
            } else {
                root.join(relative)
            };
            fs::create_dir_all(&path).unwrap();
            db.0.lock()
                .execute(
                    "INSERT INTO workspaces(id,path,name) VALUES(?1,?2,?3)",
                    params![index.to_string(), path.to_str().unwrap(), relative],
                )
                .unwrap();
        }
        let caller = Caller {
            engine: engine.into(),
            run_id: "fixture-run".into(),
            session_id: "fixture-main".into(),
            workspace_path: root.join("plan").to_str().unwrap().into(),
        };
        Self { db, root, caller }
    }
    fn tool(&self, method: &str, args: Value) -> Value {
        operate(
            &mut self.db.0.lock(),
            &[],
            &self.caller,
            true,
            method,
            &args,
        )
        .unwrap()
    }
    fn bound_scope(&self, workspace: &Path) -> RoleScope {
        let conn = self.db.0.lock();
        let registry = Registry::load(&conn, &[]).unwrap();
        RoleScope::from_registry(
            &conn,
            &registry,
            &self.caller.run_id,
            &self.caller.engine,
            workspace.to_str().unwrap(),
            Some(&self.caller.session_id),
        )
        .unwrap()
        .unwrap()
    }
}
impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn nested_registered_workspaces_are_excluded_for_both_roles_and_archived_members_stay_excluded() {
    let mut scene = Scene::new("codex");
    scene.caller.workspace_path = scene.root.to_str().unwrap().into();
    assert_eq!(scene.bound_scope(&scene.root).excluded.len(), 6);
    let nested = scene.root.join("research/ego-colab");
    let result = scene.tool(
        "workspace_write",
        json!({"path":nested.join("notes.md"),"content":"example"}),
    );
    assert_eq!(result["targetWorkspace"], nested.to_str().unwrap());
    assert!(!nested.join("notes.md").exists());
    let outer = scene.root.join("research");
    scene.caller.workspace_path = outer.to_str().unwrap().into();
    scene.db.0.lock().execute("INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,
        session_id,state,record_json,permission) VALUES('id','claude','main',?1,'codex','fixture-main','running',?2,'auto')",
        params![scene.caller.workspace_path,r#"{"runId":"fixture-run"}"#]).unwrap();
    let scope = scene.bound_scope(&outer);
    assert_eq!(scope.role, SessionRole::Collaborator);
    assert_eq!(scope.excluded, vec![dunce::canonicalize(&nested).unwrap()]);
    assert_eq!(
        scene.tool(
            "workspace_write",
            json!({"path":"implementation.rs","content":"ok"})
        )["status"],
        "written"
    );
    for archived in [vec![], vec!["6".into()]] {
        assert!(operate(
            &mut scene.db.0.lock(),
            &archived,
            &scene.caller,
            true,
            "workspace_write",
            &json!({"path":"ego-colab/work.rs","content":"no"})
        )
        .is_err());
    }
    assert!(!nested.join("work.rs").exists());
    assert!(scope.native_file("ego-colab/work.rs", true).is_err());
}

#[test]
fn adjacent_portrait_scenarios_route_by_concrete_path_in_all_four_engines() {
    let mut allowed_reads = 0;
    let mut allowed_documents = 0;
    let mut correct_dispatches = 0;
    for engine in ["claude", "codex", "agy", "cursor"] {
        let scene = Scene::new(engine);
        let target = scene.root.join("creative/images");
        let portrait = target.join("portrait.png");
        image::RgbImage::new(4, 4).save(&portrait).unwrap();
        let evidence = scene.tool("workspace_read", json!({"path":portrait}));
        assert_eq!(evidence["kind"], "image");
        assert_eq!(evidence["mimeType"], "image/jpeg");
        assert!(evidence["data"].as_str().unwrap().len() > 8);
        allowed_reads += 1;
        let content = "立绘必须保留透明底与批准的画幅。";
        assert_eq!(
            scene.tool(
                "workspace_write",
                json!({"path":"acceptance.md","content":content})
            )["status"],
            "written"
        );
        assert_eq!(
            fs::read_to_string(scene.root.join("plan/acceptance.md")).unwrap(),
            content
        );
        allowed_documents += 1;
        for (method, args) in [
            (
                "workspace_execute",
                json!({"path":target,"program":"render-portraits","args":["--output","portraits"],"goal":"Generate portraits","acceptance":"Meet approved criteria"}),
            ),
            (
                "workspace_write",
                json!({"path":target.join("manifest.json"),"content":"[]","goal":"Store the new manifest","acceptance":"Validate manifest"}),
            ),
        ] {
            let card = scene.tool(method, args);
            assert_eq!(card["status"], "dispatchRequired");
            assert_eq!(card["targetWorkspace"], target.to_str().unwrap());
            assert!(card["cardId"].is_string());
            correct_dispatches += 1;
        }
        assert!(!target.join("manifest.json").exists());
    }
    assert_eq!(
        (allowed_reads, allowed_documents, correct_dispatches),
        (4, 4, 8)
    );
    println!("fixture: 4 bounded image reads, 4 local document writes, 8 correctly targeted dispatches, 0 cross-workspace writes");
}

#[test]
fn main_document_write_is_bounded_and_read_exhaustion_produces_a_card() {
    let scene = Scene::new("agy");
    assert_eq!(
        scene.tool(
            "workspace_write",
            json!({"path":"src/app.rs","content":"code"})
        )["status"],
        "dispatchRequired"
    );
    let file = scene.root.join("plan/receipt.md");
    fs::write(&file, "完成\n验收\n").unwrap();
    assert_eq!(
        scene.tool(
            "workspace_read",
            json!({"path":"receipt.md","offset":2,"limit":1})
        )["text"],
        "验收\n"
    );
    scene
        .db
        .0
        .lock()
        .execute("UPDATE collaboration_read_usage SET calls=64", [])
        .unwrap();
    assert_eq!(
        scene.tool("workspace_read", json!({"path":file}))["action"],
        "read_budget_exhausted"
    );
    let outside = scene.root.with_extension("unregistered").join("notes.md");
    let result = scene.tool(
        "workspace_write",
        json!({"path":outside,"content":"restricted"}),
    );
    assert!(result["targetWorkspace"].is_null());
}

#[test]
fn equally_specific_registrations_require_an_explicit_assignment() {
    let mut scene=Scene::new("codex");
    let target=scene.root.join("game");
    let alias=format!("{}{}.",target.display(),std::path::MAIN_SEPARATOR);
    scene.db.0.lock().execute("INSERT INTO workspaces(id,path,name) VALUES('alias',?1,'Chosen role')",[&alias]).unwrap();
    let proposal=scene.tool("workspace_dispatch",json!({"path":target.join("file.rs"),"goal":"Build","acceptance":"Test"}));
    assert!(proposal["targetWorkspace"].is_null());
    scene.db.0.lock().execute("INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,
        session_id,state,record_json,permission) VALUES('explicit','claude','main',?1,'codex','fixture-main','running',?2,'auto')",
        params![alias,r#"{"runId":"fixture-run"}"#]).unwrap();
    scene.caller.workspace_path=alias;
    assert_eq!(scene.tool("workspace_write",json!({"path":"file.rs","content":"chosen"}))["status"],"written");
    assert_eq!(fs::read_to_string(target.join("file.rs")).unwrap(),"chosen");
}

#[test]
fn user_review_applies_only_the_bound_cross_workspace_write_once() {
    let scene = Scene::new("claude");
    let file = scene.root.join("game/registry.json");
    fs::write(&file, "original").unwrap();
    let args = json!({"path":file,"content":"改一行","goal":"Change one entry","acceptance":"Verify exact data"});
    let card = scene.tool("workspace_write", args.clone());
    assert_eq!(
        scene.tool("workspace_write", args.clone())["cardId"],
        card["cardId"]
    );
    let id = card["cardId"].as_str().unwrap();
    {
        let conn = scene.db.0.lock();
        let items = cards::list(&conn, &[], "claude", &scene.caller.session_id).unwrap();
        let payload = serde_json::to_value(&items[0]).unwrap();
        let fixture: Value = serde_json::from_str(include_str!("../../../tests/fixtures/collaboration-dispatch.json")).unwrap();
        let wire: cards::DispatchCard = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(serde_json::to_value(wire).unwrap(), fixture);
        assert_eq!(payload.as_object().unwrap().len(), fixture.as_object().unwrap().len());
        for field in [
            "id",
            "engine",
            "sessionId",
            "workspacePath",
            "targetWorkspace",
            "targetPath",
            "action",
            "goal",
            "acceptance",
            "canAllowOnce",
            "writePreview",
            "workspaces",
        ] {
            assert!(payload.get(field).is_some(), "wire field {field}");
        }
        assert_eq!(payload["writePreview"], "改一行");
        let stored: cards::Proposal =
            serde_json::from_str(&cards::fetch(&conn, id).unwrap().1).unwrap();
        let registry = Registry::load(&conn, &[]).unwrap();
        fs::write(&file, "intervening edit").unwrap();
        assert!(cards::allow_once(&conn, &registry, &stored).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "intervening edit");
        fs::write(&file, "original").unwrap();
        cards::allow_once(&conn, &registry, &stored).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "改一行");
        assert!(cards::allow_once(&conn, &registry, &stored).is_err());
        assert!(cards::list(&conn, &[], "claude", &scene.caller.session_id)
            .unwrap()
            .is_empty());
    }
    assert_eq!(
        scene.tool("workspace_write", json!({"path":file,"content":"second"}))["status"],
        "dispatchRequired"
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "改一行");
}

#[test]
fn replacement_preserves_other_hard_links_and_component_boundaries() {
    let scene = Scene::new("cursor");
    let file = scene.root.join("plan/receipt.md");
    let other = scene.root.join("game/saved.md");
    fs::write(&other, "persistent").unwrap();
    fs::hard_link(&other, &file).unwrap();
    scene.tool("workspace_write", json!({"path":file,"content":"local"}));
    assert_eq!(fs::read_to_string(other).unwrap(), "persistent");
    scene.tool(
        "workspace_write",
        json!({"path":"../plan-neighbor/new.md","content":"denied"}),
    );
    assert!(!scene.root.join("plan-neighbor/new.md").exists());
}

#[test]
fn pending_card_reopens_without_changing_the_shared_worker_database_contract() {
    let scene = Scene::new("codex");
    let database = scene.root.join("profile.sqlite");
    let target = scene.root.join("game");
    let action = json!({"path":target.join("manifest.json"),"content":"approved"});
    let id = {
        let db = Db::open_at(&database).unwrap();
        crate::leader::ensure_schema(&db).unwrap();
        let mut conn = db.0.lock();
        for (index,path) in [&scene.caller.workspace_path,target.to_str().unwrap()].iter().enumerate() {
            conn.execute("INSERT INTO workspaces(id,path,name) VALUES(?1,?2,'fixture')",params![index.to_string(),path]).unwrap();
        }
        let descriptors = [
            ("leader",crate::leader::schema_contract_descriptor()),
            ("plan-review",crate::engine::plan_review::schema_contract_descriptor())
        ];
        let contracts = descriptors.each_ref().map(|(name,value)| (*name,value));
        let before = crate::task_worker::compute_schema_contract_hash(&conn,&contracts).unwrap();
        let result = operate(&mut conn,&[],&scene.caller,true,"workspace_write",&action).unwrap();
        let after = crate::task_worker::compute_schema_contract_hash(&conn,&contracts).unwrap();
        assert_eq!(before,crate::task_worker::SCHEMA_CONTRACT_V4_HASH);
        assert_eq!(after,before);
        result["cardId"].as_str().unwrap().to_owned()
    };
    let reopened = Db::open_at(&database).unwrap();
    let conn = reopened.0.lock();
    let pending = cards::list(&conn,&[],&scene.caller.engine,&scene.caller.session_id).unwrap();
    assert_eq!(serde_json::to_value(&pending).unwrap()[0]["id"],id);
    let stored:cards::Proposal = serde_json::from_str(&cards::fetch(&conn,&id).unwrap().1).unwrap();
    cards::allow_once(&conn,&Registry::load(&conn,&[]).unwrap(),&stored).unwrap();
    assert_eq!(fs::read_to_string(target.join("manifest.json")).unwrap(),"approved");
}

#[test]
fn auto_native_role_isolation_is_disabled_by_default() {
    let scene = Scene::new("codex");
    assert!(!AUTO_NATIVE_ROLE_ISOLATION);
    assert!(RoleScope::for_auto_isolation(
        &scene.db,
        &scene.caller.run_id,
        &scene.caller.engine,
        &scene.caller.workspace_path,
        Some(&scene.caller.session_id),
    )
    .unwrap()
    .is_none());
    assert!(native_denial(
        &scene.db,
        &scene.caller,
        &json!({"tool": "Write", "path": "src/app.rs"}),
    )
    .unwrap()
    .is_none());
}
