//! 极简 adb 客户端：直接调系统 adb 可执行文件，不引第三方协议库。
//!
//! 采集流程（与原 Go capture.go 一致）：
//!   1. `adb devices -l`         → 设备列表
//!   2. `adb push gpu_hwc ...`   → 推到 /data/local/tmp/gpu_hwc + chmod 755
//!   3. `adb shell ./gpu_hwc N`  → 常驻进程，stdout 逐行吐 JSON

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const REMOTE_BIN: &str = "/data/local/tmp/gpu_hwc";

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub serial: String,
    pub model: String,
}

impl Device {
    pub fn label(&self) -> String {
        if self.model.is_empty() {
            self.serial.clone()
        } else {
            format!("{} · {}", self.serial, self.model)
        }
    }
}

/// 一条来自 gpu_hwc 的样本（ok=true）或错误（ok=false）。
#[derive(Debug, Clone)]
pub enum HelperLine {
    Sample {
        read_mb: f64,
        write_mb: f64,
        busy_pct: f64,
        via: String,
        /// Adreno 才有：group / readCounters / writeCounters / beatBytes / busyCounters。
        meta: HelperMeta,
    },
    Error {
        via: String,
        message: String,
    },
}

/// gpu_hwc 上报的计数器元数据（Adreno 路径带，Mali/PowerVR 为空）。
#[derive(Debug, Clone, Default)]
pub struct HelperMeta {
    pub counter_group: Option<u32>,
    pub read_counters: String,
    pub write_counters: String,
    pub beat_bytes: Option<f64>,
    pub busy_counters: String,
}

impl HelperMeta {
    /// 拼成一行给 UI 显示，例如
    /// `GPU adreno · group 13 · Read 34+35 · Write 46+47 · 32 B/beat · 占用 PWR:1 / XO 19.2 MHz`
    pub fn describe(&self, via: &str) -> String {
        if self.counter_group.is_none() && self.read_counters.is_empty() {
            return match via {
                "mali" => "GPU mali · kbase HWCNT · L2 ext beats × 16 B".to_string(),
                "powervr" => "GPU powervr · PVRScope memory read/write bytes".to_string(),
                other => format!("GPU {other}"),
            };
        }
        let mut s = format!("GPU {via}");
        if let Some(g) = self.counter_group {
            s.push_str(&format!(" · group {g}"));
        }
        if !self.read_counters.is_empty() {
            s.push_str(&format!(" · Read {}", self.read_counters));
        }
        if !self.write_counters.is_empty() {
            s.push_str(&format!(" · Write {}", self.write_counters));
        }
        if let Some(b) = self.beat_bytes {
            s.push_str(&format!(" · {b} B/beat"));
        }
        if !self.busy_counters.is_empty() {
            s.push_str(&format!(" · 占用 {}", self.busy_counters));
        }
        s
    }
}

impl HelperLine {
    pub fn parse(line: &str) -> Option<HelperLine> {
        let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
            return Some(HelperLine::Error {
                via: v
                    .get("via")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                message: v
                    .get("error")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
            });
        }
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        Some(HelperLine::Sample {
            read_mb: v.get("readMb").and_then(|x| x.as_f64()).unwrap_or(0.0),
            write_mb: v.get("writeMb").and_then(|x| x.as_f64()).unwrap_or(0.0),
            busy_pct: v.get("busyPct").and_then(|x| x.as_f64()).unwrap_or(-1.0),
            via: s("via"),
            meta: HelperMeta {
                counter_group: v
                    .get("counterGroup")
                    .and_then(|x| x.as_u64())
                    .map(|x| x as u32),
                read_counters: s("readCounters"),
                write_counters: s("writeCounters"),
                beat_bytes: v.get("beatBytes").and_then(|x| x.as_f64()),
                busy_counters: s("busyCounters"),
            },
        })
    }
}

/// 在 PATH / 常见位置里找 adb。
pub fn find_adb() -> PathBuf {
    if let Ok(p) = std::env::var("ADB") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return pb;
        }
    }
    for name in ["adb", "adb.exe"] {
        if let Ok(out) = Command::new(name).arg("version").output() {
            if out.status.success() {
                return PathBuf::from(name);
            }
        }
    }
    // 常见安装位置兜底
    let home = std::env::var("HOME").unwrap_or_default();
    let candidates = [
        "/usr/local/bin/adb".to_string(),
        "/opt/homebrew/bin/adb".to_string(),
        "/usr/bin/adb".to_string(),
        format!("{home}/Library/Android/sdk/platform-tools/adb"),
    ];
    for c in candidates {
        let pb = PathBuf::from(&c);
        if pb.is_file() {
            return pb;
        }
    }
    PathBuf::from("adb")
}

