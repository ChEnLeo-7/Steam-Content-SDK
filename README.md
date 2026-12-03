# Steam Content SDK

[简体中文](README.md) · [English](README_EN.md)

非官方、可嵌入的 Steam 内容框架，面向 Windows、Linux 与 Android。用 Rust 编写核心，向上提供 C ABI、C++、Kotlin/Android AAR、Node N-API 与 .NET 绑定。

> **状态：预览阶段。** 当前仓库不发布任何包，也不声明任何平台已被正式支持。请勿从当前状态发布制品。

## 提供什么

SDK 负责 Steam 内容侧的公共能力：会话与授权、创意工坊浏览、已购库内容读取、Manifest 与 CDN 访问、可恢复下载、共享缓存、增量更新，以及基于 manifest 分块的随机 Range 读取。Rust 与 .NET 同时暴露 SteamKit 风格的低层协议接口。

首个迁移消费方是 WallHub Android。UI、MPKG/纹理转换、渲染、生命周期与导出行为属于消费方，不进入可复用核心。

## 架构

工作区由 15 个 crate 组成，依赖方向自上而下，越靠下越不依赖运行时：

| Crate | 职责 |
| --- | --- |
| `sc-content` | 平台无关的高层 API 入口 |
| `sc-content-ffi` | C ABI 预览层（运行时生命周期与任务句柄） |
| `sc-workshop` | 创意工坊领域模型与注入式服务边界 |
| `sc-services` | 基于注入 `ProtocolAdapter` 的受限类型化服务调用 |
| `sc-session` | 确定性的会话与认证契约 |
| `sc-download` | 同步、可断点续传的下载引擎 |
| `sc-stream` | 基于 manifest 分块的无运行时字节流 |
| `sc-cdn` | 凭据安全的 CDN 请求 |
| `sc-depot` | 受限的 depot 数据面原语 |
| `sc-protocol` | Steam CM 线协议与内容协议类型切片 |
| `sc-proto` | 独立维护的受限 protobuf 类型 |
| `sc-transport` | 无运行时传输原语 |
| `sc-runtime` | 高层 API 所需的运行时原语 |
| `sc-storage` | 同步、持久的存储原语 |
| `sc-types` | 跨层共享的稳定数据类型 |

`bindings/` 下是各语言的适配层：`android`、`kotlin`、`cpp`、`node`、`dotnet`。适配层只做类型与生命周期转换，不含业务逻辑。

## 环境要求

| 目标 | 要求 |
| --- | --- |
| Rust 工作区 | Rust 1.85 及以上（`rust-toolchain.toml` 固定 1.98.0），Android 目标额外需要 `aarch64-linux-android` |
| Android AAR | Android NDK `27.0.12077973`，以及可用的 Gradle/JDK 17 |
| Node 绑定 | Node LTS 与 N-API 构建链 |
| .NET 绑定 | .NET 8 SDK |

## 构建与检查

```bash
# 规范本地门禁
./scripts/check.sh

# 全量可执行检查集
./scripts/check-all.sh

# 仅构建 Android AAR（产物在 target/build/android-aar/maven）
SC_ANDROID_AAR_VERSION=<version> ./scripts/check-android-aar.sh
```

按目标拆分的检查脚本位于 `scripts/`，例如 `check-protocol.sh`、`check-download.sh`、`check-android-elf-16k.js`、`check-supply-chain.sh`。CI 执行的是 `scripts/check-harness.sh`。

“能编译”不等于“可运行”：回环、真实 Steam 服务、真机、干净安装包与评审是彼此独立的证据门禁。

## 范围之外

好友/聊天/语音、库存/市场/交易、游戏启动与 DRM/反作弊、云存档与成就、视频解码与渲染、任意 URL 下载，均不在范围内。

本项目与 Valve 无隶属或背书关系，不得用于绕过授权、DRM、访问控制、区域限制或 Steam 的授权判定。

## 许可与安全

自研代码按 GNU Affero 通用公共许可证第 3 版（AGPL-3.0-only）授权，详见 [`LICENSE`](LICENSE)。该许可不扩展到采用其他许可证的第三方材料；发布任何包前仍须完成 `LICENSE-INTENT.md` 所列的依赖、协议、夹具、生成内容与来源审查。

请勿在聊天、源码、夹具、日志或报告中写入密码、Guard 码、QR URI、刷新令牌、Depot Key、CDN 令牌、签名 URL、代理凭据或原始账户抓包。漏洞与密钥处理流程见 `SECURITY.md`。

## 参与

贡献流程见 `CONTRIBUTING.md`。提交前请确保 `scripts/check.sh` 通过，并遵守 `SECURITY.md` 中的密钥处理约定。
