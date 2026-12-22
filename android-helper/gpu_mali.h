/*
 * gpu_mali.h — Mali kbase HWCNT：L2 external read/write beats 带宽。
 *
 * 抽取自 YourPerfDog/android-helper/gpu_hwc.c 的 Mali 段。
 * counter block 基址 0x200，每 slice 步长 0x100，
 * L2 external read 在 +0x80、write 在 +0xBC，beats × 16B（ARM AXI 128-bit）。
 * slice 数由 gpuprops key 0x1B 的 L2 present mask popcount 得出。
 */
#ifndef GPU_MALI_H
#define GPU_MALI_H

#include <dirent.h>
#include <fcntl.h>
#include <sys/mman.h>



/* ---- kbase ioctl 定义与 gpuprops 结构 ---- */

#define KBASE_IOCTL_VERSION_CHECK 0xc0048000u
#define KBASE_IOCTL_SET_FLAGS     0x40048001u
#define KBASE_IOCTL_GET_GPUPROPS  0x40108003u
#define KBASE_IOCTL_HWCNT_SETUP   0x40148008u
#define HWCNT_GET_BUFFER_SIZE     0x8004be01u
#define HWCNT_DUMP                0x4004be10u
#define HWCNT_CLEAR               0x4004be11u
#define HWCNT_GET_BUFFER          0x8010be20u
#define HWCNT_PUT_BUFFER          0x4010be21u

struct kbase_gpuprops {
    uint64_t buffer;
    uint32_t size;
    uint32_t flags;
};

struct hwcnt_meta {
    uint64_t timestamp;
    uint32_t event_id;
    uint32_t buffer_idx;
};

struct hwcnt_setup {
    uint32_t buffer_count;
    uint32_t jm_bm;
    uint32_t shader_bm;
    uint32_t tiler_bm;
    uint32_t mmu_l2_bm;
};

/* 量产机默认关掉非特权 profiling。shell 能写这个开关时，先打开再握手。 */
static void enable_mali_profiling(void) {
    DIR *d = opendir("/sys/module");
    struct dirent *de;
    if (!d) return;
    while ((de = readdir(d)) != NULL) {
        char path[256];
        int fd;
        if (strncmp(de->d_name, "mali_kbase", 10) != 0) continue;
        snprintf(path, sizeof(path),
                 "/sys/module/%s/parameters/kbase_unprivileged_global_profiling",
                 de->d_name);
        fd = open(path, O_WRONLY);
        if (fd < 0) continue;
        (void)write(fd, "1", 1);
        close(fd);
    }
    closedir(d);
}

static int kbase_version(int fd) {
    static const uint32_t majors[] = {11, 12, 13, 14, 15, 16, 10, 8, 1};
    uint32_t v = 11;
    int i;
    if (sys_ioctl(fd, KBASE_IOCTL_VERSION_CHECK, &v) == 0) return 0;
    /* 版本不对时，内核会把支持的 major 写回结构体。 */
    if ((v & 0xffffu) != 0 && (v & 0xffffu) != 11) {
        uint32_t want = v & 0xffffu;
        if (sys_ioctl(fd, KBASE_IOCTL_VERSION_CHECK, &want) == 0) return 0;
    }
    for (i = 0; i < (int)(sizeof(majors) / sizeof(majors[0])); i++) {
        uint32_t m = majors[i];
        if (sys_ioctl(fd, KBASE_IOCTL_VERSION_CHECK, &m) == 0) return 0;
    }
    return -1;
}

