use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

fn part(offset: u64, end: u64, bytes: &[u8]) -> OutputSlice {
    OutputSlice {
        offset,
        end,
        data: STANDARD.encode(bytes),
    }
}

fn page(stdout: OutputSlice, stderr: OutputSlice, complete: bool) -> OutputPage {
    OutputPage {
        operation_id: "op".into(),
        stdout,
        stderr,
        complete,
    }
}

#[test]
fn live_lines_are_emitted_once_across_saves_utf8_splits_and_terminal_flush() {
    let mut out: StreamCursor = serde_json::from_str("{}").unwrap();
    let mut err = StreamCursor::default();
    let bytes = "ok\n报错：磁盘满\nwarning: slow".as_bytes();
    let cut = 4; // split inside a Chinese codepoint
    let first = page(
        part(0, bytes.len() as u64, &bytes[..cut]),
        part(0, 4, b"ok\r\n"),
        false,
    );
    let findings = scan_page("op", &first, &mut out, &mut err).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        (&*findings[0].kind, &*findings[0].text),
        ("diagnostic", "ok")
    );
    assert_eq!((findings[0].offset, findings[0].end), (0, 4));
    let mut out: StreamCursor =
        serde_json::from_str(&serde_json::to_string(&out).unwrap()).unwrap();
    let second = page(
        part(cut as u64, bytes.len() as u64, &bytes[cut..]),
        part(4, 4, b""),
        false,
    );
    let findings = scan_page("op", &second, &mut out, &mut err).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        (&*findings[0].kind, &*findings[0].text),
        ("error", "报错：磁盘满")
    );
    assert_eq!((findings[0].offset, findings[0].end), (3, 22));
    let finish = page(part(out.offset, out.offset, b""), part(4, 4, b""), true);
    let findings = scan_page("op", &finish, &mut out, &mut err).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        (&*findings[0].kind, &*findings[0].text),
        ("warning", "warning: slow")
    );
    assert!(scan_page("op", &finish, &mut out, &mut err)
        .unwrap()
        .is_empty());
}

#[test]
fn invalid_second_stream_retracts_neither_cursor_nor_committed_evidence() {
    let mut out = StreamCursor::default();
    let mut err = StreamCursor::default();
    let good = page(part(0, 80, b"ER"), part(0, 0, b""), false);
    scan_page("op", &good, &mut out, &mut err).unwrap();
    let before = serde_json::to_string(&out).unwrap();
    for invalid in [
        page(part(2, 80, b"ROR\n"), part(0, 2, b""), false),
        page(part(2, 80, b"ROR\n"), part(0, 0, b""), true),
        page(part(2, 70, b"ROR\n"), part(0, 0, b""), false),
        page(part(2, 80, b"ROR\n"), part(1, 2, b"x"), false),
        page(part(2, 80, b"ROR\n"), part(0, 2, b"abc"), false),
        page(
            part(2, 80, b"ROR\n"),
            OutputSlice {
                offset: 0,
                end: 1,
                data: "%%%".into(),
            },
            false,
        ),
        page(
            part(2, 80, b"ROR\n"),
            part(0, 9000, &vec![b'x'; 8193]),
            false,
        ),
    ] {
        assert!(scan_page("op", &invalid, &mut out, &mut err).is_err());
        assert_eq!(serde_json::to_string(&out).unwrap(), before);
        assert_eq!(err.offset, 0);
    }
    assert!(scan_page("different", &good, &mut out, &mut err).is_err());
}

#[test]
fn invalid_persisted_cursors_cannot_lose_a_partial_line_or_block_other_readers() {
    use serde_json::json;
    for saved in [
        json!({"offset":2,"observed_end":1}),
        json!({"offset":1,"observed_end":1,"line_start":2}),
        json!({"offset":512,"observed_end":512,"block":vec![65;512]}),
        json!({"offset":1,"observed_end":1,"preceding":[97]}),
        json!({"offset":512,"observed_end":512}),
        json!({"offset":1,"observed_end":1,"block":[65],"sealed":true}),
        json!({"offset":0,"observed_end":1,"sealed":true}),
        json!({"offset":1,"observed_end":1,"block":[65],"excerpt":{"start":0,"level":"Output","bytes":[65]}}),
    ] {
        let mut out: StreamCursor = serde_json::from_value(saved).unwrap();
        let p = page(part(out.offset, out.offset, b""), part(0, 0, b""), true);
        assert!(scan_page("op", &p, &mut out, &mut StreamCursor::default()).is_err());
    }
}

#[test]
fn late_markers_in_very_long_lines_keep_context_but_bound_checkpoint_and_display() {
    let mut out = StreamCursor::default();
    let mut err = StreamCursor::default();
    let chunk = vec![b'x'; 8192];
    for _ in 0..32 {
        let off = out.offset;
        let p = page(part(off, off + 8192, &chunk), part(0, 0, b""), false);
        assert!(scan_page("op", &p, &mut out, &mut err).unwrap().is_empty());
        assert!(serde_json::to_vec(&out).unwrap().len() < 12 * 1024);
    }
    let off = out.offset;
    let suffix = b"\x1b[91mPANIC at parser\n";
    let p = page(
        part(off, off + suffix.len() as u64, suffix),
        part(0, 3, b" \t\n"),
        true,
    );
    let findings = scan_page("op", &p, &mut out, &mut err).unwrap();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(
        (finding.offset, finding.end),
        (0, off + suffix.len() as u64)
    );
    assert_eq!(finding.kind, "error");
    assert!(finding.text.contains("PANIC at parser"));
    assert!(!finding.text.contains('\x1b'));
    assert!(finding.text.len() < 3 * 1024);
}
