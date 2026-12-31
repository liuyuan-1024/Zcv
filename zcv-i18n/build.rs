//! 编译期从内置 TOML 语言包生成强类型 `TextKey`、`key::*` 常量与 `fmt::*` 格式化函数，并校验各语言包的词条键与占位符完全一致。

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

fn main() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let locales_dir = manifest_dir.join("../assets/locales");
    let zh_path = locales_dir.join("zh-CN.toml");
    let en_path = locales_dir.join("en-US.toml");

    println!("cargo:rerun-if-changed={}", zh_path.display());
    println!("cargo:rerun-if-changed={}", en_path.display());

    let zh = load_locale(&zh_path);
    let en = load_locale(&en_path);
    validate_catalogs(&zh, &en);

    let generated = generate_rust(&zh);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("缺少 OUT_DIR"));
    let out_path = out_dir.join("generated.rs");

    // 仅当生成代码真正变化时覆盖写盘：修改译文正文不触发下游 crate 重编。
    let unchanged = fs::read_to_string(&out_path)
        .map(|existing| existing == generated)
        .unwrap_or(false);
    if !unchanged {
        fs::write(&out_path, generated).expect("无法写入生成的 i18n 代码");
    }
}

fn load_locale(path: &Path) -> BTreeMap<String, BTreeMap<String, String>> {
    let source = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("无法读取语言包 {}：{error}", path.display()));
    let root: toml::Table = toml::from_str(&source)
        .unwrap_or_else(|error| panic!("语言包 {} 不是合法 TOML：{error}", path.display()));

    let mut sections = BTreeMap::new();
    for (section, value) in root {
        assert!(
            is_valid_ident(&section),
            "语言包 {} 的分组名不是合法标识符：{section}",
            path.display()
        );
        let table = value
            .as_table()
            .unwrap_or_else(|| panic!("语言包 {} 的顶层项 {section} 必须是分组表", path.display()));
        let mut entries = BTreeMap::new();
        for (key, value) in table {
            assert!(
                is_valid_ident(key),
                "语言包 {} 的词条键不是合法标识符：{section}.{key}",
                path.display()
            );
            let text = value.as_str().unwrap_or_else(|| {
                panic!(
                    "语言包 {} 的词条 {section}.{key} 必须是字符串",
                    path.display()
                )
            });
            assert!(
                !text.trim().is_empty(),
                "语言包 {} 的词条不能为空：{section}.{key}",
                path.display()
            );
            entries.insert(key.clone(), text.to_owned());
        }
        sections.insert(section, entries);
    }
    sections
}

fn validate_catalogs(
    zh: &BTreeMap<String, BTreeMap<String, String>>,
    en: &BTreeMap<String, BTreeMap<String, String>>,
) {
    let zh_keys = flatten_keys(zh);
    let en_keys = flatten_keys(en);
    let zh_set: BTreeSet<&str> = zh_keys.keys().map(String::as_str).collect();
    let en_set: BTreeSet<&str> = en_keys.keys().map(String::as_str).collect();

    let missing_in_en: Vec<&str> = zh_set.difference(&en_set).copied().collect();
    let extra_in_en: Vec<&str> = en_set.difference(&zh_set).copied().collect();
    assert!(
        missing_in_en.is_empty() && extra_in_en.is_empty(),
        "zh-CN.toml 与 en-US.toml 词条键不一致：en-US 缺失={missing_in_en:?}，en-US 多余={extra_in_en:?}"
    );

    for (full_key, zh_text) in &zh_keys {
        let en_text = &en_keys[full_key];
        let zh_params: BTreeSet<String> =
            extract_ordered_placeholders(zh_text).into_iter().collect();
        let en_params: BTreeSet<String> =
            extract_ordered_placeholders(en_text).into_iter().collect();
        assert_eq!(
            zh_params, en_params,
            "词条 {full_key} 在 zh-CN.toml 与 en-US.toml 中的占位符不一致"
        );
        for param in &zh_params {
            assert!(
                is_valid_ident(param) && !is_rust_keyword(param),
                "词条 {full_key} 的占位符名称非法：{param}"
            );
        }
    }
}

