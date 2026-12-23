use super::*;

// —— 平台无关：内置扩展名清单 ——

#[test]
fn document_extensions_asset_is_valid() {
    let extensions = document_extensions().unwrap();
    assert!(!extensions.is_empty());
    assert!(extensions.contains(&"md".to_owned()));
    assert!(extensions.iter().any(|name| name == "jsonc"));
    for name in &extensions {
        assert!(
            name.bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
            "非法扩展名：{name}"
        );
    }
}

#[test]
fn invalid_extension_lines_are_rejected() {
    assert!(parse_document_extensions("").is_err());
    assert!(parse_document_extensions("\n\n").is_err());
    assert!(parse_document_extensions("md\nRS\n").is_err());
    assert!(parse_document_extensions("md\nc++\n").is_err());
    assert_eq!(
        parse_document_extensions("md\n\nrs\n").unwrap(),
        vec!["md".to_owned(), "rs".to_owned()]
    );
}

// —— Windows：注册表写入 ——

#[cfg(target_os = "windows")]
mod windows_registration {
    use std::{path::Path, ptr};

    use windows_sys::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, RRF_RT_REG_SZ, RegCloseKey,
            RegDeleteTreeW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
        },
    };

    use crate::open_with::platform::windows::{RegistrationNames, write_registration};

    /// 测试专用命名空间，与生产注册完全隔离。
    const TEST_NAMES: RegistrationNames = RegistrationNames {
        prog_id: "Zcv.TestDocument",
        application_exe: "ZcvTest.exe",
        capabilities_key: "Software\\ZcvTest\\Capabilities",
        registered_name: "ZcvTest",
    };

    fn to_wide_null(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }

    fn read_string(subkey: &str, name: &str) -> String {
        let wide_subkey = to_wide_null(subkey);
        let wide_name = to_wide_null(name);
        let mut size_bytes = 0_u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide_subkey.as_ptr(),
                wide_name.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut size_bytes,
            )
        };
        assert_eq!(
            status, ERROR_SUCCESS,
            "读取注册表 {subkey}\\{name} 大小失败"
        );
        let mut buffer = vec![0_u16; (size_bytes as usize) / std::mem::size_of::<u16>()];
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide_subkey.as_ptr(),
                wide_name.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size_bytes,
            )
        };
        assert_eq!(status, ERROR_SUCCESS, "读取注册表 {subkey}\\{name} 值失败");
        let len = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16(&buffer[..len]).unwrap()
    }

    fn remove_tree(subkey: &str) {
        let wide_subkey = to_wide_null(subkey);
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, wide_subkey.as_ptr());
        }
    }

    fn remove_value(subkey: &str, name: &str) {
        let wide_subkey = to_wide_null(subkey);
        let mut key: HKEY = ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide_subkey.as_ptr(),
                0,
                KEY_READ | KEY_SET_VALUE,
                &mut key,
            )
        };
        if status == ERROR_SUCCESS {
            let wide_name = to_wide_null(name);
            unsafe {
                RegDeleteValueW(key, wide_name.as_ptr());
                RegCloseKey(key);
            }
        }
    }

    fn cleanup() {
        remove_tree("Software\\Classes\\Zcv.TestDocument");
        remove_tree("Software\\Classes\\Applications\\ZcvTest.exe");
        remove_tree("Software\\Classes\\.zcvtestmd");
        remove_tree("Software\\Classes\\.zcvtestrs");
        remove_tree("Software\\ZcvTest");
        // RegisteredApplications 被系统和其他应用共用，只能移除自己的值。
        remove_value("Software\\RegisteredApplications", "ZcvTest");
    }

    #[test]
    fn registration_writes_all_key_groups_and_refreshes_path() {
        cleanup();
        let extensions = vec!["zcvtestmd".to_owned(), "zcvtestrs".to_owned()];
        let old_location = Path::new(r"C:\解压位置\Zcv\Zcv.exe");
        if let Err(error) = write_registration(&TEST_NAMES, old_location, &extensions) {
            // 受限环境（如沙箱）会拒绝写 HKEY_CURRENT_USER；此时无法验证注册表契约。
            if error
                .to_string()
                .contains(&format!("Windows 错误码 {ERROR_ACCESS_DENIED}"))
            {
                eprintln!("跳过注册表写入测试：当前环境拒绝访问 HKEY_CURRENT_USER");
                return;
            }
            panic!("写入注册失败：{error:#}");
        }

        assert_eq!(
            read_string("Software\\Classes\\Zcv.TestDocument", ""),
            "Zcv 文档"
        );
        assert_eq!(
            read_string("Software\\Classes\\Zcv.TestDocument\\shell\\open", "Icon"),
            format!("\"{}\"", old_location.display())
        );
        assert_eq!(
            read_string(
                "Software\\Classes\\Zcv.TestDocument\\shell\\open\\command",
                ""
            ),
            format!("\"{}\" \"%1\"", old_location.display())
        );
        assert_eq!(
            read_string(
                "Software\\Classes\\Applications\\ZcvTest.exe\\shell\\open\\command",
                ""
            ),
            format!("\"{}\" \"%1\"", old_location.display())
        );
        assert_eq!(
            read_string("Software\\ZcvTest\\Capabilities", "ApplicationName"),
            "ZcvTest"
        );
        assert_eq!(
            read_string(
                "Software\\ZcvTest\\Capabilities\\FileAssociations",
                ".zcvtestmd"
            ),
            "Zcv.TestDocument"
        );
        assert_eq!(
            read_string(
                "Software\\Classes\\.zcvtestmd\\OpenWithProgids",
                "Zcv.TestDocument"
            ),
            ""
        );
        assert_eq!(
            read_string("Software\\RegisteredApplications", "ZcvTest"),
            "Software\\ZcvTest\\Capabilities"
        );

        // 移动安装目录后的再次启动：命令与图标指向新位置，注册保持一致。
        let new_location = Path::new(r"D:\新位置\release\Zcv.exe");
        write_registration(&TEST_NAMES, new_location, &extensions).unwrap();
        assert_eq!(
            read_string(
                "Software\\Classes\\Zcv.TestDocument\\shell\\open\\command",
                ""
            ),
            format!("\"{}\" \"%1\"", new_location.display())
        );
        assert_eq!(
            read_string(
                "Software\\Classes\\Applications\\ZcvTest.exe\\shell\\open\\command",
                ""
            ),
            format!("\"{}\" \"%1\"", new_location.display())
        );
        cleanup();
    }
}
