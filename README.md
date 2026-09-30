# Steam Content SDK

> 面向 Windows、Linux 和 Android 的非官方 Steam 内容访问、Workshop 管理、Depot 下载与 Range 流媒体开发框架。

## 1. 项目定位

Steam Content SDK 的目标，是提供一套可嵌入、多平台、多架构、对多种开发语言友好的 Steam 内容基础设施。

它希望把以下两类能力统一到一个框架中：

- 类似 SteamKit2 的 Steam 协议与服务访问能力；
- 类似 DepotDownloader 的 Manifest、Chunk、文件下载、验证、增量更新和恢复能力。

在此基础上，SDK 还将把面向媒体应用的 Range 读取、缓存和预取作为一等能力。

最终，应用开发者不需要了解 Steam CM 消息、Depot Key、Manifest Request Code、CDN Token、Chunk 解密或断点文件格式，只需要使用自己熟悉语言中的高级接口完成：

```text
登录 Steam
-> 浏览或查询 Workshop
-> 下载内容或打开流
-> 监听结构化状态事件
-> 将结果交给应用界面、播放器或导出流程
```

本项目不是 Steam、Valve 或 Wallpaper Engine 的官方 SDK，也不以实现完整 Steam 桌面客户端为目标。

## 1.1 本地开发与发布边界

当前仓库按两条独立路径推进：个人本地开发路径和未来的公开发布路径。

### 本地开发路径

本地开发、协议实验、loopback 测试、个人设备验证和受控 live smoke test 不等待正式的法律、
许可证、漏洞审计或发布审批。开发者可以在自己的工作区中使用精确锁定的 Schema 输入、合成
Fixture 和自己的测试账号验证技术可行性。此类验证不能被描述为 Valve 授权、官方 Steam 支持、
稳定 API 或已发布产品能力。

本地开发仍必须遵守以下工程安全规则：

- 密码、Refresh Token、Guard Code、CDN Token、签名 URL 和原始账号响应只放在本机安全存储或
  临时受控环境中，不写入 Git、Fixture、日志或诊断包；
- 只使用自己拥有或明确获准使用的账号和内容，不进行账号共享、批量滥用、作弊、绕过访问控制
  或未授权内容分发；
- TLS 必须进行证书和主机名校验，不允许 skip-verify 或自动降级到明文；
- live smoke test 必须有界、有速率限制，并且失败时不保存敏感网络材料；
- 设备、测试账号和真实内容只作为本地证据，不作为公开支持声明。

### 发布路径

公开源码、发布二进制、分发 Schema 或生成输出、提供第三方支持和 WallHub 生产迁移时，才进入
独立的发布审核路径。该路径需要重新审查 Schema provenance、第三方依赖和许可证、漏洞、Steam
条款、隐私、商标、Fixture、跨平台运行证据和发布文案。发布审核未完成不会阻塞本地开发，但会
阻止发布和正式支持声明。

因此，文档中的 `legalStatus: blocked`、许可证审核、漏洞审核和 publication gate 表示发布状态，
不表示个人本地编译、测试、Android 设备验证或受控技术实验被禁止。详细规则见
[`docs/LOCAL_DEVELOPMENT.md`](docs/LOCAL_DEVELOPMENT.md)。

WallHub Android 与 WallHub Webview 收敛为“一个 Rust Steam 后端 + 薄 Kotlin/Node 平台适配”的
依赖顺序、迁移边界和删除门槛见
[`docs/UNIFIED_WALLHUB_BACKEND_ROADMAP.md`](docs/UNIFIED_WALLHUB_BACKEND_ROADMAP.md)。

## 2. 要解决的问题

目前成熟能力分散在不同生态中：

- SteamKit2 提供成熟的 Steam 协议能力，但主要面向 .NET；
- DepotDownloader 提供成熟的内容下载编排，但本质是桌面命令行程序；
- 标准 Android APK 无法直接采用现成的 `.NET console + SteamKit2 + DepotDownloader` 运行模型；
- 不同应用因此重复实现登录、CDN、Manifest、Chunk、恢复、缓存和播放逻辑；
- UI、业务状态和错误语义经常被具体传输实现反向绑定。

Steam Content SDK 希望建立一个统一的深模块：复杂性集中在核心内部，对外只暴露稳定、易用且符合各语言习惯的接口。

WallHub 的最终产品目标不是共享少量 Rust 工具后继续维护多套后端，而是：

```text
Android Compose 图形界面        React/Web 图形界面
          |                           |
少量 Kotlin 平台适配            少量 Desktop/HTTP 平台适配
          +------ 稳定业务 API ------+
                          |
                 一个 Rust 应用服务核心
```

