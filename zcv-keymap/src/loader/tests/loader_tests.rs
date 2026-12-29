use gpui::{KeyContext, Keymap, Keystroke, OperatingSystem, TestAppContext};
use zcv_actions::FocusOrHidePanel;

use super::*;

const PLATFORMS: [(&str, OperatingSystem); 2] = [
    ("default-macos.json", OperatingSystem::Mac),
    ("default-windows.json", OperatingSystem::Windows),
];

fn builtin_json(source: &str) -> String {
    zcv_assets::text(&format!("keymaps/{source}"))
        .unwrap_or_else(|_| panic!("缺少内置快捷键 {source}"))
        .into_owned()
}

fn parse_builtin_keymap(source: &str) -> Vec<RawBindingGroup> {
    serde_json_lenient::from_str(&builtin_json(source)).expect("keymap 必须是合法 JSONC")
}

fn load_builtin_keymap(source: &str, cx: &App) -> Keymap {
    let bindings = load_json(source, &builtin_json(source), cx)
        .unwrap_or_else(|error| panic!("{source} 应能加载：{error}"));
    Keymap::new(bindings)
}

fn find_group<'a>(groups: &'a [RawBindingGroup], context: Option<&str>) -> &'a RawBindingGroup {
    groups
        .iter()
        .find(|group| group.context.as_deref() == context)
        .unwrap_or_else(|| panic!("缺少上下文 {context:?}"))
}

fn assert_bindings(source: &str, group: &RawBindingGroup, expected: &[(&str, &str)]) {
    for &(keys, action) in expected {
        assert_eq!(
            group.bindings.get(keys).map(RawAction::name),
            Some(action),
            "{source}（{:?}）的 {keys} 应绑定 {action}",
            group.context
        );
    }
}