/* key 0x1B 的值是 L2 present mask，popcount 即 slice 数。两种打包都试。 */
static unsigned mali_l2_slices(const uint8_t *buf, uint32_t len) {
    uint32_t i;
    unsigned best = 0;
    for (i = 0; i + 8 <= len; ) {
        uint32_t word, key;
        uint64_t val;
        int wide;
        memcpy(&word, buf + i, 4);
        wide = ((word & 3u) == 3u);
        if (wide) {
            if (i + 12 > len) break;
            memcpy(&val, buf + i + 4, 8);
            i += 12;
        } else {
            uint32_t v32;
            memcpy(&v32, buf + i + 4, 4);
            val = v32;
            i += 8;
        }
        key = word >> 2;
        if (key == 0x1Bu && val) {
            int n = popcount64(val);
            if (n >= 1 && n <= 8) best = (unsigned)n;
        }
    }
    if (best) return best;
    for (i = 0; i + 8 <= len; ) {
        uint32_t word, key;
        uint64_t val;
        int wide;
        memcpy(&word, buf + i, 4);
        wide = ((word >> 30) == 3u);
        key = word & 0x3fffffffu;
        if (wide) {
            if (i + 12 > len) break;
            memcpy(&val, buf + i + 4, 8);
            i += 12;
        } else {
            uint32_t v32;
            memcpy(&v32, buf + i + 4, 4);
            val = v32;
            i += 8;
        }
        if (key == 0x1Bu && val) {
            int n = popcount64(val);
            if (n >= 1 && n <= 8) return (unsigned)n;
        }
    }
    return 1;
}

static uint32_t load_u32(const uint8_t *p) {
    uint32_t v;
    memcpy(&v, p, 4);
    return v;
}

