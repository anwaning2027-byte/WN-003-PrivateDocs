# 合成共享向量

- k2-source.png 自生成，包含方向 6、Display P3、合成 GPS、设备信息、注释/XMP 和透明像素。脚本可重复生成。
- k2-plan.json 是正式入口的版本 1 示例。
- p3.png 和 p3-lcms-reference.rgb 沿用 K1 的合成色块及独立 Little CMS 参考；DisplayP3-v2-micro.icc 源自 Compact ICC Profiles，其许可证见 LICENSE-ICC.txt。
- oriented.jpg 沿用 K1 的合成渐进式 JPEG，含 EXIF 方向和模拟设备字段。

这些向量无个人资料。字体资源来源和许可见 core/assets/OFL-NotoSansSC.txt，固定试验版本与 K1 一致。

- lossy.webp 沿用 K1 通过 Pillow 生成的纯合成 VP8 样本，用于验证有损 WebP 读入。
- k3-plan.json 是带日期、角度、色块、马赛克和目标大小的版本 2 计划，使用同一 k2-source.png 合成输入。

## K5-A ABI 共享入口

| 输入和计划 | 预期 |
|---|---|
| k2-source.png + k3-plan.json | 对比任务输出 before/after RGBA，并保留 192×256、≤45,000 字节的 JPEG 主结果。源 JSON 与任务快照相互独立。 |
| p3.png + DisplayP3-v2-micro.icc 和 p3-lcms-reference.rgb | 同一 P3 输入通过编码 PNG 或显式 ICC 的 RGBA8 导入，sRGB 输出一致。对独立 RGB 向量逐通道允许误差 2。 |
| 输入 0 为 k2-source.png、输入 1 为 p3.png，k5a-pdf-plan.json | 先读输入 1 再读 0，输出两页 Letter 横版，每页保留完整画面。 |
| k2-source.png 的截断副本或空内容 | 报不支持格式、无效图片等类型化错误，任务无正式副本。 |
| k2-source.png 与 p3.png 的混合批次 | 每项独立交付或报告失败，取消时保留已交付项。 |

1200 万像素和密集 PDF 压力样本由 scripts/check-k5a-abi.py generate 即时生成，使用合成数据。构建和样本目录由本机配置指定。
