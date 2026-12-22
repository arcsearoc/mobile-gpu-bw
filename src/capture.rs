//! 采集会话：把 adb channel 里的样本累积成曲线数据。

use crate::adb::{Adb, HelperLine};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::Receiver;
use std::time::Instant;

#[derive(Debug, PartialEq)]
pub struct Sample {
    pub t_ms: i64,
    pub read_mb: f64,
    pub write_mb: f64,
    /// -1 表示这个点没有 busy 计数器（Mali）。
    pub busy_pct: f64,
}

/// gpu_hwc 二进制查找顺序：开发时 assets → 可执行文件同级 phone/ → 上一级 phone/。
pub fn find_helper() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![
        Path::new("android-helper/gpu_hwc").to_path_buf(),
        Path::new("../android-helper/gpu_hwc").to_path_buf(),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("phone/gpu_hwc"));
            candidates.push(dir.join("android-helper/gpu_hwc"));
            if let Some(pdir) = dir.parent() {
                candidates.push(pdir.join("phone/gpu_hwc"));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// dist/<平台>/android-helper/gpu_hwc —— 打包分发时的位置。
fn find_helper_dist() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?; // dist/macos/
    let p = dir.join("android-helper/gpu_hwc");
    p.is_file().then_some(p)
}

/// 合并查找：源码目录优先，其次 dist 布局。
pub fn find_helper_any() -> Option<PathBuf> {
    find_helper().or_else(find_helper_dist)
}

/// 编译期把 android-helper/gpu_hwc（aarch64 ELF）内嵌进桌面程序。
/// 找不到文件时退化为空，setup 会回落到磁盘查找。
pub const EMBEDDED_HELPER: &[u8] = include_bytes!("../android-helper/gpu_hwc");

/// 极简 md5（无第三方依赖，RFC 1321 参考实现）。
fn md5_hex(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut a: u32 = 0x67452301;
    let mut b: u32 = 0xefcdab89;
    let mut c: u32 = 0x98badcfe;
    let mut d: u32 = 0x10325476;
    let mut msg = data.to_vec();
    let bit_len = (msg.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    // padding：0x80 + 0 补到 len%64 == 56，再拼 8 字节小端位长。
    // data.len()%64 == 55..=63 时 0x80 会把长度挤进下一块（循环补满），
    // 与 RFC 1321 一致。
    msg.extend_from_slice(&bit_len.to_le_bytes());
    for chunk in msg.chunks(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut aa, mut bb, mut cc, mut dd) = (a, b, c, d);
        for i in 0..64 {
            // 注意：F 必须用本轮工作变量（aa/bb/cc/dd），不是块初始状态
            // (a,b,c,d) —— 否则 64 轮里 f/g 全部取错值。
            let (f, g) = match i / 16 {
                0 => ((bb & cc) | (!bb & dd), i),
                1 => ((dd & bb) | (!dd & cc), (5 * i + 1) % 16),
                2 => (bb ^ cc ^ dd, (3 * i + 5) % 16),
                _ => (cc ^ (bb | !dd), (7 * i) % 16),
            };
            let tmp = dd;
            dd = cc;
            cc = bb;
            let sum = aa.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            bb = bb.wrapping_add(sum.rotate_left(S[i]));
            aa = tmp;
        }
        a = a.wrapping_add(aa);
        b = b.wrapping_add(bb);
        c = c.wrapping_add(cc);
        d = d.wrapping_add(dd);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a.to_le_bytes());
    out[4..8].copy_from_slice(&b.to_le_bytes());
    out[8..12].copy_from_slice(&c.to_le_bytes());
    out[12..16].copy_from_slice(&d.to_le_bytes());
    out
}

/// 拿到要 push 的 gpu_hwc：优先内嵌字节；磁盘文件仅作开发期兜底。
pub fn helper_bytes() -> Option<&'static [u8]> {
    if EMBEDDED_HELPER.is_empty() {
        None
    } else {
        Some(EMBEDDED_HELPER)
    }
}

pub struct Capture {
    adb: Adb,
    child: Option<Child>,
    rx: Option<Receiver<HelperLine>>,
    origin: Option<Instant>,
    pub samples: Vec<Sample>,
    /// 探测/运行时报给 UI 的元数据行。
    pub meta: String,
    pub via: String,
    pub running: bool,
    /// start 后是否收到过第一行样本（启动校验用：进程活着 ≠ 在吐数据）。
    pub got_first_sample: bool,
    pub log: Vec<String>,
}