static int run_mali(void) {
    int fd = -1, reader = -1;
    uint32_t flags = 0, zero = 0, buf_size = 0;
    struct kbase_gpuprops props;
    struct hwcnt_setup setup;
    struct hwcnt_meta meta;
    uint8_t *map = NULL;
    uint8_t *prop_buf = NULL;
    unsigned slices = 1;
    int primed = 0;
    uint32_t prev_r = 0, prev_w = 0;
    uint64_t prev_ts = 0;
    char msg[160];
    const char *paths[] = {"/dev/mali0", "/dev/mali", NULL};
    int i;

    for (i = 0; paths[i]; i++) {
        fd = open(paths[i], O_RDWR);
        if (fd >= 0) break;
    }
    if (fd < 0) {
        snprintf(msg, sizeof(msg), "open /dev/mali0: %s", strerror(errno));
        emit_err("mali", msg);
        return 1;
    }
    enable_mali_profiling();
    if (kbase_version(fd) < 0) {
        int e = errno;
        if (e == EPERM || e == EACCES) {
            emit_err("mali", "内核拒绝非特权硬件计数器。这台量产系统没打开 kbase_unprivileged_global_profiling，adb 写不了这个开关");
        } else {
            snprintf(msg, sizeof(msg), "kbase version check 失败: %s", strerror(e));
            emit_err("mali", msg);
        }
        close(fd);
        return 1;
    }
    if (sys_ioctl(fd, KBASE_IOCTL_SET_FLAGS, &flags) < 0) {
        snprintf(msg, sizeof(msg), "kbase set_flags: %s", strerror(errno));
        emit_err("mali", msg);
        close(fd);
        return 1;
    }
    memset(&props, 0, sizeof(props));
    if (sys_ioctl(fd, KBASE_IOCTL_GET_GPUPROPS, &props) >= 0 && props.size > 0 && props.size < 65536) {
        prop_buf = (uint8_t *)calloc(1, props.size);
        if (prop_buf) {
            props.buffer = (uint64_t)(uintptr_t)prop_buf;
            if (sys_ioctl(fd, KBASE_IOCTL_GET_GPUPROPS, &props) == 0)
                slices = mali_l2_slices(prop_buf, props.size);
            free(prop_buf);
        }
    } else {
        /* 旧驱动把长度放在返回值里 */
        int n = sys_ioctl(fd, KBASE_IOCTL_GET_GPUPROPS, &props);
        if (n > 0 && n < 65536) {
            prop_buf = (uint8_t *)calloc(1, (size_t)n);
            if (prop_buf) {
                props.buffer = (uint64_t)(uintptr_t)prop_buf;
                props.size = (uint32_t)n;
                props.flags = 0;
                if (sys_ioctl(fd, KBASE_IOCTL_GET_GPUPROPS, &props) == 0)
                    slices = mali_l2_slices(prop_buf, (uint32_t)n);
                free(prop_buf);
            }
        }
    }
    if (slices < 1) slices = 1;
    if (slices > 8) slices = 8;

    memset(&setup, 0, sizeof(setup));
    setup.buffer_count = 4;
    setup.jm_bm = 0xffffffffu;
    setup.shader_bm = 0xffffffffu;
    setup.tiler_bm = 0xffffffffu;
    setup.mmu_l2_bm = 0xffffffffu;
    reader = sys_ioctl(fd, KBASE_IOCTL_HWCNT_SETUP, &setup);
    if (reader < 0) {
        snprintf(msg, sizeof(msg), "hwcnt setup: %s", strerror(errno));
        emit_err("mali", msg);
        close(fd);
        return 1;
    }
    if (sys_ioctl(reader, HWCNT_GET_BUFFER_SIZE, &buf_size) < 0 || buf_size < 0x300 || buf_size > 16 * 1024 * 1024) {
        snprintf(msg, sizeof(msg), "hwcnt buffer size %u 不可用", buf_size);
        emit_err("mali", msg);
        close(reader);
        close(fd);
        return 1;
    }
    map = (uint8_t *)mmap(NULL, (size_t)buf_size * 4, PROT_READ, MAP_SHARED, reader, 0);
    if (map == MAP_FAILED) {
        snprintf(msg, sizeof(msg), "hwcnt mmap: %s", strerror(errno));
        emit_err("mali", msg);
        close(reader);
        close(fd);
        return 1;
    }
    sys_ioctl(reader, HWCNT_CLEAR, &zero);

    for (;;) {
        uint32_t sum_r = 0, sum_w = 0, s;
        uint8_t *sample;
        uint64_t ts;
        double dt, read_mb, write_mb;
        sleep_ms(g_interval_ms);
        if (sys_ioctl(reader, HWCNT_DUMP, &zero) < 0) {
            emit_err("mali", "hwcnt dump 失败");
            break;
        }
        memset(&meta, 0, sizeof(meta));
        if (sys_ioctl(reader, HWCNT_GET_BUFFER, &meta) < 0 || meta.buffer_idx > 3) {
            emit_err("mali", "hwcnt get_buffer 失败");
            break;
        }
        sample = map + (size_t)buf_size * meta.buffer_idx;
        for (s = 0; s < slices; s++) {
            uint32_t off = 0x200u + s * 0x100u;
            if (off + 0xbc + 4 > buf_size) break;
            sum_r += load_u32(sample + off + 0x80);
            sum_w += load_u32(sample + off + 0xbc);
        }
        ts = meta.timestamp ? meta.timestamp : mono_ns();
        sys_ioctl(reader, HWCNT_PUT_BUFFER, &meta);
        if (!primed) {
            primed = 1;
            prev_r = sum_r;
            prev_w = sum_w;
            prev_ts = ts;
            continue;
        }
        dt = (double)(ts - prev_ts) / 1e9;
        if (dt < 0.05) dt = (double)g_interval_ms / 1000.0;
        /* L2_EXT_*_BEATS × 16 字节，与 ARM AXI 128-bit 以及 gpu_bw mali_run 一致 */
        read_mb = (double)(sum_r - prev_r) * 16.0 / 1048576.0 / dt;
        write_mb = (double)(sum_w - prev_w) * 16.0 / 1048576.0 / dt;
        if (read_mb > 50000.0 || write_mb > 50000.0) {
            prev_r = sum_r;
            prev_w = sum_w;
            prev_ts = ts;
            continue;
        }
        emit_ok(read_mb, write_mb, "mali", 0, 0.0);
        prev_r = sum_r;
        prev_w = sum_w;
        prev_ts = ts;
    }
    munmap(map, (size_t)buf_size * 4);
    close(reader);
    close(fd);
    return 0;
}

#endif /* GPU_MALI_H */
