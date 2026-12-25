use super::*;
use serde_json::json;
use std::io::Write;

#[test]
fn plugin_review_always_explains_frontend_trust_and_wildcard_file_access() {
    let mut manifest: crate::plugins::manifest::Manifest = serde_json::from_value(json!({
        "id": "review-test", "name": "Review test", "version": "1.0.0",
        "frontend": "ui.mjs", "permissions": ["ui", "files:selected"], "fileRoots": ["*"],
        "engines": {"app": "^1.0.0", "pluginApi": "^3.0.0", "uiApi": "^3.0.0"}
    }))
    .unwrap();
    let warnings = plugin_review_warnings(&manifest);
    assert!(warnings
        .iter()
        .any(|warning| warning == "前端与播放器共享界面环境，可执行代码；WASM权限不构成前端沙箱"));
    assert!(warnings
        .iter()
        .any(|warning| warning.contains("删除") && warning.contains("任意文件")));
    manifest.frontend = None;
    assert!(plugin_review_warnings(&manifest)
        .iter()
        .any(|warning| warning.contains("前端沙箱")));
    manifest.permissions.clear();
    manifest.frontend = Some("ui.mjs".into());
    assert!(plugin_review_warnings(&manifest)
        .iter()
        .any(|warning| warning.contains("前端沙箱")));
    manifest.frontend = None;
    manifest.file_roots.clear();
    assert!(plugin_review_warnings(&manifest).is_empty());
}

#[tokio::test]
async fn cancelled_ipc_waiter_keeps_installation_and_package_alive_until_completion() {
    let file = tempfile::NamedTempFile::new().unwrap().into_temp_path();
    let path = file.to_path_buf();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, proceed) = tokio::sync::oneshot::channel();
    let (completed, done) = tokio::sync::oneshot::channel();
    let waiter = tokio::spawn(finish_installation(async move {
        let _ = started.send(());
        proceed.await.map_err(|error| error.to_string())?;
        assert!(file.exists());
        drop(file);
        let _ = completed.send(());
        Ok(())
    }));
    tokio::time::timeout(Duration::from_secs(3), ready)
        .await
        .unwrap()
        .unwrap();
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    assert!(path.exists());
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), done)
        .await
        .unwrap()
        .unwrap();
    assert!(!path.exists());
    assert_eq!(
        finish_installation(async { Err("安装校验失败".into()) })
            .await
            .unwrap_err(),
        "安装校验失败"
    );
}

