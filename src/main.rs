//! gpu-bw — Android GPU 带宽监视器（egui 原生 UI）
//!
//! Adreno：KGSL VBIF group 13/16，通道 34+35 / 46+47 求和 × 32B，
//!         占用率 PWR:1 @ 19.2 MHz XO。
//! Mali：  kbase HWCNT L2 external beats × 16B。

mod adb;
mod capture;
mod theme;

use adb::Adb;
use capture::Capture;
use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints, PlotUi};
use theme::{AMBER, GREEN, ROSE, TXT_FAINT};

const INTERVALS: [i32; 5] = [500, 1000, 2000, 3000, 5000];

/// 从系统路径找一个带中文字形的字体，按优先级：冬青黑体（Hiragino Sans GB）→ STHeiti → Arial Unicode。
/// 只读文件注册进 egui，不打包任何字体；找不到就保持默认拉丁字体（中文显示为方块/占位）。
fn install_cjk_font(cc: &eframe::CreationContext<'_>) {
    // 只从系统路径加载，不打包字体文件。第一优先：STHeiti Medium（华文中黑，
    // 用户嫌 Light 不够粗），Light / Hiragino Sans GB / PingFang 兜底。
    const CANDIDATES: &[&str] = &[
        "/System/Library/Fonts/STHeiti Medium.ttc", // 华文中黑（用户选定）
        "/System/Library/Fonts/STHeiti Light.ttc",  // 华文细黑
        "/System/Library/Fonts/Hiragino Sans GB.ttc", // 冬青黑体简中 W3
        "/System/Library/Fonts/PingFang.ttc",       // 苹方
        "/Library/Fonts/Arial Unicode.ttf",
    ];
    let Some(path) = CANDIDATES
        .iter()
        .copied()
        .find(|p| std::path::Path::new(p).exists())
    else {
        return; // 没有中文字体，回退 egui 默认
    };
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };

    // 基线对齐修正：egui 0.31 中英混排时每个字形按「自己所在字体」的 ascent
    // 垂直定位（epaint text_layout.rs: glyph.pos.y += font_impl_ascent），行内
    // 所有字体共用同一基线。实测各字体 ascent/em：
    //   Ubuntu-Light(egui 默认拉丁) = 0.932，Hack(等宽默认) = 0.928
    //   STHeiti Light face0         = 0.860  ← 差 0.072em，中文比英文低 ~7%
    //   Hiragino Sans GB face0      = 0.880  ← 差 0.052em
    // 用 FontTweak.baseline_offset_factor（单位 em）把 CJK 的 ascent 补回默认
    // 拉丁的水平，中英混排基线即对齐。STHeiti Medium face0 实测 ascent 同为
    // 0.860（与 Light 一致），沿用同一修正量。
    let baseline_fix: f32 = match path {
        "/System/Library/Fonts/STHeiti Medium.ttc" => 0.932 - 0.860,
        "/System/Library/Fonts/STHeiti Light.ttc" => 0.932 - 0.860,
        "/System/Library/Fonts/Hiragino Sans GB.ttc" => 0.932 - 0.880,
        _ => 0.05, // PingFang / Arial Unicode 兜底取中间值
    };

    let mut fonts = egui::FontDefinitions::default();
    // index 0：ttc 里第一个 face（都是简体中文优先）
    let mut data = egui::FontData::from_owned(bytes);
    data.index = 0;
    data.tweak.baseline_offset_factor = baseline_fix;
    fonts
        .font_data
        .insert("cjk".to_owned(), std::sync::Arc::new(data));
    // 追加到 proportional / monospace 回退链末尾：拉丁字形仍用默认字体，
    // 中文字形缺什么 egui 会顺着 family 找过来。
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("cjk".to_owned());
    }
    cc.egui_ctx.set_fonts(fonts);
}

fn main() -> eframe::Result {
    // eframe 在 macOS 上会用 setApplicationIconImage 覆盖 bundle 里的 icns，
    // 不传图标就落到 egui 默认图标，Dock 里永远是那个黑色 "e"。
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icons/logo-512.png"))
        .expect("assets/icons/logo-512.png 不是合法 PNG");
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 720.0])
        .with_min_inner_size([860.0, 560.0])
        .with_title("GPU Bandwidth")
        .with_icon(std::sync::Arc::new(icon));
    // 截图自检模式：固定视口位置，方便外部截图工具按窗口 ID 截取核对主题。
    if std::env::var_os("GPU_BW_THEME_CHECK").is_some() {
        viewport = viewport.with_position([40.0, 60.0]);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "GPU Bandwidth",
        options,
        Box::new(|cc| {
            install_cjk_font(cc);
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(App::new(cc)))
        }),
    )
}

struct App {
    adb: Adb,
    /// 顶栏品牌 logo（assets/icons/logo-64.png，纹理句柄）。
    logo: egui::TextureHandle,
    /// 关于面板开关。
    about_open: bool,
    /// 主题自检：第一帧注入数据，第二帧存图。
    theme_check_done: bool,
    devices: Vec<adb::Device>,
    selected: usize,
    interval_idx: usize,
    pkg: String,
    capture: Option<Capture>,
    /// 探测成功后置 true，允许开始采集。
    ready: bool,
    status: String,
    busy_busy: bool,
    /// 后台任务 → UI 的回填通道（设备枚举 / 探测 / 一键读取）。
    bg_tx: std::sync::mpsc::Sender<BgMsg>,
    bg_rx: std::sync::mpsc::Receiver<BgMsg>,
    /// 设备上第三方应用包名候选（刷新时后台拉取）。
    pkg_candidates: Vec<String>,
    /// 正在运行的第三方应用包名集合（下拉候选绿色高亮）。
    running_pkgs: std::collections::HashSet<String>,
    /// 连续截图：停止标志 + 已拍张数（原子，跨线程共享）。
    shot_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    shot_count_cell: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    shot_count: usize,
}

/// 后台线程回主线程的消息。
enum BgMsg {
    /// 一键刷新：设备枚举 + 运行中包名列表（探测成功时附带 meta + 已 setup 的 Capture）。
    Refresh(Vec<adb::Device>, Vec<String>, Option<(String, Capture)>),
    /// 设备上正在运行的第三方应用包名（绿色高亮下拉候选用）。
    RunningPkgs(Vec<String>),
    /// 一键读取：setup(+可选 launch)+start 全部在后台完成后的结果。
    ReadDone(Result<(Capture, String), (String, Option<Capture>)>),
    /// 开始按钮（全后台）：setup + start，包名非空时顺带拉起应用。
    StartDone(Result<(Capture, String), (String, Option<Capture>)>),
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // 顶栏品牌 logo：assets/icons/logo-64.png 解码成 ColorImage 纹理。
        // 不加 egui_extras 依赖；64×64 解码开销可忽略。
        let logo = {
            let bytes: &[u8] = include_bytes!("../assets/icons/logo-64.png");
            let (w, h, rgba) = png_decode(bytes).expect("logo-64.png 解码失败");
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            cc.egui_ctx
                .load_texture("brand-logo", img, egui::TextureOptions::LINEAR)
        };
        // 主题自检：把 eframe 暴露的真实 glow context 存进全局 slot，
        // on_end_pass 回调里读回帧缓冲存图。
        #[cfg(feature = "theme-check")]
        if std::env::var_os("GPU_BW_THEME_CHECK").is_some() {
            let gl_slot = theme_check_gl_slot().expect("theme_check slot");
            // eframe glow backend 在 CreationContext 里暴露了 Arc<glow::Context>，
            // 和 egui 渲染用的是同一个 GL context（Metal→OpenGL 桥接层）。
            if let Some(gl) = cc.gl.clone() {
                *gl_slot.lock().unwrap() = Some(gl);
            }
            cc.egui_ctx.on_end_pass(
                "theme-check",
                std::sync::Arc::new(move |ctx: &egui::Context| {
                    static DONE: std::sync::atomic::AtomicBool =
                        std::sync::atomic::AtomicBool::new(false);
                    if DONE.load(std::sync::atomic::Ordering::Relaxed) {
                        return; // 已存图，后续帧直接跳过
                    }
                    let Some(gl) = gl_slot.lock().unwrap().clone() else {
                        return; // slot 为空（eframe 没给 glow context）
                    };
                    use glow::HasContext;
                    let screen = ctx.screen_rect();
                    let ppp = ctx.pixels_per_point();
                    let (w, h) = (
                        (screen.width() * ppp) as usize,
                        (screen.height() * ppp) as usize,
                    );
                    if w == 0 || h == 0 {
                        return;
                    }
                    let mut rgba = vec![0u8; w * h * 4];
                    unsafe {
                        gl.read_pixels(
                            0,
                            0,
                            w as i32,
                            h as i32,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            glow::PixelPackData::Slice(Some(&mut rgba)),
                        );
                    }
                    let mid = (h / 2 * w + w / 2) * 4;
                    eprintln!(
                        "theme_check(pass): {w}x{h} center={:?},{:?},{:?}",
                        rgba[mid],
                        rgba[mid + 1],
                        rgba[mid + 2]
                    );
                    // 翻转行 + 存图。
                    DONE.store(true, std::sync::atomic::Ordering::Relaxed);
                    let stride = w * 4;
                    for y in 0..h / 2 {
                        for x in 0..stride {
                            let a = y * stride + x;
                            let b = (h - 1 - y) * stride + x;
                            rgba.swap(a, b);
                        }
                    }
                    let path = std::env::var("GPU_BW_THEME_CHECK_OUT")
                        .unwrap_or_else(|_| "/tmp/theme_check.png".into());
                    match write_png_rgb(&path, w as u32, h as u32, &rgba) {
                        Ok(()) => eprintln!("theme_check(pass) → {path}"),
                        Err(e) => eprintln!("theme_check(pass) 存图失败：{e}"),
                    }
                }),
            );
        }