该拓扑由 [`ADR 0016`](docs/adr/0016-unified-application-service-topology.md) 约束。Steam 会话、
Workshop、授权、Manifest/CDN、下载恢复、共享缓存和 Range 流只允许有一份 Rust 实现。

## 3. 核心原则

### 3.1 Rust 是实现语言，不是使用门槛

核心计划使用 Rust 实现，但不要求所有开发者学习或直接编写 Rust。

SDK 将提供：

- Rust crate；
- Android/Kotlin AAR；
- Java API；
- C# NuGet；
- TypeScript/Node npm package；
- C/C++ headers 和预编译库；
- CLI 和诊断工具。

使用者看到的是惯用的 `suspend`、`Flow`、`Task`、`IAsyncEnumerable`、`Promise` 和 `AsyncIterator`，而不是裸指针、JNI 方法或 Rust runtime handle。

### 3.2 一份核心，多种语言绑定

网络协议、下载计划、Chunk 处理、缓存和恢复必须只有一份权威实现。各语言 SDK 只负责：

- 类型转换；
- 生命周期包装；
- 异步模型适配；
- 平台集成；
- 符合该语言习惯的错误和事件接口。

### 3.3 端到端拥有数据面

核心应尽量直接拥有：

```text
HTTP body
-> encrypted chunk buffer
-> decrypt/decompress/verify
-> staging file or stream cache
```

避免数据在 Java、JNI、Rust、Kotlin、C# 或 Node 之间反复完整复制。应用层只接收状态、句柄、必要的小数据对象，以及播放器请求的目标字节。

### 3.4 移动端不是桌面端的缩小版

核心必须从一开始支持：

- 有界内存；
- 可取消任务；
- 进程随时终止；
- 从持久状态重建；
- 网络切换；
- 慢速或不稳定存储；
- 32 位与 64 位地址空间差异；
- Android 后台生命周期。

不能把桌面常驻进程作为所有平台的默认假设。

### 3.5 高层易用，低层可控

SDK 同时提供：

- 面向普通应用开发者的高层内容接口；
- 面向下载器、缓存服务和媒体应用的高级内容接口；
- 面向协议研究和高级工具的低层 Steam 协议接口。

普通调用者不应被迫理解低层协议。

## 4. 最终架构拓扑

```text
┌──────────────────────────────────────────────────────────────┐
│                     Application Layer                        │
│ WallHub / GUI / CLI / Server / Third-party Applications      │
└──────────────────────────────┬───────────────────────────────┘
                               │ Idiomatic Language SDK
┌──────────────────────────────▼───────────────────────────────┐
│                     Language SDK Layer                       │
│ Rust │ Kotlin/Java │ C# │ TypeScript/Node │ C/C++           │
│ Flow │ suspend     │ Task/IAsyncEnumerable │ AsyncIterator   │
└──────────────────────────────┬───────────────────────────────┘
                               │ Stable C ABI / Native API
┌──────────────────────────────▼───────────────────────────────┐
│                 High-level Steam Content Engine              │
│ Session │ Workshop │ Downloads │ Updates │ Streams │ Cache   │
└───────────────┬────────────────┬────────────────┬────────────┘
                │                │                │
┌───────────────▼──────┐ ┌───────▼────────┐ ┌─────▼────────────┐
│ Steam Service Layer │ │ Depot Engine    │ │ Range Stream     │
│ Auth / Guard / UM   │ │ Manifest/File  │ │ readAt/Prefetch  │
│ PICS / Workshop     │ │ Chunk/Recovery │ │ Seek/Cache       │
└───────────────┬──────┘ └───────┬────────┘ └─────┬────────────┘
                └────────────────┼────────────────┘
                                 │
┌────────────────────────────────▼─────────────────────────────┐
│                    Steam Protocol Core                       │
│ CM Discovery │ TCP/WSS │ Framing │ Jobs │ Heartbeat │ Proto  │
└────────────────────────────────┬─────────────────────────────┘
                                 │
┌────────────────────────────────▼─────────────────────────────┐
│                  Transport and Runtime Core                  │
│ HTTP(S) │ DNS │ Proxy │ TLS │ Scheduler │ Memory │ Telemetry │
└────────────────────────────────┬─────────────────────────────┘
                                 │ Platform Interfaces
          ┌──────────────────────┼──────────────────────┐
          │                      │                      │
┌─────────▼─────────┐  ┌─────────▼─────────┐  ┌────────▼──────────┐
│ Android Adapter   │  │ Windows Adapter   │  │ Linux Adapter     │
│ Keystore/Network  │  │ Credential Store │  │ Secret Service   │
│ Lifecycle/Storage│  │ Files/Network     │  │ Files/Network    │
└───────────────────┘  └───────────────────┘  └───────────────────┘
```

