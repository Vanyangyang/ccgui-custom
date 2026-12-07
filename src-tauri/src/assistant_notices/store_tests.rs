use super::*;

#[test]
fn every_registered_engine_has_a_distinct_durable_completion_source() {
    let db = memory();
    for (index, engine) in crate::config::ENGINES.iter().enumerate() {
        let mut s = source("same-session");
        s.engine = (*engine).into();
        s.validate().unwrap();
        let id = format!("engine-{index}");
        let commit = db.record_completion(&pending(&id, &s, 10, 20), &s).unwrap();
        assert_eq!(commit.status, CommitStatus::Recorded, "{engine}");
        assert_eq!(db.get(&id).unwrap().unwrap().source.engine, *engine);
    }
    assert_eq!(db.unread(21).unwrap().len(), crate::config::ENGINES.len());
    let mut bad = source("same-session");
    bad.engine = "unsupported".into();
    assert!(bad.validate().is_err());
}

fn source(id: &str) -> NoticeSource {
    NoticeSource {
        engine: "codex".into(),
        session_id: id.into(),
        workspace_path: "C:/work".into(),
        label: "Project".into(),
    }
}
fn pending(id: &str, s: &NoticeSource, start: u64, end: u64) -> Pending {
    Pending {
        id: id.into(),
        engine: s.engine.clone(),
        session_id: s.session_id.clone(),
        workspace_path: s.workspace_path.clone(),
        prompt: "prompt".into(),
        summary: "done".into(),
        started_at_ms: start,
        completed_at_ms: end,
        generation: 1,
        cancel: false,
        started: false,
    }
}
fn memory() -> Arc<Store> {
    Store::open(":memory:").unwrap()
}

