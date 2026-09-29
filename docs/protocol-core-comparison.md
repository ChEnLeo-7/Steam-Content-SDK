# Comparison verdict: our Steam protocol core against SteamKit2 and DepotDownloader

Two sections carry the detail: [`protocol-core-comparison-steamkit2.md`](protocol-core-comparison-steamkit2.md) and
[`protocol-core-comparison-depotdownloader.md`](protocol-core-comparison-depotdownloader.md). This file is the
summary, the verification status of what they claim, and the decision I would take from it.

## Method and licence boundary

SteamKit2 is **LGPL-2.1** (`/tmp/SteamKit/LICENSE:1`) and DepotDownloader is **GPL-2.0**
(`/tmp/DepotDownloader/LICENSE:1`), against this workspace's Apache-2.0 intent, and the workspace rule is already
explicit: SteamKit may be used for behaviour, generator workflow and black-box comparison, and implementation code
must stay independent. So both sections compare **behaviour, structure, algorithms, defaults, invariants and test
strategy only**. No code was copied, translated, or proposed for porting; every recommendation is prose for our own
implementation. Nothing from either clone was added to this repository - only these two documents, written from
reading them.

Clones used: `github.com/SteamRE/SteamKit` and `github.com/SteamRE/DepotDownloader`, shallow, under `/tmp`.

## What I verified myself, because the summary depends on it

| Claim | Verdict | Evidence |
|---|---|---|
| `JOB_HEARTBEAT` is declared and never handled, and a message addressed to a pending job is taken as that request's completion | **confirmed, real defect** | ours: `crates/sc-protocol/src/lib.rs:387` declares `123`, `crates/sc-protocol/src/router.rs:208-223` special-cases only `CLIENT_HEARTBEAT`, `:251-274` completes any matching target job; theirs treats both job-life-cycle messages before correlation and *refreshes* rather than completes (`/tmp/SteamKit/SteamKit2/SteamKit2/Steam/SteamClient/SteamClient.cs:316-321`, `:382-388`) |
| The manifest cache exists but no production path calls it | **confirmed** | `store_manifest`/`load_manifest` have no non-test caller (`crates/sc-storage/src/lib.rs:396`, `:408`); the live resolution fetches instead (`crates/sc-content/src/account_session.rs:1750`, `:1844`) |
| We have no cross-manifest delta reuse | **confirmed** | no delta/patch path anywhere in `sc-depot`/`sc-download`/`sc-content`; theirs reuses by chunk id with an Adler-32 check (`/tmp/DepotDownloader/DepotDownloader/ContentDownloader.cs:1090-1111`) |
| We hand-roll RSA OAEP-SHA1 while depending on the `rsa` crate | **confirmed** | `crates/sc-protocol/src/steam3.rs:764-786` plus a local MGF1; `rsa` 0.10 is a workspace dependency (`Cargo.toml:36`) |
| Our per-candidate failure memory does not survive the process | **confirmed** | `failures` lives in `DepotAccess` (`crates/sc-cdn/src/lib.rs:1159`) and is reset when a client is rebuilt (`:1079`); the CM side keeps only a cached *list* on the app side (`WallHub for Android .../SteamCmListCache.kt`) |

**One correction to the sections and to what I said earlier.** I described DepotDownloader as persisting
per-server penalties. It persists the *table* in the account settings store
(`/tmp/DepotDownloader/DepotDownloader/AccountSettingsStore.cs:20`), but nothing ever writes it - their pool has a
`TODO` where the write belongs (`DepotDownloader/CDNClientPool.cs:88`). So "persist what we learn about bad CDN
hosts" is our own extension, not something to borrow from them; it stays on the list on its own merits, because
this device fails per host (302 on `cdn-0`, TLS on `cdn-2`) and we currently relearn that from scratch every run.

## The shortlist I would actually act on

### A. Worth doing before the next device build

1. **Handle the job life cycle in the router** (S, low risk). A `JobHeartbeat` aimed at a live request currently
   completes it with the heartbeat body and deletes the correlation, so the real answer arrives as `UnknownJob`;
   a destination-job failure is not recognised at all. Fix is a router branch that refreshes or fails the pending
   request instead of completing it, plus tests. This is the only finding that can silently corrupt a result.