WallHub 等上层应用仍负责图形界面、播放器渲染、权限、通知和平台交互；Steam Content SDK 负责内容能力及其一致语义。

## 5. 能力范围

### 5.1 Steam 会话与认证

目标能力：

- CM 服务器发现；
- TCP 和 WebSocket 连接；
- 匿名登录；
- 账户登录；
- Steam Guard 邮件码和移动认证；
- 二维码登录；
- Refresh Token 会话恢复；
- Heartbeat、断线重连和请求关联；
- 宿主提供的安全凭据存储；
- 可观察的结构化会话状态。

核心不得默认持久化明文密码。凭据持久化由平台安全存储 Adapter 完成。

### 5.2 Workshop 服务

目标能力：

- 按 ID 查询项目；
- 搜索、排序、分页和筛选；
- 作者内容；
- 项目详情和评论；
- 用户订阅、收藏及个人内容；
- 结构化的内容类型、标签、统计和交互状态；
- Web API、Community 或 Unified Messages 数据来源适配；
- 数据来源降级和能力报告。

不同数据源可能无法提供完全相同的字段。SDK 必须明确字段来源和缺失状态，不能用空字符串掩盖未知信息。

### 5.3 Steam Depot 内容访问

目标能力：

- App/Depot 信息；
- Depot Key；
- Manifest Request Code；
- Content Server Directory；
- CDN Auth Token；
- Manifest 下载、验证、解析和缓存；
- 文件名解密和安全路径规范化；
- Chunk URL、下载、解密、解压和校验；
- LZMA、Zstd、ZIP 等 Steam 内容格式；
- CDN 选择、健康评分、故障转移和 Token 刷新。

### 5.4 下载与更新引擎

目标能力：

- 单文件、Depot、App 和 Workshop Item 下载；
- 多任务与任务内 Chunk 并发；
- 动态并发和带宽调度；
- 有界网络、解码和写盘流水线；
- 暂停、恢复、取消和重试；
- Manifest 绑定的 Chunk 级 Checkpoint；
- 崩溃和进程终止后的恢复；
- 已有 Chunk 和跨版本内容复用；
- 增量更新及旧文件清理；
- 文件长度、Chunk checksum 和最终文件 hash 验证；
- 磁盘空间预检和 staging；
- 结构化进度、速度和阶段事件；
- 可选全局或任务级限速与优先级。

### 5.5 Range 流媒体引擎

目标能力：

- 根据逻辑字节位置执行 `readAt`；
- 将 Byte Range 映射到 Steam Chunk；
- 前台读取优先于后台预取；
- 同一 Chunk 和重叠 Range 请求去重；
- Seek 后取消过时预取；
- 首部、尾部元数据和连续区间预取；
- 根据吞吐、码率和播放器缓冲动态调整窗口；
- 有界磁盘缓存；
- read-through，即已完成 Chunk 可立即被读取，不等待整个大区间提交；
- 完整文件后台缓存；
- Range、缓存、浪费字节和 rebuffer 遥测。

SDK 提供字节流，不负责跨平台视频画面渲染：

- Android 可接入 Media3；
- Windows 可接入 Media Foundation、VLC 或 FFmpeg；
- Linux 可接入 GStreamer、VLC 或 FFmpeg；
- Node 可将流暴露为 HTTP Range Response。

### 5.6 缓存与恢复

目标能力：

- Manifest Cache；
- Chunk Cache；
- Range Cache；
- 下载 Staging；
- Checkpoint Journal；
- 原子发布；
- Cache 配额与 LRU；
- 版本化且可验证的磁盘格式；
- Cache 损坏检测和安全回退；
- 可选跨任务、跨项目和跨 Manifest Chunk 去重。

## 6. 非目标

首期及可预见范围内不计划实现：

- 完整 Steam 桌面客户端；
- 好友、聊天和语音；
- 市场与交易；
- 库存系统；
- 游戏启动器；
- 云存档和成就；
- DRM 绕过；
- 未授权内容分发；
- 跨平台视频解码和 UI 渲染；
- 绕过 Android、Windows 或 Linux 的平台安全与生命周期规则。

## 7. 建议的 Rust Workspace