        let adb = Adb::new();
        let (bg_tx, bg_rx) = std::sync::mpsc::channel();
        // 首次刷新（设备 + 运行中包名 + 探测）也走后台，启动不卡。
        spawn_refresh(&adb, None, bg_tx.clone());
        App {
            adb,
            logo,
            theme_check_done: false,
            about_open: false,
            devices: Vec::new(),
            selected: 0,
            interval_idx: 1,
            pkg: String::new(),
            capture: None,
            ready: false,
            status: "枚举设备…".into(),
            busy_busy: false,
            bg_tx,
            bg_rx,
            pkg_candidates: Vec::new(),
            running_pkgs: std::collections::HashSet::new(),
            shot_stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            shot_count_cell: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            shot_count: 0,
        }
    }

    fn selected_serial(&self) -> Option<&str> {
        self.devices.get(self.selected).map(|d| d.serial.as_str())
    }

    /// 每帧收后台消息（非阻塞）。
    fn poll_bg(&mut self) {
        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BgMsg::Refresh(list, pkgs, probe) => {
                    let n = list.len();
                    if self.selected >= n {
                        self.selected = 0;
                    }
                    let npkgs = pkgs.len();
                    self.devices = list;
                    self.pkg_candidates = pkgs;
                    match probe {
                        Some((m, cap)) => {
                            // 探测成功 → ready 亮起"开始"，存 Capture 供 do_start 复用
                            self.ready = true;
                            self.capture = Some(cap);
                            self.status = format!("✓ {m}");
                        }
                        None => self.status = format!("已连接 {n} 台设备 · {npkgs} 个应用"),
                    }
                }
                BgMsg::RunningPkgs(set) => {
                    // 默认填入第一个正在运行的包名（输入框为空时）
                    if self.pkg.trim().is_empty() {
                        if let Some(first) = set.iter().next() {
                            self.pkg = first.clone();
                        }
                    }
                    self.running_pkgs = set.into_iter().collect();
                }
                BgMsg::ReadDone(res) => match res {
                    Ok((cap, status)) => {
                        self.busy_busy = false;
                        self.ready = true;
                        self.capture = Some(cap);
                        self.status = status;
                    }
                    Err((e, cap)) => {
                        self.busy_busy = false;
                        self.ready = false;
                        if let Some(mut c) = cap {
                            c.meta = String::new();
                            self.capture = Some(c);
                        }
                        self.status = format!("✗ 探测失败：{e}");
                    }
                },
                BgMsg::StartDone(res) => match res {
                    Ok((cap, status)) => {
                        self.busy_busy = false;
                        self.ready = true;
                        self.capture = Some(cap);
                        self.status = status;
                    }
                    Err((e, cap)) => {
                        self.busy_busy = false;
                        if let Some(mut c) = cap {
                            c.meta = String::new();
                            self.capture = Some(c);
                        }
                        self.status = format!("✗ 开始失败：{e}");
                    }
                },
            }
        }
    }

    /// 一键读取（全后台）：md5 比对 + push + chmod + 探测；包名非空时先查应用
    /// 是否在跑，没跑就 monkey 拉起；然后直接 start。主线程只收 BgMsg::ReadDone。
    fn do_read(&mut self) {
        let Some(serial) = self.selected_serial().map(|s| s.to_string()) else {
            self.status = "请先选择设备".into();
            return;
        };
        if self.busy_busy {
            return; // 上一次后台任务还没回来
        }
        let interval = INTERVALS[self.interval_idx];
        let pkg = self.pkg.trim().to_string();
        self.busy_busy = true;
        self.status = format!("⏳ 推送 gpu_hwc 并探测 {serial} …");

        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res: Result<(Capture, String), (String, Option<Capture>)> = (|| {
                let mut cap = Capture::new(Adb::new());
                let meta = match cap.setup(&serial) {
                    Ok(m) => m,
                    Err(e) => return Err((e, Some(cap))),
                };
                cap.meta = meta.clone();

                // 包名非空：应用没在跑才拉起（pgrep 判断，避免重复 launch）
                let mut launched_note = String::new();
                if !pkg.is_empty() {
                    if !cap.adb().is_running(&serial, &pkg) {
                        match cap.adb().launch(&serial, &pkg) {
                            Ok(()) => launched_note = format!(" · 已拉起 {pkg}"),
                            Err(e) => launched_note = format!(" · ⚠ 拉起失败：{e}"),
                        }
                    } else {
                        launched_note = format!(" · {pkg} 已在运行");
                    }
                }

                match cap.start(&serial, interval) {
                    Ok(()) => Ok((cap, format!("✅ 采集中（{interval} ms）{launched_note}"))),
                    Err(e) => Err((e, Some(cap))),
                }
            })();
            // ReadDone 的 Err 携带 cap 供 UI 显示探测错误；Ok 直接落位。
            let _ = tx.send(match res {
                Ok(pair) => BgMsg::ReadDone(Ok(pair)),
                Err((e, cap)) => BgMsg::ReadDone(Err((e, cap))),
            });
        });
    }

    /// 开始按钮（兜底）：复用已探测的 capture 直接 start；没有就全后台 setup+start。
    fn do_start(&mut self) {
        let Some(serial) = self.selected_serial().map(|s| s.to_string()) else {
            self.status = "请先选择设备".into();
            return;
        };
        if self.busy_busy {
            return; // 上一次后台任务还没回来
        }
        let interval = INTERVALS[self.interval_idx];
        let pkg = self.pkg.trim().to_string();
        self.busy_busy = true;
        self.status = format!("⏳ 准备采集 {serial} …");

        // 复用已探测的 capture（running=false 才有意义），否则后台 setup。
        let reuse: Option<Capture> = self.capture.take().filter(|c| !c.running);

        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res: Result<(Capture, String), (String, Option<Capture>)> = (|| {
                let mut cap = match reuse {
                    Some(c) => c,
                    None => {
                        let mut c = Capture::new(Adb::new());
                        let meta = match c.setup(&serial) {
                            Ok(m) => m,
                            Err(e) => return Err((e, Some(c))),
                        };
                        c.meta = meta;
                        c
                    }
                };

                // 包名非空：没在跑才 monkey 拉起（已在跑则跳过）
                let mut launched_note = String::new();
                if !pkg.is_empty() {
                    if !cap.adb().is_running(&serial, &pkg) {
                        match cap.adb().launch(&serial, &pkg) {
                            Ok(()) => launched_note = format!(" · 已拉起 {pkg}"),
                            Err(e) => launched_note = format!(" · ⚠ 拉起失败：{e}"),
                        }
                    } else {
                        launched_note = format!(" · {pkg} 已在运行");
                    }
                }

                match cap.start(&serial, interval) {
                    Ok(()) => Ok((cap, format!("✅ 采集中（{interval} ms）{launched_note}"))),
                    Err(e) => Err((e, Some(cap))),
                }
            })();
            let _ = tx.send(match res {
                Ok(pair) => BgMsg::StartDone(Ok(pair)),
                Err((e, cap)) => BgMsg::StartDone(Err((e, cap))),
            });
        });
    }

    fn do_stop(&mut self) {
        if let Some(cap) = self.capture.as_mut() {
            cap.stop();
            self.status = "⏹ 已停止".into();
        }
    }

    fn do_export(&mut self) {
        let Some(cap) = self.capture.as_ref() else {
            self.status = "✗ 导出：先开始采集".into();
            return;
        };
        // 弹原生保存对话框，默认文件名带时间戳。
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let default_name = format!("gpu-bw-session-{ts}.json");
        let dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let Some(path) = rfd::FileDialog::new()
            .set_title("导出 GPU 带宽会话 JSON")
            .set_directory(&dir)
            .set_file_name(&default_name)
            .add_filter("JSON", &["json"])
            .save_file()
        else {
            return; // 用户取消
        };
        match capture::export_json(&path, cap, &self.pkg) {
            Ok(()) => self.status = format!("✓ 已导出 {}", path.display()),
            Err(e) => self.status = format!("✗ 导出失败：{e}"),
        }
    }

    /// 导入 JSON：文件对话框选 gpu-bw-session*.json，解析 samples 回填 capture。
    fn do_import(&mut self) {
        if let Some(file) = rfd::FileDialog::new()
            .set_title("导入 GPU 带宽会话 JSON")
            .add_filter("JSON", &["json"])
            .pick_file()
        {
            match capture::import_json(&file) {
                Ok((samples, pkg, meta)) => {
                    if !pkg.is_empty() {
                        self.pkg = pkg;
                    }
                    let n = samples.len();
                    // 回填：没有 capture 就新建一个（未运行态），有就替换样本。
                    let mut cap = self
                        .capture
                        .take()
                        .unwrap_or_else(|| Capture::new(Adb::new()));
                    cap.samples = samples;
                    cap.reset_origin();
                    cap.meta = meta;
                    cap.running = false;
                    self.capture = Some(cap);
                    self.ready = true;
                    self.status = format!("✓ 已导入 {n} 个样本（{}）", file.display());
                }
                Err(e) => self.status = format!("✗ 导入失败：{e}"),
            }
        }
    }

    /// 刷新设备（后台）：devices -l + pm list packages -3。
    fn do_refresh(&mut self) {
        spawn_refresh(&self.adb, None, self.bg_tx.clone());
        self.status = "⏳ 刷新中…".into();
    }

    /// 连续截图开关：开 → 后台线程循环 screencap；关 → 置 stop 标志。
    fn toggle_screencap(&mut self) {
        if self.shot_stop.load(std::sync::atomic::Ordering::Relaxed) {
            self.shot_stop
                .store(true, std::sync::atomic::Ordering::Relaxed); // 再点一次 = 请求停止
            self.status = "⏹ 截图停止中…".into();
            return;
        }
        let Some(serial) = self.selected_serial().map(|s| s.to_string()) else {
            self.status = "请先选择设备".into();
            return;
        };
        let interval_ms = INTERVALS[self.interval_idx].max(500);
        let max_shots = 600; // 上限 10 分钟（1s 间隔）
        self.shot_stop
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.shot_count = 0;
        self.status = format!("📸 连续截图 {serial}（{interval_ms} ms）");

        let adb_path = self.adb.path.clone();
        let stop = self.shot_stop.clone();
        let count = self.shot_count_cell.clone();
        std::thread::spawn(move || {
            let dir = std::env::current_dir()
                .unwrap_or_default()
                .join("screenshots");
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            for i in 0..max_shots {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let name = format!("shot-{ts:013}.png");
                let remote = "/data/local/tmp/gpu_bw_shot.png";
                // screencap 直接写设备临时文件，再 pull（比 exec-out 稳）
                let cap = std::process::Command::new(&adb_path)
                    .args(["-s", &serial, "shell", &format!("screencap -p {remote}")])
                    .status();
                if !cap.map(|s| s.success()).unwrap_or(false) {
                    break;
                }
                let _ = std::process::Command::new(&adb_path)
                    .args([
                        "-s",
                        &serial,
                        "pull",
                        remote,
                        dir.join(&name).to_str().unwrap(),
                    ])
                    .stdout(std::process::Stdio::null())
                    .status();
                count.store(i + 1, std::sync::atomic::Ordering::Relaxed);
                // 间隔（可被停止标志打断）
                let step: i32 = 25;
                let mut waited: i32 = 0;
                while waited < interval_ms {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(step as u64));
                    waited += step;
                }
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
    }

}

/// 主题自检的全局 glow Context slot（App::new 存入 eframe 的真实 context，
/// on_end_pass 回调读回帧缓冲用）。
#[cfg(feature = "theme-check")]
fn theme_check_gl_slot() -> Option<&'static std::sync::Mutex<Option<std::sync::Arc<glow::Context>>>>
{
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Option<std::sync::Arc<glow::Context>>>> =
        std::sync::OnceLock::new();
    Some(SLOT.get_or_init(|| std::sync::Mutex::new(None)))
}

/// RGB8 → PNG（zlib stored-deflate，仅自检用）。
#[cfg(feature = "theme-check")]
fn write_png_rgb(path: &str, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    // 每行前补 filter byte 0；RGBA → RGB。
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0u8);
        for x in 0..w as usize {
            let i = (y * w as usize + x) * 4;
            raw.push(rgba[i]);
            raw.push(rgba[i + 1]);
            raw.push(rgba[i + 2]);
        }
    }
    // stored deflate
    let mut z = vec![0x78u8, 0x01u8];
    let mut off = 0usize;
    if raw.is_empty() {
        z.push(1);
        z.extend_from_slice(&[0xff, 0xff, 0x00, 0x00]);
    }
    while off < raw.len() {
        let n = (raw.len() - off).min(65535);
        let last = off + n >= raw.len();
        z.push(if last { 1 } else { 0 });
        z.push((n & 0xff) as u8);
        z.push((n >> 8) as u8);
        z.push((!n & 0xff) as u8);
        z.push(((!n >> 8) & 0xff) as u8);
        z.extend_from_slice(&raw[off..off + n]);
        off += n;
    }
    // adler32。注意：zlib 规范规定 adler32 覆盖的是**解压原文**（raw），
    // 不是压缩后的 z 流——旧版对 z 算，解压端校验必炸（zlib error -3）。
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    // CRC32（多项式 0xEDB88320，初值/终值均异或 0xFFFF_FFFF 的标准 zlib CRC）。
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    // 修复：旧版先 `crc32(tag)` 再对 data 逐字节续算——但 crc32() 的返回值
    // 已经做过最终取反（!c），续算时把取反后的值当中间寄存器继续 XOR/移位，
    // 等价于每段都多翻了一次位，所有 chunk CRC 全错。正确做法是 tag+payload
    // 作为同一条字节流一次性喂给 crc32（CRC32 本就支持流式续算，
    // 前提是中间不做最终取反），这里直接拼流复用同一实现。
    fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut stream = Vec::with_capacity(tag.len() + data.len());
        stream.extend_from_slice(tag);
        stream.extend_from_slice(data);
        let crc = crc32(&stream);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // color type RGB
    ihdr.extend_from_slice(&[0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png).map_err(|e| e.to_string())
}

