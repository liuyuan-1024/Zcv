# zcv-find

查找交互能力域：共享查找会话、文档内查找工具项、项目内查找视图及工作区接入。

## 命名

界面统一使用“在文档中查找”“在文档中替换”和“在项目中查找”。文档指当前 Item 承载的内容，可包含普通文档、组合文档或差异投影；项目查找扫描当前项目的文件内容。

交互层使用 `Find` 命名：`DocumentFindButton` 与 `DocumentFindRow` 提供文档入口，`ProjectFindView` 承载项目结果，`FindBar` 和 `FindBarBinding` 管理共享查找会话及其呈现绑定。对应命令为 `find::DeployDocumentFind`、`find::DeployDocumentReplace` 和 `project_find::DeployProjectFind`；键位上下文按宿主使用 `DocumentFindBar`、`ProjectFindBar`、`ProjectDiffFindBar` 和 `GitGraphFindBar`。

底层匹配能力继续使用 `SearchQuery`、`SearchableItem` 与 `search`，由 `zcv-text`、`zcv-project` 和各搜索目标拥有；`zcv-find` 负责查找界面与会话的装配。界面命名不改变查询、结果或编辑状态的所有权。

`query_placeholder` 由创建 `FindBar` 的宿主显式提供，用于说明当前查询范围：

| 宿主 | 占位文字 |
|---|---|
| 普通文档 | 在文档中查找 |
| 项目查找 | 在项目中查找 |
| 差异视图 | 在差异视图中查找 |
| 提交图 | 在提交图中查找 |

`PaneToolbar` 是 Pane 顶部工具区容器，具体功能以工具项接入。`ProjectFindControls` 组合项目查找与结果折叠控件；差异与提交图的 `ProjectDiffControls`、`GitGraphFindControls` 由 `zcv-version-control` 持有。容器负责排列与显隐，功能控件负责目标绑定与操作呈现。

## 所有权与生命周期

- `FindBar` 拥有查询与替换输入、匹配选项、可见性、弱搜索目标及目标事件订阅。匹配结果和活动匹配由目标自身拥有。
- 普通文档使用 Pane 的按需查找会话；项目内查找、差异视图与提交图各自持有会话，切换标签不复制或转移查询状态。
- 工具栏通过 `FindBarBinding` 切换当前呈现的会话；切换时解绑旧目标，隐藏或释放时调用 `clear` 结束绑定。该类型不持有目标强引用，不拥有查询、选项或目标事件订阅。
- 宿主负责解析搜索目标：项目内查找与提交图搜索自身，差异视图搜索内层 `Editor`。固定会话的普通文档工具栏直接更新 `FindBar` 的目标，同样使用其订阅生命周期。
- 文件折叠控件由 `zcv_editor::file_folding_button` 构造，宿主工具栏将其与搜索控件组合；查找会话不持有文件操作或文件列表。

- 查找和替换命令共用部署流程：显式查询种子优先，否则读取目标选区；没有选区时保留已有查询。替换命令始终展开替换行，有选区时聚焦替换框，否则聚焦并全选查询。替换行箭头按钮只改变显示与焦点，不重新读取选区。

## 边界

工作区只提供 `SearchableItem` 和工具栏协议，不依赖具体搜索能力。项目扫描和搜索结果装配属于项目内查找视图；文本匹配与编辑器内导航由对应搜索目标实现。