pub struct Adb {
    pub path: PathBuf,
}

impl Clone for Adb {
    fn clone(&self) -> Self {
        Adb {
            path: self.path.clone(),
        }
    }
}

impl Adb {
    pub fn new() -> Self {
        Adb { path: find_adb() }
    }

    fn run(&self, timeout: Duration, args: &[&str]) -> Result<String, String> {
        let mut cmd = Command::new(&self.path);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("无法启动 adb: {e}"))?;

        // 简易超时：轮询 wait_timeout
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if start.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("adb 超时: {}", args.join(" ")));
                }
            }
        }
        let mut out = String::new();
        if let Some(mut s) = child.stdout.take() {
            let _ = s.read_to_string(&mut out);
        }
        Ok(out)
    }

    pub fn devices(&self) -> Vec<Device> {
        let out = match self.run(Duration::from_secs(10), &["devices", "-l"]) {
            Ok(o) => o,
            Err(_) => return Vec::new(),
        };
        let mut list = Vec::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("List of devices") {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 || parts[1] != "device" {
                continue;
            }
            let model = parts[2..]
                .iter()
                .find_map(|p| p.strip_prefix("model:"))
                .unwrap_or("")
                .to_string();
            list.push(Device {
                serial: parts[0].to_string(),
                model,
            });
        }
        list
    }

    /// GPU 家族探测：adreno / mali / other。
    pub fn gpu_family(&self, serial: &str) -> String {
        let script = "if [ -e /dev/kgsl-3d0 ]; then echo adreno; \
                      elif [ -e /dev/mali0 ] || [ -e /dev/mali ]; then echo mali; \
                      else echo other; fi";
        self.run(Duration::from_secs(5), &["-s", serial, "shell", script])
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn push_helper(&self, serial: &str, local: &Path) -> Result<(), String> {
        let local_str = local.to_string_lossy().to_string();
        self.run(
            Duration::from_secs(120),
            &["-s", serial, "push", &local_str, REMOTE_BIN],
        )?;
        self.run(
            Duration::from_secs(5),
            &["-s", serial, "shell", &format!("chmod 755 {REMOTE_BIN}")],
        )?;
        Ok(())
    }

    /// 直接 push 内嵌字节：先落到本地临时文件再 adb push（复用现有通道）。
    pub fn push_bytes(&self, serial: &str, bytes: &[u8]) -> Result<(), String> {
        let tmp = std::env::temp_dir().join("gpu_hwc.push");
        std::fs::write(&tmp, bytes).map_err(|e| format!("写临时文件失败: {e}"))?;
        self.push_helper(serial, &tmp)
    }

    /// 设备端 /data/local/tmp/gpu_hwc 的 md5（不存在返回空串）。
    pub fn remote_md5(&self, serial: &str) -> Option<String> {
        let out = self
            .run(
                Duration::from_secs(10),
                &[
                    "-s",
                    serial,
                    "shell",
                    &format!("[ -x {REMOTE_BIN} ] && md5sum {REMOTE_BIN} 2>/dev/null || echo none"),
                ],
            )
            .ok()?;
        let line = out.lines().next()?.trim();
        let hash = line.split_whitespace().next()?;
        if hash == "none" || hash.len() != 32 {
            None
        } else {
            Some(hash.to_string())
        }
    }

    /// 应用是否在前台/运行中（ps -A 里找包名）。失败按未运行处理。
    pub fn is_running(&self, serial: &str, pkg: &str) -> bool {
        let out = self.run(
            Duration::from_secs(8),
            &[
                "-s",
                serial,
                "shell",
                &format!("ps -A -o NAME= 2>/dev/null | grep -x -e '{pkg}' -e '{pkg}:' || true"),
            ],
        );
        matches!(out, Ok(o) if !o.trim().is_empty())
    }

    /// 批量：第三方候选包名里哪些正在运行（一次 ps 拿全量进程名再交集）。
    pub fn running_third_party(&self, serial: &str, candidates: &[String]) -> Vec<String> {
        if candidates.is_empty() {
            return Vec::new();
        }
        let out = match self.run(
            Duration::from_secs(10),
            &["-s", serial, "shell", "ps -A -o NAME= 2>/dev/null"],
        ) {
            Ok(o) => o,
            Err(_) => return Vec::new(),
        };
        let procs: std::collections::HashSet<String> = out
            .lines()
            .map(|l| l.trim().trim_end_matches(':').to_string())
            .filter(|s| !s.is_empty())
            .collect();
        candidates
            .iter()
            .filter(|p| procs.contains(*p))
            .cloned()
            .collect()
    }

    /// 第三方已装应用包名列表（pm list packages -3），供 UI 候选。
    pub fn list_packages(&self, serial: &str) -> Vec<String> {
        let out = match self.run(
            Duration::from_secs(15),
            &["-s", serial, "shell", "pm list packages -3"],
        ) {
            Ok(o) => o,
            Err(_) => return Vec::new(),
        };
        let mut v: Vec<String> = out
            .lines()
            .filter_map(|l| l.trim().strip_prefix("package:"))
            .map(|s| s.to_string())
            .collect();
        v.sort();
        v
    }

    /// 探测：跑 4 秒看有没有 ok=true 的样本。返回首行错误信息用于报错。
    pub fn probe(&self, serial: &str) -> Result<Option<HelperLine>, String> {
        let script = format!(
            "cd /data/local/tmp && LD_LIBRARY_PATH=/data/local/tmp timeout 4 ./gpu_hwc 200"
        );
        let out = self.run(Duration::from_secs(10), &["-s", serial, "shell", &script])?;
        let mut first_err: Option<HelperLine> = None;
        for line in out.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match HelperLine::parse(line) {
                Some(HelperLine::Sample { .. }) => {
                    return Ok(Some(HelperLine::parse(line).unwrap()))
                }
                Some(e @ HelperLine::Error { .. }) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                None => {}
            }
        }
        match first_err {
            Some(HelperLine::Error { message, .. }) => Err(message),
            _ => Err("没有读到带宽样本".to_string()),
        }
    }

    /// 启动常驻采集进程，返回 (child, rx)。后台线程逐行解析 JSON 送进 channel。
    pub fn spawn_capture(
        &self,
        serial: &str,
        interval_ms: i32,
    ) -> Result<(Child, mpsc::Receiver<HelperLine>), String> {
        let script = format!(
            "cd /data/local/tmp && LD_LIBRARY_PATH=/data/local/tmp:/vendor/lib64:/system/lib64 ./gpu_hwc {interval_ms}"
        );
        let mut cmd = Command::new(&self.path);
        cmd.args(["-s", serial, "shell", &script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("启动 gpu_hwc 失败: {e}"))?;
        let stdout = child.stdout.take().ok_or("无法拿到 gpu_hwc stdout")?;

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if let Some(parsed) = HelperLine::parse(&l) {
                            if tx.send(parsed).is_err() {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Ok((child, rx))
    }

    /// 启动被测应用（可选）。
    pub fn launch(&self, serial: &str, pkg: &str) -> Result<(), String> {
        self.run(
            Duration::from_secs(20),
            &[
                "-s",
                serial,
                "shell",
                "monkey",
                "-p",
                pkg,
                "-c",
                "android.intent.category.LAUNCHER",
                "1",
            ],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// 停止设备端残留进程。
    pub fn kill_remote(&self, serial: &str) {
        let _ = self.run(
            Duration::from_secs(5),
            &["-s", serial, "shell", &format!("pkill -f {REMOTE_BIN}")],
        );
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    // ----- devices -l 输出解析（与 Adb::devices 同一份逻辑）-----

    fn parse_devices(out: &str) -> Vec<Device> {
        let mut list = Vec::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("List of devices") {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 || parts[1] != "device" {
                continue;
            }
            let model = parts[2..]
                .iter()
                .find_map(|p| p.strip_prefix("model:"))
                .unwrap_or("")
                .to_string();
            list.push(Device {
                serial: parts[0].to_string(),
                model,
            });
        }
        list
    }

    #[test]
    fn parse_devices_output() {
        let out = "List of devices attached\n\
                   ABC123               device usb:1-1 product:raven model:Pixel_6_Pro transport_id:1\n\
                   \n\
                   def456               unauthorized usb:2-1\n\
                   ghi789               device product:f53 model:SM_F53\n\
                   offline-dev           offline\n";
        let list = parse_devices(out);
        assert_eq!(list.len(), 2);
        assert_eq!(
            list[0],
            Device {
                serial: "ABC123".into(),
                model: "Pixel_6_Pro".into()
            }
        );
        // model: 后面下划线保留原样
        assert_eq!(
            list[1],
            Device {
                serial: "ghi789".into(),
                model: "SM_F53".into()
            }
        );
    }

    #[test]
    fn parse_devices_no_devices() {
        assert!(parse_devices("List of devices attached\n").is_empty());
        assert!(parse_devices("").is_empty());
    }

    #[test]
    fn parse_devices_offline_and_unauthorized_filtered() {
        let out = "List of devices attached\n\
                   aaa                 unauthorized product:x\n\
                   bbb                 device product:x\n\
                   ccc                 offline product:x\n";
        let list = parse_devices(out);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].serial, "bbb");
        assert_eq!(list[0].model, ""); // 没有 model: 字段
    }

    // ----- remote_md5 输出解析 -----

    fn parse_remote_md5(out: &str) -> Option<String> {
        let line = out.lines().next()?.trim();
        let hash = line.split_whitespace().next()?;
        if hash == "none" || hash.len() != 32 {
            None
        } else {
            Some(hash.to_string())
        }
    }

    #[test]
    fn remote_md5_outputs() {
        let h = "d41d8cd98f00b204e9800998ecf8427e";
        assert_eq!(
            parse_remote_md5(&format!("{h}  /data/local/tmp/gpu_hwc\n")),
            Some(h.to_string())
        );
        assert_eq!(parse_remote_md5("none\n"), None); // 文件不存在
        assert_eq!(parse_remote_md5("md5sum: not found\n"), None); // 长度不对
        assert_eq!(parse_remote_md5(""), None);
        // 设备端常见的 \r\n 结尾
        assert_eq!(
            parse_remote_md5(&format!("{h}  /data/local/tmp/gpu_hwc\r\n")),
            Some(h.to_string())
        );
    }

    // ----- running_third_party 交集逻辑（一次 ps 全量输出 × 候选）-----

    fn filter_running(out: &str, candidates: &[String]) -> Vec<String> {
        let procs: std::collections::HashSet<String> = out
            .lines()
            .map(|l| l.trim().trim_end_matches(':').to_string())
            .filter(|s| !s.is_empty())
            .collect();
        candidates
            .iter()
            .filter(|p| procs.contains(*p))
            .cloned()
            .collect()
    }

    #[test]
    fn running_third_party_intersection() {
        let out = "  init\nucred_config\ncom.example.game:process\ncom.example.game\n";
        let cands: Vec<String> = ["com.example.game", "com.other.app", "com.example.game:"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // 进程名侧 trim 掉尾冒号；候选 "com.example.game:" 在进程表里没有
        // 冒号形态 → 不命中（原样匹配）。
        let hit = filter_running(out, &cands);
        assert_eq!(hit, vec!["com.example.game".to_string()]);
    }

    #[test]
    fn running_third_party_empty_candidates() {
        let out = "init\n";
        assert!(filter_running(out, &[]).is_empty());
    }

    // ----- Device::label -----

    #[test]
    fn device_label_with_model() {
        let d = Device {
            serial: "ABC123".into(),
            model: "Pixel 8".into(),
        };
        assert_eq!(d.label(), "ABC123 · Pixel 8");
    }

    #[test]
    fn device_label_without_model_falls_back_to_serial() {
        let d = Device {
            serial: "ABC123".into(),
            model: String::new(),
        };
        assert_eq!(d.label(), "ABC123");
    }

    // ----- HelperLine::parse -----

    #[test]
    fn parse_sample_adreno_full() {
        let line = r#"{"ok":true,"via":"adreno","readMb":12.5,"writeMb":3.25,
                      "busyPct":42.0,"counterGroup":13,"readCounters":"34+35",
                      "writeCounters":"46+47","beatBytes":32,"busyCounters":"PWR:1 / XO 19.2 MHz"}"#;
        match HelperLine::parse(line) {
            Some(HelperLine::Sample {
                read_mb,
                write_mb,
                busy_pct,
                via,
                meta,
            }) => {
                assert!((read_mb - 12.5).abs() < 1e-9);
                assert!((write_mb - 3.25).abs() < 1e-9);
                assert!((busy_pct - 42.0).abs() < 1e-9);
                assert_eq!(via, "adreno");
                assert_eq!(meta.counter_group, Some(13));
                assert_eq!(meta.read_counters, "34+35");
                assert_eq!(meta.write_counters, "46+47");
                assert_eq!(meta.beat_bytes, Some(32.0));
                assert_eq!(meta.busy_counters, "PWR:1 / XO 19.2 MHz");
            }
            other => panic!("期望 Sample，得到 {other:?}"),
        }
    }

    #[test]
    fn parse_sample_mali_defaults() {
        // Mali 路径没有 busy/计数器元数据：busyPct 缺省 -1，meta 全空。
        let line = r#"{"ok":true,"via":"mali","readMb":100,"writeMb":200}"#;
        match HelperLine::parse(line) {
            Some(HelperLine::Sample {
                read_mb,
                write_mb,
                busy_pct,
                via,
                meta,
            }) => {
                assert_eq!(read_mb, 100.0);
                assert_eq!(write_mb, 200.0);
                assert_eq!(busy_pct, -1.0);
                assert_eq!(via, "mali");
                assert_eq!(meta.counter_group, None);
                assert!(meta.read_counters.is_empty());
                assert_eq!(meta.beat_bytes, None);
            }
            other => panic!("期望 Sample，得到 {other:?}"),
        }
    }

    #[test]
    fn parse_error_line() {
        let line = r#"{"ok":false,"via":"adreno","error":"kgsl open: Permission denied"}"#;
        match HelperLine::parse(line) {
            Some(HelperLine::Error { via, message }) => {
                assert_eq!(via, "adreno");
                assert_eq!(message, "kgsl open: Permission denied");
            }
            other => panic!("期望 Error，得到 {other:?}"),
        }
    }

    #[test]
    fn parse_missing_ok_field_is_error() {
        // 没有 "ok" 字段 → as_bool() != Some(true) → Error。
        let line = r#"{"via":"mali"}"#;
        assert!(matches!(
            HelperLine::parse(line),
            Some(HelperLine::Error { .. })
        ));
    }

    #[test]
    fn parse_garbage_returns_none() {
        assert!(HelperLine::parse("not json at all").is_none());
        assert!(HelperLine::parse("").is_none());
        assert!(HelperLine::parse("   \n").is_none());
        // 合法 JSON 但不是对象（数组）→ get("ok") 走 Value::get 的索引路径，
        // 返回 None → 按 Error 处理（不是 panic）。
        assert!(matches!(
            HelperLine::parse("[1,2,3]"),
            Some(HelperLine::Error { message, .. }) if message.is_empty()
        ));
    }

    #[test]
    fn parse_tolerates_surrounding_whitespace_and_crlf() {
        let line = "  {\"ok\":true,\"via\":\"mali\",\"readMb\":1,\"writeMb\":2}  \r\n";
        match HelperLine::parse(line) {
            Some(HelperLine::Sample { read_mb, .. }) => assert_eq!(read_mb, 1.0),
            other => panic!("期望 Sample，得到 {other:?}"),
        }
    }

    #[test]
    fn parse_wrong_field_types_default() {
        // 字段类型不对（字符串代替数字）→ 走 unwrap_or 默认值。
        let line = r#"{"ok":true,"via":"mali","readMb":"x","writeMb":null,"busyPct":"y"}"#;
        match HelperLine::parse(line) {
            Some(HelperLine::Sample {
                read_mb,
                write_mb,
                busy_pct,
                ..
            }) => {
                assert_eq!(read_mb, 0.0);
                assert_eq!(write_mb, 0.0);
                assert_eq!(busy_pct, -1.0);
            }
            other => panic!("期望 Sample，得到 {other:?}"),
        }
    }

    // ----- HelperMeta::describe -----

    #[test]
    fn describe_adreno_full() {
        let meta = HelperMeta {
            counter_group: Some(13),
            read_counters: "34+35".into(),
            write_counters: "46+47".into(),
            beat_bytes: Some(32.0),
            busy_counters: "PWR:1 / XO 19.2 MHz".into(),
        };
        assert_eq!(
            meta.describe("adreno"),
            "GPU adreno · group 13 · Read 34+35 · Write 46+47 · 32 B/beat · 占用 PWR:1 / XO 19.2 MHz"
        );
    }

    #[test]
    fn describe_empty_meta_mali() {
        let meta = HelperMeta::default();
        assert_eq!(
            meta.describe("mali"),
            "GPU mali · kbase HWCNT · L2 ext beats × 16 B"
        );
    }

    #[test]
    fn describe_empty_meta_powervr() {
        let meta = HelperMeta::default();
        assert_eq!(
            meta.describe("powervr"),
            "GPU powervr · PVRScope memory read/write bytes"
        );
    }

    #[test]
    fn describe_empty_meta_unknown_falls_back() {
        let meta = HelperMeta::default();
        assert_eq!(meta.describe("videocore"), "GPU videocore");
    }

    #[test]
    fn describe_partial_meta_only_has_group() {
        let meta = HelperMeta {
            counter_group: Some(16),
            ..Default::default()
        };
        assert_eq!(meta.describe("adreno"), "GPU adreno · group 16");
    }
}
