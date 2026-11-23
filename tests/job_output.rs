use std::io::{self, Cursor};

use base64::{engine::general_purpose::STANDARD, Engine};
use kagent_core::job_output::{follow_output, JobEvent, Level, Offsets, Outcome, Stream};
use serde_json::json;

fn chunk(stream: &str, offset: u64, data: &[u8]) -> String {
    json!({
        "type": "output", "stream": stream, "offset": offset,
        "next_offset": offset + data.len() as u64, "data": STANDARD.encode(data)
    })
    .to_string()
}

#[test]
fn flags_errors_across_chunks_before_finishing() {
    let frames = [
        chunk("stdout", 0, b"ER"),
        chunk("stderr", 0, b"still working"),
        chunk("stdout", 2, b"ROR: bad input"),
        json!({"type":"finished","exit_code":7,"stdout_offset":16,"stderr_offset":13}).to_string(),
    ]
    .join("\n");
    let mut events = Vec::new();
    let mut cursor = Offsets::default();
    let code = follow_output(Cursor::new(frames), &mut cursor, |e| {
        events.push(e);
        Ok(())
    })
    .unwrap();
    assert_eq!(code, Outcome::Finished(7));
    assert!(matches!(
        &events[1],
        JobEvent::Output {
            stream: Stream::Stderr,
            level: Level::Diagnostic,
            ..
        }
    ));
    assert!(matches!(
        &events[2],
        JobEvent::Output {
            level: Level::ErrorHint,
            ..
        }
    ));
    assert!(matches!(&events[3], JobEvent::Ended(Outcome::Finished(7))));
    assert_eq!(cursor.stdout, 16);
}

#[test]
fn disconnect_preserves_acknowledged_offset_and_never_invents_success() {
    let mut cursor = Offsets::default();
    let err = follow_output(Cursor::new(chunk("stdout", 0, b"abc")), &mut cursor, |_| {
        Ok(())
    })
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    assert_eq!(cursor.stdout, 3);
    let resumed = [
        chunk("stdout", 3, b"d"),
        json!({"type":"finished","exit_code":0,"stdout_offset":4,"stderr_offset":0}).to_string(),
    ]
    .join("\n");
    assert_eq!(
        follow_output(Cursor::new(resumed), &mut cursor, |_| Ok(())).unwrap(),
        Outcome::Finished(0)
    );
}

#[test]
fn missing_session_is_not_a_successful_exit() {
    let frame = json!({"type":"unknown","reason":"session_unavailable","stdout_offset":0,"stderr_offset":0}).to_string();
    let outcome = follow_output(Cursor::new(frame), &mut Offsets::default(), |_| Ok(())).unwrap();
    assert_eq!(
        outcome,
        Outcome::NeedsReconciliation("session_unavailable".into())
    );
}

#[test]
fn rejects_gaps_and_unacknowledged_receipts() {
    for frame in [
        chunk("stderr", 1, b"x"),
        json!({"type":"finished","exit_code":0,"stdout_offset":5,"stderr_offset":0}).to_string(),
        json!({"type":"output","stream":"stdout","offset":0,"next_offset":9,"data":"eA=="})
            .to_string(),
    ] {
        assert_eq!(
            follow_output(Cursor::new(frame), &mut Offsets::default(), |_| Ok(()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    let mut cursor = Offsets::default();
    follow_output(Cursor::new(chunk("stdout", 0, b"x")), &mut cursor, |_| {
        Err(io::Error::other("storage full"))
    })
    .unwrap_err();
    assert_eq!(cursor.stdout, 0);
}
