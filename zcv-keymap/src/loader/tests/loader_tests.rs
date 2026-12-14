use gpui::{KeyContext, Keymap, Keystroke, OperatingSystem, TestAppContext};
use zcv_actions::FocusOrHidePanel;

use super::*;

/// 三个平台的内置 keymap 都必须能构建，且引用的 action 已注册（集成校验：注册来自 zcv-actions）。
#[gpui::test]
fn every_platform_keymap_builds_every_registered_action(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for (source, json) in [
            (
                "default-macos.json",
                zcv_assets::text("keymaps/default-macos.json").expect("内置 macOS 快捷键应存在"),
            ),
            (
                "default-linux.json",
                zcv_assets::text("keymaps/default-linux.json").expect("内置 Linux 快捷键应存在"),
            ),
            (
                "default-windows.json",
                zcv_assets::text("keymaps/default-windows.json")
                    .expect("内置 Windows 快捷键应存在"),
            ),
        ] {
            let keybindings =
                load_json(source, &json, cx).expect("每个平台的全部内置绑定都应能构建");
            assert!(!keybindings.bindings.is_empty());
            assert!(
                cx.build_action("workspace::Save", None).is_ok(),
                "workspace::Save 应已注册且 keymap 可引用"
            );
        }
    });
}

#[gpui::test]
fn built_in_keymap_rejects_unknown_actions(cx: &mut TestAppContext) {
    let error = cx.update(|cx| {
        load_json(
            "invalid.json",
            r#"[{"bindings":{"ctrl-x":"missing::Action"}}]"#,
            cx,
        )
        .err()
        .expect("未知 action 必须使内置 keymap 加载失败")
    });
    assert!(error.to_string().contains("missing::Action"));
}

#[gpui::test]
fn parameterized_actions_have_distinct_shortcuts(cx: &mut TestAppContext) {
    let keybindings = cx.update(|cx| {
        load_json(
            "parameterized.json",
            r#"[{"bindings":{
                "cmd-shift-e":["dock::FocusOrHidePanel",{"panel":"project-tree"}],
                "cmd-shift-g":["dock::FocusOrHidePanel",{"panel":"version-control"}]
            }}]"#,
            cx,
        )
        .unwrap()
    });

    assert_eq!(
        keybindings.display_shortcut(&FocusOrHidePanel::new("project-tree")),
        Some(display_for_test("cmd-shift-e"))
    );
    assert_eq!(
        keybindings.display_shortcut(&FocusOrHidePanel::new("version-control")),
        Some(display_for_test("cmd-shift-g"))
    );
}

#[test]
fn quick_access_shortcut_is_bound_without_commands_shortcut() {
    for (source, search_keys, removed_command_keys) in [
        ("default-macos.json", "cmd-p", "cmd-shift-p"),
        ("default-linux.json", "ctrl-p", "ctrl-shift-p"),
        ("default-windows.json", "ctrl-p", "ctrl-shift-p"),
    ] {
        let groups = parse_builtin_keymap(source);
        let global = groups
            .iter()
            .find(|group| group.context.is_none() && group.bindings.contains_key(search_keys))
            .unwrap_or_else(|| panic!("{source} 缺少统一入口快捷键"));

        assert_eq!(
            global.bindings.get(search_keys).map(RawAction::name),
            Some("workspace::FocusQuickAccess")
        );
        assert!(
            !global.bindings.contains_key(removed_command_keys),
            "{source} 不应继续绑定 {removed_command_keys}"
        );
    }
}

/// Picker 搜索框使用的嵌套 context 必须可解析。
#[test]
fn composite_context_parses() {
    KeyBindingContextPredicate::parse("Picker > Editor").expect("Picker 嵌套 context 必须可解析");
    KeyBindingContextPredicate::parse(
        "(BufferSearchBar || ProjectSearchBar) && in_replace > Editor",
    )
    .expect("搜索条复合 context 必须可解析");
}

