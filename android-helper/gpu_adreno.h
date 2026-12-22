/*
 * gpu_adreno.h — Adreno KGSL perfcounter：VBIF/GBIF 带宽 + PWR 占用率。
 *
 * 抽取自 YourPerfDog/android-helper/gpu_hwc.c 的 Adreno 段。三个指标：
 *   读带宽  group 13/16，通道 34+35 求和 × 32B
 *   写带宽  同上，通道 46+47 求和
 *   占用率  PWR 组 countable 1，固定 19.2 MHz XO 时钟
 * group 16 是不同 KGSL 版本对 GBIF 的另一种暴露，profile 表逐个探测。
 */
#ifndef GPU_ADRENO_H
#define GPU_ADRENO_H

/* ---------- Adreno：KGSL perf counter ---------- */

#define KGSL_IOC_TYPE 0x09

struct kgsl_perfcounter_get {
    unsigned int groupid;
    unsigned int countable;
    unsigned int offset;
    unsigned int offset_hi;
    unsigned int __pad;
};

struct kgsl_perfcounter_put {
    unsigned int groupid;
    unsigned int countable;
    unsigned int __pad[2];
};

struct kgsl_perfcounter_read_group {
    unsigned int groupid;
    unsigned int countable;
    unsigned long long value;
};

struct kgsl_perfcounter_read {
    struct kgsl_perfcounter_read_group *reads;
    unsigned int count;
    unsigned int __pad[2];
};

#define IOCTL_KGSL_PERFCOUNTER_GET \
    _IOWR(KGSL_IOC_TYPE, 0x38, struct kgsl_perfcounter_get)
#define IOCTL_KGSL_PERFCOUNTER_PUT \
    _IOW(KGSL_IOC_TYPE, 0x39, struct kgsl_perfcounter_put)
#define IOCTL_KGSL_PERFCOUNTER_READ \
    _IOWR(KGSL_IOC_TYPE, 0x3B, struct kgsl_perfcounter_read)

#define ADRENO_BEAT_BYTES 32.0
#define ADRENO_MAX_COUNTERS 4
/* A6xx 的 GPU busy cycles 在 PWR 组 countable 1，固定由 19.2 MHz XO 驱动。 */
#define ADRENO_BUSY_CLOCK_HZ 19200000.0
#define ADRENO_BUSY_GROUP 12u
#define ADRENO_BUSY_COUNTABLE 1u

/* A6xx 的 GBIF 总带宽由两个并行通道组成。34/46 只是通道 0，
 * 35/47 是通道 1；只读前者会稳定少算约一半。不同 KGSL 版本把
 * GBIF/VBIF 暴露为 group 13 或 16，因此两组都保留探测。 */
struct adreno_profile {
    unsigned group;
    unsigned read[2];
    unsigned read_n;
    unsigned write[2];
    unsigned write_n;
};

static const struct adreno_profile k_adreno_profiles[] = {
    {13, {34, 35}, 2, {46, 47}, 2},
    {16, {34, 35}, 2, {46, 47}, 2},
    {13, {63, 0}, 1, {84, 0}, 1},
    {16, {63, 0}, 1, {84, 0}, 1},
    {13, {150, 0}, 1, {151, 0}, 1},
};

static int kgsl_get(int fd, unsigned group, unsigned countable) {
    struct kgsl_perfcounter_get g;
    memset(&g, 0, sizeof(g));
    g.groupid = group;
    g.countable = countable;
    return sys_ioctl(fd, IOCTL_KGSL_PERFCOUNTER_GET, &g);
}

static void kgsl_put(int fd, unsigned group, unsigned countable) {
    struct kgsl_perfcounter_put p;
    memset(&p, 0, sizeof(p));
    p.groupid = group;
    p.countable = countable;
    sys_ioctl(fd, IOCTL_KGSL_PERFCOUNTER_PUT, &p);
}

static void kgsl_release_profile(int fd, const struct adreno_profile *profile) {
    unsigned i;
    for (i = 0; i < profile->read_n; i++)
        kgsl_put(fd, profile->group, profile->read[i]);
    for (i = 0; i < profile->write_n; i++)
        kgsl_put(fd, profile->group, profile->write[i]);
}