#[tokio::test]
#[ignore = "Requires network"]
async fn live_catalog_sources_parse_current_online_schema() {
    let http = Http::new().expect("NETWORK: 无法创建公共网络客户端");
    let mut failures = Vec::new();
    for source in [Source::Cdn, Source::Github] {
        let url = source.url();
        let result: AppResult<Vec<u8>> = match tokio::time::timeout(INDEX_TIMEOUT, async {
            let url = secure_url(url)?;
            let mut response = http
                .client(&url)
                .get(url)
                .timeout(INDEX_TIMEOUT)
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .send()
                .await
                .map_err(|error| format!("NETWORK: {error:?}"))?;
            Ok::<_, String>(()).map_err(|error| format!("NETWORK_POLICY: {error}"))?;
            if response.status() != reqwest::StatusCode::OK {
                return Err(format!("HTTP: {}", response.status()));
            }
            if response
                .content_length()
                .is_some_and(|size| size > INDEX_BYTES as u64)
            {
                return Err("SIZE_LIMIT: 商店索引超过 2MiB".into());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| format!("NETWORK: 读取响应失败：{error:?}"))?
            {
                if chunk.len() > INDEX_BYTES.saturating_sub(bytes.len()) {
                    return Err("SIZE_LIMIT: 商店索引超过 2MiB".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err("NETWORK: 读取商店索引超过 20 秒期限".into()),
        };
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                let failure = format!("{} {url}: {error}", source.setting());
                eprintln!("{failure}");
                failures.push(failure);
                continue;
            }
        };
        let catalog = match parse_catalog(&bytes) {
            Ok(catalog) => catalog,
            Err(error) => {
                let failure = format!("{} {url}: SCHEMA: {error}", source.setting());
                eprintln!("{failure}");
                failures.push(failure);
                continue;
            }
        };
        let plugins = catalog
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Plugin)
            .count();
        println!("source={} url={url} schema=1 generatedAt={} plugins={plugins} adapters={} bytes={} indexSha256={}",
            source.setting(), catalog.generated_at, catalog.entries.len() - plugins,
            bytes.len(), hex::encode(Sha256::digest(&bytes)));
        for entry in catalog.entries {
            let artifact = if entry.text("distribution") == "source" {
                "sourceArtifact"
            } else {
                "artifact"
            };
            println!(
                "  {} {} version={} {artifact}.sha256={}",
                entry.kind.as_str(),
                entry.text("id"),
                entry.text("version"),
                entry
                    .fields
                    .get(artifact)
                    .and_then(|value| value.get("sha256"))
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>")
            );
        }
    }
    assert!(
        failures.is_empty(),
        "联网索引验证失败：\n{}",
        failures.join("\n")
    );
}

fn artifact(bytes: &[u8]) -> Artifact {
    Artifact {
        url: "https://nons-dist.example/plugin-example-1.2.0-0123456789abcdef.zip".into(),
        size: Some(bytes.len() as u64),
        sha256: hex::encode(Sha256::digest(bytes)),
        fallbacks: vec![
            "https://github.com/NonsPlayer/example/releases/download/v1.2.0/example-1.2.0.zip"
                .into(),
        ],
    }
}
fn plugin() -> Value {
    let artifact = artifact(b"package");
    json!({
        "id": "example", "kind": "plugin", "name": "Example", "version": "1.2.0",
        "repository": "https://github.com/NonsPlayer/example",
        "authors": [{"name": "Owner"}],
        "release": {"tag": "v1.2.0", "created_at": "2026-10-30T12:00:00Z"},
        "blocked": false, "unavailable": false, "deprecated": false,
        "engines": {"app": "^1.0.0", "pluginApi": "^3.0.0", "uiApi": "^3.0.0"},
        "permissions": ["ui"], "artifact": {
            "url": artifact.url, "size": artifact.size, "sha256": artifact.sha256
        }, "futureMetadata": {"preserved": true}
    })
}
fn adapter() -> Value {
    let mut value = plugin();
    value["kind"] = json!("adapter");
    value["authors"] = json!([{"name": "Miaoyww"}]);
    value["distribution"] = json!("component");
    value["contractVersion"] = json!(crate::music::CONTRACT_VERSION);
    value["platforms"] = json!(["netease", "qqmusic"]);
    value["permissions"] = json!({"system": true, "state": false, "credentials": false});
    value
}
fn catalog(plugin: Vec<Value>, adapters: Vec<Value>) -> AppResult<Catalog> {
    parse_catalog(&serde_json::to_vec(&json!({"schema_version": 1, "generated_at": "2026-10-30T12:00:00Z", "plugins": plugin, "adapters": adapters})).unwrap())
}
fn entry(value: Value) -> Entry {
    if value["kind"] == "plugin" {
        catalog(vec![value], vec![]).unwrap().entries.remove(0)
    } else {
        catalog(vec![], vec![value]).unwrap().entries.remove(0)
    }
}

#[test]
fn catalog_preserves_metadata_and_uses_semver_and_music_contract() {
    let plugin = entry(plugin());
    assert!(plugin.compatible());
    let decorated = plugin.decorated(Some("1.1.0"), false);
    assert_eq!(decorated["futureMetadata"]["preserved"], true);
    assert_eq!(decorated["installedVersion"], "1.1.0");
    assert_eq!(decorated["updateAvailable"], true);
    let mut incompatible = plugin.fields.clone();
    incompatible.get_mut("engines").unwrap()["app"] = json!(">=999.0.0");
    let incompatible = entry(Value::Object(incompatible));
    assert!(!incompatible.compatible());
    assert!(incompatible.review(None, false, "1.2.0").is_err());
    let mut value = adapter();
    assert!(entry(value.clone()).compatible());
    value["permissions"] = json!({
        "system": true,
        "state": false,
        "credentials": false
    });
    assert!(entry(value.clone()).compatible());
    value["contractVersion"] = json!(999);
    assert!(!entry(value).compatible());
    let mut invalid = adapter();
    invalid["permissions"]["system"] = json!("yes");
    assert!(catalog(vec![], vec![invalid]).is_err());
}

#[test]
fn catalog_rejects_invalid_schema_and_entries_without_panicking() {
    for value in [
        json!({}),
        json!({"schema_version": 2}),
        json!({"schema_version": 1, "generated_at": "now"}),
    ] {
        assert!(parse_catalog(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    assert!(parse_catalog(&vec![b' '; INDEX_BYTES + 1]).is_err());
    assert!(catalog(vec![plugin(), plugin()], vec![]).is_err());
    for (key, value) in [
        ("blocked", json!("false")),
        ("id", json!("../escape")),
        ("version", json!("latest")),
        ("kind", json!("adapter")),
        ("permissions", json!([42])),
    ] {
        let mut invalid = plugin();
        invalid[key] = value;
        assert!(catalog(vec![invalid], vec![]).is_err(), "accepted {key}");
    }
    let mut invalid = plugin();
    invalid["engines"]["pluginApi"] = json!("invalid");
    assert!(catalog(vec![invalid], vec![]).is_err());
    for repository in [
        None,
        Some(json!("")),
        Some(json!("file:///repo")),
        Some(json!("https://github.com")),
    ] {
        let mut invalid = plugin();
        match repository {
            Some(value) => invalid["repository"] = value,
            None => {
                invalid.as_object_mut().unwrap().remove("repository");
            }
        }
        assert!(catalog(vec![invalid], vec![]).is_err());
    }
    let mut missing_plugin_authors = plugin();
    missing_plugin_authors
        .as_object_mut()
        .unwrap()
        .remove("authors");
    assert!(catalog(vec![missing_plugin_authors], vec![]).is_err());
    let mut missing_authors = adapter();
    missing_authors.as_object_mut().unwrap().remove("authors");
    assert!(catalog(vec![], vec![missing_authors]).is_err());
    let mut missing_adapter_repo = adapter();
    missing_adapter_repo
        .as_object_mut()
        .unwrap()
        .remove("repository");
    assert!(catalog(vec![], vec![missing_adapter_repo]).is_err());
    assert!(catalog(vec![plugin(); MAX_ENTRIES + 1], vec![]).is_err());
}

#[test]
fn blocked_unavailable_source_and_missing_artifact_are_refused_but_deprecated_is_reviewable() {
    for flag in ["blocked", "unavailable"] {
        let mut value = plugin();
        value[flag] = json!(true);
        let entry = entry(value);
        assert!(entry.review(None, false, "1.2.0").is_err());
        assert_eq!(
            entry.decorated(Some("1.0.0"), false)["updateAvailable"],
            false
        );
    }
    let mut deprecated = plugin();
    deprecated["deprecated"] = json!(true);
    assert!(entry(deprecated).review(None, false, "1.2.0").is_ok());
    let mut missing = plugin();
    missing["artifact"] = Value::Null;
    assert!(entry(missing).review(None, false, "1.2.0").is_err());
    let mut source = adapter();
    source["distribution"] = json!("source");
    source["installable"] = json!(false);
    let source = entry(source);
    assert_eq!(source.reason(false), Some(UNFINISHED));
    assert_ne!(source.reason(true), Some(UNFINISHED));
    assert!(source.review(None, false, "1.2.0").is_err());
    assert!(source.review(Some("1.0.0"), true, "1.2.0").is_err());
    assert!(entry(adapter())
        .review(Some("1.0.0"), true, "1.2.0")
        .is_err());
}

#[test]
fn versions_and_identity_require_exact_selection_and_strict_upgrade() {
    let entry = entry(plugin());
    for version in ["1.2.0", "2.0.0", "1.2.0+local"] {
        assert!(entry.review(Some(version), false, "1.2.0").is_err());
    }
    assert!(entry.review(None, false, "1.3.0").is_err());
    assert!(higher_version("1.2.0+new", Some("1.2.0+old")).is_err());
    assert!(higher_version("1.2.0", Some("1.2.0-rc.1")).is_ok());
    assert!(verify_identity("a", "1.0.0", "b", "1.0.0").is_err());
    assert!(verify_identity("a", "1.0.0", "a", "1.0.1").is_err());
    assert!(verify_identity("a", "1.0.0", "a", "1.0.0").is_ok());
}

#[test]
fn confirmation_rechecks_catalog_removal_status_version_and_artifact() {
    let initial = catalog(vec![plugin()], vec![]).unwrap();
    let selected = find_entry(&initial, Kind::Plugin, "example").unwrap();
    let reviewed = selected.review(None, false, "1.2.0").unwrap();
    assert!(find_entry(&initial, Kind::Adapter, "example").is_err());
    let empty = catalog(vec![], vec![]).unwrap();
    assert!(find_entry(&empty, Kind::Plugin, "example").is_err());
    for flag in ["blocked", "unavailable"] {
        let mut value = plugin();
        value[flag] = json!(true);
        assert!(entry(value).review(None, false, "1.2.0").is_err());
    }
    let mut value = plugin();
    value["version"] = json!("1.3.0");
    assert!(entry(value).review(None, false, "1.2.0").is_err());
    assert!(unchanged_artifact(reviewed, reviewed).is_ok());
    for changed in [
        Artifact {
            size: Some(reviewed.size.unwrap() + 1),
            ..reviewed.clone()
        },
        Artifact {
            sha256: "0".repeat(64),
            ..reviewed.clone()
        },
        Artifact {
            url: "https://github.com/NonsPlayer/other/releases/download/v1.2.0/example.zip".into(),
            ..reviewed.clone()
        },
    ] {
        assert!(unchanged_artifact(&changed, reviewed).is_err());
    }
}

#[test]
fn release_urls_accept_any_http_host_and_redirect() {
    let url = artifact(b"package").url;
    assert!(release_url(&url, false).is_ok());
    for url in [
        "http://github.com/a/b/releases/download/v1/a.zip",
        "https://github.com.evil.test/a/b/releases/download/v1/a.zip",
        "https://github.com@evil.test/a/b/releases/download/v1/a.zip",
        "https://evil.test@github.com/a/b/releases/download/v1/a.zip",
        "https://github.com:8443/a/b/releases/download/v1/a.zip",
        "https://github.com/a/b/archive/refs/heads/main.zip",
        "https://raw.githubusercontent.com/a/b/main/a.zip",
        "https://127.0.0.1/a.zip",
        "https://release-assets.githubusercontent.com.evil.test/asset",
        "https://github.com/a/b/releases/download/v1/a.zip#fragment",
    ] {
        assert!(release_url(url, false).is_ok(), "rejected {url}");
        assert!(release_url(url, true).is_ok(), "rejected redirect {url}");
    }
    assert!(release_url("file:///tmp/package.zip", false).is_err());
}

#[test]
fn cdn_artifacts_derive_github_release_fallbacks() {
    let plugin_entry = entry(plugin());
    assert_eq!(
        plugin_entry.artifact.unwrap().fallbacks,
        [
            "https://github.com/NonsPlayer/example/releases/download/v1.2.0/example-1.2.0.zip",
            "https://github.com/NonsPlayer/example/releases/download/v1.2.0/example-v1.2.0.zip"
        ]
    );
    let adapter = entry(adapter());
    assert_eq!(
        adapter.artifact.unwrap().fallbacks,
        [
            "https://github.com/NonsPlayer/example/releases/download/v1.2.0/example-v1.2.0.zip",
            "https://github.com/NonsPlayer/example/releases/download/v1.2.0/example-1.2.0.zip"
        ]
    );
    let mut github = plugin();
    github["artifact"]["url"] =
        json!("https://github.com/NonsPlayer/example/releases/download/v1.2.0/example-1.2.0.zip");
    assert!(entry(github).artifact.unwrap().fallbacks.is_empty());
    let mut other = plugin();
    other["repository"] = json!("https://gitlab.com/NonsPlayer/example");
    assert!(entry(other).artifact.unwrap().fallbacks.is_empty());
    let mut missing = plugin();
    missing.as_object_mut().unwrap().remove("release");
    assert!(entry(missing).artifact.unwrap().fallbacks.is_empty());
    let mut nested = plugin();
    nested["repository"] = json!("https://github.com/NonsPlayer/example/tree/main");
    assert!(entry(nested).artifact.unwrap().fallbacks.is_empty());
}

#[test]
fn unavailable_reasons_and_download_failures_are_localized() {
    assert_eq!(http_error(404, true), "安装包暂不可用（HTTP 404）");
    assert_eq!(http_error(503, false), "商店索引暂不可用（HTTP 503）");
    let mut source = adapter();
    source["distribution"] = json!("source");
    assert_eq!(entry(source).reason(true), Some("官方已随包安装"));
    for flag in ["blocked", "unavailable"] {
        let mut value = plugin();
        value[flag] = json!(true);
        let reason = entry(value).reason(false).unwrap();
        assert!(!reason.is_ascii());
    }
    assert_eq!(
        permission_label(Kind::Plugin, "files:selected"),
        "申请访问用户选择的外部目录"
    );
    assert_eq!(
        permission_label(Kind::Adapter, "credentials"),
        "敏感权限：读取当前平台账号凭据"
    );
    assert_eq!(
        permission_label(Kind::Adapter, "http"),
        "网络请求：可访问任意 HTTP(S) 地址"
    );
    assert_eq!(
        permission_label(Kind::Adapter, "websocket"),
        "WebSocket 长连接：可访问任意地址"
    );
}

#[test]
fn missing_size_and_bad_artifacts_only_disable_their_own_entry() {
    for (id, artifact, reason) in [
        (
            "null-size",
            json!({"url": "https://github.com/a/b/releases/download/v1/a.zip", "size": null, "sha256": "0".repeat(64)}),
            "缺大小暂不可安装",
        ),
        (
            "bad-url",
            json!({"url": "file:///asset.zip", "size": 4, "sha256": "0".repeat(64)}),
            "安装包链接无效，暂不可安装",
        ),
        (
            "malformed",
            json!({"size": "wrong"}),
            "安装包声明无效，暂不可安装",
        ),
    ] {
        let mut bad = plugin();
        bad["id"] = json!(id);
        bad["artifact"] = artifact.clone();
        let catalog = catalog(vec![bad, plugin()], vec![]).unwrap();
        let bad = find_entry(&catalog, Kind::Plugin, id).unwrap();
        assert_eq!(bad.reason(false), Some(reason));
        assert!(bad.review(None, false, "1.2.0").is_err());
        assert_eq!(bad.decorated(None, false)["artifact"], artifact);
        assert!(find_entry(&catalog, Kind::Plugin, "example")
            .unwrap()
            .review(None, false, "1.2.0")
            .is_ok());
    }
}

async fn fixture_response(response: &'static [u8]) -> reqwest::Response {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = [0; 4096];
        assert!(socket.read(&mut request).unwrap() > 0);
        let _ = socket.write_all(response);
    });
    let http = Http::for_test(
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap(),
    );
    let url = Url::parse(&format!("http://{address}/asset.zip")).unwrap();
    let response = http.client(&url).get(url).send().await.unwrap();
    server.join().unwrap();
    response
}

#[tokio::test]
async fn http_download_stream_checks_hash_declared_limits_and_404() {
    let expected = artifact(b"package");
    let response = fixture_response(
        b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npackage",
    )
    .await;
    let package = download_response(response, &expected).await.unwrap();
    assert_eq!(std::fs::read(&package).unwrap(), b"package");
    verify_file(&package, &expected).unwrap();
    let path = package.to_path_buf();
    drop(package);
    assert!(!path.exists());

    let response = fixture_response(
        b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nchanged",
    )
    .await;
    assert!(download_response(response, &expected)
        .await
        .unwrap_err()
        .contains("SHA256"));
    let response = fixture_response(
        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\npackage",
    )
    .await;
    assert!(download_response(response, &expected)
        .await
        .unwrap_err()
        .contains("长度"));
    let response = fixture_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n8\r\npackage!\r\n0\r\n\r\n").await;
    assert!(download_response(response, &expected)
        .await
        .unwrap_err()
        .contains("超过声明大小"));
    let response = fixture_response(
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(
        download_response(response, &expected).await.unwrap_err(),
        "安装包暂不可用（HTTP 404）"
    );
    let oversized = Artifact {
        size: Some(PACKAGE_BYTES + 1),
        fallbacks: vec![],
        ..expected
    };
    let response =
        fixture_response(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
    assert!(download_response(response, &oversized)
        .await
        .unwrap_err()
        .contains("大小超过"));
}

#[tokio::test]
async fn failed_cdn_download_falls_back_and_verifies_the_same_digest() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for response in [
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npackage".as_slice(),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).unwrap() > 0);
            socket.write_all(response).unwrap();
        }
    });
    let http = Http::for_test(
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap(),
    );
    let artifact = Artifact {
        url: format!("http://{address}/missing.zip"),
        fallbacks: vec![format!("http://{address}/asset.zip")],
        ..artifact(b"package")
    };
    let package = download_artifact(&http, &artifact).await.unwrap();
    assert_eq!(std::fs::read(&package).unwrap(), b"package");
    server.join().unwrap();
}

#[test]
fn streamed_and_retained_packages_check_digest_size_and_mutation() {
    let artifact = artifact(b"package");
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"package").unwrap();
    file.flush().unwrap();
    assert!(verify_file(file.path(), &artifact).is_ok());
    std::fs::write(file.path(), b"changed").unwrap();
    assert!(verify_file(file.path(), &artifact).is_err());
    std::fs::write(file.path(), b"short").unwrap();
    assert!(verify_file(file.path(), &artifact).is_err());
    let mut size = 0;
    checked_size(&mut size, 3, 7).unwrap();
    assert!(checked_size(&mut size, 5, 7).is_err());
    assert!(verify_digest(6, &artifact.sha256, &artifact).is_err());
    let mut bad = artifact.clone();
    bad.size = Some(PACKAGE_BYTES + 1);
    assert!(bad.validate().is_err());
    bad.size = Some(0);
    assert!(bad.validate().is_err());
    bad.size = Some(7);
    bad.sha256 = "not-a-digest".into();
    assert!(bad.validate().is_err());
    bad.sha256 = "g".repeat(64);
    assert!(bad.validate().is_err());
}