/// 读取内置 keymap 并按 JSONC 语义解析。
fn parse_builtin_keymap(source: &str) -> Vec<RawBindingGroup> {
    let json = zcv_assets::text(&format!("keymaps/{source}"))
        .unwrap_or_else(|_| panic!("缺少内置快捷键 {source}"));
    serde_json_lenient::from_str(&json).expect("keymap 必须是合法 JSONC")
}

/// 注释和尾逗号由统一的 JSONC 解析器处理，字符串内容保持原样。
#[test]
fn jsonc_comments_and_trailing_comma_parse() {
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
}

/// 内置 keymap 的所有 chord 段必须能被 gpui 解析，否则加载时会失败。
#[test]
fn all_builtin_keymap_keystrokes_parse() {
    for (source, os) in [
        ("default-macos.json", OperatingSystem::Mac),
        ("default-linux.json", OperatingSystem::Linux),
        ("default-windows.json", OperatingSystem::Windows),
    ] {
        let groups = parse_builtin_keymap(source);
        for group in &groups {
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

#[test]
fn default_keymap_resolves_to_platform_asset() {
    let (default_source, _) = platform::keymap().unwrap();
    #[cfg(target_os = "macos")]
    assert_eq!(default_source, "default-macos.json");
    #[cfg(target_os = "windows")]
    assert_eq!(default_source, "default-windows.json");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    assert_eq!(default_source, "default-linux.json");
}

#[gpui::test]
fn init_registers_bindings_and_shortcut_queries(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init(cx).unwrap();
        let keybindings = cx.global::<KeyBindings>();
        #[cfg(target_os = "macos")]
        assert_eq!(
            keybindings.display_shortcut(&zcv_actions::Save),
            Some("⌘S".to_string())
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            keybindings.display_shortcut(&zcv_actions::Save),
            Some("Ctrl+S".to_string())
        );
    });
}

/// 提交快捷键必须覆盖版本控制变更树和提交信息编辑器，并遵循各平台主修饰键约定。
#[test]
fn version_control_keymap_binds_commit_on_every_platform() {
    for (source, keys) in [
        ("default-macos.json", "cmd-enter"),
        ("default-linux.json", "ctrl-enter"),
        ("default-windows.json", "ctrl-enter"),
    ] {
        let groups = parse_builtin_keymap(source);
        let version_control = groups
            .iter()
            .find(|group| group.context.as_deref() == Some("GitPanel"))
            .unwrap_or_else(|| panic!("{source} 缺少版本控制提交上下文"));
        assert_eq!(
            version_control.bindings.get(keys).map(RawAction::name),
            Some("version_control::Commit"),
            "{source} 的 {keys} 应提交当前暂存"
        );
    }
}

/// macOS 上会产生字符的 Alt 字母快捷键必须包含 Cmd，避免被输入法优先消费。
#[test]
fn macos_search_shortcuts_keep_cmd_with_alt_letters() {
    let groups = parse_builtin_keymap("default-macos.json");
    let search = groups
        .iter()
        .find(|group| {
            group.context.as_deref()
                == Some("BufferSearchBar || ProjectSearchBar || ProjectDiffSearchBar || GitGraphSearchBar")
        })
        .expect("macOS 搜索上下文应存在");

    for (keys, action) in [
        ("cmd-alt-c", "search::ToggleCaseSensitive"),
        ("cmd-alt-w", "search::ToggleWholeWord"),
        ("cmd-alt-x", "search::ToggleRegex"),
    ] {
        assert_eq!(
            search.bindings.get(keys).map(RawAction::name),
            Some(action),
            "macOS 的 {keys} 应保留 Cmd 以绕过输入法字符处理"
        );
    }

    for keys in ["alt-c", "alt-w", "alt-x"] {
        assert!(
            !search.bindings.contains_key(keys),
            "macOS 不应继续注册会被输入法抢占的 {keys}"
        );
    }
}

#[test]
fn macos_editor_keymap_binds_structured_selection_pair() {
    let groups = parse_builtin_keymap("default-macos.json");
    let editor = groups
        .iter()
        .find(|group| group.context.as_deref() == Some("Editor"))
        .expect("macOS Editor 上下文应存在");

    assert_eq!(
        editor.bindings.get("alt-cmd-right").map(RawAction::name),
        Some("editor::SelectLargerSyntaxNode")
    );
    assert_eq!(
        editor.bindings.get("alt-cmd-left").map(RawAction::name),
        Some("editor::SelectSmallerSyntaxNode")
    );
}

/// 替换框的 Enter 语义由 in_replace 标签分组声明，不得缺失或退化。
#[test]
fn search_replace_input_enter_is_declared_by_in_replace_on_every_platform() {
    for source in [
        "default-macos.json",
        "default-linux.json",
        "default-windows.json",
    ] {
        let groups = parse_builtin_keymap(source);
        let in_replace = groups
            .iter()
            .find(|group| {
                group.context.as_deref()
                    == Some(
                        "(BufferSearchBar || ProjectSearchBar || ProjectDiffSearchBar || GitGraphSearchBar) && in_replace > Editor",
                    )
            })
            .unwrap_or_else(|| panic!("{source} 缺少替换框 in_replace 上下文"));
        assert_eq!(
            in_replace.bindings.get("enter").map(RawAction::name),
            Some("search::ReplaceNext"),
            "{source} 的替换框 Enter 应替换当前匹配"
        );
    }
}

/// 变更树快捷键不得泄漏到同一面板内的提交信息编辑器。
#[test]
fn version_control_tree_keymap_is_scoped_on_every_platform() {
    for source in [
        "default-macos.json",
        "default-linux.json",
        "default-windows.json",
    ] {
        let groups = parse_builtin_keymap(source);
        let changes_tree = groups
            .iter()
            .find(|group| group.context.as_deref() == Some("GitPanel > ChangesList"))
            .unwrap_or_else(|| panic!("{source} 缺少版本控制变更树上下文"));
        assert_eq!(
            changes_tree.bindings.get("space").map(RawAction::name),
            Some("version_control::ToggleStaged"),
            "{source} 的空格键只应在版本控制变更树内切换暂存"
        );
    }
}

/// macOS 显示格式：修饰键与功能键都使用键帽符号。
fn display_for_test(raw: &'static str) -> String {
    let keystrokes: Vec<_> = raw
        .split_whitespace()
        .map(|chord| gpui::KeybindingKeystroke::from_keystroke(Keystroke::parse(chord).unwrap()))
        .collect();
    platform::display_keystrokes(&keystrokes)
}

/// macOS 显示格式：修饰键与功能键都使用键帽符号。
#[cfg(target_os = "macos")]
#[test]
fn macos_display_uses_key_cap_symbols() {
    assert_eq!(display_for_test("cmd-backspace"), "⌘⌫");
    assert_eq!(display_for_test("cmd-shift-e"), "⌘⇧E");
    assert_eq!(display_for_test("cmd--"), "⌘-");
    assert_eq!(display_for_test("alt-cmd--"), "⌥⌘-");
    assert_eq!(display_for_test("ctrl-alt-delete"), "⌃⌥⌦");
    assert_eq!(display_for_test("shift-pageup"), "⇧⇞");
    assert_eq!(display_for_test("cmd-enter"), "⌘↩");
    assert_eq!(display_for_test("alt-left"), "⌥←");
    assert_eq!(display_for_test("shift-tab"), "⇧⇥");
    assert_eq!(display_for_test("cmd-space"), "⌘␣");
    assert_eq!(display_for_test("cmd-a"), "⌘A");
    // chord 段用空格分隔，不粘连
    assert_eq!(display_for_test("ctrl-k ctrl-s"), "⌃K ⌃S");
}

/// Editor 上下文必须始终覆盖行首尾选择绑定，防止 keymap 编辑时被意外删除。
#[gpui::test]
fn editor_keymap_covers_line_selection_extensions(cx: &mut TestAppContext) {
    cx.update(|_cx| {
        for source in [
            "default-macos.json",
            "default-linux.json",
            "default-windows.json",
        ] {
            let groups = parse_builtin_keymap(source);
            let editor = groups
                .iter()
                .find(|group| group.context.as_deref() == Some("Editor"))
                .unwrap_or_else(|| panic!("{source} 缺少 Editor 上下文"));
            for (keys, action) in [
                ("shift-home", "editor::SelectToBeginningOfLine"),
                ("shift-end", "editor::SelectToEndOfLine"),
            ] {
                assert_eq!(
                    editor.bindings.get(keys).map(RawAction::name),
                    Some(action),
                    "{source} 的 {keys} 应绑定 {action}"
                );
            }
        }
    });
}

/// 无选区时终端的 Ctrl-C 必须发送中断字符；有选区时的复制由 `Terminal && selection` 上下文单独声明（见下方优先级测试）。
#[test]
fn terminal_keymap_binds_ctrl_c_to_interrupt_on_every_platform() {
    for source in [
        "default-macos.json",
        "default-linux.json",
        "default-windows.json",
    ] {
        let groups = parse_builtin_keymap(source);
        let terminal = groups
            .iter()
            .find(|group| group.context.as_deref() == Some("Terminal"))
            .unwrap_or_else(|| panic!("{source} 缺少 Terminal 上下文"));
        assert_eq!(
            terminal.bindings.get("ctrl-c").map(RawAction::name),
            Some("terminal::Interrupt"),
            "{source} 的 Ctrl-C 必须发送终端中断"
        );
    }
}

/// 终端粘贴键位在 Windows 与 Linux 保持一致：ctrl-v 与 ctrl-shift-v 都是粘贴。
/// 有意偏离 Zed 的 Linux 惯例（把 ctrl-v 留给 shell 的 literal-next）：
/// Zcv 的终端键位跨平台统一，极少使用的 literal-next 可由用户自定义 keymap 找回。
#[test]
fn terminal_paste_shortcuts_are_uniform_across_platforms() {
    for source in ["default-linux.json", "default-windows.json"] {
        let groups = parse_builtin_keymap(source);
        let terminal = groups
            .iter()
            .find(|group| group.context.as_deref() == Some("Terminal"))
            .unwrap_or_else(|| panic!("{source} 缺少 Terminal 上下文"));
        assert_eq!(
            terminal.bindings.get("ctrl-v").map(RawAction::name),
            Some("editor::Paste"),
            "{source} 终端的 ctrl-v 应为粘贴"
        );
        assert_eq!(
            terminal.bindings.get("ctrl-shift-v").map(RawAction::name),
            Some("editor::Paste"),
            "{source} 终端的 ctrl-shift-v 应保持粘贴"
        );
    }
}

/// 有选区时终端的 ctrl-c 优先解析为复制，无选区时保持中断；
/// 两个平台共用同一组绑定，行为不得分叉。
#[gpui::test]
fn terminal_ctrl_c_prefers_copy_when_selection_exists(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for source in ["default-linux.json", "default-windows.json"] {
            let json = zcv_assets::text(&format!("keymaps/{source}"))
                .unwrap_or_else(|_| panic!("缺少内置快捷键 {source}"));
            let keybindings = load_json(source, &json, cx)
                .unwrap_or_else(|error| panic!("{source} 应能加载：{error}"));
            let keymap = Keymap::new(keybindings.bindings);
            let keystroke = [Keystroke::parse("ctrl-c").expect("ctrl-c 应合法")];

            let with_selection = keymap.bindings_for_input(
                &keystroke,
                &[
                    KeyContext::parse("Workspace").expect("工作区上下文应合法"),
                    KeyContext::parse("Terminal selection").expect("选区上下文应合法"),
                ],
            );
            assert_eq!(
                with_selection
                    .0
                    .first()
                    .map(|binding| binding.action().name()),
                Some("editor::Copy"),
                "{source} 有选区时 ctrl-c 应优先复制"
            );

            let without_selection = keymap.bindings_for_input(
                &keystroke,
                &[
                    KeyContext::parse("Workspace").expect("工作区上下文应合法"),
                    KeyContext::parse("Terminal").expect("终端上下文应合法"),
                ],
            );
            assert_eq!(
                without_selection
                    .0
                    .first()
                    .map(|binding| binding.action().name()),
                Some("terminal::Interrupt"),
                "{source} 无选区时 ctrl-c 应保持中断"
            );
        }
    });
}

