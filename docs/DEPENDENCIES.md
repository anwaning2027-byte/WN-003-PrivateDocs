# K5-A 依赖与资源许可

列出实际锁定的 Rust 包，含目标条件、编译期与可选包。K5-A 重新查询了全部 50 个实际锁定第三方包的精确版本。C ABI crate 仅依赖同一仓库中的业务内核，本阶段未增加第三方 Rust 依赖。

| 依赖 | 版本 | 包清单许可证 | OSV |
|---|---|---|---|
| ab_glyph_rasterizer | 0.1.10 | Apache-2.0 | 无返回条目 |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | 无返回条目 |
| autocfg | 1.5.2 | Apache-2.0 OR MIT | 无返回条目 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | 无返回条目 |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT | 无返回条目 |
| bytemuck_derive | 1.12.1 | Zlib OR Apache-2.0 OR MIT | 无返回条目 |
| byteorder-lite | 0.1.0 | Unlicense OR MIT | 无返回条目 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | 无返回条目 |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 | 无返回条目 |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 | 无返回条目 |
| flate2 | 1.1.11 | MIT OR Apache-2.0 | 无返回条目 |
| foldhash | 0.2.0 | Zlib | 无返回条目 |
| font-types | 0.12.7 | MIT OR Apache-2.0 | 无返回条目 |
| harfrust | 0.16.2 | MIT | 无返回条目 |
| image | 0.25.10 | MIT OR Apache-2.0 | 无返回条目 |
| image-webp | 0.2.5 | MIT OR Apache-2.0 | 无返回条目 |
| itoa | 1.0.19 | MIT OR Apache-2.0 | 无返回条目 |
| memchr | 2.8.4 | Unlicense OR MIT | 无返回条目 |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 | 无返回条目 |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 | 无返回条目 |
| moxcms | 0.8.1 | BSD-3-Clause OR Apache-2.0 | 无返回条目 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 | 无返回条目 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 | 无返回条目 |
| pdf-writer | 0.15.0 | MIT OR Apache-2.0 | 无返回条目 |
| png | 0.18.1 | MIT OR Apache-2.0 | 无返回条目 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | 无返回条目 |
| pxfm | 0.1.30 | BSD-3-Clause OR Apache-2.0 | 无返回条目 |
| quick-error | 2.0.1 | MIT/Apache-2.0 | 无返回条目 |
| quote | 1.0.47 | MIT OR Apache-2.0 | 无返回条目 |
| read-fonts | 0.47.0 | MIT OR Apache-2.0 | 无返回条目 |
| ryu | 1.0.23 | Apache-2.0 OR BSL-1.0 | 无返回条目 |
| serde | 1.0.230 | MIT OR Apache-2.0 | 无返回条目 |
| serde_core | 1.0.230 | MIT OR Apache-2.0 | 无返回条目 |
| serde_derive | 1.0.230 | MIT OR Apache-2.0 | 无返回条目 |
| serde_json | 1.0.157 | MIT OR Apache-2.0 | 无返回条目 |
| simd-adler32 | 0.3.10 | MIT | 无返回条目 |
| skrifa | 0.50.0 | MIT OR Apache-2.0 | 无返回条目 |
| smallvec | 1.16.6 | MIT OR Apache-2.0 | 无返回条目 |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 | 无返回条目 |
| syn | 3.0.10 | MIT OR Apache-2.0 | 无返回条目 |
| synstructure | 0.14.0 | MIT | 无返回条目 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | 无返回条目 |
| yoke | 0.8.4 | Unicode-3.0 | 无返回条目 |
| yoke-derive | 0.8.4 | Unicode-3.0 | 无返回条目 |
| zerofrom | 0.1.8 | Unicode-3.0 | 无返回条目 |
| zerofrom-derive | 0.1.8 | Unicode-3.0 | 无返回条目 |
| zlib-rs | 0.6.9 | Zlib | 无返回条目 |
| zmij | 1.0.23 | MIT | 无返回条目 |
| zune-core | 0.5.4 | MIT OR Apache-2.0 OR Zlib | 无返回条目 |
| zune-jpeg | 0.5.15 | MIT OR Apache-2.0 OR Zlib | 无返回条目 |

项目第一方源码采用根目录的 MIT 许可证。以下随附资源及第三方依赖适用各自的许可证。字体资源为改名的 Noto Sans SC 试验子集，适用 OFL 1.1。固定 sRGB ICC 和色彩测试资源适用 CC0 1.0，完整许可随仓库。HarfRust 的 Unicode 数据声明保留在其锁定的上游包中，正式发布时按最终依赖收集随带声明。Python 的 Pillow 和 pypdf 仅用于本机独立读回。K4 将已有的 flate2 设为直接依赖，并增加 pdf-writer 及其传递依赖 ryu。