#[test]
fn completion_replay_preserves_read_and_rejects_mutated_payload() {
    let db = memory();
    let s = source("one");
    let p = pending("event", &s, 10, 20);
    assert_eq!(
        db.record_completion(&p, &s).unwrap().status,
        CommitStatus::Recorded
    );
    assert!(db.mark_read(&p.id, 100).unwrap());
    let mut renamed = s.clone();
    renamed.label = "Renamed".into();
    let replay = db.record_completion(&p, &renamed).unwrap();
    assert_eq!(replay.status, CommitStatus::Duplicate);
    assert!(replay.notice.unwrap().read);
    let mut bad = p.clone();
    bad.summary = "different".into();
    assert_eq!(
        db.record_completion(&bad, &s).unwrap_err(),
        "payload_conflict"
    );
    bad = p.clone();
    bad.generation += 1;
    assert_eq!(
        db.record_completion(&bad, &s).unwrap_err(),
        "payload_conflict"
    );
}
#[test]
fn latest_order_and_old_id_dismissal() {
    let db = memory();
    let s = source("one");
    db.record_completion(&pending("old", &s, 10, 100), &s)
        .unwrap();
    db.record_completion(&pending("new", &s, 20, 30), &s)
        .unwrap();
    assert!(!db.mark_read("old", 100).unwrap());
    assert_eq!(
        db.record_completion(&pending("late", &s, 15, 200), &s)
            .unwrap()
            .status,
        CommitStatus::Superseded
    );
    assert_eq!(db.unread(500).unwrap()[0].id, "new");
    db.record_completion(&pending("z", &s, 20, 30), &s).unwrap();
    assert_eq!(
        db.record_completion(&pending("a", &s, 20, 30), &s)
            .unwrap()
            .status,
        CommitStatus::Superseded
    );
    assert_eq!(db.history(512).unwrap().len(), 1);
}
#[test]
fn attention_is_strict_persistent_and_completion_only() {
    let path = std::env::temp_dir().join(format!("ccgui-notices-{}.sqlite", uuid::Uuid::new_v4()));
    let s = source("one");
    {
        let db = Store::open(&path).unwrap();
        db.attention(&s, 100).unwrap();
        let n = db
            .record_completion(&pending("equal", &s, 10, 100), &s)
            .unwrap()
            .notice
            .unwrap();
        assert!(!n.read);
        assert!(!db.attention(&s, 100).unwrap());
        db.add_aside("aside", &s, "turn", "Tease", "Body", 100, 8000)
            .unwrap();
        assert!(db.attention(&s, 101).unwrap());
        assert!(!db.get("aside").unwrap().unwrap().read);
        db.attention(&source("two"), 500).unwrap();
    }
    {
        let db = Store::open(&path).unwrap();
        assert!(db.get("equal").unwrap().unwrap().read);
        assert!(
            db.record_completion(
                &pending("replayed", &source("two"), 20, 499),
                &source("two")
            )
            .unwrap()
            .notice
            .unwrap()
            .read
        );
        assert!(
            !db.record_completion(&pending("future", &s, 200, 300), &s)
                .unwrap()
                .notice
                .unwrap()
                .read
        );
        assert_eq!(db.unread(400).unwrap().len(), 2);
    }
    std::fs::remove_file(path).unwrap();
}
#[test]
fn bounds_and_capacity_never_evict_unread() {
    let db = memory();
    let s = source("one");
    let mut bad = s.clone();
    bad.session_id = "bad/id".into();
    assert_eq!(bad.validate().unwrap_err(), "invalid_source");
    let mut p = pending("bad", &s, 10, 20);
    p.cancel = true;
    assert_eq!(
        db.record_completion(&p, &s).unwrap_err(),
        "invalid_completion"
    );
    p.cancel = false;
    p.summary = "界".repeat(8001);
    assert_eq!(
        db.record_completion(&p, &s).unwrap_err(),
        "invalid_completion"
    );
    for i in 0..512 {
        let s = source(&format!("s{i}"));
        db.record_completion(&pending(&format!("e{i}"), &s, 1, 2), &s)
            .unwrap();
    }
    assert_eq!(
        db.add_aside("a", &s, "t", "hello", "body", 100_000, 8000)
            .unwrap_err(),
        "inbox_capacity"
    );
    assert_eq!(db.history(1000).unwrap().len(), 512);
    db.mark_read("e0", 100).unwrap();
    db.add_aside("a", &s, "t", "hello", "body", 100_000, 8000)
        .unwrap();
    assert!(db.get("e0").unwrap().is_none());
    assert!(db.get("e1").unwrap().is_some());
    // A pruned completion still remembers its event identity and read state.
    assert_eq!(
        db.record_completion(&pending("e0", &source("s0"), 1, 2), &source("s0"))
            .unwrap()
            .status,
        CommitStatus::Duplicate
    );
}
#[test]
fn asides_expire_pin_deduplicate_and_limit_active() {
    let db = memory();
    let s = source("one");
    db.add_aside("a", &s, "t", "  Hello\n WORLD ", "body", 100_000, 8000)
        .unwrap();
    assert_eq!(
        db.add_aside(
            "same",
            &source("two"),
            "t",
            "hello world",
            "other",
            100_001,
            8000
        )
        .unwrap()
        .status,
        CommitStatus::Duplicate
    );
    assert!(db.set_pinned("a", true, 100_001).unwrap());
    // Pinning moves "a" out of the unpinned slot budget, so 3 fresh unpinned asides still fit.
    db.add_aside("b", &s, "t", "second", "body", 100_002, 8000)
        .unwrap();
    db.add_aside("c", &s, "t", "third", "body", 100_003, 8000)
        .unwrap();
    db.add_aside("d", &s, "t", "fourth", "body", 100_004, 8000)
        .unwrap();
    assert_eq!(
        db.add_aside("e", &s, "t", "fifth", "body", 100_005, 8000)
            .unwrap_err(),
        "aside_capacity"
    );
    assert!(db.expire(108_004).unwrap());
    assert!(db.get("b").unwrap().unwrap().read);
    assert!(db.get("c").unwrap().unwrap().read);
    assert!(db.get("d").unwrap().unwrap().read);
    assert!(!db.get("a").unwrap().unwrap().read);
    assert_eq!(
        db.add_aside("a", &s, "t", "  Hello\n WORLD ", "body", 100_000, 8000)
            .unwrap()
            .notice
            .unwrap()
            .pinned,
        true
    );
    db.set_pinned("a", false, 110_000).unwrap();
    assert_eq!(db.get("a").unwrap().unwrap().expires_at_ms, Some(128_000));
    db.set_expiry("a", None).unwrap();
    assert!(!db.expire(200_000).unwrap());
    db.mark_read("a", 100).unwrap();
    assert_eq!(
        db.add_aside("new", &s, "t", "hello world", "body", 160_000, 8000)
            .unwrap()
            .status,
        CommitStatus::Recorded
    );
    assert!(!db.set_expiry("a", Some(200_000)).unwrap());
}
#[test]
fn source_identity_includes_exact_workspace_and_validates_unicode_bounds() {
    let db = memory();
    let a = source("same");
    let mut b = a.clone();
    b.workspace_path = "C:/other".into();
    db.record_completion(&pending("a", &a, 1, 2), &a).unwrap();
    db.record_completion(&pending("b", &b, 1, 2), &b).unwrap();
    db.attention(&a, 3).unwrap();
    assert_eq!(db.unread(3).unwrap()[0].id, "b");
    b.label = "界".repeat(200);
    assert!(b.validate().is_ok());
    b.label.push('界');
    assert!(b.validate().is_err());
    assert!(!db.set_pinned("b", true, 3).unwrap());
    assert!(!db.set_expiry("b", Some(4)).unwrap());
}