/// 内容与 UI 缩放均为全局快捷键；终端在自身上下文覆盖内容缩放键位。
#[test]
fn zoom_keymaps_keep_content_ui_and_terminal_scopes_distinct() {
    for (source, content_keys, ui_keys, terminal_keys) in [
        ("default-macos.json", "cmd-=", "alt-cmd-=", "cmd-="),
        ("default-linux.json", "ctrl-=", "ctrl-alt-=", "ctrl-="),
        ("default-windows.json", "ctrl-=", "ctrl-alt-=", "ctrl-="),
    ] {
        let groups = parse_builtin_keymap(source);
        let global = groups
            .iter()
            .find(|group| group.context.is_none() && group.bindings.contains_key(ui_keys))
            .unwrap_or_else(|| panic!("{source} 缺少当前窗口界面缩放绑定"));

        assert_eq!(
            global.bindings.get(content_keys).map(RawAction::name),
            Some("workspace::IncreaseContentZoom"),
            "{source} 的 {content_keys} 应全局缩放工作区内容"
        );
        assert_eq!(
            global.bindings.get(ui_keys).map(RawAction::name),
            Some("workspace::IncreaseUiZoom"),
            "{source} 的 {ui_keys} 应缩放工作区 UI"
        );

        let terminal = groups
            .iter()
            .find(|group| group.context.as_deref() == Some("Terminal"))
            .unwrap_or_else(|| panic!("{source} 缺少终端上下文"));
        assert_eq!(
            terminal.bindings.get(terminal_keys).map(RawAction::name),
            Some("terminal::IncreaseFontSize"),
            "{source} 的 {terminal_keys} 在终端中应只缩放终端字号"
        );
    }
}

