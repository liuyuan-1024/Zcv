use super::super::*;
use ed25519_dalek::{Signer as _, SigningKey};

fn release_asset(url: &str, size: u64, sha256: String) -> ReleaseAsset {
    ReleaseAsset {
        url: url.to_owned(),
        size,
        sha256,
    }
}

fn manifest(version: &str) -> ReleaseManifest {
    let digest = "00".repeat(32);
    ReleaseManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        channel: STABLE_CHANNEL.to_owned(),
        version: version.parse().unwrap(),
        published_at: "2026-08-29T00:00:00Z".to_owned(),
        assets: BTreeMap::from([
            (
                "macos-aarch64".to_owned(),
                release_asset(
                    "https://github.com/liuyuan-1024/Zcv/releases/download/v1/Zcv.zip",
                    10,
                    digest.clone(),
                ),
            ),
            (
                "windows-x86_64".to_owned(),
                release_asset(
                    "https://github.com/liuyuan-1024/Zcv/releases/download/v1/Zcv.exe.zip",
                    10,
                    digest,
                ),
            ),
        ]),
    }
}

#[test]
fn signed_manifest_is_verified_before_parsing() {
    let mut seed = [0_u8; 32];
    getrandom::fill(&mut seed).unwrap();
    let signing_key = SigningKey::from_bytes(&seed);
    let bytes = serde_json::to_vec(&manifest("1.0.1")).unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(signing_key.sign(&bytes).to_bytes());
    let public_key =
        base64::engine::general_purpose::STANDARD.encode(signing_key.verifying_key().as_bytes());

    assert_eq!(
        verify_and_parse_manifest(&bytes, signature.as_bytes(), &public_key).unwrap(),
        manifest("1.0.1")
    );

    let mut tampered = bytes;
    tampered.push(b' ');
    assert!(verify_and_parse_manifest(&tampered, signature.as_bytes(), &public_key).is_err());
}

#[test]
fn atomic_json_write_replaces_content_and_preserves_destination_on_failure() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.json");
    std::fs::write(&path, br#"{"status":"old"}"#).unwrap();

    atomic_write_json(&path, &serde_json::json!({"status": "new"})).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\n  \"status\": \"new\"\n}"
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);

    let failed_dir = tempfile::tempdir().unwrap();
    let destination = failed_dir.path().join("state.json");
    std::fs::create_dir(&destination).unwrap();
    assert!(atomic_write_json(&destination, &serde_json::json!({"status": "new"})).is_err());
    assert!(destination.is_dir());
    assert_eq!(std::fs::read_dir(failed_dir.path()).unwrap().count(), 1);
}

#[test]
fn only_newer_matching_platform_release_is_selected() {
    let current = "1.0.0".parse().unwrap();
    let release = manifest("1.1.0")
        .select_newer_release(&current, "macos-aarch64")
        .unwrap()
        .unwrap();
    assert_eq!(release.version, "1.1.0".parse::<Version>().unwrap());
    assert!(
        manifest("1.0.0")
            .select_newer_release(&current, "macos-aarch64")
            .unwrap()
            .is_none()
    );
    assert!(
        manifest("1.1.0")
            .select_newer_release(&current, "macos-x86_64")
            .is_err()
    );
    assert!(
        manifest("1.1.0")
            .select_newer_release(&current, "windows-x86_64")
            .unwrap()
            .is_some()
    );
}

