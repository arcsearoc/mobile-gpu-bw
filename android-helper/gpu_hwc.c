/*
 * gpu_hwc — Android GPU 带宽 + 占用率采集（不制造 GPU 流量）
 *
 * 按厂商拆成三个模块，本文件只做分发和参数解析：
 *   gpu_common.h  ioctl 包装 / 计时 / JSON 输出
 *   gpu_adreno.h  KGSL VBIF group 13+16 探测、通道 34+35 / 46+47 求和 × 32B，
 *                 占用率 PWR:1 @ 19.2 MHz XO
 *   gpu_mali.h    kbase HWCNT L2 external beats × 16B
 *
 * 采集逻辑抽取自 YourPerfDog/android-helper/gpu_hwc.c。
 *
 * 构建（NDK r27）：
 *   aarch64-linux-android28-clang -O2 -pie -fPIE \
 *     -Wl,-z,max-page-size=16384 \
 *     -o android-helper/gpu_hwc android-helper/gpu_hwc.c
 *
 * stdout 每行一个 JSON：
 *   {"ok":true,"readMb":1.2,"writeMb":3.4,"busyPct":40.0,"via":"adreno",
 *    "counterGroup":13,"readCounters":"34+35","writeCounters":"46+47",
 *    "beatBytes":32,"busyCounters":"PWR:1 / XO 19.2 MHz"}
 */
#include "gpu_common.h"
#include "gpu_adreno.h"
#include "gpu_mali.h"

int g_interval_ms = 500;

static int is_adreno(void) {
    return exists("/dev/kgsl-3d0") || exists("/sys/class/kgsl/kgsl-3d0");
}

static int is_mali(void) {
    return exists("/dev/mali0") || exists("/dev/mali");
}

int main(int argc, char **argv) {
    if (argc > 1) {
        int v = atoi(argv[1]);
        if (v >= 100 && v <= 60000) g_interval_ms = v;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (is_adreno()) return run_adreno();
    if (is_mali()) return run_mali();
    emit_err("unknown", "既不是 Adreno 也不是 Mali（没有 /dev/kgsl-3d0 也没有 /dev/mali0）");
    return 1;
}