2. **Stop collapsing `Source` and `SourcePermanent` into `CdnUnavailable`** (S, low risk, no ABI addition). The
   split is computed and then discarded at the FFI edge (`crates/sc-download/src/lib.rs:1980-1990`), so a 403 or
   404 is advertised as retry-after-1s and the app shows `(network)` for a permanent refusal. It is also the reason
   the two device wordings looked interchangeable. Mapped through the existing `ErrorCode` families and the
   existing `SdkError::retry` field, this makes the next failure reading decisive.
3. **Let the `rsa` crate own OAEP** (S). Replacing a hand-written padding encoder with the library's `Oaep::new::<Sha1>()`
   removes the highest-risk hand-written crypto in the workspace; the existing OAEP decode test is the oracle.

### B. High-value test work (no behaviour change)

4. **A hash-locked inbound packet corpus** replayed through decode and route (M), including the job-life-cycle
   families - which is what would have caught finding 1. Ours cannot be their captures (licence and provenance), so
   the corpus is generated from our own encoders and hash-locked.
5. **A golden encoded-chunk corpus per envelope** with independently produced hashes (S/M). Our chunk fixtures come
   from our own encoder, so a shared misreading of the format round-trips cleanly and passes.

### C. Optimisations, in the order they pay off

6. **Wire the manifest cache into resolution** (M, medium risk) and prefetch it when an item's detail is opened.
   This is the single largest term in "tap to real download": the resolve is 2 s warm and 16.9 s cold, and every
   retry re-fetches it. The section specifies the pre-trust checks (raw encrypted container, re-run identity and
   envelope validation with live limits, evict on decode failure) - a cached manifest is a *candidate*, never truth.
7. **Cross-manifest delta reuse by chunk id + Adler-32** (L, medium risk). A one-chunk update currently re-stages
   the whole file; theirs reuses what is already on disk. It has to re-verify destination bytes, which is the same
   discipline our publish path already applies.
8. **Persist a bad-host penalty across runs** (M). Ordering only, no protocol change: the hosts that failed last
   time start last next time.

### D. Smaller items, each self-contained

9. Overwrite channel key material on close/drop, matching what tokens and payloads already do (S).
10. Honour a server-requested retry delay and add jittered backoff for `RateLimited`/5xx instead of immediate
    re-attempts (S/M).
11. Bound the protocol-class candidate exclusion in time, or expose a reset (S).
12. A per-request progress deadline so a server reporting progress is not failed by one flat wall-clock bound (S/M).
13. Consider the directory's reported load in candidate ordering: ours discards `WeightedLoad`
    (`crates/sc-cdn/src/lib.rs:541-574`) - the section's one "they are ahead" on ordering (M).
14. An aggregate in-flight byte budget so host concurrency cannot multiply the per-chunk body limit (M).
15. The QR auth flow, which the SDK schema already covers: `AuthenticationChallenge::Qr` exists but nothing
    produces it and `new_challenge_url` is parsed and unused (M; verify the generator lock first).

## Deliberate differences to keep

Both sections list these; condensed, the ones that matter: their caller-driven reconnect with no host schedule
(ours is host-owned by ADR 0025), hardcoded fallback CM hostnames, wall-clock cache freshness, an unbounded
envelope allocation, key material dropped unzeroed, the generated .NET codec as the wire authority, no address
policy at all, DEBUG-only behavioural tests, host-computed machine identity, an unverified destination file trusted
on a manifest hash match, uncapped delay-free retry loops, and a single CDN client pinned to one host.

## What neither section could settle

Whether a real CM sends a job heartbeat for the service calls we make (the defect is defensive until a reading
shows one); whether chunk captures with provenance can be approved at all, which decides finding 4/5's shape;
whether the device's 302 is a legitimate edge redirect or a gateway interception, which decides whether redirect
following is ever worth its credential-leak risk; and whether real Steam manifests are permitted as fixtures.

## Every item in one table

`复核` = ✅ means I read both sides myself for that row; 📄 means it comes from the section document with
`path:line` on both sides and was not re-read here. `批次` = A means worth doing before the next device build,
B is test-only work, C is optimisation, D is smaller self-contained work.