/// 同一按键同时存在全局与终端绑定时，终端焦点必须优先调度终端动作。
#[gpui::test]
fn terminal_font_size_binding_overrides_global_binding(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for (source, keys) in [
            ("default-macos.json", "cmd-="),
            ("default-linux.json", "ctrl-="),
            ("default-windows.json", "ctrl-="),
        ] {
            let json = zcv_assets::text(&format!("keymaps/{source}"))
                .unwrap_or_else(|_| panic!("缺少内置快捷键 {source}"));
            let keybindings = load_json(source, &json, cx)
                .unwrap_or_else(|error| panic!("{source} 应能加载：{error}"));
            let keymap = Keymap::new(keybindings.bindings);
            let (bindings, _) = keymap.bindings_for_input(
                &[Keystroke::parse(keys).expect("字号快捷键应合法")],
                &[
                    KeyContext::parse("Workspace").expect("工作区上下文应合法"),
                    KeyContext::parse("Terminal").expect("终端上下文应合法"),
                ],
            );

            assert_eq!(
                bindings.first().map(|binding| binding.action().name()),
                Some("terminal::IncreaseFontSize"),
                "{source} 的 {keys} 在终端聚焦时应优先调整终端字号"
            );
        }
    });
}

/// 编辑区与终端共用 Pane 标签切换键位，不在终端上下文维护第二套规则。
#[test]
fn macos_pane_keymap_binds_adjacent_tabs_to_cmd_brackets() {
    let groups = parse_builtin_keymap("default-macos.json");
    let pane = groups
        .iter()
        .find(|group| group.context.as_deref() == Some("Pane"))
        .expect("macOS 快捷键应包含 Pane 上下文");

    assert_eq!(
        pane.bindings.get("cmd-[").map(RawAction::name),
        Some("pane::PrevTab")
    );
    assert_eq!(
        pane.bindings.get("cmd-]").map(RawAction::name),
        Some("pane::NextTab")
    );
}