static int kgsl_acquire_profile(int fd, const struct adreno_profile *profile) {
    unsigned acquired_read = 0, acquired_write = 0, i;
    for (i = 0; i < profile->read_n; i++) {
        if (kgsl_get(fd, profile->group, profile->read[i]) != 0)
            goto fail;
        acquired_read++;
    }
    for (i = 0; i < profile->write_n; i++) {
        if (kgsl_get(fd, profile->group, profile->write[i]) != 0)
            goto fail;
        acquired_write++;
    }
    return 0;

fail:
    for (i = 0; i < acquired_read; i++)
        kgsl_put(fd, profile->group, profile->read[i]);
    for (i = 0; i < acquired_write; i++)
        kgsl_put(fd, profile->group, profile->write[i]);
    return -1;
}

static int kgsl_read_profile(int fd, const struct adreno_profile *profile, int have_busy,
                             unsigned long long *rv, unsigned long long *wv,
                             unsigned long long *always, unsigned long long *busy) {
    struct kgsl_perfcounter_read_group groups[ADRENO_MAX_COUNTERS + 2];
    struct kgsl_perfcounter_read req;
    unsigned i, index = 0;
    memset(groups, 0, sizeof(groups));
    for (i = 0; i < profile->read_n; i++, index++) {
        groups[index].groupid = profile->group;
        groups[index].countable = profile->read[i];
    }
    for (i = 0; i < profile->write_n; i++, index++) {
        groups[index].groupid = profile->group;
        groups[index].countable = profile->write[i];
    }
    if (have_busy) {
        groups[index].groupid = ADRENO_BUSY_GROUP;
        groups[index].countable = ADRENO_BUSY_COUNTABLE;
        index++;
    }
    memset(&req, 0, sizeof(req));
    req.reads = groups;
    req.count = index;
    if (sys_ioctl(fd, IOCTL_KGSL_PERFCOUNTER_READ, &req) < 0) return -1;
    *rv = 0;
    *wv = 0;
    for (i = 0; i < profile->read_n; i++)
        *rv += groups[i].value;
    for (i = 0; i < profile->write_n; i++)
        *wv += groups[profile->read_n + i].value;
    if (have_busy)
        *busy = groups[profile->read_n + profile->write_n].value;
    (void)always;
    return 0;
}

static void format_countables(char *out, size_t size, const unsigned values[2], unsigned count) {
    if (count > 1)
        snprintf(out, size, "%u+%u", values[0], values[1]);
    else
        snprintf(out, size, "%u", values[0]);
}

static void emit_adreno_ok(double read_mb, double write_mb,
                           const struct adreno_profile *profile,
                           int have_busy, double busy_pct) {
    char read_ids[24], write_ids[24];
    format_countables(read_ids, sizeof(read_ids), profile->read, profile->read_n);
    format_countables(write_ids, sizeof(write_ids), profile->write, profile->write_n);
    if (have_busy)
        printf("{\"ok\":true,\"readMb\":%.3f,\"writeMb\":%.3f,\"busyPct\":%.1f,\"via\":\"adreno\","
               "\"counterGroup\":%u,\"readCounters\":\"%s\",\"writeCounters\":\"%s\","
               "\"beatBytes\":%.0f,\"busyCounters\":\"PWR:1 / XO 19.2 MHz\"}\n",
               read_mb, write_mb, busy_pct, profile->group, read_ids, write_ids, ADRENO_BEAT_BYTES);
    else
        printf("{\"ok\":true,\"readMb\":%.3f,\"writeMb\":%.3f,\"via\":\"adreno\","
               "\"counterGroup\":%u,\"readCounters\":\"%s\",\"writeCounters\":\"%s\","
               "\"beatBytes\":%.0f}\n",
               read_mb, write_mb, profile->group, read_ids, write_ids, ADRENO_BEAT_BYTES);
    fflush(stdout);
}