#[test]
fn read_source_slots_can_be_reclaimed_without_blocking_new_sources() {
    let db = memory();
    for i in 0..512 {
        let s = source(&format!("source{i}"));
        db.record_completion(&pending(&format!("event{i}"), &s, 1, 2), &s)
            .unwrap();
    }
    db.mark_read("event0", 100).unwrap();
    let s = source("fresh");
    assert_eq!(
        db.record_completion(&pending("fresh-event", &s, 3, 4), &s)
            .unwrap()
            .status,
        CommitStatus::Recorded
    );
    assert_eq!(db.history(512).unwrap().len(), 512);
    assert!(db.get("event1").unwrap().is_some());
}

#[test]
fn dedup_includes_epoch_zero_and_exact_sixty_second_boundary() {
    let db = memory();
    let s = source("one");
    db.add_aside("zero", &s, "t", "HELLO", "body", 0, 8000)
        .unwrap();
    assert_eq!(
        db.add_aside("early", &source("two"), "t", "hello", "body", 1, 8000)
            .unwrap()
            .status,
        CommitStatus::Duplicate
    );
    assert_eq!(
        db.add_aside("boundary", &s, "t", "hello", "body", 60_000, 8000)
            .unwrap()
            .status,
        CommitStatus::Recorded
    );
}