#[test]
fn macos_discard_changes_keymap_is_scoped_to_changes_tree() {
    let groups = parse_builtin_keymap("default-macos.json");
    let bindings = groups
        .iter()
        .filter(|group| {
            group
                .bindings
                .get("cmd-backspace")
                .is_some_and(|action| action.name() == "version_control::DiscardChanges")
        })
        .collect::<Vec<_>>();
    assert_eq!(bindings.len(), 1);
    assert_eq!(
        bindings[0].context.as_deref(),
        Some("GitPanel > ChangesList")
    );
}

#[test]
fn project_tree_and_open_directory_shortcuts_are_consistent_across_platforms() {
    for (source, open_keys, replace_all_keys) in [
        ("default-macos.json", "cmd-o", "cmd-enter"),
        ("default-linux.json", "ctrl-o", "ctrl-enter"),
        ("default-windows.json", "ctrl-o", "ctrl-enter"),
    ] {
        let groups = parse_builtin_keymap(source);
        let global = groups
            .iter()
            .find(|group| group.context.is_none())
            .unwrap_or_else(|| panic!("{source} 缺少全局绑定"));
        assert_eq!(
            global.bindings.get(open_keys).map(RawAction::name),
            Some("workspace::OpenLocalDirectory")
        );

        let tree = groups
            .iter()
            .find(|group| group.context.as_deref() == Some("ProjectTree && not_editing"))
            .unwrap_or_else(|| panic!("{source} 缺少项目树绑定"));
        assert_eq!(
            tree.bindings.get("enter").map(RawAction::name),
            Some("project_tree::TreeActivate")
        );
        assert_eq!(
            tree.bindings.get("f2").map(RawAction::name),
            Some("project_tree::TreeRename")
        );
        assert!(!tree.bindings.contains_key("space"));

        let replace = groups
            .iter()
            .find(|group| {
                group
                    .context
                    .as_deref()
                    .is_some_and(|ctx| ctx.contains("in_replace > Editor"))
            })
            .unwrap_or_else(|| panic!("{source} 缺少替换框绑定"));
        assert_eq!(
            replace.bindings.get("enter").map(RawAction::name),
            Some("search::ReplaceNext")
        );
        assert_eq!(
            replace.bindings.get(replace_all_keys).map(RawAction::name),
            Some("search::ReplaceAll")
        );
    }
}

