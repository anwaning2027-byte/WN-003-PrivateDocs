# 合成共享向量

- k2-source.png 自生成，包含方向 6、Display P3、合成 GPS、设备信息、注释/XMP 和透明像素。脚本可重复生成。
- k2-plan.json 是正式入口的版本 1 示例。
- p3.png 和 p3-lcms-reference.rgb 沿用 K1 的合成色块及独立 Little CMS 参考；DisplayP3-v2-micro.icc 源自 Compact ICC Profiles，其许可证见 LICENSE-ICC.txt。
- oriented.jpg 沿用 K1 的合成渐进式 JPEG，含 EXIF 方向和模拟设备字段。

这些向量无个人资料。字体资源来源和许可见 core/assets/OFL-NotoSansSC.txt，固定试验版本与 K1 一致。

- lossy.webp 沿用 K1 通过 Pillow 生成的纯合成 VP8 样本，用于验证有损 WebP 读入。
- k3-plan.json 是带日期、角度、色块、马赛克和目标大小的版本 2 计划，使用同一 k2-source.png 合成输入。
