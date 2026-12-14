# PrivateDocs C ABI 1.0

公开契约在 [wanning_privatedocs.h](../bindings/c-abi/include/wanning_privatedocs.h)。候选 Rust 内核版本为 0.1.0，ABI 版本值为 `0x00010000`。ABI 主版本变更时客户端应拒绝加载。ABI 1 的小版本只能追加接口或定义新值，现有结构体布局、状态值与符号保持兼容。所有结构体使用目标平台默认 C 对齐。保留字段传零，接收时忽略。业务计划版本独立于 ABI。单图接纳现有 v1 和 v2，PDF 使用 v1。结构化参数是 UTF-8 JSON 字节及长度，上限分别为 8 KiB 和 512 KiB。字段和枚举见 [共享 Schema](../shared/schemas)。Rust 在 Schema 的结构约束之上校验坐标、能力、页序和资源。

## 数据和生命周期

1. 查询 ABI、内核版本及能力。打开已编码 JPG/PNG/WebP，或者传入已由系统端解码的 RGBA8。打开时内核建立不可变内存快照。坐标为处理 EXIF 方向后的源像素，左上原点，矩形右、下边界不包含。新源应打开新会话。弃用旧预览，已准备任务仍使用其固定快照。
2. `wnpd_prepare_image` 校验计划并准备导出、预览或对比任务。编辑界面可用 `wnpd_edit_set` 初始化或应用计划，再用 `wnpd_edit_step` 撤销或重做。历史由 Rust 维护，最多保存 32 个计划。`wnpd_prepare_current` 冻结当前编辑状态，后续撤销、重做或释放会话不会改动已准备的任务。无有效历史位置时返回 `WNPD_NOT_FOUND`。
3. 在原生工作线程调用 `wnpd_job_run`。处理后用 `wnpd_job_result` 获取长度和格式，通过 `wnpd_job_copy` 将结果复制到调用方缓冲区。每次调用复制容量和剩余长度中的较小值。偏移以字节计，等于长度时返回零，超出长度报参数错误。预览返回紧密、逐行排列的直通 Alpha sRGB RGBA8。对比任务的 BEFORE/AFTER 为同一视口，PRIMARY 为已经验证的正式编码。用户确认后交付该份 PRIMARY。
4. 用 `wnpd_release` 释放句柄。句柄从不复用。会话释放后已有任务仍可运行，并在结束后释放自身输入引用。任务输出留在任务句柄上，复制到调用方后即可释放。重复释放或使用错误种类的句柄返回 `WNPD_INVALID_HANDLE`。保存副本、系统分享、目标文件落盘与清理由原生层管理。

RGBA8 开放逐行填充。步幅是相邻行起始位置的字节数，尾行只要求包含有效像素。已归一化方向传 1。其他方向使用 EXIF 1–8 语义。`WNPD_ALPHA_PREMULTIPLIED` 表示在已编码的输入色空间中预乘，量化误差会保留。已知 sRGB 选择 `WNPD_COLOR_SRGB`。其他已知 RGB 色彩传支持的 ICC 矩阵/TRC 配置，Display P3 使用其 ICC。上游无法确认颜色、方向或预乘语义时，应由适配器显式报告。HEIC/HEIF 解码由平台提供。单图优先传 RGBA8，PDF 与批处理的加载回调接收有界编码字节，平台导入可用携带正确 ICC 或 sRGB 声明的无损 PNG。

## 多项任务和并发

- PDF 计划的页列表是输入索引排列。加载只在需要时发起。先查询快照长度，再用同一不可变快照填满内核提供的缓冲区。PDF 整份通过校验后作为 PRIMARY 提取。指定页失败、超限或取消时整份不交付。
- 批处理依序加载，用同步交付回调逐项接收副本。回调返回成功表示该项已交付。回调报错时必须自行撤回本项暂存，之前提交的文件会保留。使用 `job_item` 查逐项状态。全失败或部分失败时汇总状态见 `progress.batch_state`。取消返回 `WNPD_CANCELLED`，此时仍能查询已交付、失败、取消及未开始的明细。
- 查询、取消及准备线程可独立访问同一库实例。每个库实例一次执行一项耗内存操作，打开会话也参加该并发门限。另一个耗内存操作遇到占用会返回 `WNPD_BUSY`，保持待执行状态。并行宿主应使用原生工作队列。正在运行的任务无法释放，应先取消或等到终态。取消为协作式，当前解码或外部回调可先返回，完成提交后取消不会撤销落盘。
- 回调在 `job_run` 的工作线程同步执行。可以查询进度或请求取消，调用方回调不得将异常或 longjmp 传过接口。提供的缓冲和指针仅在相应调用期间有效。库不会保留外部指针。无效但非空的地址由调用方负责。Rust unwind panic 由 ABI 捕获并转为 `WNPD_PANIC`。分配器进程级故障以及外部进程异常属于宿主进程契约。
- `job_poll.code` 表示查询状态，`job_poll.error` 表示任务终态错误。准备错误的句柄为零。忙、无结果、参数错误、资源上限、画布尺寸不可达、编码、验证、输入及交付失败均有独立错误码。各阶段已完成数从零计，PDF 的处理和验证阶段分别计数。取消后的批次总数保持不变。
- 核心限制单图 4,194,304 像素、最长边 4096、编码输入 16 MiB、RGBA 输入 20 MiB、ICC 64 KiB、正式单图输出 24 MiB。ABI 实例同时最多 4 个会话句柄和 4 个任务句柄。多图默认限制 64 项、256 MiB 作业准入估算、32 MiB 累计输出。PDF 的 32 MiB 为硬上限。保留会话、已完成结果与客户端缓冲会增加进程驻留，确认交付后应及时释放。以上为当前候选的实现上限，移动端容量另测。

## 三端接入准备

| 端 | 接入约定 |
|---|---|
| Swift | 用 Clang 模块或 bridging header 暴露同一头文件。用 Swift `Data.withUnsafeBytes` 传入单图，在工作队列运行任务，复制出 `Data` 后解除句柄。设备和模拟器归档分别验证。 |
| Kotlin | 用自有薄 JNI 包装 C 入口，把目标 Rust 静态库链接到 NDK `.so`。输入可来自 `ByteArray`、直接 `ByteBuffer` 或授权 URI 的固定快照。回调上下文须在 run 期间存活。把任务 ID 保持为不透明 64 位值。 |
| ArkTS | 用 HarmonyOS NEXT 原生 C/C++ Node-API 包装，链接 OHOS 目标静态库。将同步运行放入原生异步工作，使用原生注册表或 BigInt 保持不透明 64 位句柄，避免把它转换为可能丢失精度的 JS Number。 |

各桥接层共用头文件和语义。目标静态库只是链接输入。客户端打包、系统导入、运行、设备覆盖和发行仍须各自验收。构建需要对应平台工具链。 [Rust Android 目标](https://doc.rust-lang.org/rustc/platform-support/android.html) · [Rust OHOS 目标](https://doc.rust-lang.org/rustc/platform-support/openharmony.html)

最小导出示例见 [export.c](../bindings/c-abi/examples/export.c)。完整契约例子见 ABI 测试和 [共享向量](../shared/test-vectors/README.md)。使用同一输入、计划和预期矩阵执行三端验证。
