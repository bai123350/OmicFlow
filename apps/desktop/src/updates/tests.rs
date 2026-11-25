use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};
use tauri::test::{mock_builder, mock_context, noop_assets};

// This throwaway fixture signs only the following text, with trusted version 2.0.0.
// Neither a private key nor a production signing key is used by these tests.
const PAYLOAD: &[u8] = b"Kagent update test fixture";
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IGVwaGVtZXJhbCB0ZXN0IHB1YmxpYyBrZXkKUldRS1djbDgyR3dReWtEeGNRaGdUUnpMYmwxZUJXaSt3NTEvT2RrOTQ5T0Fwa00zWlF2dytZMGkK";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHRlc3QgZml4dHVyZQpSVVFLV2NsODJHd1F5bklCcXpmOUJZUUVab20zR2FNNThhL1dacDJBbklWc0laTjc1SzdVWjFZT1FOZ3FQY0ZsVzQzOFRQeFBXcWFuU0ZOWmE4QzBNcC9CRm5oTW5uMDlCQUU9CnRydXN0ZWQgY29tbWVudDogdGltZXN0YW1wOjEJZmlsZTpmaXh0dXJlLnR4dAl2ZXJzaW9uOjIuMC4wCjdzSHN1Nk90VUZXNll1RnI0OUhNZGpoQVlsQXVWcUJScmRpYUZuUFoyNGZTRmlETG5XbVZ3RTBZYUVDU3dtcmR5OUMrS1Z6TGFNanpranFBbnMrckRRPT0K";

#[test]
fn release_configuration_requires_a_pinned_key_and_secure_versioned_channel() {
    assert!(check_configuration(None).is_err());
    let config = json!({"endpoints":["https://releases.example.org/latest.json"], "pubkey":PUBKEY,"requireSignedVersion":true});
    assert!(check_configuration(Some(&config)).is_ok());
    for (field, value) in [
        ("endpoints", json!(["http://example.org"])),
        ("endpoints", json!([])),
        ("pubkey", json!("")),
        ("dangerousAcceptInvalidCerts", json!(true)),
        ("requireSignedVersion", json!(false)),
        ("allowDowngrades", json!(true)),
    ] {
        let mut invalid = config.clone();
        invalid[field] = value;
        assert!(check_configuration(Some(&invalid)).is_err(), "{field}");
    }
}

async fn candidate(version: &str, signature: &str, body: &'static [u8]) -> Release {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    let manifest = json!({"version":version, "url":format!("{base}/package"), "signature":signature,"notes":"fixture"}).to_string();
    thread::spawn(move || {
        for (path, data) in [("/release", manifest.as_bytes()), ("/package", body)] {
            let mut stream = server.accept().unwrap().0;
            let mut header = String::new();
            {
                let mut reader = BufReader::new(&stream);
                assert!(reader.read_line(&mut header).unwrap() > 0);
                assert!(header.starts_with(&format!("GET {path} ")));
                loop {
                    header.clear();
                    if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                        break;
                    }
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len()
            )
            .unwrap();
            stream.write_all(data).unwrap();
        }
    });
    let mut context = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        json!({
            "pubkey":PUBKEY, "requireSignedVersion":true,
            "endpoints":[format!("{base}/release")], "dangerousInsecureTransportProtocol":true
        }),
    );
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    let update = app
        .updater_builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .check()
        .await
        .unwrap()
        .unwrap();
    Release::Candidate {
        update: Box::new(update),
        bytes: None,
    }
}

#[tokio::test]
async fn issuer_signature_and_signed_version_gate_installation() {
    let mut valid = candidate("2.0.0", SIGNATURE, PAYLOAD).await;
    assert!(valid.verified("2.0.0").is_err());
    assert!(valid.download("2.0.1").await.is_err());
    valid.download("2.0.0").await.unwrap();
    assert_eq!(valid.verified("2.0.0").unwrap().1, PAYLOAD);
    assert!(valid.verified("3.0.0").is_err());
    for (version, signature, bytes) in [
        ("2.0.0", SIGNATURE, &b"corrupt fixture"[..]),
        ("2.0.0", "", PAYLOAD),
        ("3.0.0", SIGNATURE, PAYLOAD),
    ] {
        let mut rejected = candidate(version, signature, bytes).await;
        assert!(rejected.download(version).await.is_err());
        assert!(rejected.verified(version).is_err());
    }
}