/// 后台线程：设备枚举 + 运行中包名列表 + （可选）gpu_hwc 探测。
/// serial 为 None 时只对第一台设备做探测；探测成功随消息带回 meta。
fn spawn_refresh(adb: &Adb, probe_serial: Option<String>, tx: std::sync::mpsc::Sender<BgMsg>) {
    let adb2 = adb.clone();
    std::thread::spawn(move || {
        let devices = adb2.devices();
        let pkgs = match devices.first() {
            Some(d) => adb2.list_packages(&d.serial),
            None => Vec::new(),
        };
        // 运行中包名：ps -A 交集第三方候选（下拉绿色高亮用），独立消息先回。
        if let Some(first) = devices.first() {
            let running = adb2.running_third_party(&first.serial, &pkgs);
            let _ = tx.send(BgMsg::RunningPkgs(running));
        }
        // 探测：选中设备（或第一台）上 gpu_hwc 是否可用。
        // 成功时带回 (meta, Capture)，do_start 可复用免去二次 setup。
        let probe = probe_serial
            .or_else(|| devices.first().map(|d| d.serial.clone()))
            .and_then(|serial| {
                let mut cap = Capture::new(Adb::new());
                cap.setup(&serial).ok().map(|meta| (meta, cap))
            });
        let _ = tx.send(BgMsg::Refresh(devices, pkgs, probe));
    });
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 主题自检模式（feature = "theme-check" + GPU_BW_THEME_CHECK=1）：
        // 注入演示样本；第一帧注入后请求重绘，第二帧 glReadPixels 读回
        // 默认帧缓冲存 PNG 后退出（egui 自己截屏，无需屏幕录制权限）。
        #[cfg(feature = "theme-check")]
        let theme_check = std::env::var_os("GPU_BW_THEME_CHECK").is_some();
        #[cfg(not(feature = "theme-check"))]
        let theme_check = false;
        if theme_check {
            if !self.theme_check_done {
                if let Ok(text) = std::fs::read_to_string("/tmp/demo-session.json") {
                    if let Ok((samples, pkg, meta)) = capture::import_json_from_str(&text) {
                        if !pkg.is_empty() {
                            self.pkg = pkg;
                        }
                        let mut cap = Capture::new(Adb::new());
                        cap.samples = samples;
                        cap.reset_origin();
                        cap.meta = meta;
                        cap.running = false;
                        self.capture = Some(cap);
                        self.ready = true;
                        self.status = "✅ 主题自检（演示数据）".into();
                    }
                }
                self.theme_check_done = true;
                ctx.request_repaint();
            } else {
                // 第二帧起：glow context 已在 App::new 里存进 slot，
                // end_pass 回调直接读回帧缓冲存图（只执行一次）。
                static LOGGED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    eprintln!("theme_check: 第二帧，end_pass 回调将读回帧缓冲…");
                }
            }
        }

        // 背景氛围层（面板下层）：渐变底 + 光晕，每帧重画。
        theme::paint_backdrop(ctx);

        // 后台任务消息泵 + 采集样本泵
        self.poll_bg();
        if let Some(cap) = self.capture.as_mut() {
            cap.poll();
            // 启动校验：start 后 3 秒没收到第一行样本 → gpu_hwc 在设备端没起来，
            // 明确报错（而不是"采集中"却永远空曲线）。
            if let Err(e) = cap.check_started(std::time::Duration::from_secs(3)) {
                self.status = format!("✗ {e}");
                cap.push_log(format!("✗ {e}"));
            }
        }

        // ---- 顶栏 ----（灰蓝底 + 底部描边，与内容区白色卡片形成层次）
        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::default()
                    .fill(theme::INSET_FILL)
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .stroke(egui::Stroke::new(1.0_f32, theme::CARD_STROKE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // 品牌 logo（与 AppIcon 同源：assets/icons/logo-64.png）
                    ui.image((self.logo.id(), egui::vec2(28.0, 28.0)));
                    ui.heading(egui::RichText::new("GPU Bandwidth").size(18.0));
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("{} 台设备", self.devices.len())).size(15.0),
                    );
                    if ui.add(theme::secondary_button("刷新设备")).clicked() {
                        self.do_refresh();
                    }
                    if ui
                        .add(theme::ghost_button("ⓘ"))
                        .on_hover_text("关于")
                        .clicked()
                    {
                        self.about_open = true;
                    }
                    // 状态文本右对齐在「左侧元素之后的剩余矩形」里。egui 在不换行的
                    // 水平布局里默认 wrap_mode = Extend（max_width = ∞），窗口变窄时
                    // 这段长文本会向左溢出、画到标题/设备数/按钮上面叠成两层字。
                    // truncate() 用子 Ui 的可用宽度单行截断（末尾补 …），任何宽度都不再重叠；
                    // 完整内容挪到悬停提示里，窄窗口下信息不丢。
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // 状态胶囊（参考图顶部 pill 控件）：语义色圆点 + 截断文字。
                        // 先按窗口右缘量出最大可用宽度，再交给 theme::status_pill。
                        let avail = ui.available_width();
                        theme::status_pill(
                            ui,
                            &self.status,
                            theme::status_color(&self.status),
                            avail,
                        );
                    });
                });
            });

        // ---- 关于面板 ----（顶栏 ⓘ 触发，居中弹窗，与卡片同风格）
        if self.about_open {
            let mut open = true;
            egui::Window::new("关于")
                .id(egui::Id::new("about"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(400.0)
                .frame(
                    egui::Frame::window(&ctx.style())
                        .fill(theme::CARD_FILL)
                        .stroke(egui::Stroke::new(1.0_f32, theme::CARD_STROKE))
                        .corner_radius(egui::CornerRadius::same(18))
                        .inner_margin(egui::Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.image((self.logo.id(), egui::vec2(56.0, 56.0)));
                        ui.vertical(|ui| {
                            ui.add_space(2.0);
                            ui.label(
                                egui::RichText::new("GPU Bandwidth")
                                    .size(22.0)
                                    .strong()
                                    .color(theme::TXT),
                            );
                            theme::caption(
                                ui,
                                &format!(
                                    "v{} · Android GPU 带宽监视器",
                                    env!("CARGO_PKG_VERSION")
                                ),
                            );
                        });
                    });
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(
                            "通过 adb 连接 Android 手机，被动读取 Adreno KGSL / Mali kbase \
                             硬件计数器，实时绘制 GPU 占用率与读/写带宽——只观测，不制造流量。",
                        )
                        .size(14.0)
                        .color(theme::TXT_DIM),
                    );
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    for (k, v) in [
                        ("作者", "小黑"),
                        (
                            "平台",
                            "macOS (universal) · Linux (deb) · Windows (exe)",
                        ),
                        ("仓库", "github.com/arcsearoc/mobile-gpu-bw"),
                    ] {
                        ui.horizontal(|ui| {
                            ui.colored_label(theme::TXT_FAINT, egui::RichText::new(k).size(13.0));
                            ui.colored_label(theme::TXT, egui::RichText::new(v).size(14.0));
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary_button("关闭")).clicked() {
                            open = false;
                        }
                    });
                });
            if !open {
                self.about_open = false;
            }
        }

        // ---- 左侧控制栏 ----（整栏字号 12–13 → 15，标题/日志再大一档）
        egui::SidePanel::left("side")
            .default_width(280.0)
            .resizable(true)
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .fill(theme::CARD_FILL)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.heading(egui::RichText::new("准备采集").size(17.0));

                egui::ComboBox::from_id_salt("device")
                    .selected_text(
                        egui::RichText::new(
                            self.devices
                                .get(self.selected)
                                .map(|d| d.label())
                                .unwrap_or_else(|| "（无设备）".into()),
                        )
                        .size(15.0),
                    )
                    .show_ui(ui, |ui| {
                        for (i, d) in self.devices.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.selected,
                                i,
                                egui::RichText::new(d.label()).size(15.0),
                            );
                        }
                    });

                ui.add_space(8.0);
                // 单按钮"刷新"：后台依次做设备枚举 + 运行中包名 + gpu_hwc 探测，
                // 探测成功自动 ready 亮起"开始"。一键读取保留为独立入口。
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(egui::RichText::new("🔄 刷新").size(15.0)))
                        .clicked()
                    {
                        self.do_refresh();
                    }
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("📥 一键读取").size(15.0),
                        ))
                        .clicked()
                    {
                        self.do_read();
                    }
                });

                ui.add_space(12.0);
                ui.label(egui::RichText::new("包名（选中即后台起采集）").size(15.0));
                ui.text_edit_singleline(&mut self.pkg);
                // 已装第三方应用候选（刷新设备时后台拉取）。
                // 正在运行的绿色高亮；点击 → 填入 + 直接后台起采集（跳过开始按钮）。
                if !self.pkg_candidates.is_empty() {
                    egui::ComboBox::from_id_salt("pkg_candidates")
                        .width(250.0)
                        .selected_text(
                            egui::RichText::new(if self.pkg.trim().is_empty() {
                                format!("从 {} 个应用选择…", self.pkg_candidates.len())
                            } else {
                                self.pkg.trim().to_string()
                            })
                            .size(15.0),
                        )
                        .show_ui(ui, |ui| {
                            // ScrollArea 包裹：候选多时正常滚动，不再溢出叠字
                            egui::ScrollArea::vertical()
                                .max_height(360.0)
                                .id_salt("pkg_list")
                                .show(ui, |ui| {
                                    let mut picked: Option<(String, bool)> = None;
                                    let cur = self.pkg.trim();
                                    for p in &self.pkg_candidates {
                                        let running = self.running_pkgs.contains(p);
                                        let text = egui::RichText::new(p.clone())
                                            .size(15.0)
                                            .color(if running {
                                                egui::Color32::from_rgb(90, 220, 140)
                                            } else {
                                                ui.visuals().text_color()
                                            })
                                            .strong();
                                        if ui.selectable_label(p == cur, text).clicked() {
                                            picked = Some((p.clone(), running));
                                        }
                                    }
                                    // 选中候选 → 填入输入框 + 立即开始采集。
                                    // do_start 里包名非空时自动 monkey 拉起未运行的应用。
                                    if let Some((p, _running)) = picked {
                                        self.pkg = p.clone();
                                        self.do_start();
                                    }
                                });
                        });
                }

                ui.add_space(12.0);
                ui.label(egui::RichText::new("采样间隔").size(15.0));
                egui::ComboBox::from_id_salt("interval")
                    .selected_text(
                        egui::RichText::new(format!("{}", INTERVALS[self.interval_idx])).size(15.0),
                    )
                    .show_ui(ui, |ui| {
                        for (i, ms) in INTERVALS.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.interval_idx,
                                i,
                                egui::RichText::new(format!("{ms} ms")).size(15.0),
                            );
                        }
                    });

                ui.add_space(16.0);
                let running = self.capture.as_ref().map(|c| c.running).unwrap_or(false);
                ui.horizontal(|ui| {
                    if !running {
                        if ui
                            .add_enabled(
                                self.ready,
                                egui::Button::new(egui::RichText::new("▶ 开始").size(16.0)),
                            )
                            .clicked()
                        {
                            self.do_start();
                        }
                    } else {
                        if ui
                            .add(egui::Button::new(egui::RichText::new("⏹ 停止").size(15.0)))
                            .clicked()
                        {
                            self.do_stop();
                        }
                        if ui
                            .add(egui::Button::new(egui::RichText::new("清空").size(15.0)))
                            .clicked()
                        {
                            if let Some(cap) = self.capture.as_mut() {
                                cap.clear();
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("导出 JSON").size(15.0),
                        ))
                        .clicked()
                    {
                        self.do_export();
                    }
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("导入 JSON").size(15.0),
                        ))
                        .clicked()
                    {
                        self.do_import();
                    }
                });

                if let Some(cap) = self.capture.as_ref() {
                    if !cap.meta.is_empty() {
                        ui.add_space(12.0);
                        ui.separator();
                        ui.label(egui::RichText::new(&cap.meta).size(13.0));
                    }
                }

                ui.add_space(10.0);
                ui.separator();
                ui.heading(egui::RichText::new("日志").size(17.0));
                let log: Vec<String> = self
                    .capture
                    .as_ref()
                    .map(|c| c.log.iter().rev().take(12).cloned().collect())
                    .unwrap_or_default();
                for l in log {
                    ui.label(egui::RichText::new(l).size(13.0));
                }
            });

        // ---- 中央：实时读数 + 三线合并曲线（占用率 / 读取 / 写入）----
        egui::CentralPanel::default().show(ctx, |ui| {
            let st = self.capture.as_ref().map(|c| c.stats()).unwrap_or_default();

            // 顶部一行：三个实时读数（大数字 + 均值/峰值小字）。
            egui::Frame::group(ui.style())
                .fill(theme::CARD_FILL)
                .stroke(egui::Stroke::new(1.0_f32, theme::CARD_STROKE))
                .corner_radius(theme::RADIUS_CARD)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // 左侧：三个实时读数（大数字 + 均值/峰值小字）。
                        // Mali 无 busy 计数器（busy_pct = -1）时占用列显示 "—"。
                        let busy_live = self
                            .capture
                            .as_ref()
                            .and_then(|c| c.samples.iter().rev().find(|s| s.busy_pct >= 0.0))
                            .map(|s| s.busy_pct);
                        let stat_col =
                            |ui: &mut egui::Ui,
                             title: &str,
                             big: &str,
                             sub: &str,
                             color: egui::Color32| {
                                ui.vertical(|ui| {
                                    ui.colored_label(
                                        TXT_FAINT,
                                        egui::RichText::new(title).size(13.0),
                                    );
                                    ui.label(
                                        egui::RichText::new(big).size(24.0).strong().color(color),
                                    );
                                    ui.colored_label(
                                        TXT_FAINT,
                                        egui::RichText::new(sub).size(11.5),
                                    );
                                });
                            };
                        stat_col(
                            ui,
                            "GPU 占用",
                            &match busy_live {
                                Some(v) => format!("{v:.1}%"),
                                None => "—".into(),
                            },
                            &format!("均值 {:.1}% · 峰值 {:.1}%", st.busy.avg, st.busy.peak),
                            GREEN,
                        );
                        ui.add_space(18.0);
                        stat_col(
                            ui,
                            "读取",
                            &format!("{:.1}", st.read.cur),
                            &format!("均值 {:.1} · 峰值 {:.1} MB/s", st.read.avg, st.read.peak),
                            ROSE,
                        );
                        ui.add_space(18.0);
                        stat_col(
                            ui,
                            "写入",
                            &format!("{:.1}", st.write.cur),
                            &format!("均值 {:.1} · 峰值 {:.1} MB/s", st.write.avg, st.write.peak),
                            AMBER,
                        );
                    });
                });

            ui.add_space(4.0);
            if let Some(cap) = self.capture.as_ref() {
                if !cap.meta.is_empty() {
                    ui.colored_label(TXT_FAINT, egui::RichText::new(&cap.meta).size(11.5));
                }
            }
            ui.add_space(4.0);

            // 读 + 写合并进同一个 Plot（两条曲线，不同颜色），高度吃满剩余空间。
            // 两轴范围都从样本算（留 5% 边距），show 闭包里 set_plot_bounds。
            // 注意：不能只锁 Y 让 X 走 auto——set_plot_bounds 会把 mem.auto_bounds
            // 两轴一起置 false，X 从此冻结在首帧的空范围（[-1,1] 量级），
            // t_ms 上千的样本全被画到可视窗口右边外面，曲线永远看不见。
            let bounds_of = |vals: &[f64]| -> [f64; 2] {
                if vals.is_empty() {
                    return [0.0, 1.0];
                }
                let mut lo = f64::MAX;
                let mut hi = f64::MIN;
                for v in vals {
                    lo = lo.min(*v);
                    hi = hi.max(*v);
                }
                if (hi - lo).abs() < 1e-9 {
                    hi = lo + 1.0;
                }
                let pad = (hi - lo) * 0.05;
                [lo - pad, hi + pad]
            };
            let bw_vals: Vec<(f64, f64)> = self
                .capture
                .as_ref()
                .map(|c| {
                    c.samples
                        .iter()
                        .flat_map(|s| [(s.t_ms as f64, s.read_mb), (s.t_ms as f64, s.write_mb)])
                        .collect()
                })
                .unwrap_or_default();
            // GPU 占用率曲线（busy_pct >= 0 的样本）
            let busy_vec: Vec<[f64; 2]> = self
                .capture
                .as_ref()
                .map(|c| {
                    c.samples
                        .iter()
                        .filter(|s| s.busy_pct >= 0.0)
                        .map(|s| [s.t_ms as f64, s.busy_pct])
                        .collect()
                })
                .unwrap_or_default();

            // Y 轴范围：带宽 + 占用率的并集（占用率 0-100，带宽自适应）
            let all_y_vals: Vec<f64> = bw_vals
                .iter()
                .map(|(_, v)| *v)
                .chain(busy_vec.iter().map(|p| p[1]))
                .collect();
            let bw_y = bounds_of(&all_y_vals);
            let bw_x = bounds_of(&bw_vals.iter().map(|(t, _)| *t).collect::<Vec<_>>());

            let h = (ui.available_height() - 4.0).max(120.0);
            let read_pts: PlotPoints = self
                .capture
                .as_ref()
                .map(|c| {
                    c.samples
                        .iter()
                        .map(|s| [s.t_ms as f64, s.read_mb])
                        .collect()
                })
                .unwrap_or_default();
            let write_pts: PlotPoints = self
                .capture
                .as_ref()
                .map(|c| {
                    c.samples
                        .iter()
                        .map(|s| [s.t_ms as f64, s.write_mb])
                        .collect()
                })
                .unwrap_or_default();

            // 图例带实时数值：取最后一个样本的读/写速率和占用率。
            let last_sample = self.capture.as_ref().and_then(|c| c.samples.last());
            let read_label = match last_sample {
                Some(s) => format!("读取 {:.1} MB/s", s.read_mb),
                None => "读取 MB/s".to_string(),
            };
            let write_label = match last_sample {
                Some(s) => format!("写入 {:.1} MB/s", s.write_mb),
                None => "写入 MB/s".to_string(),
            };
            let busy_label = match last_sample.filter(|s| s.busy_pct >= 0.0) {
                Some(s) => format!("GPU 占用 {:.1}%", s.busy_pct),
                None => "GPU 占用 %".to_string(),
            };

            Plot::new("bw_plot")
                .height(h)
                .allow_zoom([true, false]) // 只允许 X 缩放
                .allow_drag([true, false]) // 只允许 X 平移
                .legend(Legend::default().position(egui_plot::Corner::LeftTop))
                .show(ui, |plot_ui: &mut PlotUi| {
                    plot_ui.line(Line::new(busy_vec).name(&busy_label).color(GREEN));
                    plot_ui.line(Line::new(read_pts).name(&read_label).color(ROSE));
                    plot_ui.line(Line::new(write_pts).name(&write_label).color(AMBER));
                    // X/Y 都锁在数据范围，跟随新样本扩展
                    plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                        [bw_x[0], bw_y[0]],
                        [bw_x[1], bw_y[1]],
                    ));
                });
        });

        // 持续重绘。不只在采集期间：后台消息（设备枚举/刷新/开始结果）要靠
        // 重绘时 poll_bg 才会被取出，否则点完按钮不动鼠标，界面就永远停在
        // 「枚举设备…／准备采集…」。空闲 500 ms 一帧，采集时 200 ms。
        let period = if self.capture.as_ref().map(|c| c.running).unwrap_or(false) {
            200
        } else {
            500
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(period));
    }
}