| id | 分类 | 可优化/可学习点 | 参照（他们 ↔ 我们） | 价值 | 成本·风险 | ABI/ADR | 复核 | 建议批次 |
|---|---|---|---|---|---|---|---|---|
| C1 | 缺陷 | 在关联之前处理 job 生命周期消息；心跳是**续期**而不是完成请求 | SteamKit2 `SteamClient.cs:316-321`,`:382-388` ↔ 我们 `sc-protocol/src/router.rs:208-223`,`:251-274`（`JOB_HEARTBEAT=123` 声明于 `lib.rs:387` 却无人处理） | 高：唯一会静默给出错误结果并丢掉关联的一条 | S·低 | 无 | ✅ | A（并进 0.1.70） |
| C2 | 优化·提速 | 把已存在但生产零调用的 manifest 缓存接进解析路径，并在详情页预热 | DepotDownloader 每个 manifest 落盘 `{depot}_{manifest}.manifest`+`.sha`（`Util.cs:125-206`，但无身份校验/无淘汰）↔ 我们 `sc-storage/src/lib.rs:396`,`:408` 无生产调用者；活路径重抓 `sc-content/src/account_session.rs:1750`,`:1844` | 高：解析热 2 s / 冷 16.9 s，且每次重试都重抓——"点击到真下载"最大项 | M·中（缓存必须当候选人而非真理：原始加密容器 + 重跑身份/信封校验 + 解码失败即淘汰） | 无 | ✅ | C（其后，独立批） |
| C3 | 缺陷·可观测 | 停止把 `Source` 与 `SourcePermanent` 都折成 `CdnUnavailable` | DepotDownloader 不适用（其错误面是控制台）↔ 我们 `sc-download/src/lib.rs:1980-1990`：403/404 被宣告为"1 s 后重试" | 高：直接决定下一次设备读数能否区分"网络抖动"与"永久拒绝" | S·低（映射到既有 `ErrorCode` 家族 + 既有 `SdkError::retry`） | 不加新 ABI，但 app 按序号分支 → 建议小 ADR | ✅ | A（走小 ADR 后并进 0.1.70） |
| C4 | 测试 | 每种压缩封套的"黄金编码分块"语料 + 独立产出的哈希 | SteamKit2 固定真实抓包分块 PKZip/VZip/ZStd + 真 depot key（`Tests/DepotChunkFacts.cs:17-109`）↔ 我们的分块 fixture 由自家编码器生成 | 高：格式被共同误读时自测会通过 | S/M·低（合成生成即可，需 provenance 记录） | 无 | 📄 | B |
| C5 | 测试 | 哈希锁定的入站报文语料，经 decode+route 回放，含 job 生命周期族 | SteamKit2 按文件名编码 EMsg 的真实包（`Tests/PacketFacts.cs:47-79`）↔ 我们只有合成回放（`sc-protocol/src/replay.rs`） | 高：本该抓出 C1 | M·低 | 无 | 📄 | B |
| C6 | 缺陷·卫生 | 用 `rsa` crate 的 `Oaep` 取代手写 OAEP/MGF1 | SteamKit2 用库实现 ↔ 我们 `sc-protocol/src/steam3.rs:764-786` 手写 MGF1（依赖里已有 `rsa` 0.10） | 中高：全仓最高风险的手写密码学 | S·低（现有 OAEP decode 测试即对照物） | 无 | ✅ | A（并进 0.1.70） |
| C7 | 优化 | 跨 manifest 的增量复用（按 chunk id + Adler-32） | DepotDownloader 与旧 manifest 比对后复用已装数据（`ContentDownloader.cs:1090-1111`）↔ 我们无任何 delta 路径，改一个块要重下整文件 | 高（大更新时） | L·中（必须重验目标字节） | 无 | ✅ | C（大改动，单独立项） |
| C8 | 优化 | 按目录报的负载排序候选，并跨运行记住坏 host | DepotDownloader 读惩罚表但**从不写入**（`CDNClientPool.cs:88` 是 TODO）→ 此条属我们自己的扩展 ↔ 我们 `sc-cdn/src/lib.rs:1159` 内存计数、`:1079` 重建即清；`WeightedLoad` 被丢弃（`:541-574`） | 中：这台设备按 host 失败，且每次都要重新踩一遍 | M·低（仅排序） | 无 | ✅ | C |
| C9 | 卫生 | 关停/drop 时覆盖信道密钥材料 | SteamKit2 直接丢弃不擦除（反面教材）↔ 我们 `sc-protocol/src/steam3.rs:373-378`，而令牌/载荷已是覆盖规则 | 中：磁盘转储与 swap | S·低 | 无 | 📄 | D |
| C10 | 健壮性 | 遵守服务端给的退避，并对 `RateLimited`/5xx 加有界抖动 | DepotDownloader 无上限、无延迟地重试（反面教材）↔ 我们 `sc-cdn` 抓取循环 | 中（弱网） | S/M·低 | 无 | 📄 | D |
| C11 | 健壮性 | 给"协议类"候选排除加时限或提供重置 | SteamKit2 的服务器质量可回落 ↔ 我们 `sc-protocol/src/lib.rs:894-899`,`:863-871` 进程内永久排除 | 中：一次坏握手不该长期吊销一个 host | S·低 | 无 | 📄 | D |
| C12 | 健壮性 | 长服务调用用"有进度就续期"的 deadline | SteamKit2 每个 job 有独立超时并靠心跳续期 ↔ 我们单一墙钟界 | 中 | S/M·低 | 无 | 📄 | D |
| C13 | 优化 | 聚合在途字节预算（宿主并发不得放大每块上限） | DepotDownloader 无字节上限（只有 ArrayPool 缓冲）↔ 我们 `sc-download` 有每块 64/256 MiB 预算但无聚合上限 | 中（手机上） | M·低 | 无 | 📄 | D |
| C14 | 功能 | 补全 QR 登录流程 | SteamKit2 有完整流程含中途换 URL（`QrAuthSession.cs:26-42`）↔ 我们 `AuthenticationChallenge::Qr` 存在却无人产出（`sc-session/src/lib.rs:409-412`，`sc-proto/src/authentication.rs:542` 的 `new_challenge_url` 被解析未使用） | 中（无密码/无头登录） | M·低-中（generator lock 先核对） | 需先验 schema 锁 | 📄 | D |
| C15 | 卫生 | 按主机而非 `transport://host:port` 标记坏节点 | SteamKit2 以 endpoint 记录质量 ↔ 我们按端口粒度，死机会被逐端口走一遍 | 低-中 | S·低 | 无 | 📄 | D |