fn flatten_keys(sections: &BTreeMap<String, BTreeMap<String, String>>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (section, entries) in sections {
        for (key, value) in entries {
            out.insert(format!("{section}.{key}"), value.clone());
        }
    }
    out
}

fn extract_ordered_placeholders(template: &str) -> Vec<String> {
    let mut ordered = Vec::new();
    let mut seen = BTreeSet::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        let name = &after_open[..close];
        if seen.insert(name.to_owned()) {
            ordered.push(name.to_owned());
        }
        rest = &after_open[close + 1..];
    }
    ordered
}

struct TemplateEntry<'a> {
    key: &'a str,
    index: usize,
    params: Vec<String>,
}

fn generate_rust(zh: &BTreeMap<String, BTreeMap<String, String>>) -> String {
    let mut key_names = Vec::new();
    let mut static_sections: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
    let mut template_sections: BTreeMap<&str, Vec<TemplateEntry<'_>>> = BTreeMap::new();

    for (section, entries) in zh {
        for (key, text) in entries {
            let index = key_names.len();
            key_names.push(format!("{section}.{key}"));
            let params = extract_ordered_placeholders(text);
            if params.is_empty() {
                static_sections
                    .entry(section.as_str())
                    .or_default()
                    .push((key.as_str(), index));
            } else {
                template_sections
                    .entry(section.as_str())
                    .or_default()
                    .push(TemplateEntry {
                        key: key.as_str(),
                        index,
                        params,
                    });
            }
        }
    }

    assert!(
        key_names.len() <= u16::MAX as usize,
        "词条总数超出 u16 上限"
    );

    let mut out = String::with_capacity(64 * 1024);
    writeln!(
        &mut out,
        "// 自动生成文件：由 build.rs 根据 assets/locales/*.toml 生成，请勿手改。\n"
    )
    .unwrap();
    writeln!(&mut out, "const KEY_COUNT: usize = {};", key_names.len()).unwrap();
    writeln!(&mut out, "const KEY_NAMES: [&str; KEY_COUNT] = [").unwrap();
    for name in &key_names {
        writeln!(&mut out, "    {name:?},").unwrap();
    }
    writeln!(&mut out, "];\n").unwrap();

    writeln!(&mut out, "/// 无占位符的静态词条键。").unwrap();
    writeln!(&mut out, "pub mod key {{").unwrap();
    for (section, items) in &static_sections {
        writeln!(&mut out, "    pub mod {section} {{").unwrap();
        writeln!(&mut out, "        use crate::TextKey;").unwrap();
        for (key, index) in items {
            let const_name = key.to_ascii_uppercase();
            writeln!(
                &mut out,
                "        pub const {const_name}: TextKey = TextKey({index});"
            )
            .unwrap();
        }
        writeln!(&mut out, "    }}").unwrap();
    }
    writeln!(&mut out, "}}\n").unwrap();

    writeln!(&mut out, "/// 带编译期强类型参数的格式化词条函数。").unwrap();
    writeln!(&mut out, "pub mod fmt {{").unwrap();
    for (section, items) in &template_sections {
        writeln!(&mut out, "    pub mod {section} {{").unwrap();
        writeln!(&mut out, "        use std::fmt::Display;").unwrap();
        writeln!(&mut out, "        use crate::LocaleSource;").unwrap();
        for TemplateEntry { key, index, params } in items {
            let args_sig = params
                .iter()
                .map(|param| format!("{param}: impl Display"))
                .collect::<Vec<_>>()
                .join(", ");
            let args_map = params
                .iter()
                .map(|param| format!("(\"{param}\", &{param} as &dyn Display)"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                &mut out,
                "        pub fn {key}(source: &(impl LocaleSource + ?Sized), {args_sig}) -> String {{"
            )
            .unwrap();
            writeln!(
                &mut out,
                "            crate::format_template(source.locale(), {index}, &[{args_map}])"
            )
            .unwrap();
            writeln!(&mut out, "        }}").unwrap();
        }
        writeln!(&mut out, "    }}").unwrap();
    }
    writeln!(&mut out, "}}").unwrap();

    out
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_rust_keyword(s: &str) -> bool {
    matches!(
        s,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
    )
}