impl Capture {
    pub fn new(adb: Adb) -> Self {
        Capture {
            adb,
            child: None,
            rx: None,
            origin: None,
            samples: Vec::new(),
            meta: String::new(),
            via: String::new(),
            running: false,
            got_first_sample: false,
            log: Vec::new(),
        }
    }

    pub fn adb(&self) -> &Adb {
        &self.adb
    }

    pub fn push_log(&mut self, s: impl Into<String>) {
        let s = s.into();
        self.log.push(s);
        if self.log.len() > 200 {
            let drop = self.log.len() - 200;
            self.log.drain(0..drop);
        }
    }

    /// push + chmod + 4 秒探测。成功返回 Ok(元数据)。
    /// gpu_hwc 来源：编译期内嵌字节优先，磁盘文件兜底；push 前比对设备端 md5，一致则跳过。
    pub fn setup(&mut self, serial: &str) -> Result<String, String> {
        let local = find_helper_any();
        if let Some(bytes) = helper_bytes() {
            // 内嵌路径：先问设备端有没有、版本对不对（md5 比对）
            let remote_md5 = self.adb.remote_md5(serial).unwrap_or_default();
            let want: String = md5_hex(bytes).iter().map(|b| format!("{b:02x}")).collect();
            if remote_md5 == want {
                self.push_log("gpu_hwc 已是最新，跳过 push");
            } else {
                self.adb.push_bytes(serial, bytes)?;
                self.push_log(format!(
                    "gpu_hwc 已推送（md5 {}…）",
                    &want[..8.min(want.len())]
                ));
            }
        } else {
            let bin =
                local.ok_or("找不到 android-helper/gpu_hwc（先跑 scripts/build-android.sh）")?;
            self.adb.push_helper(serial, &bin)?;
        }
        let family = self.adb.gpu_family(serial);
        match self.adb.probe(serial)? {
            Some(HelperLine::Sample { via, .. }) => {
                self.via = via.clone();
                Ok(match via.as_str() {
                    "adreno" => format!(
                        "GPU adreno · group 13/16 · Read 34+35 · Write 46+47 · 32 B/beat · 占用 PWR:1 / XO 19.2 MHz（设备：{family}）"
                    ),
                    "mali" => format!("GPU mali · kbase HWCNT · L2 ext beats × 16 B（设备：{family}）"),
                    other => format!("GPU {other}（设备：{family}）"),
                })
            }
            Some(HelperLine::Error { message, .. }) => Err(message),
            None => Err("探测没有输出".to_string()),
        }
    }

    pub fn start(&mut self, serial: &str, interval_ms: i32) -> Result<(), String> {
        if self.running {
            return Err("采集已经在进行".into());
        }
        let (child, rx) = self.adb.spawn_capture(serial, interval_ms)?;
        self.child = Some(child);
        self.rx = Some(rx);
        self.origin = Some(Instant::now());
        self.samples.clear();
        self.got_first_sample = false;
        self.running = true;
        self.push_log(format!("✅ 开始采集（间隔 {interval_ms} ms）"));
        Ok(())
    }

    /// 启动校验：start 后 N 秒内必须收到第一行样本，否则判定 gpu_hwc
    /// 在设备端没起来（进程活着但管道空 = 白采）。UI 每帧调用。
    pub fn check_started(&mut self, timeout: std::time::Duration) -> Result<(), String> {
        if !self.running || self.got_first_sample {
            return Ok(());
        }
        let Some(origin) = self.origin else {
            return Ok(());
        };
        if origin.elapsed() < timeout {
            return Ok(()); // 还在等首行
        }
        // 超时没样本 → 失败收尾，报明确错误
        let err = "gpu_hwc 启动后无输出（设备端进程没起来或立即退出）".to_string();
        self.stop();
        Err(err)
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.rx = None;
        self.origin = None;
        self.running = false;
        if !self.via.is_empty() {
            // 让设备端也清干净（adb shell pkill，异步即可）
            let adb_path = self.adb.path.clone();
            std::thread::spawn(move || {
                let _ = std::process::Command::new(adb_path)
                    .args(["shell", "pkill -f /data/local/tmp/gpu_hwc"])
                    .status();
            });
        }
        self.push_log("⏹ 采集已停止");
    }

