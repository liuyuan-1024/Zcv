# zcv-crash

本地崩溃采集：panic 最小元数据、独立进程转储、事故摘要。应用入口显式装配，不依赖工作区、普通日志器、上传服务或遥测。

## 模块与生命周期

| 模块 | 所有权与职责 |
| --- | --- |
| `emergency` | 预开 panic 文件、安装最小记录 hook，跳过动态消息和现场堆栈捕获 |
| `runtime` | 主进程持有原生处理器与采集器，限定握手和关闭等待，回收所有初始化失败路径的子进程 |
| `collector` | 同一可执行文件的辅助进程入口，持有会话保护，独占转储文件写入 |
| `report` | 解析转储异常流，汇合会话与 panic 材料，原子发布摘要 |
| `platform` | 原生异常、线程暂停与 Windows 超时保护，不依赖业务 UI |

启动连接和就绪确认共用 10 秒期限；正常关闭的消息发送、连接释放及进程退出共用 3 秒期限。普通通信由工作线程执行；失败时先回收对端，再释放未消费的连接结果。进程守卫先于连接销毁，避免 Windows socket 析构等待仍存活的对端。

原生危险现场只置位已准备的保护状态并执行采集库协议，不创建通信线程。Windows 保护线程在请求之前启动计时；panic 时在应急写入之前置位。超时通过预开的句柄先结束采集器，再结束目标。macOS 使用采集库的原生发送与确认期限。

panic 文件保存分类、位置和线程，不执行 `Backtrace::force_capture` 或文件同步等待。完整堆栈依赖转储及匹配发布符号；采集失败不能宣称已有堆栈。应急 IO 仍为尽力写入，不保证断电或系统 IO 故障下的持久性。

## 验证与限制

```bash
cargo test -p zcv-crash --lib
cargo test -p zcv-crash --test collector -- panic-without-collector stalled-startup
cargo test -p zcv-crash --test collector
```

测试替身、故意 panic 和原生异常只存在于测试目标，不提供产品菜单、生产测试 API 或 Cargo feature。真实转储需要允许本地 IPC 的原生执行环境；macOS 结果不能代替 Windows，开发构建不能代替发布包的采集与源码定位。详细材料、隐私和验证缺口见 [日志系统使用说明](../docs/日志系统使用说明.md)。