/// 极简 PNG 解码：8bit RGB/RGBA/灰度、非隔行、zlib（stored + fixed/dynamic
/// Huffman）。只用于顶栏 64×64 logo，返回 (width, height, RGBA)。
fn png_decode(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if bytes.len() < 8 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos = 8usize;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut color_type = 0u8;
    let mut idat: Vec<u8> = Vec::new();
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        let tag = &bytes[pos + 4..pos + 8];
        let data = bytes.get(pos + 8..pos + 8 + len)?;
        match tag {
            b"IHDR" => {
                width = u32::from_be_bytes(data[0..4].try_into().ok()?) as usize;
                height = u32::from_be_bytes(data[4..8].try_into().ok()?) as usize;
                // IHDR 数据布局：w(4) h(4) bitDepth(1) colorType(1)
                // compression(1) filter(1) interlace(1)。
                let bit_depth = data[8];
                color_type = data[9];
                if bit_depth != 8 || data[10] != 0 || data[11] != 0 || data[12] != 0 {
                    return None; // 只支持 8bit / deflate / filter 0 / 非隔行
                }
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos += 12 + len;
    }
    let channels = match color_type {
        0 => 1, // gray
        2 => 3, // rgb
        6 => 4, // rgba
        _ => return None,
    };
    let raw = inflate(&idat)?;
    // 反 filter（PNG 逐行：0 none / 1 sub / 2 up / 3 average / 4 paeth）
    let stride = width * channels;
    let mut out = vec![0u8; stride * height];
    let mut prev = vec![0u8; stride];
    for y in 0..height {
        let ftype = *raw.get(y * (stride + 1))?;
        let mut line = vec![0u8; stride];
        for i in 0..stride {
            let a = if i >= channels { line[i - channels] } else { 0 };
            let b = prev[i];
            let c = if i >= channels { prev[i - channels] } else { 0 };
            let x = raw[y * (stride + 1) + 1 + i];
            line[i] = match ftype {
                0 => x,
                1 => x.wrapping_add(a),
                2 => x.wrapping_add(b),
                3 => x.wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => {
                    let pp = a as i32 + b as i32 - c as i32;
                    let pa = (pp - a as i32).abs();
                    let pb = (pp - b as i32).abs();
                    let pc = (pp - c as i32).abs();
                    let pred = if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    };
                    x.wrapping_add(pred)
                }
                _ => return None,
            };
        }
        out[y * stride..(y + 1) * stride].copy_from_slice(&line);
        prev = line;
    }
    // 转 RGBA
    let mut rgba = Vec::with_capacity(width * height * 4);
    for px in out.chunks(channels) {
        match channels {
            1 => rgba.extend_from_slice(&[px[0], px[0], px[0], 255]),
            3 => rgba.extend_from_slice(&[px[0], px[1], px[2], 255]),
            _ => rgba.extend_from_slice(px),
        }
    }
    Some((width, height, rgba))
}

