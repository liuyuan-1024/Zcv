use super::super::*;
use ed25519_dalek::{Signer as _, SigningKey};

fn manifest(version: &str) -> ReleaseManifest {
    ReleaseManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        channel: STABLE_CHANNEL.to_owned(),
        version: version.parse().unwrap(),
        published_at: "2026-08-29T00:00:00Z".to_owned(),
        assets: BTreeMap::from([
            (
                "macos-aarch64".to_owned(),
                ReleaseAsset {
                    url: "https://github.com/liuyuan-1024/Zcv/releases/download/v1/Zcv.zip"
                        .to_owned(),
                    size: 10,
                    sha256: "00".repeat(32),
                },
            ),
            (
                "windows-x86_64".to_owned(),
                ReleaseAsset {
                    url: "https://github.com/liuyuan-1024/Zcv/releases/download/v1/Zcv.exe.zip"
                        .to_owned(),
                    size: 10,
                    sha256: "00".repeat(32),
                },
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
fn atomic_json_write_replaces_existing_content() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.json");
    std::fs::write(&path, br#"{"status":"old"}"#).unwrap();

    atomic_write_json(&path, &serde_json::json!({"status": "new"})).unwrap();

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\n  \"status\": \"new\"\n}"
    );
    assert!(!path.with_extension("json.tmp").exists());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_replace_failure_preserves_existing_destination() {
    let directory = tempfile::tempdir().unwrap();
    let temporary = directory.path().join("state.json.tmp");
    let destination = directory.path().join("state.json");
    std::fs::write(&temporary, b"new").unwrap();
    std::fs::create_dir(&destination).unwrap();

    assert!(platform::replace_file(&temporary, &destination).is_err());
    assert!(destination.is_dir());
    assert!(temporary.is_file());
}

#[test]
fn only_newer_matching_platform_release_is_selected() {
    let release = manifest("1.1.0")
        .select_newer_release(&"1.0.0".parse().unwrap(), "macos-aarch64")
        .unwrap()
        .unwrap();
    assert_eq!(release.version, "1.1.0".parse::<Version>().unwrap());
    assert!(
        manifest("1.0.0")
            .select_newer_release(&"1.0.0".parse().unwrap(), "macos-aarch64")
            .unwrap()
            .is_none()
    );
    assert!(
        manifest("1.1.0")
            .select_newer_release(&"1.0.0".parse().unwrap(), "macos-x86_64")
            .is_err()
    );
    assert!(
        manifest("1.1.0")
            .select_newer_release(&"1.0.0".parse().unwrap(), "windows-x86_64")
            .unwrap()
            .is_some()
    );
}

#[test]
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn archive_paths_must_stay_inside_expected_bundle() {
    #[cfg(target_os = "macos")]
    {
        assert!(validate_archive_entry_path("Zcv.app/Contents/MacOS/Zcv").is_ok());
        assert!(validate_archive_entry_path("__MACOSX/._Zcv.app").is_ok());
        assert!(validate_archive_entry_path("__MACOSX/Zcv.app/._Zcv").is_ok());
        assert!(validate_archive_entry_path("../Zcv.app").is_err());
        assert!(validate_archive_entry_path("/Applications/Zcv.app").is_err());
        assert!(validate_archive_entry_path("other/Zcv.app").is_err());
        assert!(validate_archive_entry_path("Zcv.app\\..\\evil").is_err());
    }
    #[cfg(target_os = "windows")]
    {
        assert!(validate_archive_entry_path("Zcv/Zcv.exe").is_ok());
        assert!(validate_archive_entry_path("../Zcv").is_err());
        assert!(validate_archive_entry_path("/Program Files/Zcv").is_err());
        assert!(validate_archive_entry_path("other/Zcv").is_err());
        assert!(validate_archive_entry_path("Zcv\\..\\evil").is_err());
        assert!(validate_archive_entry_path("__MACOSX/._Zcv.app").is_err());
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
    let install_path = if cfg!(target_os = "macos") {
        PathBuf::from("/Applications/Zcv.app")
    } else {
        PathBuf::from("/Program Files/Zcv")
    };
    let staged_path = if cfg!(target_os = "macos") {
        PathBuf::from("/tmp/Zcv.app")
    } else {
        PathBuf::from("/tmp/Zcv")
    };
    assert!(
        UpdateTransaction::new(
            "1.0.0".parse().unwrap(),
            "1.0.0".parse().unwrap(),
            install_path,
            staged_path,
            result.path().join("result.json"),
        )
        .is_err()
    );
}

#[test]
#[cfg(target_os = "macos")]
fn translocated_paths_are_detected_by_component() {
    assert!(
        UpdateInstallation::from_process_path(Path::new(
            "/private/var/folders/ab/cd/T/AppTranslocation/uuid/d/Zcv.app"
        ))
        .is_err()
    );
    assert!(UpdateInstallation::from_process_path(Path::new("/Applications/Zcv.app")).is_ok());
    assert!(UpdateInstallation::from_process_path(Path::new("/tmp/Zcv.app")).is_ok());
}

/// macOS 发布 zip 由 ditto 生成，大文件条目使用 deflate 压缩。
/// 使用真实 deflate 样本回归验证中央目录解析、Deflate 解压与 CRC-32 校验。
#[test]
#[cfg(target_os = "macos")]
fn deflated_release_archive_is_valid() {
    let bytes = include_bytes!("fixtures/deflated.zip");
    let result = validate_archive(bytes);
    assert!(result.is_ok(), "deflate 条目解析失败：{result:?}");

    let archive = zip_archive::ZipArchive::parse(bytes).unwrap();
    for entry in archive.entries() {
        if !entry.is_dir() {
            archive
                .read_entry(entry)
                .expect("deflate 条目应能正确解压并通过 CRC-32 校验");
        }
    }
}

#[test]
fn downloaded_digest_and_size_are_both_verified() {
    let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let asset = ReleaseAsset {
        url: "https://example.com/Zcv.zip".to_owned(),
        size: 3,
        sha256: sha256.to_owned(),
    };
    assert!(verify_downloaded(3, sha256, &asset).is_ok());
    assert!(
        verify_downloaded(2, sha256, &asset).is_err(),
        "大小不符必须拒绝"
    );
    assert!(
        verify_downloaded(3, "00", &asset).is_err(),
        "摘要不符必须拒绝"
    );
}

#[test]
fn streaming_download_verifier_checks_chunks_size_and_digest() {
    let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let asset = ReleaseAsset {
        url: "https://example.com/Zcv.zip".to_owned(),
        size: 3,
        sha256: sha256.to_owned(),
    };

    let mut verifier = DownloadVerifier::new(&asset);
    assert_eq!(verifier.update(b"a").unwrap(), 1);
    assert_eq!(verifier.update(b"bc").unwrap(), 3);
    assert!(verifier.finish().is_ok());

    let mut oversized = DownloadVerifier::new(&asset);
    assert!(oversized.update(b"abcd").is_err(), "超长流必须立即拒绝");

    let mut truncated = DownloadVerifier::new(&asset);
    assert_eq!(truncated.update(b"ab").unwrap(), 2);
    assert!(truncated.finish().is_err(), "截断流必须在结束时拒绝");

    let mut corrupted = DownloadVerifier::new(&asset);
    assert_eq!(corrupted.update(b"abd").unwrap(), 3);
    assert!(corrupted.finish().is_err(), "内容被篡改必须在结束时拒绝");
}

#[test]
fn acknowledgement_path_is_shared_by_app_and_helper() {
    let directory = tempfile::tempdir().unwrap();
    let path = acknowledgement_path(directory.path(), "7-9");
    assert_eq!(path, directory.path().join("ack-7-9.json"));

    write_acknowledgement(directory.path(), "7-9", &path).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["transaction_id"], "7-9");

    let other = directory.path().join("ack-other.json");
    assert!(write_acknowledgement(directory.path(), "7-9", &other).is_err());
}

#[test]
fn update_result_is_consumed_after_reading() {
    let directory = tempfile::tempdir().unwrap();
    let result = UpdateResult {
        transaction_id: "42-1".to_owned(),
        from_version: "1.0.0".parse().unwrap(),
        to_version: "1.0.1".parse().unwrap(),
        status: UpdateResultStatus::RolledBack,
        error: Some("签名无效".to_owned()),
    };
    atomic_write_json(&update_result_path(directory.path()), &result).unwrap();

    let first = take_update_result(directory.path()).unwrap().unwrap();
    assert_eq!(first, result);
    assert!(
        !update_result_path(directory.path()).exists(),
        "结果文件应被消费"
    );
    assert!(take_update_result(directory.path()).unwrap().is_none());
}
