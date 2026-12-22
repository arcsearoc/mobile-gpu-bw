/*
 * gpu_common.h — 共享工具：ioctl 包装、计时、sleep、JSON 输出。
 *
 * 从 YourPerfDog/android-helper/gpu_hwc.c 抽取（去掉 PowerVR 与 contains_ci）。
 */
#ifndef GPU_COMMON_H
#define GPU_COMMON_H

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

/* 采样间隔（毫秒），由 main 的 argv[1] 设定。 */
extern int g_interval_ms;

/* bionic 的 ioctl(int) 会把 bit31=1 的命令号符号扩展，内核对不上。 */
static int sys_ioctl(int fd, unsigned long req, void *arg) {
    return (int)syscall(__NR_ioctl, fd, req, arg);
}

/* ---- JSON 输出 ----
 * busyPct < 0 表示这一路没有占用率计数器（Mali）。
 * Adreno 路径另外带 counterGroup / readCounters / writeCounters /
 * beatBytes / busyCounters 元数据，由 gpu_adreno.h 自己 printf。 */

static void emit_ok(double read_mb, double write_mb, const char *via,
                    int have_busy, double busy_pct) {
    if (have_busy)
        printf("{\"ok\":true,\"readMb\":%.3f,\"writeMb\":%.3f,"
               "\"busyPct\":%.1f,\"via\":\"%s\"}\n",
               read_mb, write_mb, busy_pct, via);
    else
        printf("{\"ok\":true,\"readMb\":%.3f,\"writeMb\":%.3f,"
               "\"busyPct\":-1.0,\"via\":\"%s\"}\n",
               read_mb, write_mb, via);
    fflush(stdout);
}

static void emit_err(const char *via, const char *msg) {
    printf("{\"ok\":false,\"via\":\"%s\",\"error\":\"%s\"}\n", via, msg);
    fflush(stdout);
}

static int exists(const char *path) {
    return access(path, F_OK) == 0;
}

static uint64_t mono_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static void sleep_ms(int ms) {
    struct timespec ts;
    if (ms < 1) ms = 1;
    ts.tv_sec = ms / 1000;
    ts.tv_nsec = (long)(ms % 1000) * 1000000L;
    nanosleep(&ts, NULL);
}

static int popcount64(uint64_t v) {
    int n = 0;
    while (v) {
        n += (int)(v & 1u);
        v >>= 1;
    }
    return n;
}

#endif /* GPU_COMMON_H */