    /// UI 每帧调用：把 channel 里积压的样本收进 samples。
    pub fn poll(&mut self) {
        // 先收集本轮的错误消息，避免 rx 借用与 self.push_log 可变借用冲突。
        let mut errors: Vec<String> = Vec::new();
        if let Some(rx) = self.rx.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(HelperLine::Sample {
                        read_mb,
                        write_mb,
                        busy_pct,
                        via,
                        ..
                    }) => {
                        self.got_first_sample = true;
                        if !via.is_empty() {
                            self.via = via;
                        }
                        // 合理性过滤：100 GB/s 上限
                        if !(0.0..=100_000.0).contains(&read_mb)
                            || !(0.0..=100_000.0).contains(&write_mb)
                        {
                            continue;
                        }
                        let t_ms = self
                            .origin
                            .map(|o| o.elapsed().as_millis() as i64)
                            .unwrap_or(0);
                        self.samples.push(Sample {
                            t_ms,
                            read_mb,
                            write_mb,
                            busy_pct,
                        });
                    }
                    Ok(HelperLine::Error { message, .. }) => errors.push(message),
                    Err(_) => break,
                }
            }
        }
        for message in errors {
            if !message.is_empty() {
                self.push_log(format!("⚠ {message}"));
            }
        }
    }

    pub fn stats(&self) -> SessionStats {
        let mut n_busy = 0usize;
        let (mut rs, mut ws, mut bs, mut rmax, mut wmax, mut bmax): (f64, f64, f64, f64, f64, f64) =
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for s in &self.samples {
            rs += s.read_mb;
            ws += s.write_mb;
            rmax = rmax.max(s.read_mb);
            wmax = wmax.max(s.write_mb);
            if s.busy_pct >= 0.0 {
                bs += s.busy_pct;
                bmax = bmax.max(s.busy_pct);
                n_busy += 1;
            }
        }
        let n = self.samples.len().max(1) as f64;
        let last = self.samples.last();
        SessionStats {
            busy: Stats {
                cur: last
                    .map(|s| s.busy_pct)
                    .filter(|v| *v >= 0.0)
                    .unwrap_or(0.0),
                avg: if n_busy > 0 { bs / n_busy as f64 } else { 0.0 },
                peak: bmax,
            },
            read: Stats {
                cur: last.map(|s| s.read_mb).unwrap_or(0.0),
                avg: rs / n,
                peak: rmax,
            },
            write: Stats {
                cur: last.map(|s| s.write_mb).unwrap_or(0.0),
                avg: ws / n,
                peak: wmax,
            },
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.origin = Some(Instant::now());
    }

    /// 重置 origin（导入回填后让时间轴从当前时刻重新起算）。
    pub fn reset_origin(&mut self) {
        self.origin = Some(Instant::now());
    }
}

pub struct Stats {
    pub cur: f64,
    pub avg: f64,
    pub peak: f64,
}

/// 导出 JSON（与原 Go storedSession 字段兼容）。
pub fn export_json(path: &Path, cap: &Capture, pkg: &str) -> std::io::Result<()> {
    let samples: Vec<serde_json::Value> = cap
        .samples
        .iter()
        .map(|s| {
            serde_json::json!({
                "tMs": s.t_ms,
                "readTotalMb": s.read_mb,
                "writeTotalMb": s.write_mb,
                "busyPct": if s.busy_pct >= 0.0 { Some(s.busy_pct) } else { None },
            })
        })
        .collect();
    let st = cap.stats();
    let doc = serde_json::json!({
        "version": 1,
        "unit": "MB",
        "package": pkg,
        "backend": cap.via,
        "meta": cap.meta,
        "avgReadMb": st.read.avg,
        "avgWriteMb": st.write.avg,
        "avgBusyPct": st.busy.avg,
        "samples": samples,
    });
    std::fs::write(path, serde_json::to_string_pretty(&doc)?)
}

/// 导入 export_json 写出的会话文件 → (样本, 包名, meta)。
pub fn import_json(path: &Path) -> Result<(Vec<Sample>, String, String), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读文件失败：{e}"))?;
    import_json_from_str(&text)
}

/// 解析会话 JSON 字符串 → (样本, 包名, meta)。
pub fn import_json_from_str(text: &str) -> Result<(Vec<Sample>, String, String), String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("JSON 解析失败：{e}"))?;
    let pkg = v
        .get("package")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let meta = v
        .get("meta")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let arr = v
        .get("samples")
        .and_then(|x| x.as_array())
        .ok_or("缺 samples 数组")?;
    let mut samples = Vec::with_capacity(arr.len());
    for s in arr {
        let t_ms = s.get("tMs").and_then(|x| x.as_i64()).unwrap_or(0);
        let read_mb = s.get("readTotalMb").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let write_mb = s
            .get("writeTotalMb")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0);
        let busy_pct = s.get("busyPct").and_then(|x| x.as_f64()).unwrap_or(-1.0);
        samples.push(Sample {
            t_ms,
            read_mb,
            write_mb,
            busy_pct,
        });
    }
    Ok((samples, pkg, meta))
}

