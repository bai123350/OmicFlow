use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

#[test]
fn independent_routes_and_mirrors_persist_and_reject_credentials() {
    let mut conn = crate::storage::test_connection();
    let proxy = Route::Custom {
        address: "http://127.0.0.1:8374".into(),
    }
    .validate()
    .unwrap();
    assert!(Route::Custom {
        address: "https://user:pass@proxy.example/".into()
    }
    .validate()
    .is_err());
    assert!(Route::Custom {
        address: "http://proxy.example/path".into()
    }
    .validate()
    .is_err());
    assert!(Route::Custom {
        address: "socks5://127.0.0.1:1080".into()
    }
    .validate()
    .is_ok());
    update(&mut conn, |settings| {
        *settings.route(Category::Model) = proxy.clone();
        Ok(())
    })
    .unwrap();
    update(&mut conn, |settings| {
        *settings.route(Category::Mcp) = Route::Direct;
        Ok(())
    })
    .unwrap();
    let mirrors = Mirrors {
        python: "https://mirror.example/pypi/simple".into(),
        ..Mirrors::default()
    }
    .validate()
    .unwrap();
    let output = update(&mut conn, |settings| {
        settings.mirrors = mirrors.clone();
        Ok(())
    })
    .unwrap();
    assert_eq!(output.model, proxy);
    assert_eq!(output.mcp, Route::Direct);
    assert_eq!(output.code, Route::System);
    assert_eq!(output.mirrors, mirrors);
    assert!(Mirrors {
        conda: "https://mirror.example/channels?key=private".into(),
        ..Mirrors::default()
    }
    .validate()
    .is_err());
    assert!(Mirrors {
        python: "http://mirror.example/simple".into(),
        ..Mirrors::default()
    }
    .validate()
    .is_err());
}

#[tokio::test]
async fn setting_the_code_route_configures_only_the_new_child_environment() {
    let env_for = |command: &Command, name: &str| {
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| {
                if cfg!(windows) {
                    key.to_string_lossy().eq_ignore_ascii_case(name)
                } else {
                    *key == name
                }
            })
            .map(|(_, value)| value.map(|value| value.to_owned()))
    };
    let inherited = std::env::var_os("HTTP_PROXY");
    let mirrors = Mirrors {
        conda: "https://mirrors.example/conda".into(),
        python: "https://mirrors.example/simple".into(),
        ca_bundle: String::new(),
    };
    scoped(
        Settings {
            code: Route::Direct,
            mirrors,
            ..Settings::default()
        },
        async {
            let mut child = Command::new("never-spawned");
            CURRENT.with(|settings| settings.configure_code_process(&mut child));
            assert_eq!(env_for(&child, "HTTP_PROXY"), Some(None));
            assert_eq!(env_for(&child, "https_proxy"), Some(None));
            assert_eq!(env_for(&child, "NO_PROXY"), Some(Some("*".into())));
            assert_eq!(
                env_for(&child, "PIP_INDEX_URL"),
                Some(Some("https://mirrors.example/simple".into()))
            );
            assert_eq!(
                env_for(&child, "CONDA_CHANNELS"),
                Some(Some("https://mirrors.example/conda".into()))
            );
            let mut external_mcp = Command::new("never-spawned");
            configure_mcp_process(&mut external_mcp, false).unwrap();
            assert_eq!(env_for(&external_mcp, "HTTP_PROXY"), None);
            assert_eq!(env_for(&external_mcp, "PIP_INDEX_URL"), None);
        },
    )
    .await;
    assert_eq!(std::env::var_os("HTTP_PROXY"), inherited);
}

fn server(reply: &'static str) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let reader = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut stream = BufReader::new(stream);
        let mut frame = String::new();
        while !frame.ends_with("\r\n\r\n") {
            if stream.read_line(&mut frame).unwrap() == 0 {
                break;
            }
        }
        stream.get_mut().write_all(reply.as_bytes()).unwrap();
        frame
    });
    (host, reader)
}