#[test]
fn aside_persists_observer_persona_entries_and_source_scoped_history() {
    let db = memory();
    let s = source("one");
    let other = source("two");
    let observer_a = NoticeObserver {
        engine: "agy_vertex".into(),
        model: "gemini-4-argon".into(),
        effort: "medium".into(),
        persona: Some("architect".into()),
    };
    let observer_b = NoticeObserver {
        engine: "agy".into(),
        model: "gemini-pro-orchestrator".into(),
        effort: String::new(),
        persona: Some("minimalist".into()),
    };
    let entries = vec![
        NoticeEntry {
            observer: observer_a.clone(),
            tease: "先把边界收口".into(),
            body: "避免跨模块耦合。".into(),
        },
        NoticeEntry {
            observer: observer_b.clone(),
            tease: "直接做最薄改动".into(),
            body: "过度分层反而难维护。".into(),
        },
    ];
    let commit = db
        .add_aside_full(
            "aside-adv",
            &s,
            Some(&observer_a),
            entries.clone(),
            None,
            "turn-1",
            "先把边界收口",
            "摘要",
            1000,
            24_000,
        )
        .unwrap();
    assert_eq!(commit.status, CommitStatus::Recorded);
    let stored = db.get("aside-adv").unwrap().unwrap();
    assert_eq!(stored.observer, Some(observer_a.clone()));
    let primary_slot = stored.debate_primary_slot.unwrap() as usize;
    assert_eq!(stored.entries[primary_slot], entries[0]);
    assert_eq!(stored.entries[1 - primary_slot], entries[1]);
    assert_eq!(stored.degraded, None);
    // Reject single-entry adversarial payload.
    assert_eq!(
        db.add_aside_full(
            "aside-bad",
            &s,
            None,
            vec![entries[0].clone()],
            None,
            "turn-1",
            "only one",
            "body",
            1001,
            24_000,
        )
        .unwrap_err(),
        "invalid_aside"
    );
    let degraded = NoticeDegraded {
        stage: "primary".into(),
        engine: "agy".into(),
        model: "gemini-4-neon-xhigh".into(),
        effort: "xhigh".into(),
        reason: "observer_timeout".into(),
    };
    // Reject degraded flag attached to a full 2-entry debate card.
    assert_eq!(
        db.add_aside_full(
            "aside-bad-degraded-pair",
            &s,
            Some(&observer_a),
            entries.clone(),
            Some(degraded.clone()),
            "turn-1",
            "both and degraded",
            "body",
            1001,
            24_000,
        )
        .unwrap_err(),
        "invalid_aside"
    );
    // Reject degraded metadata with invalid stage.
    assert_eq!(
        db.add_aside_full(
            "aside-bad-degraded-stage",
            &s,
            Some(&observer_b),
            Vec::new(),
            Some(NoticeDegraded {
                stage: "unknown".into(),
                ..degraded.clone()
            }),
            "turn-1",
            "invalid stage",
            "body",
            1001,
            24_000,
        )
        .unwrap_err(),
        "invalid_aside"
    );
    // Persist single-card adversarial fallback reason cleanly.
    let fallback = db
        .add_aside_full(
            "aside-fallback",
            &s,
            Some(&observer_b),
            Vec::new(),
            Some(degraded.clone()),
            "turn-1",
            "容灾单视角",
            "主来源超时后由对抗来源补位。",
            1002,
            24_000,
        )
        .unwrap();
    assert_eq!(fallback.status, CommitStatus::Recorded);
    let stored_fallback = db.get("aside-fallback").unwrap().unwrap();
    assert_eq!(stored_fallback.degraded, Some(degraded.clone()));

    assert_eq!(stored_fallback.debate_primary_slot, None);
    assert_eq!(
        db.present_debate(&stored_fallback, 1_003).unwrap_err(),
        "invalid_aside"
    );

    db.add_aside(
        "aside-other",
        &other,
        "turn-2",
        "other source",
        "body",
        1_003,
        24_000,
    )
    .unwrap();
    let recent = db.recent_source_asides(&s.key(), 4).unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|notice| notice.id.as_str())
            .collect::<Vec<_>>(),
        ["aside-fallback", "aside-adv"]
    );
}