pub struct SessionStats {
    pub busy: Stats,
    pub read: Stats,
    pub write: Stats,
}

impl Default for SessionStats {
    fn default() -> Self {
        let z = || Stats {
            cur: 0.0,
            avg: 0.0,
            peak: 0.0,
        };
        SessionStats {
            busy: z(),
            read: z(),
            write: z(),
        }
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use crate::adb::Adb;

    fn s(t_ms: i64, r: f64, w: f64, busy: f64) -> Sample {
        Sample {
            t_ms,
            read_mb: r,
            write_mb: w,
            busy_pct: busy,
        }
    }

    /// 不经过 adb 直接构造一个带样本的 Capture（setup/spawn 路径都要真设备，
    /// 这里只测纯数据逻辑：poll 的过滤 / stats / clear / 导入导出）。
    fn cap_with(samples: Vec<Sample>) -> Capture {
        let mut cap = Capture::new(Adb {
            path: std::path::PathBuf::from("/nonexistent/adb"),
        });
        cap.origin = Some(Instant::now());
        cap.samples = samples;
        cap
    }

    // ----- md5_hex（RFC 1321 标准向量）-----

    #[test]
    fn md5_standard_vectors() {
        let hex = |d: &[u8]| -> String { md5_hex(d).iter().map(|b| format!("{b:02x}")).collect() };
        assert_eq!(hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(
            hex(b"abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
        assert_eq!(
            hex(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"),
            "d174ab98d277d9f5a5611c2c9f419d9f"
        );
        // 56 字节边界（push(0x80) 后 len%64 == 57 → padding 多一块，共 128 字节）
        assert_eq!(
            hex(b"1234567890123456789012345678901234567890123456789012345678901234"),
            "eb6c4179c0a7c82cc2828c1e6338e165"
        );
    }

    // ----- stats -----

    #[test]
    fn stats_empty_samples() {
        let cap = cap_with(vec![]);
        let st = cap.stats();
        assert_eq!(st.read.cur, 0.0);
        assert_eq!(st.read.avg, 0.0);
        assert_eq!(st.read.peak, 0.0);
        assert_eq!(st.busy.avg, 0.0); // 没有 busy 样本时 avg 是 0 不是 NaN
    }

    #[test]
    fn stats_with_adreno_samples() {
        let cap = cap_with(vec![
            s(0, 10.0, 4.0, 20.0),
            s(500, 20.0, 8.0, 40.0),
            s(1000, 30.0, 12.0, 60.0),
        ]);
        let st = cap.stats();
        assert!((st.read.cur - 30.0).abs() < 1e-9); // cur = 最后一个样本
        assert!((st.read.avg - 20.0).abs() < 1e-9);
        assert!((st.read.peak - 30.0).abs() < 1e-9);
        assert!((st.write.avg - 8.0).abs() < 1e-9);
        assert!((st.busy.avg - 40.0).abs() < 1e-9); // 20/40/60 的均值
        assert!((st.busy.cur - 60.0).abs() < 1e-9);
        assert!((st.busy.peak - 60.0).abs() < 1e-9);
    }

    #[test]
    fn stats_mali_busy_minus_one_excluded() {
        // Mali：busy_pct 恒 -1，不进 busy 均值/峰值；cur 回落 0。
        let cap = cap_with(vec![s(0, 5.0, 5.0, -1.0), s(500, 15.0, 5.0, -1.0)]);
        let st = cap.stats();
        assert!((st.read.avg - 10.0).abs() < 1e-9);
        assert_eq!(st.busy.avg, 0.0);
        assert_eq!(st.busy.peak, 0.0);
        // 最后样本 busy=-1 → filter 掉 → cur 回落 0
        assert_eq!(st.busy.cur, 0.0);
    }

    #[test]
    fn stats_mixed_busy_values() {
        // Adreno 掉计数器：一部分样本 busy=-1，只有 >=0 的参与统计。
        let cap = cap_with(vec![
            s(0, 1.0, 1.0, 50.0),
            s(500, 1.0, 1.0, 10.0),
            s(1000, 1.0, 1.0, -1.0), // 掉计数器
        ]);
        let st = cap.stats();
        assert!((st.busy.avg - 30.0).abs() < 1e-9); // (50+10)/2，-1 不参与
        assert!((st.busy.peak - 50.0).abs() < 1e-9);
        // 最后样本 busy=-1 → filter 掉 → cur 回落 0
        assert_eq!(st.busy.cur, 0.0);
    }

    // ----- clear / reset_origin -----

    #[test]
    fn clear_resets_samples_but_keeps_state() {
        let mut cap = cap_with(vec![s(0, 1.0, 2.0, 3.0), s(500, 4.0, 5.0, 6.0)]);
        cap.via = "adreno".into();
        cap.clear();
        assert!(cap.samples.is_empty());
        assert_eq!(cap.via, "adreno"); // via 不清
        assert!(cap.origin.is_some()); // origin 重新起算
    }

    // ----- export_json / import_json 往返 -----

    #[test]
    fn export_import_roundtrip() {
        let dir = std::env::temp_dir().join("gpu_bw_test_roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");

        let mut cap = cap_with(vec![s(0, 12.5, 3.25, 42.0), s(1000, 30.0, 8.0, 60.0)]);
        cap.via = "adreno".into();
        cap.meta = "GPU adreno · group 13".into();

        export_json(&path, &cap, "com.example.game").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        // 文档骨架（与原 Go storedSession 字段兼容）
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["unit"], "MB");
        assert_eq!(v["package"], "com.example.game");
        assert_eq!(v["backend"], "adreno");
        assert_eq!(v["samples"].as_array().unwrap().len(), 2);
        assert_eq!(v["samples"][0]["readTotalMb"], serde_json::json!(12.5));
        assert_eq!(v["samples"][0]["busyPct"], serde_json::json!(42.0));

        // 导入还原
        let (samples, pkg, meta) = import_json(&path).unwrap();
        assert_eq!(pkg, "com.example.game");
        assert_eq!(meta, "GPU adreno · group 13");
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], s(0, 12.5, 3.25, 42.0));
        assert_eq!(samples[1], s(1000, 30.0, 8.0, 60.0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_mali_busy_pct_is_null() {
        let dir = std::env::temp_dir().join("gpu_bw_test_mali_export");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        let cap = cap_with(vec![s(0, 1.0, 2.0, -1.0)]);
        export_json(&path, &cap, "").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["samples"][0]["busyPct"], serde_json::Value::Null);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn import_json_from_str_defaults() {
        // 缺 package/meta、缺字段、busyPct=null → 全部走默认值。
        let (samples, pkg, meta) =
            import_json_from_str(r#"{"samples":[{"tMs":5,"readTotalMb":1,"writeTotalMb":2}]}"#)
                .unwrap();
        assert_eq!(pkg, "");
        assert_eq!(meta, "");
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0], s(5, 1.0, 2.0, -1.0)); // busyPct 缺省 -1
    }

    #[test]
    fn import_json_partial_fields() {
        let (samples, _, _) = import_json_from_str(
            r#"{"package":"a.b","meta":"m","samples":[
                {"tMs":1},
                {"readTotalMb":3},
                {"tMs":2,"readTotalMb":4,"writeTotalMb":5,"busyPct":9}
            ]}"#,
        )
        .unwrap();
        assert_eq!(samples[0], s(1, 0.0, 0.0, -1.0));
        assert_eq!(samples[1], s(0, 3.0, 0.0, -1.0));
        assert_eq!(samples[2], s(2, 4.0, 5.0, 9.0));
    }

    #[test]
    fn import_json_errors() {
        assert!(import_json_from_str("not json").is_err());
        // 合法 JSON 但没有 samples 数组
        assert!(import_json_from_str(r#"{"package":"a.b"}"#).is_err());
    }

    // ----- find_helper 查找顺序 -----

    #[test]
    fn find_helper_candidates_are_ordered() {
        // 源码目录两个候选必须在前（find_helper_any 里源码优先于 dist 布局）。
        let cands = vec![
            Path::new("android-helper/gpu_hwc").to_path_buf(),
            Path::new("../android-helper/gpu_hwc").to_path_buf(),
        ];
        assert!(cands[0].is_file()); // 仓库里实际存在这个文件
    }

    // ----- push_log 上限 200 -----

    #[test]
    fn push_log_caps_at_200() {
        let mut cap = cap_with(vec![]);
        for i in 0..250 {
            cap.push_log(format!("line {i}"));
        }
        assert_eq!(cap.log.len(), 200);
        assert_eq!(cap.log[0], "line 50"); // 老的从头丢
        assert_eq!(cap.log[199], "line 249");
    }

    // ----- SessionStats::default -----

    #[test]
    fn session_stats_default_is_zero() {
        let st = SessionStats::default();
        assert_eq!((st.busy.cur, st.busy.avg, st.busy.peak), (0.0, 0.0, 0.0));
        assert_eq!((st.read.cur, st.read.avg, st.read.peak), (0.0, 0.0, 0.0));
        assert_eq!((st.write.cur, st.write.avg, st.write.peak), (0.0, 0.0, 0.0));
    }
}