#[test]
fn tickets_are_single_use_expire_and_delete_owned_temp_files() {
    let mut tickets = Tickets::default();
    let path = tempfile::NamedTempFile::new().unwrap().into_temp_path();
    let disk_path = path.to_path_buf();
    let review = Review {
        token: "one".into(),
        kind: Kind::Plugin,
        id: "example".into(),
        name: "Example".into(),
        version: "1.2.0".into(),
        installed_version: None,
        permissions: vec![],
        warnings: vec![],
    };
    tickets.0.insert(
        "one".into(),
        Pending {
            expires: token_expiry(),
            source: Source::Cdn,
            artifact: artifact(b"package"),
            file: path,
            review,
        },
    );
    let pending = tickets.take("one").unwrap();
    assert!(tickets.take("one").is_err());
    assert!(disk_path.exists());
    drop(pending);
    assert!(!disk_path.exists());
    let path = tempfile::NamedTempFile::new().unwrap().into_temp_path();
    let disk_path = path.to_path_buf();
    tickets.0.insert(
        "expired".into(),
        Pending {
            expires: Instant::now()
                .checked_sub(TOKEN_TTL)
                .unwrap_or_else(Instant::now),
            source: Source::Cdn,
            artifact: artifact(b"package"),
            file: path,
            review: Review {
                token: "expired".into(),
                kind: Kind::Plugin,
                id: "a".into(),
                name: "A".into(),
                version: "1.0.0".into(),
                installed_version: None,
                permissions: vec![],
                warnings: vec![],
            },
        },
    );
    assert!(tickets.take("expired").is_err());
    assert!(!disk_path.exists());
}

