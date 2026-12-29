use std::path::Path;

use super::is_html_path;

#[test]
fn detects_html_and_htm_extensions_case_insensitively() {
    for path in ["index.html", "page.htm", "INDEX.HTML", "PAGE.HTM"] {
        assert!(is_html_path(Path::new(path)), "{path} 应识别为 HTML 文件");
    }
    for path in ["index.xhtml", "style.css", "README.md", "html"] {
        assert!(
            !is_html_path(Path::new(path)),
            "{path} 不应识别为 HTML 文件"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_resolves_default_browser_app_path() {
    let app = super::platform::default_browser_app_path()
        .expect("macOS 应能查询到系统默认浏览器应用路径");
    assert!(app.extension().and_then(|ext| ext.to_str()) == Some("app"));
}