fn resolve_action(keymap: &Keymap, keys: &'static str, contexts: &[&str]) -> Option<&'static str> {
    let keystroke = [Keystroke::parse(keys).expect("测试按键应合法")];
    let parsed: Vec<_> = contexts
        .iter()
        .map(|ctx| KeyContext::parse(ctx).expect("测试上下文应合法"))
        .collect();
    keymap
        .bindings_for_input(&keystroke, &parsed)
        .0
        .first()
        .map(|binding| binding.action().name())
}

fn display_for_test(raw: &'static str) -> String {
    let keystrokes: Vec<_> = raw
        .split_whitespace()
        .map(|chord| gpui::KeybindingKeystroke::from_keystroke(Keystroke::parse(chord).unwrap()))
        .collect();
    platform::display_keystrokes(&keystrokes)
}

/// 校验 JSONC 语法、复合 context 以及双平台内置 keymap 所有键位均可解析。
#[test]
fn keymap_parsing_and_syntax_validation() {
    for predicate in [
        "Picker > Editor",
        "(DocumentFindBar || ProjectFindBar) && in_replace > Editor",
    ] {
        KeyBindingContextPredicate::parse(predicate).expect("嵌套/复合 context 必须可解析");
    }

    let parsed: Value = serde_json_lenient::from_str(
        r#"// 头部注释
{
"url": "https://example.com", // 行尾注释
"escaped": "a\"b // 不是注释",
}"#,
    )
    .expect("带注释和尾逗号的 keymap 应可解析");
    assert_eq!(parsed["url"], "https://example.com");
    assert_eq!(parsed["escaped"], "a\"b // 不是注释");

    for (source, os) in PLATFORMS {
        for group in parse_builtin_keymap(source) {
            for keys in group.bindings.keys() {
                for keystroke in keys.split_whitespace() {
                    Keystroke::parse_with_os(keystroke, os).unwrap_or_else(|error| {
                        panic!("{source} 的键位 {keys:?} 无法解析：{error}")
                    });
                }
            }
        }
    }
}

/// 双平台内置 keymap 的核心绑定、作用域隔离与移除键位保持一致。
#[test]
fn builtin_keymaps_cross_platform_bindings() {
    for (
        source,
        quick_access,
        removed_cmd,
        open_dir,
        commit,
        add_annotation,
        content_zoom,
        ui_zoom,
        discard,
    ) in [
        (
            "default-macos.json",
            "cmd-p",
            "cmd-shift-p",
            "cmd-o",
            "cmd-enter",
            "cmd-shift-a",
            "cmd-=",
            "alt-cmd-=",
            "cmd-backspace",
        ),
        (
            "default-windows.json",
            "ctrl-p",
            "ctrl-shift-p",
            "ctrl-o",
            "ctrl-enter",
            "ctrl-shift-a",
            "ctrl-=",
            "ctrl-alt-=",
            "ctrl-backspace",
        ),
    ] {
        let groups = parse_builtin_keymap(source);

        // 全局绑定：统一入口、打开目录、内容/UI 缩放
        let quick_global = groups
            .iter()
            .find(|g| g.context.is_none() && g.bindings.contains_key(quick_access))
            .unwrap_or_else(|| panic!("{source} 缺少统一入口快捷键"));
        assert_bindings(
            source,
            quick_global,
            &[(quick_access, "workspace::FocusQuickAccess")],
        );
        assert!(
            !quick_global.bindings.contains_key(removed_cmd),
            "{source} 不应继续绑定 {removed_cmd}"
        );
        assert_bindings(
            source,
            find_group(&groups, None),
            &[(open_dir, "workspace::OpenLocalDirectory")],
        );
        let zoom_global = groups
            .iter()
            .find(|g| g.context.is_none() && g.bindings.contains_key(ui_zoom))
            .unwrap_or_else(|| panic!("{source} 缺少当前窗口界面缩放绑定"));
        assert_bindings(
            source,
            zoom_global,
            &[
                (content_zoom, "workspace::IncreaseContentZoom"),
                (ui_zoom, "workspace::IncreaseUiZoom"),
            ],
        );

        // Editor / DiffView / 意图与标注
        assert_bindings(
            source,
            find_group(&groups, Some("Editor")),
            &[
                ("shift-home", "editor::SelectToBeginningOfLine"),
                ("shift-end", "editor::SelectToEndOfLine"),
            ],
        );
        assert_bindings(
            source,
            find_group(&groups, Some("Editor && mode == full")),
            &[
                (add_annotation, "editor::AddAnnotation"),
                ("alt-shift-down", "editor::NextAnnotation"),
                ("alt-shift-up", "editor::PrevAnnotation"),
            ],
        );
        let diff_view = find_group(&groups, Some("DiffView"));
        assert_bindings(
            source,
            diff_view,
            &[
                ("alt-down", "diff_review::NextHunk"),
                ("alt-up", "diff_review::PrevHunk"),
            ],
        );
        assert!(!diff_view.bindings.contains_key("f7"));
        assert!(!diff_view.bindings.contains_key("shift-f7"));

        // 版本控制与变更树作用域隔离
        assert_bindings(
            source,
            find_group(&groups, Some("GitPanel")),
            &[(commit, "version_control::Commit")],
        );
        assert_bindings(
            source,
            find_group(&groups, Some("GitPanel > ChangesList")),
            &[("space", "version_control::ToggleStaged")],
        );
        let discard_groups: Vec<_> = groups
            .iter()
            .filter(|g| {
                g.bindings
                    .get(discard)
                    .is_some_and(|a| a.name() == "version_control::DiscardChanges")
            })
            .collect();
        assert_eq!(discard_groups.len(), 1);
        assert_eq!(
            discard_groups[0].context.as_deref(),
            Some("GitPanel > ChangesList")
        );

        // 终端与项目树、替换框
        assert_bindings(
            source,
            find_group(&groups, Some("Terminal")),
            &[
                ("ctrl-c", "terminal::Interrupt"),
                (content_zoom, "terminal::IncreaseFontSize"),
            ],
        );
        let tree = find_group(&groups, Some("ProjectTree && not_editing"));
        assert_bindings(
            source,
            tree,
            &[
                ("enter", "project_tree::Activate"),
                ("f2", "project_tree::Rename"),
            ],
        );
        assert!(!tree.bindings.contains_key("space"));

        let in_replace = find_group(
            &groups,
            Some(
                "(DocumentFindBar || ProjectFindBar || ProjectDiffFindBar || GitGraphFindBar) && in_replace > Editor",
            ),
        );
        assert_bindings(
            source,
            in_replace,
            &[("enter", "find::ReplaceNext"), (commit, "find::ReplaceAll")],
        );
    }
}

/// 平台特有约定：macOS 禁止纯 Alt 可打印键位、Pane 标签切换；Windows 按词导航与终端粘贴；默认资产解析。
#[test]
fn platform_specific_builtin_keymap_conventions() {
    let (default_source, _) = platform::keymap().unwrap();
    #[cfg(target_os = "macos")]
    assert_eq!(default_source, "default-macos.json");
    #[cfg(target_os = "windows")]
    assert_eq!(default_source, "default-windows.json");

    // macOS：禁止纯 Alt + 单可打印字符（会被输入法消费），且 Pane 绑定 cmd-[ / cmd-]
    let macos = parse_builtin_keymap("default-macos.json");
    for group in &macos {
        for keys in group.bindings.keys() {
            for chord in keys.split_whitespace() {
                let stroke = Keystroke::parse_with_os(chord, OperatingSystem::Mac)
                    .unwrap_or_else(|error| panic!("键位 {keys:?} 解析失败：{error}"));
                let is_single_printable = stroke.key.chars().count() == 1
                    && stroke
                        .key
                        .chars()
                        .next()
                        .is_some_and(|ch| !ch.is_control() && !ch.is_whitespace());
                assert!(
                    !(stroke.modifiers.alt
                        && !stroke.modifiers.platform
                        && !stroke.modifiers.control
                        && is_single_printable),
                    "macOS keymap 禁止纯 Alt 可打印键位：{keys:?}（上下文：{:?}）",
                    group.context
                );
            }
        }
    }
    assert_bindings(
        "default-macos.json",
        find_group(&macos, Some("Pane")),
        &[("cmd-[", "pane::PrevTab"), ("cmd-]", "pane::NextTab")],
    );

    // Windows：Editor 按词/文档导航与 Terminal 双粘贴快捷键
    let windows = parse_builtin_keymap("default-windows.json");
    assert_bindings(
        "default-windows.json",
        find_group(&windows, Some("Editor")),
        &[
            ("ctrl-left", "editor::MoveToPreviousWord"),
            ("ctrl-right", "editor::MoveToNextWord"),
            ("ctrl-backspace", "editor::DeleteToPreviousWordStart"),
            ("ctrl-delete", "editor::DeleteToNextWordEnd"),
            ("ctrl-home", "editor::MoveToBeginning"),
            ("ctrl-end", "editor::MoveToEnd"),
        ],
    );
    assert_bindings(
        "default-windows.json",
        find_group(&windows, Some("Terminal")),
        &[
            ("ctrl-v", "editor::Paste"),
            ("ctrl-shift-v", "editor::Paste"),
        ],
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_display_uses_key_cap_symbols() {
    for (raw, expected) in [
        ("cmd-backspace", "⌘⌫"),
        ("cmd-shift-e", "⌘⇧E"),
        ("cmd--", "⌘-"),
        ("alt-cmd--", "⌥⌘-"),
        ("ctrl-alt-delete", "⌃⌥⌦"),
        ("shift-pageup", "⇧⇞"),
        ("cmd-enter", "⌘↩"),
        ("alt-left", "⌥←"),
        ("shift-tab", "⇧⇥"),
        ("cmd-space", "⌘␣"),
        ("cmd-a", "⌘A"),
        // chord 段用空格分隔，不粘连
        ("ctrl-k ctrl-s", "⌃K ⌃S"),
    ] {
        assert_eq!(display_for_test(raw), expected, "键位 {raw}");
    }
}

/// 校验内置键位加载、未知 action 报错、参数化 action 与运行时绑定追踪。
#[gpui::test]
fn load_json_and_shortcut_tracking(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for (source, _) in PLATFORMS {
            let keybindings =
                load_json(source, &builtin_json(source), cx).expect("全部内置绑定都应能构建");
            assert!(!keybindings.is_empty());
            assert!(cx.build_action("workspace::Save", None).is_ok());
        }

        let error = load_json(
            "invalid.json",
            r#"[{"bindings":{"ctrl-x":"missing::Action"}}]"#,
            cx,
        )
        .expect_err("未知 action 必须使内置 keymap 加载失败");
        assert!(error.to_string().contains("missing::Action"));

        let bindings = load_json(
            "parameterized.json",
            r#"[{"bindings":{
                "cmd-shift-e":["dock::FocusOrHidePanel",{"panel":"project-tree"}],
                "cmd-shift-g":["dock::FocusOrHidePanel",{"panel":"version-control"}]
            }}]"#,
            cx,
        )
        .unwrap();
        cx.bind_keys(bindings);
        assert_eq!(
            display_shortcut(&FocusOrHidePanel::new("project-tree"), cx),
            Some(display_for_test("cmd-shift-e"))
        );
        assert_eq!(
            display_shortcut(&FocusOrHidePanel::new("version-control"), cx),
            Some(display_for_test("cmd-shift-g"))
        );

        init(cx).unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(
            display_shortcut(&zcv_actions::Save, cx),
            Some("⌘S".to_string())
        );
        #[cfg(target_os = "windows")]
        assert_eq!(
            display_shortcut(&zcv_actions::Save, cx),
            Some("Ctrl+S".to_string())
        );

        cx.clear_key_bindings();
        assert_eq!(display_shortcut(&zcv_actions::Save, cx), None);
        cx.bind_keys([
            KeyBinding::new("ctrl-j", zcv_actions::Save, None),
            KeyBinding::new("ctrl-k", zcv_actions::Save, None),
        ]);
        assert_eq!(
            display_shortcut(&zcv_actions::Save, cx),
            Some(display_for_test("ctrl-k"))
        );
        cx.bind_keys([KeyBinding::new("ctrl-k", gpui::NoAction {}, None)]);
        assert_eq!(
            display_shortcut(&zcv_actions::Save, cx),
            Some(display_for_test("ctrl-j"))
        );
    });
}