#[tokio::test]
async fn one_api_base_overrides_the_model_route_for_catalog_and_completion() {
    let reject = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (global, global_frame) = server(reject);
    let (specific, completion_frame) = server(reject);
    let (same_base, catalog_frame) = server(reject);
    let a = model_api_base("custom", Some("https://deployment.example/lab/v1")).unwrap();
    let b = model_api_base("custom", Some("https://other.example/v1")).unwrap();
    assert_eq!(a.as_str(), "https://deployment.example/lab/v1/");
    assert!(model_api_base(
        "custom",
        Some("https://user:pass@deployment.example/lab/v1")
    )
    .is_err());
    let default = Route::Custom { address: global };
    let settings = |specific| Settings {
        model: default.clone(),
        model_api_routes: [(a.to_string(), Route::Custom { address: specific })].into(),
        ..Settings::default()
    };
    let request = |base: Url, path| async move {
        let client = model_client(&base).unwrap();
        assert!(client.get(base.join(path).unwrap()).send().await.is_err());
    };
    scoped(settings(specific), async {
        request(a.clone(), "chat/completions").await;
        request(b.clone(), "models").await;
    })
    .await;
    scoped(settings(same_base), request(a.clone(), "models")).await;
    assert!(completion_frame
        .join()
        .unwrap()
        .starts_with("CONNECT deployment.example:443"));
    assert!(catalog_frame
        .join()
        .unwrap()
        .starts_with("CONNECT deployment.example:443"));
    assert!(global_frame
        .join()
        .unwrap()
        .starts_with("CONNECT other.example:443"));
}

#[tokio::test]
async fn routes_model_and_mcp_requests_separately_and_keeps_loopback_direct() {
    let reject = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (model_address, model_wire) = server(reject);
    let (mcp_address, mcp_wire) = server(reject);
    let (local_url, local_wire) =
        server("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    let settings = Settings {
        model: Route::Custom {
            address: model_address,
        },
        mcp: Route::Custom {
            address: mcp_address,
        },
        ..Settings::default()
    };
    scoped(settings, async {
        let endpoint = Url::parse("https://model.example/v1/models").unwrap();
        let builder = || reqwest::Client::builder().timeout(Duration::from_secs(2));
        let model = model_client(&endpoint).unwrap();
        assert!(model
            .get(endpoint)
            .bearer_auth("fixture-secret")
            .send()
            .await
            .is_err());
        let mcp = mcp_client(builder()).unwrap().build().unwrap();
        assert!(mcp.get("https://catalog.example/mcp").send().await.is_err());
        let local = Url::parse(&local_url).unwrap();
        let loopback = model_client(&local).unwrap();
        assert_eq!(
            loopback
                .get(local)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "ok"
        );
    })
    .await;
    let model = model_wire.join().unwrap();
    assert!(model.starts_with("CONNECT model.example:443 HTTP/1.1"));
    assert!(!model.contains("fixture-secret"));
    assert!(mcp_wire
        .join()
        .unwrap()
        .starts_with("CONNECT catalog.example:443 HTTP/1.1"));
    assert!(local_wire.join().unwrap().starts_with("GET / HTTP/1.1"));
}

#[tokio::test]
async fn clients_are_reused_only_for_the_same_route_and_profile() {
    let mut pool = ClientPool::default();
    let profile = ClientProfile::Crossref;
    pool.get(profile, Route::Direct, Client::builder).unwrap();
    pool.get(profile, Route::Direct, || panic!("rebuilt client"))
        .unwrap();
    pool.get(profile, Route::System, Client::builder).unwrap();
    pool.get(ClientProfile::Pubmed, Route::Direct, Client::builder)
        .unwrap();
    assert_eq!(pool.0.len(), 3);
    let system = pool
        .0
        .iter_mut()
        .find(|entry| entry.route == Route::System)
        .unwrap();
    assert!(system.refresh_at.is_some());
    system.refresh_at = Some(Instant::now());
    let mut rebuilt = false;
    pool.get(profile, Route::System, || {
        rebuilt = true;
        Client::builder()
    })
    .unwrap();
    assert!(rebuilt);
    assert_eq!(pool.0.len(), 3);
}