// ---------------------------------------------------------------------------
// 最小 zlib inflate（仅 logo 解码用；stored + fixed/dynamic Huffman）
// ---------------------------------------------------------------------------

struct BitR<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
}

impl<'a> BitR<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit: 0,
        }
    }
    fn read(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for i in 0..n {
            let byte = *self.data.get(self.pos)? as u32;
            v |= ((byte >> self.bit) & 1) << i;
            self.bit += 1;
            if self.bit == 8 {
                self.bit = 0;
                self.pos += 1;
            }
        }
        Some(v)
    }
    fn align(&mut self) {
        if self.bit > 0 {
            self.bit = 0;
            self.pos += 1;
        }
    }
}

/// canonical Huffman：码长表 → (reverse(code), len) 列表。
fn build_tables(lens: &[u8]) -> Vec<(u32, u8)> {
    let mut counts = vec![0u32; 16];
    for &l in lens {
        counts[l as usize] += 1;
    }
    counts[0] = 0;
    let mut next = [0u32; 16];
    for i in 1..16 {
        next[i] = (next[i - 1] + counts[i - 1]) << 1;
    }
    // canonical code 按 (码长, 符号) 升序分配；表按符号下标存
    // （table[sym] = (code, len)），huff_decode 返回的下标就是符号。
    let mut order: Vec<usize> = (0..lens.len()).filter(|&i| lens[i] > 0).collect();
    order.sort_by_key(|&i| (lens[i], i));
    let mut table = vec![(0u32, 0u8); lens.len()];
    for &i in &order {
        let l = lens[i] as usize;
        table[i] = (next[l], l as u8);
        next[l] += 1;
    }
    table
}

