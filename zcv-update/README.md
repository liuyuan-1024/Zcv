# zcv-update

`zcv-update` 定义 Zcv 自动更新的可信清单、产物校验、压缩包约束和跨进程替换事务。它不持有 GPUI 状态，也不决定何时检查更新。

公共入口是 [`src/update.rs`](src/update.rs)。应用级策略和界面状态由 [`zcv/src/auto_update.rs`](../zcv/src/auto_update.rs) 的 `UpdateManager` 持有。

## 职责边界

```text
GitHub Release
  latest.json + latest.json.sig + macOS / Windows 平台更新包
                         ↓
zcv::UpdateManager：检查、下载、进度与重启时机
                         ↓
zcv-update：签名、哈希、归档、平台安装目录与事务校验
                         ↓
zcv-update-helper：应用退出后替换、启动确认与回滚
```

- `UpdateManager` 在应用启动时检查一次并自动下载可信更新；TopBar 只观察状态，用户只决定何时重启。
- 临时网络失败不在 TopBar 留下失败状态；永久产物错误通过一次性 Toast 告知用户。
- 启动确认失败并回滚后，应用下次启动读取 `last-result.json`，以一次性 Toast 告知失败原因；已应用的更新只记录并从文件系统消费该结果，不打扰用户。
- `zcv-update` 负责纯协议与文件系统操作，不能反向依赖应用 UI。
- helper 只消费应用进程已经验证并写入的事务，不下载更新，也不选择版本。
- 事务状态机、启动确认与结果落盘是 `zcv-update` 的平台无关编排；`zcv-update-helper` 与 `src/platform.rs` 选择的私有后端只提供进程退出等待、路径布局和原子切换/回滚原语；`src/helper/backend.rs` 定义事务协议并持有共同进程启动流程。

## 信任模型

验证顺序是安全边界的一部分：

1. 使用应用内置 Ed25519 公钥验证 `latest.json.sig`。
2. 签名通过后才解析清单并选择更高版本与目标平台产物。
3. 下载后核对文件大小和 SHA-256。
4. 检查 ZIP 路径与展开大小，解压完整 `Zcv.app` 或 Windows `Zcv` 安装目录。
5. 验证平台可执行文件、helper 和版本标记一致性（macOS 另验证 bundle seal）。
6. 写入版本化更新事务，交给独立 helper 完成平台替换。
7. 新版本启动后写入确认；未确认或替换失败时按事务协议回滚。

当前 macOS 包使用零费用 ad-hoc 签名。它提供 bundle 本地完整性校验，但不提供 Developer ID 身份或 Apple 公证。更新来源的身份与防篡改保证来自 Ed25519 清单签名；不要用 Team ID、Gatekeeper 或隐式网络信任替代这条链路。

签名私钥只存在于发布环境，不能提交到仓库、写入文档或打印到日志。源码只保存公钥。

## 发布产物

GitHub Release 必须同时包含：

- `latest.json`
- `latest.json.sig`
- `Zcv_<version>_darwin_arm64.zip`
- `Zcv_<version>_windows_x86_64.zip`

`.github/workflows/release.yml` 分别在 macOS 和 Windows runner 上构建平台包，调用：

- `scripts/bundle-mac --no-dmg`：构建应用和 helper，组装并 ad-hoc 签名完整 app bundle。
- `scripts/bundle-windows.ps1`：构建 `Zcv.exe` 和 helper，组装 Windows 安装目录 ZIP；传入 `--app-only` 时只生成安装目录，不生成 ZIP。若 PowerShell 拒绝运行未签名脚本，可使用 `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\bundle-windows.ps1 --app-only`，执行策略仅对该进程生效。
- `scripts/release-update <私钥路径> [--no-build]`：在 GitHub Actions 发布工作区中自动发现两个平台的构建产物，合并生成清单、签名并核对私钥对应公钥与源码内置公钥一致。`--no-build` 表示跳过发布工作区中的打包步骤，只使用已准备好的更新包。

发布 tag 必须是 `v<版本>`，并与根 `Cargo.toml` 的工作区版本一致。不要手工编辑清单中的大小或 SHA-256。

删除远程版本 tag 时，发布工作流会删除同名 GitHub Release（包括草稿）；没有对应 Release 时无需额外处理。删除事件只会在工作流已进入默认分支时运行。GitHub 一次删除超过三个 tag 不会产生删除事件，这种批量删除需要单独清理 Release。

## 修改约束

- 清单与事务格式变更必须升级对应 schema 版本，并同步应用、helper、生成工具和测试。
- 更新必须替换并验证完整平台安装目录，不只覆盖主可执行文件。
- Windows 更新在应用退出后由 helper 请求释放外部文件占用，备份旧目录并切换新目录；启动确认失败时恢复旧目录。
- 安装目标、暂存目录、确认文件和事务 ID 必须相互校验，不能接受事务外路径。
- 不增加静默回退、未签名清单或跳过哈希的兼容路径。
- 私钥轮换需要先更新应用内置公钥，再使用对应私钥发布后续版本。

## 验证

```bash
cargo check -p zcv-update --all-targets
cargo test -p zcv-update --all-targets
```

涉及应用策略时，还应运行 `zcv` 中自动更新相关测试；涉及打包或发布脚本时，应在 macOS 环境核对生成的三个 Release 资产和公钥一致性。