/// 校验运行时上下文优先级：终端选区复制 vs 中断、终端字号覆盖全局缩放、Escape 分层且不劫持终端。
#[gpui::test]
fn builtin_keymap_context_priority_resolution(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let windows = load_builtin_keymap("default-windows.json", cx);
        assert_eq!(
            resolve_action(&windows, "ctrl-c", &["Workspace", "Terminal selection"]),
            Some("editor::Copy")
        );
        assert_eq!(
            resolve_action(&windows, "ctrl-c", &["Workspace", "Terminal"]),
            Some("terminal::Interrupt")
        );

        for (source, zoom_keys) in [
            ("default-macos.json", "cmd-="),
            ("default-windows.json", "ctrl-="),
        ] {
            let keymap = load_builtin_keymap(source, cx);
            assert_eq!(
                resolve_action(&keymap, zoom_keys, &["Workspace", "Terminal"]),
                Some("terminal::IncreaseFontSize"),
                "{source} 的 {zoom_keys} 在终端聚焦时应优先调整终端字号"
            );

            for (contexts, expected) in [
                (&["Workspace", "Editor"][..], Some("workspace::Cancel")),
                (
                    &["Workspace", "ProjectTree not_editing"],
                    Some("workspace::Cancel"),
                ),
                (&["Workspace", "GitPanel"], Some("workspace::Cancel")),
                (&["Workspace", "outline"], Some("workspace::Cancel")),
                (&["Workspace", "Picker", "Editor"], Some("picker::Cancel")),
                (
                    &["Workspace", "DocumentFindBar", "Editor"],
                    Some("find::ClearFind"),
                ),
                (&["Workspace", "Terminal"], None),
            ] {
                assert_eq!(
                    resolve_action(&keymap, "escape", contexts),
                    expected,
                    "{source} 在 {contexts:?} 下 escape 解析不符"
                );
            }
        }
    });
}
