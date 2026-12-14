# 本地开发与验收

执行 `cargo fmt --all --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked --release`。工作目录、工具链、缓存、临时目录与构建产物可配置到 D 盘。运用可验证备份和项目所在地的磁盘停写条件。无需移动 SDK。 `rust-toolchain.toml` 固定已验证的 Rust 版本。

若需要保存合成验收产物，先创建本地输出目录，将 `K2_EVIDENCE_DIR` 设置为该目录，再运行集成测试。独立验证可使用安装了 Pillow 的 Python 运行 `scripts/check-evidence.py <验收目录>`。它读回实际输出及项目中的合成输入。 `scripts/make-fixture.py` 可生成合成 PNG。无需运行该脚本即可使用已提交的向量。

Windows exFAT 工作环境可能拒绝还原 Cargo 归档的早期时间戳。当前环境使用按 Cargo.lock 校验并解包的本地目录源，再运行 Cargo 的 `--locked --offline`。目录源配置是本机文件，未纳入仓库。正常文件系统可直接运行锁定构建。

K3 证据另用 K3_EVIDENCE_DIR 选择目录，并运行 scripts/check-k3-evidence.py 验证三个格式。资源观测分别运行 closed_loop 的 resource_sample 和 k3_single_image 的 k3_resource_sample，使用 --ignored --exact --nocapture；这两项单列，不把跳过记成通过。

K4 合成输出用 K4_EVIDENCE_DIR 选择目录。运行 release 测试后，用已提供 pypdf 和 Pillow 的 Python 运行 `scripts/check-k4-evidence.py <验收目录>`。用独立进程执行 k4_jobs 的 k4_resource_probe，参数为 `--ignored --exact --nocapture`，环境变量 K4_PROBE_PAGES 指定页数。资源观测应记录页数、输出字节、耗时和系统报告的峰值工作集。

K5-A 用 `cargo clippy --locked --workspace --all-targets -- -D warnings` 和 `cargo test --release --locked --workspace` 检查内核与 ABI。交叉目标使用 `cargo build --release --locked -p privatedocs-c-abi --target aarch64-linux-android --target aarch64-unknown-linux-ohos` 构建静态库。Windows 动态库用于外部调用验证，可用 `cargo rustc --release --locked -p privatedocs-c-abi --lib --crate-type cdylib` 生成，再用 `py scripts/check-k5a-abi.py smoke <DLL>` 验证。