#[test]
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn archive_paths_must_stay_inside_expected_bundle() {
    #[cfg(target_os = "macos")]
    let cases = [
        ("Zcv.app/Contents/MacOS/Zcv", true),
        ("__MACOSX/._Zcv.app", true),
        ("__MACOSX/Zcv.app/._Zcv", true),
        ("../Zcv.app", false),
        ("/Applications/Zcv.app", false),
        ("other/Zcv.app", false),
        ("Zcv.app\\..\\evil", false),
    ];
    #[cfg(target_os = "windows")]
    let cases = [
        ("Zcv/Zcv.exe", true),
        ("../Zcv", false),
        ("/Program Files/Zcv", false),
        ("other/Zcv", false),
        ("Zcv\\..\\evil", false),
        ("__MACOSX/._Zcv.app", false),
    ];
    for (path, expected_ok) in cases {
        assert_eq!(
            validate_archive_entry_path(path).is_ok(),
            expected_ok,
            "path={path}"
        );
    }
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn unsupported_platform_does_not_accept_update_archive_paths() {
    assert!(validate_archive_entry_path("Zcv/Zcv").is_err());
}

#[test]
fn transaction_requires_an_upgrade_and_exact_bundle_path() {
    let result = tempfile::tempdir().unwrap();
    let (install, staged) = if cfg!(target_os = "macos") {
        ("/Applications/Zcv.app", "/tmp/Zcv.app")
    } else {
        ("/Program Files/Zcv", "/tmp/Zcv")
    };
    assert!(
        UpdateTransaction::new(
            "1.0.0".parse().unwrap(),
            "1.0.0".parse().unwrap(),
            PathBuf::from(install),
            PathBuf::from(staged),
            result.path().join("result.json"),
        )
        .is_err()
    );
}

#[test]
#[cfg(target_os = "macos")]
fn translocated_paths_are_detected_by_component() {
    for (path, expected_ok) in [
        (
            "/private/var/folders/ab/cd/T/AppTranslocation/uuid/d/Zcv.app",
            false,
        ),
        ("/Applications/Zcv.app", true),
        ("/tmp/Zcv.app", true),
    ] {
        assert_eq!(
            UpdateInstallation::from_process_path(Path::new(path)).is_ok(),
            expected_ok,
            "path={path}"
        );
    }
}

/// macOS 发布 zip 由 ditto 生成，大文件条目使用 deflate 压缩；验证中央目录解析、解压与 CRC-32。
#[test]
#[cfg(target_os = "macos")]
fn deflated_release_archive_is_valid() {
    let bytes = include_bytes!("fixtures/deflated.zip");
    assert!(validate_archive(bytes).is_ok());

    let archive = zip_archive::ZipArchive::parse(bytes).unwrap();
    for entry in archive.entries().iter().filter(|entry| !entry.is_dir()) {
        archive
            .read_entry(entry)
            .expect("deflate 条目应能正确解压并通过 CRC-32 校验");
    }
}

#[test]
fn download_verification_checks_size_chunks_and_digest() {
    let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let asset = release_asset("https://example.com/Zcv.zip", 3, sha256.to_owned());

    assert!(verify_downloaded(3, sha256, &asset).is_ok());
    assert!(
        verify_downloaded(2, sha256, &asset).is_err(),
        "大小不符必须拒绝"
    );
    assert!(
        verify_downloaded(3, "00", &asset).is_err(),
        "摘要不符必须拒绝"
    );

    let mut verifier = DownloadVerifier::new(&asset);
    assert_eq!(verifier.update(b"a").unwrap(), 1);
    assert_eq!(verifier.update(b"bc").unwrap(), 3);
    assert!(verifier.finish().is_ok());

    let mut oversized = DownloadVerifier::new(&asset);
    assert!(oversized.update(b"abcd").is_err(), "超长流必须立即拒绝");

    for (chunk, message) in [
        (&b"ab"[..], "截断流必须在结束时拒绝"),
        (&b"abd"[..], "内容被篡改必须在结束时拒绝"),
    ] {
        let mut verifier = DownloadVerifier::new(&asset);
        assert_eq!(verifier.update(chunk).unwrap(), chunk.len() as u64);
        assert!(verifier.finish().is_err(), "{message}");
    }
}

#[test]
fn acknowledgement_and_update_result_files_follow_expected_lifecycle() {
    let directory = tempfile::tempdir().unwrap();
    let path = acknowledgement_path(directory.path(), "7-9");
    assert_eq!(path, directory.path().join("ack-7-9.json"));

    write_acknowledgement(directory.path(), "7-9", &path).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["transaction_id"], "7-9");
    assert!(
        write_acknowledgement(
            directory.path(),
            "7-9",
            &directory.path().join("ack-other.json")
        )
        .is_err()
    );

    let result = UpdateResult {
        transaction_id: "42-1".to_owned(),
        from_version: "1.0.0".parse().unwrap(),
        to_version: "1.0.1".parse().unwrap(),
        status: UpdateResultStatus::RolledBack,
        error: Some("签名无效".to_owned()),
    };
    atomic_write_json(&update_result_path(directory.path()), &result).unwrap();

    assert_eq!(take_update_result(directory.path()).unwrap(), Some(result));
    assert!(
        !update_result_path(directory.path()).exists(),
        "结果文件应被消费"
    );
    assert!(take_update_result(directory.path()).unwrap().is_none());
}