/// 逐位 Huffman 解码：读 1 bit 拼 code，在表里找 (reversed, len)。
fn huff_decode(br: &mut BitR<'_>, table: &[(u32, u8)], max_len: u32) -> Option<u32> {
    let mut code = 0u32;
    for len in 1..=max_len {
        let bit = br.read(1)?;
        code = (code << 1) | bit;
        // 位流按编码顺序（MSB first）逐位到达，拼出的就是 canonical code；
        // 表按符号下标存（table[sym] = (code, len)），下标即符号。
        if let Some((idx, _)) = table
            .iter()
            .enumerate()
            .find(|&(_, &(c, l))| l as u32 == len && c == code)
        {
            return Some(idx as u32);
        }
    }
    None
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// 用给定 lit/dist 表解 RLE 块到 out，直到 EOB(256)。
fn inflate_block(
    br: &mut BitR<'_>,
    lit: &[(u32, u8)],
    dist: &[(u32, u8)],
    out: &mut Vec<u8>,
) -> Option<()> {
    let lit_max = lit.iter().map(|&(_, l)| l as u32).max().unwrap_or(0);
    let dist_max = dist.iter().map(|&(_, l)| l as u32).max().unwrap_or(0);
    loop {
        let sym = huff_decode(br, lit, lit_max)?;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Some(());
        } else {
            let i = (sym - 257) as usize;
            if i >= LEN_BASE.len() {
                return None;
            }
            let len = LEN_BASE[i] as u32 + br.read(LEN_EXTRA[i])?;
            let dsym = huff_decode(br, dist, dist_max)? as usize;
            if dsym >= DIST_BASE.len() {
                return None;
            }
            let d = DIST_BASE[dsym] as u32 + br.read(DIST_EXTRA[dsym])?;
            let start = out.len().checked_sub(d as usize)?;
            for k in 0..len as usize {
                let b = out[start + k];
                out.push(b);
            }
        }
    }
}

fn fixed_literal_lengths() -> Vec<u8> {
    let mut l = vec![0u8; 288];
    for i in 0..144 {
        l[i] = 8;
    }
    for i in 144..256 {
        l[i] = 9;
    }
    for i in 256..280 {
        l[i] = 7;
    }
    for i in 280..288 {
        l[i] = 8;
    }
    l
}
fn fixed_distance_lengths() -> Vec<u8> {
    vec![5; 30]
}

/// 最小 zlib inflate：zlib header + deflate 块流（stored/fixed/dynamic）。
fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2 {
        return None;
    }
    let cmf = data[0];
    let flg = data[1];
    if cmf & 0x0f != 8 || (((cmf as u16) << 8) | flg as u16) % 31 != 0 {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut br = BitR::new(data);
    br.pos = 2; // 跳过 zlib header（尾部 adler 忽略）
    loop {
        let last = br.read(1)?;
        let btype = br.read(2)?;
        match btype {
            0 => {
                br.align();
                let len = u16::from_le_bytes(data[br.pos..br.pos + 2].try_into().ok()?) as usize;
                br.pos += 4; // 跳过 NLEN
                out.extend_from_slice(data.get(br.pos..br.pos + len)?);
                br.pos += len;
            }
            1 => {
                let lit = build_tables(&fixed_literal_lengths());
                let dist = build_tables(&fixed_distance_lengths());
                inflate_block(&mut br, &lit, &dist, &mut out)?;
            }
            2 => {
                let (lit, dist) = read_dynamic_tables(&mut br)?;
                inflate_block(&mut br, &lit, &dist, &mut out)?;
            }
            _ => return None,
        }
        if last == 1 {
            break;
        }
    }
    Some(out)
}

/// 动态 Huffman 表：读 HLIT/HDIST/HCLEN + code-length 表 → 解出 lit/dist 码长。
fn read_dynamic_tables(br: &mut BitR<'_>) -> Option<(Vec<(u32, u8)>, Vec<(u32, u8)>)> {
    let hlit = br.read(5)? as usize + 257;
    let hdist = br.read(5)? as usize + 1;
    let hclen = br.read(4)? as usize + 4;
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut cl_lens = vec![0u8; 19];
    for i in 0..hclen {
        cl_lens[CL_ORDER[i]] = br.read(3)? as u8;
    }
    let cl_table = build_tables(&cl_lens);
    let cl_max = cl_lens.iter().map(|&x| x as u32).max().unwrap_or(0);

    let mut lens: Vec<u8> = Vec::with_capacity(hlit + hdist);
    while lens.len() < hlit + hdist {
        let sym = huff_decode(br, &cl_table, cl_max)?;
        match sym {
            0..=15 => lens.push(sym as u8),
            16 => {
                let prev = *lens.last()?;
                let n = 3 + br.read(2)?;
                for _ in 0..n {
                    lens.push(prev);
                }
            }
            17 => {
                let n = 3 + br.read(3)?;
                for _ in 0..n {
                    lens.push(0);
                }
            }
            18 => {
                let n = 11 + br.read(7)?;
                for _ in 0..n {
                    lens.push(0);
                }
            }
            _ => return None,
        }
    }
    let lit = build_tables(&lens[..hlit]);
    let dist = build_tables(&lens[hlit..]);
    Some((lit, dist))
}