```text
steam-content-sdk/
├── crates/
│   ├── steam-types/          # ID、模型、错误、事件和稳定值对象
│   ├── steam-proto/          # Steam protobuf 生成代码
│   ├── steam-transport/      # CM TCP/WSS、HTTP、DNS、Proxy、TLS
│   ├── steam-session/        # 登录、Guard、Token、Heartbeat、重连
│   ├── steam-services/       # UM、PICS、Workshop、Content Directory
│   ├── steam-depot/          # Manifest、Chunk、crypto、compression
│   ├── steam-download/       # 下载计划、调度、写盘、恢复、更新
│   ├── steam-stream/         # Range、prefetch、cache、readAt
│   ├── steam-storage/        # 存储接口和默认文件实现
│   ├── steam-runtime/        # Engine、handle、事件总线和任务生命周期
│   ├── steam-content/        # 面向应用的高级 Rust API
│   └── steam-content-ffi/    # 稳定 C ABI
├── bindings/
│   ├── kotlin/
│   ├── java/
│   ├── dotnet/
│   ├── node/
│   └── cpp/
├── adapters/
│   ├── android/
│   ├── windows/
│   └── linux/
├── examples/
│   ├── rust-cli/
│   ├── android-compose/
│   ├── dotnet-console/
│   ├── node-server/
│   └── cpp-cli/
├── fixtures/
├── conformance/
├── docs/
└── tools/
```

模块依赖必须保持单向。`steam-depot` 不应依赖 Android、Node 或具体 GUI；语言绑定也不应承载业务规则。

## 8. 公共接口分层

### 8.1 高层应用接口

面向绝大多数应用开发者：

```text
SteamContentEngine
SteamAccount
WorkshopClient
DownloadManager
PlaybackStream
ContentCache
```

高层接口隐藏：

- Steam Job ID；
- Protobuf message；
- Depot Key；
- Manifest Request Code；
- CDN Token；
- Chunk ID；
- 压缩格式；
- Checkpoint 文件；
- 重试和 CDN 排序细节。

### 8.2 高级内容接口

面向下载器、缓存代理和媒体应用：

```text
DepotSession
DepotManifest
DownloadPlan
ChunkSource
RangeStream
CheckpointStore
StorageProvider
RetryPolicy
SchedulingPolicy
```

高级调用者可以配置并发、缓存、代理、存储、调度和验证策略，但仍不需要直接处理 Steam 消息帧。

### 8.3 低层协议接口

面向协议研究和高级工具：

```text
SteamConnection
SteamSession
SteamJob
UnifiedMessageClient
ContentDirectoryClient
```

低层接口必须显式标记稳定级别。Steam 内部协议变化不应无意破坏高层内容接口。

## 9. 跨语言 ABI 设计

### 9.1 稳定底座

跨语言最低层采用版本化 C ABI，使用：

- Opaque Handle；
- 固定宽度整数；
- UTF-8；
- 调用方提供或 SDK 明确管理的 Buffer；
- 显式 `release`；
- 错误码和结构化错误详情；
- 命令与事件流；
- ABI 版本协商。

不要跨 ABI 直接暴露：

- Rust struct 内存布局；
- Rust `Future`、`Stream` 或 trait object；
- C++ class；
- C# object；
- Java object；
- 未捕获异常或 panic；
- 由多个运行时隐式共同管理的内存。

建议的底层形态：

```c
sc_status sc_engine_create(const sc_engine_options*, sc_engine_handle* out);
sc_status sc_command_submit(sc_engine_handle, const sc_command*, sc_task_handle* out);
sc_status sc_event_poll(sc_engine_handle, sc_event_buffer* out, uint32_t timeout_ms);
sc_status sc_stream_read(sc_stream_handle, uint64_t position, uint8_t* data, size_t capacity, size_t* written);
void sc_task_cancel(sc_task_handle);
void sc_handle_release(sc_handle);
```

具体名称将在 ABI RFC 中确定。C ABI 是内部兼容基础，不是多数开发者的首选接口。

### 9.2 异步模型

Rust 内部使用 async runtime。跨 FFI 不直接传递 Future，而采用：

```text
Command
-> Task Handle
-> Event Queue
-> Completion or Failure
```

语言绑定转换为：

| 语言 | 开发者接口 |
|---|---|
| Rust | `Future`、`Stream` |
| Kotlin | `suspend`、`Flow`、`StateFlow` |
| Java | `CompletableFuture`、Listener/Publisher |
| C# | `Task`、`IAsyncEnumerable` |
| TypeScript | `Promise`、`AsyncIterator` |
| C++ | RAII Handle、callback/event queue |

### 9.3 生命周期

所有 Handle 必须：

- 可显式关闭；
- 重复关闭安全；
- 关闭时传播取消；
- 不允许 use-after-free；
- 不依赖语言 GC 及时释放；
- 能在进程终止后通过持久状态重建，而不是恢复旧 Handle。

## 10. 推荐的开发者体验

### 10.1 Kotlin / Android

安装目标：

```kotlin
implementation("io.steamcontent:steam-content-android:<version>")
```

示例目标：