#[test]
fn debate_exposures_and_final_choices_are_idempotent_and_durable() {
    let path = std::env::temp_dir().join(format!("ccgui-debate-{}.sqlite", uuid::Uuid::new_v4()));
    let s = source("one");
    let primary = NoticeObserver {
        engine: "claude".into(),
        model: "opus".into(),
        effort: "high".into(),
        persona: Some("architect".into()),
    };
    let secondary = NoticeObserver {
        engine: "agy".into(),
        model: "neon".into(),
        effort: "high".into(),
        persona: Some("minimalist".into()),
    };
    let add_comparison = |db: &Store, id: &str, at: u64| {
        let entries = [&primary, &secondary]
            .into_iter()
            .map(|observer| NoticeEntry {
                observer: observer.clone(),
                tease: format!("{} perspective", observer.model),
                body: "Private opinion".into(),
            })
            .collect();
        db.add_aside_full(
            id,
            &s,
            Some(&primary),
            entries,
            None,
            "turn",
            id,
            "Private comparison",
            at,
            24_000,
        )
        .unwrap()
        .notice
        .unwrap()
    };
    let (slot, second_slot) = {
        let db = Store::open(&path).unwrap();
        let chosen = add_comparison(&db, "chosen", 1_000);
        let slot = chosen.debate_primary_slot.unwrap();
        assert_eq!(add_comparison(&db, "chosen", 1_000), chosen);
        db.present_debate(&chosen, 1_001).unwrap();
        db.present_debate(&chosen, 1_002).unwrap();
        assert!(db
            .complete_focus_action("chosen", "wrong-source", Some(DebateChoice::Both), 1_003)
            .is_err());
        let choice = if slot == 0 {
            DebateChoice::First
        } else {
            DebateChoice::Second
        };
        db.complete_focus_action("chosen", &s.key(), Some(choice), 1_004)
            .unwrap();
        db.complete_focus_action("chosen", &s.key(), Some(DebateChoice::Both), 1_005)
            .unwrap();

        let both = add_comparison(&db, "both-1", 2_000);
        db.present_debate(&both, 2_001).unwrap();
        db.complete_focus_action(&both.id, &s.key(), Some(DebateChoice::Both), 2_002)
            .unwrap();

        let unselected = add_comparison(&db, "unselected", 3_000);
        db.present_debate(&unselected, 3_001).unwrap();
        let never_shown = add_comparison(&db, "not-shown", 4_000);
        db.mark_read(&never_shown.id, 4_001).unwrap();
        db.expire(30_000).unwrap();
        (slot, both.debate_primary_slot.unwrap())
    };
    let db = Store::open(&path).unwrap();
    let c = db.connection.lock();
    let totals: (i64, i64, i64, i64) = c.query_row(
        "SELECT COUNT(*), COUNT(CASE WHEN choice IN (0,1) THEN 1 END), COUNT(CASE WHEN choice=2 THEN 1 END),
                COUNT(CASE WHEN closed_at IS NOT NULL AND choice IS NULL THEN 1 END) FROM debate_exposures",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).unwrap();
    assert_eq!(totals, (3, 1, 1, 1));
    let selected: (u8, u8, i64, String) = c.query_row(
        "SELECT primary_slot,choice,shown_at,first_observer || second_observer FROM debate_exposures WHERE comparison_id='chosen'",
        [], |r| Ok((r.get(0)?, r.get(1)?,r.get(2)?,r.get(3)?)),
    ).unwrap();
    assert_eq!((selected.0, selected.1, selected.2), (slot, slot, 1_001));
    assert!(!selected.3.contains("Private"));
    let primary_totals: (i64, i64, i64, i64) = c
        .query_row(
            "SELECT SUM(exposures),SUM(selections),SUM(both_selections),SUM(unselected)
         FROM debate_selection_rates WHERE model='opus' AND is_primary=1 AND blind=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(primary_totals, (3, 1, 1, 1));
    assert_ne!(
        slot, second_slot,
        "fixture IDs exercise both randomized positions"
    );
    drop(c);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn legacy_progressive_asides_load_as_single_cards_with_normal_expiry() {
    let path = std::env::temp_dir().join(format!(
        "ccgui-legacy-debate-{}.sqlite",
        uuid::Uuid::new_v4()
    ));
    {
        let db = Store::open(&path).unwrap();
        db.add_aside(
            "legacy",
            &source("one"),
            "turn",
            "Earlier single perspective",
            "Still readable",
            10_000,
            24_000,
        )
        .unwrap();
        db.connection.lock().execute(
            "UPDATE notices SET expires=105000, data=json_set(data,'$.expiresAtMs',105000,'$.pending',json('{}')) WHERE id='legacy'",
            [],
        ).unwrap();
    }
    let db = Store::open(&path).unwrap();
    let notice = db.get("legacy").unwrap().unwrap();
    assert_eq!(notice.body, "Still readable");
    assert!(notice.entries.is_empty() && notice.debate_primary_slot.is_none());
    assert_eq!(notice.expires_at_ms, Some(34_000));
    drop(db);
    std::fs::remove_file(path).unwrap();
}
