# Mobile GPU Bandwidth

Android 手机 GPU 读写带宽监视器：Rust（egui/eframe）桌面 App，经 adb 连手机，被动读取 Adreno / Mali 驱动计数器，实时绘制带宽与占用率。

## 功能

- **真实带宽**：Adreno KGSL VBIF / Mali kbase HWCNT 硬件计数器，读出读 MB/s、写 MB/s、busy%
- **被动观测**：`gpu_hwc` 只读计数器，不制造 GPU 流量
- **三端出包**：macOS universal .app / Linux deb / Windows exe，均内嵌手机助手
- **实用细节**：多设备选择、第三方应用拉起、5 档采样间隔、KPI 卡 + 三线图表、截图连拍

## 快速上手

```bash
./scripts/build-all.sh        # macOS + Linux + Windows 全量出包到 dist/
./scripts/build-android.sh    # 单独交叉编译手机端 gpu_hwc（NDK）
cargo test --target aarch64-apple-darwin
```

## 结构

```
src/            main.rs（UI）· theme.rs（主题）· adb.rs（adb 封装）· capture.rs（采集会话）
android-helper/ gpu_hwc C 采集器（gpu_hwc.c + adreno/mali 头），include_bytes! 内嵌进各端二进制
assets/icons/   logo.png 源图 + logo-{16..1024}.png 派生尺寸（icns / deb / 界面图标）
scripts/        build-all.sh · build-android.sh 等
dist/           macos/mobile_gpu_bw.app · linux/*.deb · windows/*.exe
```

## 环境

- rustup targets：`aarch64-apple-darwin`、`x86_64-apple-darwin`、`x86_64-unknown-linux-gnu`、`x86_64-pc-windows-gnu`
- Linux 链接器：messense/macos-cross-toolchains；Windows 链接器：`brew install mingw-w64`
- Android NDK（编 gpu_hwc）；adb（运行时）