/* 超过 100% 是掉电重置或读取竞态，丢掉这个点，不截成假的 100%。回绕同样丢掉。 */
static int adreno_busy_pct(unsigned long long b0, unsigned long long b1, double dt, double *pct) {
    if (b1 < b0 || dt <= 0.0) return -1;
    *pct = (double)(b1 - b0) * 100.0 / (ADRENO_BUSY_CLOCK_HZ * dt);
    if (*pct < 0.0 || *pct > 100.0) return -1;
    return 0;
}

static void release_adreno_busy(int fd, int have_busy) {
    if (!have_busy) return;
    kgsl_put(fd, ADRENO_BUSY_GROUP, ADRENO_BUSY_COUNTABLE);
}

static int run_adreno(void) {
    int fd, i, got = 0, have_busy = 0;
    const struct adreno_profile *profile = NULL;
    unsigned long long r0 = 0, w0 = 0, r1, w1, ignored = 0, b0 = 0, b1 = 0;
    uint64_t t0, t1;
    char msg[160];

    fd = open("/dev/kgsl-3d0", O_RDWR);
    if (fd < 0) {
        snprintf(msg, sizeof(msg), "open /dev/kgsl-3d0: %s", strerror(errno));
        emit_err("adreno", msg);
        return 1;
    }
    for (i = 0; i < (int)(sizeof(k_adreno_profiles) / sizeof(k_adreno_profiles[0])); i++) {
        if (kgsl_acquire_profile(fd, &k_adreno_profiles[i]) == 0) {
            profile = &k_adreno_profiles[i];
            got = 1;
            break;
        }
    }
    if (!got) {
        snprintf(msg, sizeof(msg), "KGSL GPU perfcounter 不可用 (%s)", strerror(errno));
        emit_err("adreno", msg);
        close(fd);
        return 1;
    }
    if (kgsl_get(fd, ADRENO_BUSY_GROUP, ADRENO_BUSY_COUNTABLE) == 0)
        have_busy = 1;
    if (kgsl_read_profile(fd, profile, have_busy, &r0, &w0, &ignored, &b0) < 0) {
        snprintf(msg, sizeof(msg), "KGSL read: %s", strerror(errno));
        emit_err("adreno", msg);
        release_adreno_busy(fd, have_busy);
        kgsl_release_profile(fd, profile);
        close(fd);
        return 1;
    }
    t0 = mono_ns();
    for (;;) {
        double dt, read_mb, write_mb, busy_pct = 0.0;
        int emit_busy = 0;
        sleep_ms(g_interval_ms);
        if (kgsl_read_profile(fd, profile, have_busy, &r1, &w1, &ignored, &b1) < 0) {
            emit_err("adreno", "KGSL read 中断");
            break;
        }
        t1 = mono_ns();
        /* GPU 掉电时 KGSL 会把计数器读成 0，无符号相减会爆成 1e15。这种点丢掉，重新对齐。 */
        if (r1 < r0 || w1 < w0) {
            r0 = r1;
            w0 = w1;
            b0 = b1;
            t0 = t1;
            continue;
        }
        dt = (double)(t1 - t0) / 1e9;
        if (dt < 0.05) dt = 0.05;
        read_mb = (double)(r1 - r0) * ADRENO_BEAT_BYTES / 1048576.0 / dt;
        write_mb = (double)(w1 - w0) * ADRENO_BEAT_BYTES / 1048576.0 / dt;
        if (read_mb > 50000.0 || write_mb > 50000.0) {
            r0 = r1;
            w0 = w1;
            b0 = b1;
            t0 = t1;
            continue;
        }
        if (have_busy && adreno_busy_pct(b0, b1, dt, &busy_pct) == 0)
            emit_busy = 1;
        emit_adreno_ok(read_mb, write_mb, profile, emit_busy, busy_pct);
        r0 = r1;
        w0 = w1;
        b0 = b1;
        t0 = t1;
    }
    release_adreno_busy(fd, have_busy);
    kgsl_release_profile(fd, profile);
    close(fd);
    return 0;
}

#endif /* GPU_ADRENO_H */