```kotlin
val engine = SteamContentEngine.create(
    SteamContentOptions(
        storage = AndroidSteamStorage(context),
        credentials = AndroidSecureCredentialStore(context),
    ),
)

engine.session.login(LoginRequest.Account(accountName)).collect { event ->
    when (event) {
        is LoginEvent.GuardRequired -> showGuardInput(event.challenge)
        is LoginEvent.Authenticated -> openLibrary()
        is LoginEvent.Failed -> showError(event.error)
    }
}

val download = engine.downloads.startWorkshopDownload(
    WorkshopDownloadRequest(
        workshopId = 3794937077uL,
        destination = stagingDirectory,
    ),
)

download.state.collect(::renderDownload)
```

Android AAR 内部隐藏 JNI、native library 装载、线程切换和 ABI 细节。

### 10.2 C# / .NET

安装目标：

```bash
dotnet add package SteamContent.SDK
```

示例目标：

```csharp
await using var engine = await SteamContentEngine.CreateAsync(options);

await foreach (var update in engine.Downloads.DownloadWorkshopAsync(
    workshopId: 3794937077,
    destination: destination,
    cancellationToken))
{
    Render(update);
}
```

### 10.3 TypeScript / Node

安装目标：

```bash
npm install @steam-content/sdk
```

示例目标：

```typescript
const engine = await SteamContentEngine.create(options);

const task = await engine.downloads.startWorkshopDownload({
  workshopId: "3794937077",
  destination,
});

for await (const event of task.events()) {
  render(event);
}
```

Node binding 应使用 N-API，并提供平台预编译二进制，避免普通用户安装 Rust toolchain。

### 10.4 C++

安装目标由 CMake package、vcpkg 或预编译 SDK 提供。

示例目标：

```cpp
auto engine = steam_content::engine::create(options);
auto task = engine.downloads().start_workshop_download(request);

for (const auto& event : task.events()) {
    render(event);
}
```

C++ wrapper 使用 RAII 管理 C Handle，禁止调用者手动匹配绝大多数分配与释放操作。

### 10.5 Rust

安装目标：

```toml
[dependencies]
steam-content = "<version>"
```

示例目标：

```rust
let engine = SteamContentEngine::new(options).await?;
let mut task = engine
    .downloads()
    .download_workshop(WorkshopId::new(3_794_937_077), destination)
    .await?;

while let Some(event) = task.next().await {
    render(event?);
}
```

## 11. 统一任务与事件模型

建议的任务状态：

```text
Queued
Resolving
Authenticating
Downloading
Paused
Verifying
Committing
Completed
Failed
Cancelled
```

建议的事件：

```text
TaskCreated
PhaseChanged
AuthenticationRequired
ManifestResolved
ChunkProgress
ThroughputUpdated
RetryScheduled
CheckpointCommitted
Paused
Resumed
Completed
Failed
Cancelled
```

进度必须明确口径：

- network bytes：从 CDN 收到的压缩字节；
- decoded bytes：解压后的内容字节；
- committed bytes：已持久化并可安全恢复的字节；
- cache bytes：当前缓存占用；
- duplicate bytes：因重试、取消或重叠 Range 产生的重复流量。

不得使用同一个 `downloadedBytes` 同时表达多个阶段。

## 12. 错误模型

调用者不应解析日志字符串。公共错误至少需要覆盖：

```text
AuthenticationRequired
GuardCodeRequired
DeviceConfirmationRequired
SessionExpired
LicenseMissing
WorkshopNotFound
WorkshopAccessDenied
DepotNotFound
DepotAccessDenied
ManifestUnavailable
CdnUnavailable
NetworkTimeout
NetworkChanged
ProxyFailure
StorageFull
StorageUnavailable
CheckpointInvalid
ContentCorrupted
UnsupportedCompression
Cancelled
InternalError
```

每个错误包含：

- 稳定错误码；
- 面向开发者的简短说明；
- 是否可重试；
- 推荐动作；
- 可选底层诊断链；
- 已脱敏上下文。

## 13. 存储与平台接口

共享核心不得直接暴露 Android `Uri`、Node `fs` 或特定桌面路径语义。

建议接口：

```text
RandomAccessSource
RandomAccessSink
AtomicFileStore
CheckpointStore
ManifestStore
CacheStore
CredentialStore
DeviceIdentityProvider
NetworkMonitor
Clock
Logger
```

默认文件系统实现面向普通路径。Android SAF 不适合作为高并发随机写 staging，推荐：

```text
App-private random-access staging
-> verify and commit
-> Android adapter exports to SAF/MediaStore
```

## 14. 调度、性能与内存

下载引擎应使用分阶段预算，而不是让单个 Chunk 在整个生命周期持有最大内存许可：