fn metric_card(ui: &mut egui::Ui, title: &str, value: &str, avg: f64, peak: f64, unit: &str) {
    let w = (ui.available_width() - 12.0) / 3.0;
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10i8))
        .show(ui, |ui| {
            ui.set_width(w);
            ui.colored_label(egui::Color32::GRAY, egui::RichText::new(title).size(13.0));
            ui.label(egui::RichText::new(value).size(20.0).strong());
            ui.colored_label(
                egui::Color32::GRAY,
                egui::RichText::new(format!("均值 {avg:.1}{unit} · 峰值 {peak:.1}{unit}"))
                    .size(11.5),
            );
        });
    ui.add_space(6.0);
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    // ----- status_color：状态胶囊语义色 -----

    #[test]
    fn status_color_failure() {
        assert_eq!(theme::status_color("✗ 探测失败：kgsl open"), theme::RED);
        assert_eq!(theme::status_color("✗ 开始失败：adb 超时"), theme::RED);
        assert_eq!(theme::status_color("探测失败：没有输出"), theme::RED); // 含「失败」
        assert_eq!(theme::status_color("✗ 导出失败：权限"), theme::RED);
    }

    #[test]
    fn status_color_success() {
        assert_eq!(theme::status_color("✅ 采集中（1000 ms）"), theme::GREEN);
        assert_eq!(theme::status_color("✓ GPU adreno · group 13"), theme::GREEN);
        assert_eq!(theme::status_color("✓ 已导入 12 个样本"), theme::GREEN);
    }

    #[test]
    fn status_color_pending_and_stopped() {
        assert_eq!(
            theme::status_color("⏳ 推送 gpu_hwc 并探测 …"),
            theme::AMBER
        );
        assert_eq!(theme::status_color("⏹ 已停止"), theme::AMBER);
        assert_eq!(theme::status_color("⏹ 截图停止中…"), theme::AMBER);
    }

    #[test]
    fn status_color_unknown_is_faint() {
        assert_eq!(theme::status_color("枚举设备…"), theme::TXT_FAINT);
        assert_eq!(
            theme::status_color("已连接 2 台设备 · 5 个应用"),
            theme::TXT_FAINT
        );
        assert_eq!(theme::status_color(""), theme::TXT_FAINT);
    }

    #[test]
    fn status_color_failure_beats_success_prefixes() {
        // ✗ 优先于包含关系（如 "✗ 探测失败" 不该因为含 ✅ 而变绿）
        assert_eq!(theme::status_color("✗ ✅ 混合"), theme::RED);
    }

    // ----- INTERVALS 常量 -----

    #[test]
    fn intervals_table() {
        assert_eq!(INTERVALS, [500, 1000, 2000, 3000, 5000]);
    }

    // ----- PNG 解码：真实资产 -----

    #[test]
    fn decode_logo_assets() {
        // logo-64.png 是 App::new 里实际解码的那张；其余尺寸走同一管线，全量过一遍。
        // include_bytes! 需要字面量路径，逐个写。
        let cases: &[(&[u8], usize, usize)] = &[
            (include_bytes!("../assets/icons/logo-16.png"), 16, 16),
            (include_bytes!("../assets/icons/logo-32.png"), 32, 32),
            (include_bytes!("../assets/icons/logo-64.png"), 64, 64),
            (include_bytes!("../assets/icons/logo-128.png"), 128, 128),
            (include_bytes!("../assets/icons/logo-256.png"), 256, 256),
            (include_bytes!("../assets/icons/logo-512.png"), 512, 512),
        ];
        for (bytes, w, h) in cases {
            let (dw, dh, rgba) = png_decode(bytes).unwrap_or_else(|| panic!("{w}px 解码失败"));
            assert_eq!((dw, dh), (*w, *h));
            assert_eq!(rgba.len(), w * h * 4);
            // 不是全透明黑屏（logo 有内容）：至少存在一个 alpha > 0 的像素
            assert!(
                rgba.chunks(4).any(|px| px[3] > 0),
                "{w}px logo 全是 alpha=0"
            );
        }
    }

    #[test]
    fn decode_logo_source_2048() {
        // 1024 已经覆盖 dynamic Huffman + 大 IDAT 分块；2048 只在 gen 脚本
        // 用，运行时不碰，抽查一次防路径回退。
        let bytes = include_bytes!("../assets/icons/logo-source-2048.png");
        let (w, h, rgba) = png_decode(bytes).expect("2048 解码失败");
        assert_eq!((w, h), (2048, 2048));
        assert_eq!(rgba.len(), 2048 * 2048 * 4);
    }

    #[test]
    fn png_decode_rejects_bad_input() {
        assert!(png_decode(b"").is_none());
        assert!(png_decode(b"not a png").is_none());
        // magic 对但 chunk 长度越界
        let mut bad = b"\x89PNG\r\n\x1a\n".to_vec();
        bad.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, b'I', b'H', b'D', b'R']);
        assert!(png_decode(&bad).is_none());
    }

    // ----- zlib 流构造（stored 块）-----

    /// 手工拼一个 zlib 流：header(0x78 0x9c) + N 个 stored 块 + adler32。
    fn zlib_stored(chunks: &[&[u8]]) -> Vec<u8> {
        let mut out = vec![0x78u8, 0x9c];
        for c in chunks {
            let len = c.len() as u16;
            out.push(0); // BFINAL=0, BTYPE=00 → 第一 bit 起即 stored
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(c);
        }
        // 最后一个块要 BFINAL=1：重写第一块首字节（单块场景足够）。
        out[2] |= 1;
        // adler32（忽略尾部内容， inflate 不校验，这里为真实感补 1）
        out.extend_from_slice(&1u32.to_le_bytes());
        out
    }

    #[test]
    fn inflate_stored_block() {
        let data = zlib_stored(&[b"hello, inflate!"]);
        let out = inflate(&data).expect("stored 块解压失败");
        assert_eq!(out, b"hello, inflate!".to_vec());
    }

    #[test]
    fn inflate_multi_stored_blocks() {
        // 两块 stored：第一块 BFINAL=0（zlib_stored 会把首字节 |1，多块时
        // 首字节即第二字节处，重新手工拼一次）。
        let a = b"AAAA";
        let b = b"BBBB";
        let mut out = vec![0x78u8, 0x9c];
        for c in [a, b] {
            let len = c.len() as u16;
            out.push(0); // BFINAL=0
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(c);
        }
        out[2] |= 1; // 第一块 BFINAL=1 —— 单块结束就停
        let got = inflate(&out).unwrap();
        assert_eq!(got, a.to_vec()); // 只解了第一块
    }

    #[test]
    fn inflate_rejects_bad_header() {
        // CM 不是 8
        let mut d = vec![0x78u8, 0x9c];
        d[0] = 0x68;
        assert!(inflate(&d).is_none());
        // FCHECK 不对：0x7800 = 30720，31*991 = 30721 → 30720 % 31 = 30 ≠ 0
        let d2 = vec![0x78u8, 0x00];
        assert!(inflate(&d2).is_none());
        // 太短
        assert!(inflate(&[0x78]).is_none());
    }

    // ----- deflate fixed Huffman：手写位流 -----

    /// 固定表下 EOB(256) = 7 bit 0000000；literal 'A'(0x41) = 8 bit
    /// 0b0011_0000(码 0x30=48, 8bit 区间)。手工构造一个 fixed 块：
    /// BFINAL=1, BTYPE=01, 字面量 A B C, EOB。
    fn fixed_block_stream() -> Vec<u8> {
        let mut bits: Vec<u8> = Vec::new();
        // 按「位流顺序」逐 bit 写入（每 bit 是流里的下一个位置）。
        let put = |bits: &mut Vec<u8>, code: u32, len: u32| {
            for i in (0..len).rev() {
                bits.push(((code >> i) & 1) as u8);
            }
        };
        // 块头：BFINAL=1；BTYPE=01（fixed）按 LSB-first 到达 → 流里是 1,0。
        put(&mut bits, 1, 1);
        put(&mut bits, 1, 1);
        put(&mut bits, 0, 1);
        // fixed literal 码：0-143 → 8 bit 0x30+i；144-255 → 9 bit 0x190+i-144；
        // 256-279 → 7 bit (i-256)；280-287 → 8 bit (i-256)。
        let lit = |s: &mut Vec<u8>, sym: u32| match sym {
            0..=143 => put(s, 0x30 + sym, 8),
            144..=255 => put(s, 0x190 + sym - 144, 9),
            256..=279 => put(s, sym - 256, 7),
            _ => put(s, sym - 256, 8),
        };
        lit(&mut bits, b'A' as u32);
        lit(&mut bits, b'B' as u32);
        lit(&mut bits, b'C' as u32);
        lit(&mut bits, 256); // EOB
                             // 打包字节（LSB first）
        let mut out = vec![0x78u8, 0x9c];
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &b) in chunk.iter().enumerate() {
                byte |= b << i;
            }
            out.push(byte);
        }
        out.extend_from_slice(&1u32.to_le_bytes());
        out
    }

    #[test]
    fn inflate_fixed_huffman_block() {
        let data = fixed_block_stream();
        let out = inflate(&data).expect("fixed 块解压失败");
        assert_eq!(out, b"ABC".to_vec());
    }

    #[test]
    fn inflate_dynamic_huffman_roundtrip() {
        // 用真实 PNG 的 IDAT 流走 dynamic Huffman 路径：512×512 RGBA logo
        // 的 IDAT 拼起来就是一条合法 zlib 流，解出来必须是
        // height × (1 + width*4) 字节的「filter 字节 + 像素」原始行数据。
        let bytes = include_bytes!("../assets/icons/logo-512.png");
        let mut idat: Vec<u8> = Vec::new();
        let mut pos = 8usize;
        while pos + 8 <= bytes.len() {
            let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            if &bytes[pos + 4..pos + 8] == b"IDAT" {
                idat.extend_from_slice(&bytes[pos + 8..pos + 8 + len]);
            }
            if &bytes[pos + 4..pos + 8] == b"IEND" {
                break;
            }
            pos += 12 + len;
        }
        assert!(idat.len() > 1024);
        let raw = inflate(&idat).expect("dynamic IDAT 解压失败");
        assert_eq!(raw.len(), 512 * (1 + 512 * 4));
    }

    #[test]
    fn inflate_fixed_then_stored_blocks() {
        // fixed 块（BFINAL=0）+ stored 块（BFINAL=1）：验证多块循环。
        // 位流按「到达顺序」逐 bit 写：
        //   第一块头 BFINAL=0，BTYPE=01（LSB-first → 流里 1,0）
        //   字面量 h e l l o（fixed 码 0x30+i，8 bit MSB-first）
        //   EOB（7 bit 0）
        //   第二块头 BFINAL=1，BTYPE=00（流里 1,0,0）—— 必须紧跟 EOB 写进
        //   同一位流，不能另起字节，否则 inflate 读块头时错位。
        // 打包后（53 bit → 第 7 字节用 5 bit），stored 块体 LEN/NLEN/数据
        // 从下一字节边界开始（inflate 读 LEN 前 align）。
        // 两块各解出 "hello" → 总共 "hellohello"。
        let a = b"hello";
        let mut bits: Vec<u8> = Vec::new();
        let put = |bits: &mut Vec<u8>, code: u32, len: u32| {
            for i in (0..len).rev() {
                bits.push(((code >> i) & 1) as u8);
            }
        };
        put(&mut bits, 0, 1); // BFINAL=0
        put(&mut bits, 1, 1); // BTYPE bit0 = 1
        put(&mut bits, 0, 1); // BTYPE bit1 = 0
        for sym in b"hello".iter() {
            put(&mut bits, 0x30 + *sym as u32, 8);
        }
        put(&mut bits, 0, 7); // EOB
        put(&mut bits, 1, 1); // 第二块 BFINAL=1
        put(&mut bits, 0, 1); // BTYPE bit0 = 0
        put(&mut bits, 0, 1); // BTYPE bit1 = 0
                              // 打包成字节（LSB first）
        let mut data = vec![0x78u8, 0x9c];
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &b) in chunk.iter().enumerate() {
                byte |= b << i;
            }
            data.push(byte);
        }
        // stored 块体：LEN + NLEN + 数据
        let len = a.len() as u16;
        data.extend_from_slice(&len.to_le_bytes());
        data.extend_from_slice(&(!len).to_le_bytes());
        data.extend_from_slice(a);
        data.extend_from_slice(&1u32.to_le_bytes());

        let out = inflate(&data).expect("多块解压失败");
        assert_eq!(out, b"hellohello".to_vec());
    }

    // ----- build_tables canonical Huffman 性质 -----

    #[test]
    fn build_tables_codes_are_prefix_free() {
        // RFC1951 固定 literal 表：码长按 8/9/7/8 分布，无码长冲突。
        let lens = fixed_literal_lengths();
        assert_eq!(lens.len(), 288);
        let table = build_tables(&lens);
        // 0..=143 → 8 bit；144..=255 → 9 bit；256..=279 → 7 bit；280..=287 → 8 bit
        assert_eq!(table[0], (0x30, 8)); // 符号 0 → 码 0b00110000
        assert_eq!(table[143], (0x30 + 143, 8));
        assert_eq!(table[256], (0, 7)); // 7 bit 段
        assert_eq!(table[279], (23, 7));
        assert_eq!(table[280], (0xc0, 8)); // 8 bit 段（0b11000000）
    }

    #[test]
    fn build_tables_empty_codes_zero_len() {
        let table = build_tables(&[0, 0, 0]);
        assert!(table.iter().all(|&(_, l)| l == 0));
    }

    #[test]
    fn bit_r_basic_reads() {
        // 字节 0b1011_0001 的 bit0..bit7 = 1,0,0,0,1,1,0,1（LSB first 到达）。
        // read(3)：收 bit0..2 = 1,0,0 → v = 1<<0 = 1
        // read(1)：bit3 = 0
        // read(1)：bit4 = 1
        // read(3)：bit5..7 = 1,0,1 → v = 1<<0 | 1<<2 = 5
        let mut br = BitR::new(&[0b1011_0001, 0b0000_0010]);
        assert_eq!(br.read(3).unwrap(), 1);
        assert_eq!(br.read(1).unwrap(), 0);
        assert_eq!(br.read(1).unwrap(), 1);
        assert_eq!(br.read(3).unwrap(), 5);
        br.align(); // bit 已到 8 的倍数，align 不动
                    // 第二字节 0x02：bit0=0, bit1=1 → read(2) = 0b10 = 2
        assert_eq!(br.read(2).unwrap(), 2);
        // 第二字节 8 bit 读完后 data.get 越界 → None。
        // （bit2..7 共 6 个 0；read(1) 读满 8 后 bit 归 0、pos 越过末尾。）
        for _ in 0..6 {
            assert_eq!(br.read(1).unwrap(), 0);
        }
        assert!(br.read(1).is_none());
    }

    fn bit_r_read_across_byte_boundary() {
        // 0xff 低 6 bit 全 1；read(6) 再收：ff 剩 2 个 1 + 0x0f 低 4 个 1
        // → 0b11_1111 = 63（跨字节拼接）。
        let mut br = BitR::new(&[0xff, 0x0f]);
        assert_eq!(br.read(6).unwrap(), 0b111111);
        assert_eq!(br.read(6).unwrap(), 0b111111);
        br.align(); // bit 是 8 的倍数，不动
        assert_eq!(br.read(4).unwrap(), 0b0000); // 0x0f 高 4 bit
        assert!(br.read(1).is_none());
    }

    // ----- theme-check 自检 PNG 编码：CRC/zlib 合法性 -----

    /// 最小 PNG 结构校验（不依赖第三方解码器）：
    /// 签名 + IHDR/IDAT/IEND 三 chunk，每个 chunk 的 CRC32 必须等于
    /// zlib::crc32(type + payload)；IDAT zlib 流必须能被 decompressobj
    /// 完整解压（BFINAL 正确、无残留 unconsumed 数据）。
    #[test]
    #[cfg(feature = "theme-check")]
    fn write_png_rgb_produces_valid_png() {
        // 1×1 红色像素。
        let path = std::env::temp_dir().join("gpu_bw_png_selftest_1x1.png");
        let path_s = path.to_string_lossy().to_string();
        write_png_rgb(&path_s, 1, 1, &[255, 0, 0, 255]).expect("写 PNG 失败");
        let data = std::fs::read(&path).unwrap();
        validate_png(&data, 1, 1);

        // 大图：触发多块 stored-deflate（> 65535 字节需要分块）。
        let (w, h) = (400u32, 300u32);
        let rgba: Vec<u8> = (0..(w * h) as usize)
            .map(|i| [(i % 251) as u8, (i % 197) as u8, (i % 173) as u8, 255])
            .flatten()
            .collect();
        let path2 = std::env::temp_dir().join("gpu_bw_png_selftest_400x300.png");
        let path2_s = path2.to_string_lossy().to_string();
        write_png_rgb(&path2_s, w, h, &rgba).expect("写大图失败");
        let data2 = std::fs::read(&path2).unwrap();
        validate_png(&data2, w, h);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&path2);
    }

    /// 校验 `data` 是合法 PNG：签名、IHDR 尺寸、逐 chunk CRC、IDAT 可完整解压。
    /// 与 write_png_rgb 同 crate 但不共享内部实现，纯外部格式校验。
    fn validate_png(data: &[u8], w: u32, h: u32) {
        assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n", "PNG 签名错误");
        let mut off = 8usize;
        let mut idat = Vec::new();
        let mut saw_ihdr = false;
        let mut saw_iend = false;
        while off < data.len() {
            assert!(off + 12 <= data.len(), "chunk 头截断");
            let ln = u32::from_be_bytes(data[off..off + 4].try_into().unwrap()) as usize;
            let tag = &data[off + 4..off + 8];
            let payload = &data[off + 8..off + 8 + ln];
            assert!(off + 12 + ln <= data.len(), "chunk 载荷截断");
            let crc_stored =
                u32::from_be_bytes(data[off + 8 + ln..off + 12 + ln].try_into().unwrap());
            let crc_calc = crc32_ref(tag, payload);
            assert_eq!(crc_stored, crc_calc, "chunk {tag:?} CRC 不匹配");
            match tag {
                b"IHDR" => {
                    saw_ihdr = true;
                    let (pw, ph) = (
                        u32::from_be_bytes(payload[0..4].try_into().unwrap()),
                        u32::from_be_bytes(payload[4..8].try_into().unwrap()),
                    );
                    assert_eq!((pw, ph), (w, h), "IHDR 尺寸不符");
                    assert_eq!(payload[8], 8, "位深应为 8");
                    assert_eq!(payload[9], 2, "color type 应为 RGB");
                    assert_eq!(&payload[10..13], &[0, 0, 0]);
                }
                b"IDAT" => idat.extend_from_slice(payload),
                b"IEND" => {
                    saw_iend = true;
                    assert_eq!(ln, 0);
                }
                _ => {}
            }
            off += 12 + ln;
        }
        assert!(saw_ihdr && saw_iend, "缺 IHDR 或 IEND");
        // IDAT zlib 流完整性：stored-deflate 解压即原文拼接，
        // 逐块解析后长度必须 == (w*3+1)*h，adler32 必须匹配原文。
        let expected = (w as usize * 3 + 1) * h as usize;
        let mut d = &idat[..];
        assert_eq!(&d[..2], &[0x78, 0x01], "zlib 头应为 0x78 0x01");
        d = &d[2..];
        let mut raw = Vec::new();
        loop {
            assert!(!d.is_empty(), "stored 块流提前结束");
            let bfinal = d[0] & 1 != 0;
            let blen = u16::from_le_bytes([d[1], d[2]]) as usize;
            let nlen = u16::from_le_bytes([d[3], d[4]]) as usize;
            assert_eq!(blen, (!nlen as u16) as usize, "LEN/NLEN 不互补");
            d = &d[5..];
            assert!(d.len() >= blen, "stored 块载荷截断");
            raw.extend_from_slice(&d[..blen]);
            d = &d[blen..];
            if bfinal {
                break;
            }
        }
        assert_eq!(d.len(), 4, "末尾应剩 adler32 4 字节");
        assert_eq!(raw.len(), expected, "解压原文长度不符");
        // adler32 交叉校验（对原文，非对 z 流）。
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        let adler = u32::from_be_bytes(d.try_into().unwrap());
        assert_eq!(adler, (b << 16) | a, "adler32 不匹配");
    }

    /// 参考 CRC32（与 write_png_rgb 内实现同多项式，测试独立再写一份防同错）。
    fn crc32_ref(tag: &[u8], payload: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in tag.iter().chain(payload.iter()) {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
}