#[gpui::test]
fn escape_bindings_layer_by_context_without_capturing_terminal(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let escape = [Keystroke::parse("escape").expect("escape 应合法")];
        for source in [
            "default-macos.json",
            "default-linux.json",
            "default-windows.json",
        ] {
            let json = zcv_assets::text(&format!("keymaps/{source}"))
                .unwrap_or_else(|_| panic!("缺少内置快捷键 {source}"));
            let keybindings = load_json(source, &json, cx)
                .unwrap_or_else(|error| panic!("{source} 应能加载：{error}"));
            let keymap = Keymap::new(keybindings.bindings);

            let resolve = |contexts: &[&str]| {
                let parsed: Vec<_> = contexts
                    .iter()
                    .map(|ctx| KeyContext::parse(ctx).expect("测试上下文应合法"))
                    .collect();
                let (bindings, _) = keymap.bindings_for_input(&escape, &parsed);
                bindings.first().map(|binding| binding.action().name())
            };

            assert_eq!(resolve(&["Workspace", "Editor"]), Some("workspace::Cancel"));
            assert_eq!(
                resolve(&["Workspace", "ProjectTree not_editing"]),
                Some("workspace::Cancel")
            );
            assert_eq!(
                resolve(&["Workspace", "GitPanel"]),
                Some("workspace::Cancel")
            );
            assert_eq!(
                resolve(&["Workspace", "outline"]),
                Some("workspace::Cancel")
            );
            assert_eq!(
                resolve(&["Workspace", "Picker", "Editor"]),
                Some("picker::PickerCancel")
            );
            assert_eq!(
                resolve(&["Workspace", "BufferSearchBar", "Editor"]),
                Some("search::ClearSearch")
            );
            assert_eq!(resolve(&["Workspace", "Terminal"]), None);
        }
    });
}