## Explicitly not to copy

| 他们的做法 | 我们为什么不学 |
|---|---|
| 调用方驱动的重连、无宿主调度 | ADR 0025：调度属于宿主 |
| 硬编码兜底 CM 主机名 | 地址策略与候选来源都要可审计 |
| 墙钟缓存新鲜度判定 | 需要与权威时间/来源绑定 |
| 无上限的信封分配 | 我们按 `max_body_bytes` 有界 |
| 密钥材料 drop 时不擦除 | 我们已有覆盖规则，C9 是把它补齐 |
| 生成的 .NET 序列化作为线路权威 | 我们的 schema 溯源闭合是既定约束 |
| 完全没有地址策略 | 我们默认 `PublicOnly`，且代理是显式豁免 |
| 仅 DEBUG 下的行为测试 | 我们的检查在发布路径也要跑 |
| 由 host 计算硬件机器标识 | ADR 0010：平台拥有设备身份 |
| 命中旧 manifest 哈希即信任目标文件、不校验字节 | 我们坚持发布前整文件重验 |
| 无上限、无延迟的重试循环 | 弱网下会放大拥塞 |

## Attempted and blocked: C6 (let the crypto library own OAEP)

Tried, and backed out with the reason recorded so it is not retried blindly. `rsa 0.10.0-rc.18` implements its
`Oaep<D>` for a digest from **digest 0.11** (`Cargo.lock`: `rsa` depends on `digest 0.11.3`), while the `sha1`
this workspace pins (`sha1 0.10.7`) implements **digest 0.10**. `Oaep::<Sha1>::new()` therefore does not satisfy
its own trait bound and does not compile; the hand-written MGF1 encoder had to be restored.

The change becomes available when the tracked `rsa` upgrade lands (the supply-chain policy already records
`rsa 0.10.0-rc.18` as a pre-release to be moved to a stable release, `policy.json`), because that is the point
where the digest families can be aligned. Adding a `sha1` pre-release to force it now is a dependency-source
decision for the owner, not something to smuggle into a feature build.
