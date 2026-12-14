# WN-003-隐私文档

晚宁共创计划 #003，离线图片隐私与交付工具的共享 Rust 内核。此仓库包含单图片、图片转 PDF 和批处理，以及 K5-A 的正式 C ABI 候选。 [晚宁项目页](https://anwaning.online/projects/privatedocs)

传入静态 JPG、PNG 或 WebP 字节后，通过 `Session::open` 建立只读快照。用 `ProcessingPlan::from_json` 读取版本 1 的处理计划，再调用 `Session::prepare`、`preview` 或 `export`。导出得到已经读回验证的图片副本字节和结果信息，保存位置与分享由调用方负责。

新版计划示例见 `shared/test-vectors/k3-plan.json` 与 [K3 单图契约](docs/K3-SINGLE-IMAGE.md)，端到端调用见 `core/tests/closed_loop.rs`。本阶段的包与格式、隐私边界和验证命令见 `docs/PRODUCT.md`、`docs/PRIVACY.md` 和 `docs/DEVELOPMENT.md`。

通过 `render_pdf` 指定图片次序与 A4/Letter 版式。通过 `run_batch` 为多张图片应用同一计划，逐项接收校验后的结果。调用示例见 `core/tests/k4_jobs.rs`，进度、资源及交付契约见 [K4 验收报告](docs/K4-RESULTS.md)。

客户端接入见 [C ABI 1.0 契约](docs/API.md)和[头文件](bindings/c-abi/include/wanning_privatedocs.h)。实际验证状态见 [K5-A 验收报告](docs/K5A-RESULTS.md)。

当前内核源码依据 Apache-2.0。随附字体适用单独的 OFL 1.1，ICC 测试资源适用 CC0 1.0。保留第三方声明。三端原生集成及真机验收后置。
