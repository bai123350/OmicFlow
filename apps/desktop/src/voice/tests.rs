use super::*;

fn attach(sessions: &VoiceSessions, voice_id: &str) -> (Arc<Scope>, oneshot::Receiver<()>) {
    let scope = Arc::new(Scope {
        voice_id: voice_id.into(),
        project_path: "project".into(),
        session_id: 7,
    });
    let (stop, cancelled) = oneshot::channel();
    *sessions.0.lock().unwrap() = Some(Session {
        scope: scope.clone(),
        finals: VecDeque::new(),
        commands: mpsc::channel(1).0,
        _cancel: stop,
    });
    (scope, cancelled)
}

fn phrase(kind: Kind) -> Message {
    Message {
        kind,
        text: "打开第二篇".into(),
        playback_id: None,
    }
}

#[test]
fn only_final_recognition_becomes_one_scoped_turn() {
    let sessions = VoiceSessions::default();
    let (scope, _) = attach(&sessions, "A");
    for kind in [
        Kind::Partial,
        Kind::Speaking,
        Kind::Paused,
        Kind::Listening,
        Kind::Warning,
        Kind::Ended,
    ] {
        assert_eq!(sessions.accept(&scope, &phrase(kind)).unwrap(), None);
    }
    let id = sessions
        .accept(&scope, &phrase(Kind::Final))
        .unwrap()
        .unwrap();
    assert!(Uuid::parse_str(&id).is_ok());
    assert!(sessions.consume("B", "project", 7, &id).is_err());
    assert!(sessions.consume("A", "other", 7, &id).is_err());
    assert!(sessions.consume("A", "project", 8, &id).is_err());
    assert_eq!(
        sessions.consume("A", "project", 7, &id).unwrap(),
        "打开第二篇"
    );
    assert!(sessions.consume("A", "project", 7, &id).is_err());
}

#[tokio::test]
async fn delayed_transcript_and_shutdown_cannot_follow_a_round_trip_to_the_same_project() {
    let sessions = VoiceSessions::default();
    let (a, cancelled) = attach(&sessions, "A");
    let old = sessions.accept(&a, &phrase(Kind::Final)).unwrap().unwrap();
    let (b, _) = attach(&sessions, "B");
    assert!(cancelled.await.is_err());
    let (new_a, stopped) = attach(&sessions, "A");
    assert!(sessions.accept(&a, &phrase(Kind::Final)).is_err());
    assert!(sessions.accept(&b, &phrase(Kind::Final)).is_err());
    assert!(sessions.consume("A", "project", 7, &old).is_err());
    sessions.remove(&a);
    assert!(Arc::ptr_eq(&new_a, &sessions.active("A").unwrap()));
    sessions.close();
    assert!(stopped.await.is_err());
    assert!(sessions.active("A").is_err());
}

#[test]
fn expired_and_unhandled_transcripts_are_bounded() {
    let sessions = VoiceSessions::default();
    let (scope, _) = attach(&sessions, "A");
    let initial = sessions
        .accept(&scope, &phrase(Kind::Final))
        .unwrap()
        .unwrap();
    for _ in 0..PENDING_LIMIT {
        sessions.accept(&scope, &phrase(Kind::Final)).unwrap();
    }
    assert!(sessions.consume("A", "project", 7, &initial).is_err());
    let old = sessions
        .0
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .queue("继续".into(), Instant::now() - PENDING_TTL);
    assert!(sessions.consume("A", "project", 7, &old).is_err());
}

#[test]
fn targeted_events_have_a_stable_top_level_scope_and_sequence() {
    let scope = Scope {
        voice_id: "v".into(),
        project_path: "p".into(),
        session_id: 3,
    };
    let payload = serde_json::to_value(Event {
        scope: &scope,
        seq: 9,
        kind: &Kind::Final,
        text: "查文献",
        playback_id: None,
        utterance_id: Some("utterance"),
    })
    .unwrap();
    assert_eq!(
        payload,
        serde_json::json!({
            "voice_id":"v","project_path":"p","session_id":3,"seq":9,
            "kind":"final","text":"查文献","playback_id":null,"utterance_id":"utterance"
        })
    );
}