#[test]
fn explicit_source_is_persisted_before_requests_and_implicit_read_preserves_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("store.sqlite3")).unwrap();
    assert_eq!(select_source(&store, None).unwrap(), Source::Cdn);
    assert!(store.setting(SOURCE_KEY).unwrap().is_none());
    let slow_source = select_source(&store, Some(Source::Github)).unwrap();
    assert_eq!(
        store.setting(SOURCE_KEY).unwrap().as_deref(),
        Some("github")
    );
    let fast_source = select_source(&store, Some(Source::Cdn)).unwrap();
    assert_eq!(fast_source, Source::Cdn);
    assert_eq!(slow_source, Source::Github);
    assert_eq!(select_source(&store, None).unwrap(), Source::Cdn);
    assert_eq!(store.setting(SOURCE_KEY).unwrap().as_deref(), Some("cdn"));
}

#[test]
fn native_bundled_version_is_read_from_the_locked_dependency() {
    assert_eq!(native_version("[[package]]\nname = \"unrelated\"\nversion = \"9.0.0\"\n[[package]]\nname = \"nons-adapter-netease\"\nversion = \"1.3.0\"\n").unwrap(), "1.3.0");
    assert!(native_version("").is_err());
    assert!(native_version(include_str!("../../../Cargo.lock")).is_ok());
}

#[test]
fn store_package_attribution_must_match_catalog() {
    let author = AdapterAuthor {
        name: "Owner".into(),
        link: None,
    };
    assert!(verify_attribution(
        "https://github.com/owner/repo",
        std::slice::from_ref(&author),
        Some("https://github.com/owner/repo.git"),
        &[author.clone()],
    )
    .is_ok());
    assert!(verify_attribution(
        "https://github.com/owner/repo",
        std::slice::from_ref(&author),
        Some("https://github.com/owner/other"),
        &[author.clone()],
    )
    .is_err());
    assert!(verify_attribution(
        "https://github.com/owner/repo",
        std::slice::from_ref(&author),
        Some("https://github.com/owner/repo"),
        &[],
    )
    .is_err());
    assert!(verify_attribution(
        "https://github.com/owner/repo",
        std::slice::from_ref(&author),
        Some("https://github.com/owner/repo"),
        &[AdapterAuthor {
            name: "Other".into(),
            link: None,
        }],
    )
    .is_err());
}