```text
Network stage: compressed buffers and active HTTP bodies
Decode stage: encrypted + decrypt/decompress workspace
Write stage: verified decoded buffers waiting for disk
```

核心调度器至少管理：

- active request limit；
- per-host limit；
- network byte budget；
- decode concurrency；
- decoded write backlog；
- cache write budget；
- foreground stream priority；
- background download fairness；
- conversion CPU/I/O pressure；
- optional bandwidth limit。

默认策略必须根据平台、内存和运行指标自适应，配置值表示上限而不是虚假的“实际连接数”。

超时应区分：

- DNS/connect timeout；
- TLS/response header timeout；
- first-byte timeout；
- no-progress timeout；
- 根据 Chunk 大小和历史吞吐计算的 total deadline。

## 15. 安全要求

- 不记录密码、Refresh Token、Guard Code、CDN Token 或完整认证 URL；
- 凭据由宿主平台安全存储持久化；
- 所有服务端文件名必须经过路径规范化和目录穿越防护；
- Manifest、Chunk 长度和计数必须有上限；
- 所有整数转换、offset 和文件大小运算必须检查溢出；
- 临时文件使用不可预测名称并执行原子提交；
- FFI 捕获 Rust panic，不允许 panic 或异常跨 ABI；
- 对外网络默认使用系统信任或明确配置的 Trust Provider；
- Diagnostic bundle 在导出前必须脱敏；
- 应支持宿主注入审计日志和隐私策略。

## 16. 协议生成与长期维护

Steam 协议不是官方稳定 SDK。协议核心不能依赖大规模手写消息类型。

建议建立：

```text
Pinned Steam protobuf/schema inputs
-> reproducible code generation
-> generated Rust message types
-> service descriptors
-> recorded protocol fixtures
-> compatibility and conformance tests
```

每次 Schema 更新必须：

- 固定来源和版本；
- 生成可审查的变更；
- 跑登录、Workshop、PICS 和 Content Directory fixtures；
- 在真实 Steam 环境运行最小 smoke test；
- 不因内部协议变化破坏高层 SDK 接口。

## 17. 支持平台与架构

建议首批正式支持：

| 平台 | 架构 | 目标产物 | 优先级 |
|---|---|---|---|
| Windows | x86_64 | DLL、NuGet、npm、CLI | P0 |
| Linux glibc | x86_64 | SO、NuGet、npm、CLI | P0 |
| Android | ARM64 | AAR + SO | P0 |
| Linux glibc | ARM64 | SO、CLI | P1 |
| Windows | ARM64 | DLL、NuGet、CLI | P1 |
| Android | ARMv7 | AAR + SO | P1 |
| Android Emulator | x86_64 | AAR + SO | P1 |
| Linux musl | x86_64/ARM64 | SO、CLI | P2 |
| macOS | ARM64/x86_64 | dylib、bindings、CLI | P2 |

所有文件大小、Chunk offset 和统计值从第一天使用 64 位类型。Android ARMv7 只有在内存和大文件测试通过后才进入正式支持范围。

## 18. 构建与发布体验

普通 SDK 用户不应安装 Rust、CMake、Android NDK 或平台 C 编译器。

计划发布：

```text
crates.io          steam-content
Maven Central      steam-content-android
NuGet              SteamContent.SDK
npm                @steam-content/sdk
GitHub Releases    C/C++ SDK and CLI archives
```

每个发布版本应包含：

- 各平台预编译二进制；
- SHA-256；
- SBOM；
- 许可证和第三方依赖清单；
- ABI/API 兼容说明；
- 升级与迁移说明；
- 最小示例；
- Debug symbols 或单独 symbol artifact；
- 精确源码 commit 和可复现构建信息。

## 19. 测试策略

### 19.1 纯单元测试

- Steam packet framing；
- Job ID 和 request correlation；
- Manifest parser；
- 文件名解密和路径安全；
- Chunk crypto、compression 和 checksum；
- Download plan；
- Checkpoint；
- Range 映射；
- Cache eviction；
- 状态机和错误分类。

### 19.2 Fixture 与差分测试

- 使用脱敏、合法保存的协议 fixture；
- 相同 Manifest 在各架构得到相同模型；
- 相同 Chunk 在各实现得到相同内容和 checksum；
- 与可信参考实现比较 Depot 计划和文件结果；
- 多语言绑定对同一命令产生等价事件序列。

### 19.3 故障注入

- DNS失败；
- TLS失败；
- 首包超时；
- Body中途停止；
- CDN返回错误长度；
- Token失效；
- 磁盘空间不足；
- 部分写入；
- Checkpoint损坏；
- 进程被终止；
- 网络切换；
- Seek和取消竞争；
- 多任务内存压力。

