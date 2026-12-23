# 开发脚本

以下命令从项目根目录执行。脚本负责构建、打包与发布操作；更新协议见 [`zcv-update`](../zcv-update/README.md)，崩溃材料的使用与源码定位见[日志系统使用说明](../docs/日志系统使用说明.md)。

| 脚本 | 用法与职责 | 额外依赖 |
| --- | --- | --- |
| [bundle-mac](bundle-mac) | `scripts/bundle-mac` 生成 `.app`、ZIP 和 DMG；`--no-dmg` 省略 DMG；`--app-only` 只生成应用目录及符号归档 | macOS Apple Silicon、macOS 26 或更新 SDK、Xcode Metal Toolchain、Python 3 |
| [bundle-windows.ps1](bundle-windows.ps1) | `pwsh -File scripts/bundle-windows.ps1` 生成安装目录和 ZIP；`-AppOnly` 省略 ZIP | Windows x86_64、MSVC、Windows SDK、PowerShell、Python |
| [release-update](release-update) | `scripts/release-update <私钥路径> [--no-build]` 生成并签署更新清单，核对源码内置公钥；不自动上传或发布 | Bash、Cargo、Git、`curl`；Windows 自动打包需 `pwsh` |
| [generate-app-icons](generate-app-icons) | `scripts/generate-app-icons` 从 SVG 生成 ICNS 和 ICO，两种格式均生成后再覆盖现有图标 | macOS、`rsvg-convert`、`iconutil`、`sips`、Python 3 |
| [check-platform-boundaries](check-platform-boundaries) | `scripts/check-platform-boundaries [--base <提交>]` 检查变更中新增的平台实现；默认与 `HEAD` 比较，CI 传入变更基准 | Bash、Git、`rg` |
| [check-dependencies](check-dependencies) | `scripts/check-dependencies [--target <三元组>]` 检查未使用/错放依赖、禁止回归的冗余轮子、可控核心依赖重复版本与原生构建链白名单 | Python 3、Cargo |
| [verify-debug-symbols](verify-debug-symbols) | `python3 scripts/verify-debug-symbols <二进制> <符号路径> <清单路径>` 校验符号身份并生成归档清单，由打包脚本调用 | Python 3、Git；macOS 另需 Xcode 命令行工具 |

macOS 产物位于 `target/aarch64-apple-darwin/release/`，Windows 产物位于 `target/x86_64-pc-windows-msvc/release/`。更新包命名为 `Zcv_<版本>_darwin_arm64.zip` 和 `Zcv_<版本>_windows_x86_64.zip`。macOS 使用 ad-hoc 签名，未提供 Developer ID 或 Apple 公证。

macOS 打包显式设置 `split-debuginfo=packed`，由 rustc 在清理链接临时文件前生成 `Zcv.dSYM`，打包阶段直接复制该产物，不重新执行 `dsymutil`；随后剥离发布副本中的调试与局部符号并签名。Windows 在组装前检查 EXE、更新助手和 `Zcv.pdb` 均存在。两端均校验实际发布二进制与符号身份；macOS 还检查发布二进制已剥离调试信息、dSYM 包含编译单元与行表。这些检查不等于验证全部依赖的符号完整性。

打包脚本自动生成 `ZCV_BUILD_ID`，发布环境可显式提供该值。符号校验脚本读取它并写入归档清单；单独调用校验脚本时也需要设置。签名后的应用二进制、符号和 `manifest.json` 分别归档到 `symbols-macos/` 或 `symbols-windows/`，不进入用户更新包。

`release-update` 的私钥相对路径以启动脚本时的工作目录为准，私钥不存在或不可读时立即退出。`--no-build` 只使用已有更新包：优先读取上述平台输出目录，再搜索 `target/release-assets/macos/` 与 `target/release-assets/windows/`；搜索目录中出现多个同名产物时拒绝继续。清单与签名写入当前平台的 release 目录；其他宿主使用 macOS 的 release 目录。脚本只生成已发现平台的资产条目，正式发布应按更新协议准备全部平台产物。私钥不得提交到仓库。

清单与签名在临时目录中生成，签名公钥与源码内置公钥一致后才替换正式产物。

## 脚本验证

Bash 语法检查：

```bash
(
    for script in scripts/{bundle-mac,release-update,generate-app-icons,check-platform-boundaries}; do
        bash -n "$script" || exit 1
    done
)
```

修改打包或发布流程后，在对应原生平台实际打包，核对包内主程序与更新助手、符号归档和清单身份；macOS 还需核对签名。修改图标脚本后核对 ICNS 与 ICO 均成功生成。修改边界检查后运行脚本，并用实际变更确认允许的后端／测试目录与禁止的业务分支。语法检查不能替代这些行为验证。