### 19.4 真机和端到端测试

至少覆盖：

- Windows x86_64；
- Linux x86_64；
- Android ARM64低内存与高内存设备；
- Wi-Fi、移动网络、代理和高延迟网络；
- 前后台切换、Doze和进程重启；
- 下载、暂停恢复、在线播放、Seek和完整缓存。

## 20. 版本与兼容策略

- 公共语言 SDK 使用 SemVer；
- C ABI 独立版本化并支持运行时协商；
- 事件 Schema、Checkpoint 和 Cache 格式独立携带版本；
- 内部 Steam 协议更新不应自动构成高层 SDK breaking change；
- 废弃接口至少保留一个明确迁移周期；
- 持久格式升级必须支持原子迁移或安全回退；
- Preview 能力必须通过 capability query 暴露，不能伪装为稳定能力。

## 21. 可观察性

核心应原生提供脱敏指标：

- session连接和重连；
- active HTTP body和峰值；
- per-CDN吞吐与失败率；
- memory permit等待；
- decode队列和耗时；
- write backlog和耗时；
- checkpoint耗时；
- network/decoded/committed吞吐；
- retry和duplicate bytes；
- stream first-byte、first-frame support metric；
- rebuffer、seek和cancelled waste；
- cache hit、miss和eviction。

日志与指标是可选输出接口，不能写死到 stdout、Android Log 或某个日志框架。

## 22. 开发阶段

### v0.1：Depot 数据面

- Rust workspace和公共类型；
- Manifest parser；
- Chunk下载、解密、解压和校验；
- CDN候选与重试；
- 文件计划和基础Checkpoint；
- Windows/Linux/Android ARM64；
- Rust API与最小C ABI；
- 外部调用者提供Depot访问材料。

此阶段不自研Steam登录；Depot访问材料通过受校验的 provider seam 注入。SteamKit2/KSteam 只能
作为行为或黑盒参考，不是 SDK 的运行时依赖或实现来源。

### v0.2：可靠下载管理

- 多文件和多任务；
- 分阶段内存预算；
- 暂停、恢复、取消；
- 增量更新和Chunk复用；
- 完整进度事件；
- 崩溃恢复；
- 故障注入和差分测试。

### v0.3：Range 流媒体

- `readAt`；
- Range/Chunk映射；
- foreground/prefetch优先级；
- seek取消；
- read-through缓存；
- 自适应buffer；
- Media3和HTTP Range示例Adapter。

### v0.4：Rust Steam 内容控制面基础

- 调用方提供的 CM 候选列表校验、健康度排序和有界异步连接故障转移；
- live CM 候选发现仍待实现；
- 匿名登录；
- 账户登录与Guard；
- Refresh Token恢复；
- PICS、Depot Key、Manifest Code；
- Content Directory和CDN Token。

当前本地开发采用类似 SteamKit 的务实 schema 路线：精确锁定
`SteamTracking/Protobufs` 的 CM/login/content-manifest 最小输入闭包，独立维护 Rust generator，
并通过测试更新 generated Rust。账户 Session、PICS、Depot Key、Manifest、Content Directory、
CDN 授权与下载/Range 数据面已由 `sc-content` 的 canonical session composition 组合；调用方仍需
提供受信根、存储根与可选代理。正式发布法律审查、最新源码的完整跨平台构建以及真实账户设备
验证仍未关闭，因此这些能力不能被解释为已发布平台支持。

### v0.5：WallHub 内容核心闭环

- 真实账号登录、Guard/QR/Refresh Token 策略；
- 基础账号数据和游戏时长 provider；
- 真实 Manifest 解析；
- `ContentAccessProvider -> CDN -> Download -> Recovery -> Range`；
- Linux、Windows、Android ARM64 共同 Rust composition root；
- WallHub 薄平台适配和 opt-in 集成。

### v0.6：Workshop

- details、search、comments；
- subscribe/favorite；
- personal content；
- 分页、来源降级和统一错误。

### v1.0：公共SDK

- 稳定高层接口；
- Kotlin、Java、C#、Node和C/C++绑定；
- 三平台正式CI矩阵；
- 文档、示例和迁移指南；
- 安全、许可证和兼容审查；
- WallHub生产迁移验证。

## 23. WallHub 集成后的目标形态

```text
┌────────────────────────────────────────────────────┐
│             WallHub Shared Product/UI              │
│ Browse │ Detail │ Downloads │ Library │ Settings   │
└─────────────────────────┬──────────────────────────┘
                          │ Kotlin SDK
┌─────────────────────────▼──────────────────────────┐
│                 Steam Content SDK                  │
│ Steam │ Workshop │ Depot │ Download │ Stream       │
└─────────────────────────┬──────────────────────────┘
                          │ Platform Interfaces
          ┌───────────────┼───────────────┐
          │               │               │
┌─────────▼────────┐ ┌────▼──────────┐ ┌──▼──────────────┐
│ WallHub Android  │ │ WallHub Win   │ │ WallHub Linux  │
│ Media3           │ │ Desktop Player│ │ Desktop Player │
│ WorkManager/FGS  │ │ Task Service  │ │ Task Service   │
│ SAF/MediaStore   │ │ Native FS     │ │ Native FS      │
│ Keystore         │ │ Credential Mgr│ │ Secret Service │
└──────────────────┘ └───────────────┘ └─────────────────┘
```

SDK完成后，WallHub主要维护：

- 图形界面和产品交互；
- 播放器画面与控件；
- Android/Windows/Linux后台任务入口；
- 平台文件选择、导出和通知；
- 平台安全存储Adapter；
- 少量WallHub特有的转换和导入逻辑。

Steam协议、Workshop数据、Depot下载、Chunk恢复和Range缓存不应继续在每个平台重复实现。

## 24. 面向第三方开发者的要求

一个公开可用的SDK不只是一组编译产物。v1.0前至少应具备：

- 十分钟内可以运行的Quick Start；
- 每种语言一个最小应用；
- 登录、Guard、搜索、下载、恢复和流媒体完整示例；
- 明确的线程安全和生命周期文档；
- 稳定错误码；
- 可查询的能力矩阵；
- 预编译包和自动平台选择；
- 不要求普通用户安装Rust工具链；
- 可注入存储、日志、凭据和网络策略；
- 完整API Reference；
- 升级指南和Changelog；
- 安全问题报告渠道。

开发者体验的成功标准是：调用者只需要理解自己的产品需求，不需要理解SDK内部用了Rust、Tokio、Protobuf、Steam CM或Depot Chunk。

## 25. 许可证与合规边界

项目需要在编码前确定许可证策略。若目标是被广泛嵌入，优先考虑宽松许可证，但最终选择需要结合协议研究方式和第三方依赖审查。

开发要求：

- 不直接复制 DepotDownloader 的 GPL 实现代码到宽松许可核心；
- 使用 SteamKit2、DepotDownloader 或其他参考实现时记录来源和许可证；
- 尽可能使用公开协议资料、独立行为测试和 clean-room 实现方式；
 - 自动生成代码必须记录 Schema 来源、精确 commit、文件 hash、生成器版本和许可；
- 每个发布包包含第三方依赖和许可证清单；
- Steam、Valve和Wallpaper Engine商标及非官方关系需清晰说明；
- SDK不得宣传或实现DRM规避和未授权内容分发；
- 正式发布前进行专业许可证与服务条款审查。

## 26. 首批架构决策

正式开发前应通过ADR确定：

1. 项目名称、crate/package命名和商标表述；
2. Rust async runtime是否固定为Tokio；
3. HTTP、TLS、WebSocket和Proxy实现；
4. Protobuf来源、代码生成和更新流程；
5. C ABI版本与事件序列化格式；
6. Checkpoint、Manifest Cache和Range Cache磁盘格式；
7. 凭据及Device Identity接口；
8. 默认调度、内存和超时策略；
9. Kotlin、C#和Node绑定生成或手写策略；
10. SDK许可证和第三方参考实现隔离规则；
11. 首期真实Steam测试账号和CI安全策略；
12. Android后台恢复由SDK与宿主分别承担的职责。

## 27. 完成定义

“核心准备好”不等于可以下载一个Chunk。满足以下条件后，才可以作为WallHub和第三方应用的稳定地基：

- 三个目标平台使用同一核心完成同一Workshop内容下载；
- 下载结果逐字节一致；
- 暂停、崩溃和进程终止后不重复下载已提交Chunk；
- 在线Range读取支持启动、顺序播放和Seek；
- Android前后台和进程重启可恢复；
- 内存、请求、解码和写盘均有明确上限与指标；
- Kotlin、C#和Node开发者无需接触C ABI；
- API、ABI和磁盘格式具有版本与兼容策略；
- 协议、故障注入、跨架构和真机测试通过；
- 安全、许可证和发布供应链完成审查；
- WallHub可以删除重复的平台Steam内容实现，而不降低现有功能或可靠性。

---

Steam Content SDK 的核心价值不是“用Rust重写SteamKit2”，而是提供一个真正适合现代应用嵌入的跨平台Steam内容深模块：协议、下载、恢复和流媒体复杂性由SDK承担，应用开发者只负责自己的产品与界面。
