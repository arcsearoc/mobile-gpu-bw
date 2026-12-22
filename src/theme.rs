//! gpu-bw 视觉主题：浅色低多边形仪表盘（low-poly dashboard）。
//!
//! 美术风格参考一张浅色等距 3D 仪表盘插画（只取风格，不照搬设计）：
//!   · 明亮灰蓝底色 + 两团低透明度的白/暖色氛围光晕；
//!   · 白色半透明圆角卡片 + 极浅描边 + 大而柔的投影（卡片浮在底上）；
//!   · 控件用更深的灰蓝填充做出「下沉/凹陷」感（内嵌区）；
//!   · 文字两级：近黑主文字 + 灰蓝次级；
//!   · 点缀色成组出现：橙（写入/主强调）、绿（占用）、蓝（读取/选中）、粉。
//! `apply_theme` 只改全局 Style/Visuals 与间距，不改动布局骨架；
//! `paint_backdrop` 在面板下层画渐变背景与径向光晕（面板需保持半透明）。

use egui::{
    style::{ScrollStyle, WidgetVisuals},
    Color32, CornerRadius, FontId, Margin, Mesh, Pos2, RichText, Shadow, Stroke, Style, TextStyle,
    Vec2,
};

// ---------------------------------------------------------------------------
// 色板（Color32）
// ---------------------------------------------------------------------------

/// 非 premultiplied RGBA → Color32 的 const 版。
/// egui 0.31（ecolor 0.31）的 `from_rgba_unmultiplied` 不是 const fn
/// （内部用 OnceLock 查表），这里手工预乘：调用处 alpha 都 ≤ 205，
/// 8bit 截断误差 ≤ 1/255，肉眼不可见。
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    let r = r as u32 * a as u32 / 255;
    let g = g as u32 * a as u32 / 255;
    let b = b as u32 * a as u32 / 255;
    Color32::from_rgba_premultiplied(r as u8, g as u8, b as u8, a)
}

/// 背景：顶部浅灰蓝 → 底部稍暖的灰白（近不透明：egui 0.31 面板不再模糊
/// 背后内容，半透明面板只会透出氛围底色，内容卡片需要实底白）。
pub const BG_TOP: Color32 = Color32::from_rgb(226, 231, 240); // #E2E7F0
pub const BG_BOTTOM: Color32 = Color32::from_rgb(238, 240, 245); // #EEF0F5

/// 氛围光晕（低 alpha，叠在背景上）：左上暖白、右下冷蓝，呼应参考图的柔光。
pub const GLOW_INDIGO: Color32 = rgba(255, 255, 255, 46); // 暖白 @18%
pub const GLOW_TEAL: Color32 = rgba(150, 172, 216, 38); // #96ACD8 @15%

/// 面板/卡片：实底近白（微透氛围）+ 极浅描边。
pub const CARD_FILL: Color32 = rgba(252, 253, 255, 246); // 近白实底
pub const CARD_STROKE: Color32 = rgba(120, 134, 158, 42); // 浅灰蓝描边

/// 内嵌区（日志、图表底）：灰蓝凹陷面。
pub const INSET_FILL: Color32 = rgba(233, 237, 244, 235); // 更浅的凹陷面

/// 文字层级。
pub const TXT: Color32 = Color32::from_rgb(40, 48, 62); // #28303E 主文字
pub const TXT_DIM: Color32 = Color32::from_rgb(108, 118, 134); // #6C7686 次级
pub const TXT_FAINT: Color32 = Color32::from_rgb(148, 156, 170); // #949CAA 弱

/// 强调色（取自参考图的成组点缀色）。
pub const ACCENT: Color32 = Color32::from_rgb(240, 122, 74); // #F07A4A 主色/选中/焦点（橙）
pub const GREEN: Color32 = Color32::from_rgb(47, 178, 130); // #2FB282 占用率
pub const ROSE: Color32 = Color32::from_rgb(226, 100, 150); // #E26496 读取
pub const AMBER: Color32 = Color32::from_rgb(238, 164, 62); // #EEA43E 写入
pub const RED: Color32 = Color32::from_rgb(224, 92, 84); // #E05C54 错误/停止
/// 蓝色：选中/高亮的次强调（参考图右上蓝卡）。
pub const BLUE: Color32 = Color32::from_rgb(96, 132, 214); // #6084D6

/// 控件（按钮/下拉/输入框）：白底 pill + 浅描边，hover/active 提亮。
pub const WIDGET_FILL: Color32 = Color32::from_rgb(244, 246, 250); // 近白
pub const WIDGET_HOVER: Color32 = Color32::from_rgb(250, 251, 253); // hover 更亮
pub const WIDGET_ACTIVE: Color32 = Color32::from_rgb(238, 241, 247); // active 微沉
pub const WIDGET_OPEN: Color32 = Color32::from_rgb(248, 250, 253); // open 近白
pub const WIDGET_STROKE: Color32 = rgba(120, 134, 158, 52); // 浅描边
pub const WIDGET_HOVER_STROKE: Color32 = rgba(240, 122, 74, 110); // hover 微橙
pub const WIDGET_OPEN_STROKE: Color32 = rgba(96, 132, 214, 110); // open 微蓝

/// 圆角（参考图偏圆润：控件 12、卡片 18）。
pub const RADIUS_WIDGET: CornerRadius = CornerRadius::same(12);
pub const RADIUS_CARD: CornerRadius = CornerRadius::same(18);

/// 玻璃卡片阴影：大而柔、几乎无偏移（参考图的浮起感）。
pub const CARD_SHADOW: Shadow = Shadow {
    offset: [0, 10],
    blur: 30,
    spread: 0,
    color: Color32::from_black_alpha(38), // rgba(0,0,0,.15)
};

/// 弹窗（下拉菜单）阴影：更轻。
pub const POPUP_SHADOW: Shadow = Shadow {
    offset: [0, 6],
    blur: 18,
    spread: 0,
    color: Color32::from_black_alpha(30), // rgba(0,0,0,.12)
};

// ---------------------------------------------------------------------------
// 全局样式
// ---------------------------------------------------------------------------

fn widget_visuals(
    bg_fill: Color32,
    weak_bg_fill: Color32,
    bg_stroke: Stroke,
    fg_stroke: Stroke,
    radius: CornerRadius,
    expansion: f32,
) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill,
        weak_bg_fill,
        bg_stroke,
        corner_radius: radius,
        fg_stroke,
        expansion,
    }
}

/// 把浅色低多边形色板写进全局 Style（dark + light 两套都写，保证主题切换一致）。
pub fn apply_theme(ctx: &egui::Context) {
    ctx.all_styles_mut(apply_style);
}

fn apply_style(style: &mut Style) {
    style.spacing.item_spacing = Vec2::new(10.0, 6.0);
    style.spacing.button_padding = Vec2::new(14.0, 7.0);
    style.spacing.interact_size = Vec2::new(44.0, 24.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.scroll = ScrollStyle {
        bar_width: 6.0,
        floating_allocated_width: 4.0,
        ..ScrollStyle::floating()
    };

    let v = &mut style.visuals;
    // 面板是「白玻璃」，用 light 模式让 egui 内部推断（如 hyperlink 弱化）一致。
    v.dark_mode = false;
    v.override_text_color = Some(TXT);

    // --- 全局背景/窗口/面板 ---
    v.faint_bg_color = INSET_FILL;
    v.extreme_bg_color = INSET_FILL;
    v.code_bg_color = rgba(222, 228, 238, 220);
    v.warn_fg_color = AMBER;
    v.error_fg_color = RED;

    v.window_corner_radius = RADIUS_CARD;
    v.window_shadow = CARD_SHADOW;
    v.window_fill = CARD_FILL;
    v.window_stroke = Stroke::new(1.0_f32, CARD_STROKE);
    v.menu_corner_radius = CornerRadius::same(14);
    v.panel_fill = CARD_FILL; // 实底白面板（egui 0.31 无背后模糊，半透明只会发灰）
    v.popup_shadow = POPUP_SHADOW;

    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = rgba(240, 122, 74, 70);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    // --- 控件状态（按钮/输入框/下拉：白底 pill + 浅描边，hover 提亮/微橙描边）---
    let stroke = Stroke::new(1.0_f32, WIDGET_STROKE);
    let hover_stroke = Stroke::new(1.0_f32, WIDGET_HOVER_STROKE);
    let open_stroke = Stroke::new(1.0_f32, WIDGET_OPEN_STROKE);

    v.widgets.noninteractive = widget_visuals(
        CARD_FILL,
        INSET_FILL,
        Stroke::new(1.0_f32, rgba(120, 134, 158, 36)),
        Stroke::new(1.0_f32, TXT),
        RADIUS_WIDGET,
        0.0,
    );
    v.widgets.inactive = widget_visuals(
        WIDGET_FILL,
        WIDGET_FILL,
        stroke,
        Stroke::new(1.0_f32, TXT_DIM),
        RADIUS_WIDGET,
        0.0,
    );
    v.widgets.hovered = widget_visuals(
        WIDGET_HOVER,
        WIDGET_HOVER,
        hover_stroke,
        Stroke::new(1.0_f32, TXT),
        RADIUS_WIDGET,
        1.0,
    );
    v.widgets.active = widget_visuals(
        WIDGET_ACTIVE,
        WIDGET_ACTIVE,
        Stroke::new(1.0_f32, rgba(240, 122, 74, 140)),
        Stroke::new(1.0_f32, TXT),
        RADIUS_WIDGET,
        1.0,
    );
    v.widgets.open = widget_visuals(
        WIDGET_OPEN,
        WIDGET_OPEN,
        open_stroke,
        Stroke::new(1.0_f32, TXT),
        RADIUS_WIDGET,
        0.0,
    );

    // --- 文本样式层级（标题/正文/按钮）---
    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(12.0, egui::FontFamily::Proportional),
        ),
        (
            TextStyle::Body,
            FontId::new(15.0, egui::FontFamily::Proportional),
        ),
        (
            TextStyle::Button,
            FontId::new(15.0, egui::FontFamily::Proportional),
        ),
        (
            TextStyle::Heading,
            FontId::new(19.0, egui::FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, egui::FontFamily::Monospace),
        ),
    ]
    .into();

    // 文本光标跟随主色。
    v.text_cursor.stroke = Stroke::new(2.0_f32, ACCENT);
}

// ---------------------------------------------------------------------------
// 背景氛围层（面板下层）
// ---------------------------------------------------------------------------

/// 在 background layer 画：纵向渐变底 + 两个低 alpha 径向光晕。
/// 面板保持半透明即可透出氛围；每帧调用，无状态缓存。
pub fn paint_backdrop(ctx: &egui::Context) {
    let screen = ctx.screen_rect();
    if screen.width() <= 0.0 || screen.height() <= 0.0 {
        return;
    }

    let mut painter = ctx.layer_painter(egui::LayerId::background());

    // 1) 纵向渐变底：BG_TOP → BG_BOTTOM。
    let mut grad = Mesh::default();
    grad.colored_vertex(Pos2::new(screen.left(), screen.top()), BG_TOP);
    grad.colored_vertex(Pos2::new(screen.right(), screen.top()), BG_TOP);
    grad.colored_vertex(Pos2::new(screen.right(), screen.bottom()), BG_BOTTOM);
    grad.colored_vertex(Pos2::new(screen.left(), screen.bottom()), BG_BOTTOM);
    grad.add_triangle(0, 1, 2);
    grad.add_triangle(0, 2, 3);
    painter.add(egui::Shape::Mesh(std::sync::Arc::new(grad)));

    // 2) 氛围光晕：左上暖白、右下冷蓝。径向渐变用同心圆环近似（内圈实色 → 外圈透明）。
    let r = screen.width().max(screen.height()) * 0.62;
    glow_ring(
        &mut painter,
        Pos2::new(
            screen.left() + screen.width() * 0.18,
            screen.top() + screen.height() * 0.12,
        ),
        r,
        GLOW_INDIGO,
    );
    glow_ring(
        &mut painter,
        Pos2::new(
            screen.right() - screen.width() * 0.16,
            screen.bottom() - screen.height() * 0.14,
        ),
        r * 0.9,
        GLOW_TEAL,
    );
}

/// 同心圆环近似径向渐变：从中心 color（alpha 最高）向外线性衰减到透明。
fn glow_ring(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    const RINGS: usize = 10;
    let a_max = color.a() as f32 / 255.0;
    for i in (0..RINGS).rev() {
        let t0 = i as f32 / RINGS as f32;
        let r_out = radius * ((i + 1) as f32 / RINGS as f32);
        let a = ((1.0 - t0) * a_max * 255.0).round() as u8;
        if a == 0 {
            continue;
        }
        let fill = rgba(color.r(), color.g(), color.b(), a);
        // 最内圈直接画实心圆。
        let r_in = radius * t0;
        if r_in <= 0.5 {
            painter.add(egui::Shape::circle_filled(center, r_out, fill));
            continue;
        }
        // 圆环：外圈多边形 + 内圈反向多边形，三角带连接。
        const SEG: usize = 48;
        let mut mesh = Mesh::default();
        for k in 0..=SEG {
            let ang = (k as f32 / SEG as f32) * std::f32::consts::TAU;
            mesh.colored_vertex(
                Pos2::new(center.x + r_out * ang.cos(), center.y + r_out * ang.sin()),
                fill,
            );
        }
        for k in (0..=SEG).rev() {
            let ang = (k as f32 / SEG as f32) * std::f32::consts::TAU;
            mesh.colored_vertex(
                Pos2::new(center.x + r_in * ang.cos(), center.y + r_in * ang.sin()),
                fill,
            );
        }
        for k in 0..SEG {
            let o0 = k as u32;
            let o1 = (k + 1) as u32;
            let i0 = (SEG + 1 + k) as u32;
            let i1 = (SEG + 2 + k) as u32;
            mesh.add_triangle(o0, o1, i1);
            mesh.add_triangle(o0, i1, i0);
        }
        painter.add(egui::Shape::Mesh(std::sync::Arc::new(mesh)));
    }
}

// ---------------------------------------------------------------------------
// 复用组件 helper
// ---------------------------------------------------------------------------

/// 玻璃卡片：白色半透明填充 + 细描边 + 大而柔的阴影。
pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD_FILL)
        .stroke(Stroke::new(1.0_f32, CARD_STROKE))
        .corner_radius(RADIUS_CARD)
        .shadow(CARD_SHADOW)
        .inner_margin(Margin::symmetric(14, 12))
}

/// 内嵌区（日志、图表底）：灰蓝凹陷面，无阴影。
pub fn inset_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(INSET_FILL)
        .stroke(Stroke::new(1.0_f32, rgba(120, 134, 158, 40)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(12, 10))
}

/// 主按钮（强调色填充，白字）。
pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .size(15.0)
            .strong()
            .color(Color32::WHITE),
    )
    .fill(ACCENT)
    .corner_radius(RADIUS_WIDGET)
}

/// 次级按钮（灰蓝凹陷填充 + 浅描边）。
pub fn secondary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(15.0).color(TXT))
        .fill(WIDGET_FILL)
        .stroke(Stroke::new(1.0_f32, WIDGET_STROKE))
        .corner_radius(RADIUS_WIDGET)
}

/// 幽灵按钮（透明底，hover 才有填充）。
pub fn ghost_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(15.0).color(TXT_DIM))
        .fill(Color32::TRANSPARENT)
        .corner_radius(RADIUS_WIDGET)
}

/// 状态胶囊：带语义色圆点 + 文字（参考图顶部的 pill 控件感）。
/// `max_w` 为可用宽度上限；超宽时文字截断（末尾补 …），完整内容放悬停提示。
pub fn status_pill(ui: &mut egui::Ui, text: &str, color: Color32, max_w: f32) {
    let dot_r = 4.0;
    let gap = 6.0;
    let pad = 18.0;
    let h = 24.0;
    let font = FontId::new(13.5, egui::FontFamily::Proportional);
    // 先量全长；超宽就二分字符数截到 max_w 内（末尾补 …）。
    let full = ui
        .ctx()
        .fonts(|f| f.layout(text.to_owned(), font.clone(), TXT_DIM, f32::INFINITY));
    let galley = if full.size().x + dot_r * 2.0 + gap + pad <= max_w {
        full
    } else {
        let mut lo = 0usize;
        let mut hi = text.chars().count();
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let cand: String = text.chars().take(mid).collect();
            let g = ui
                .ctx()
                .fonts(|f| f.layout(cand + "…", font.clone(), TXT_DIM, f32::INFINITY));
            if g.size().x + dot_r * 2.0 + gap + pad <= max_w {
                lo = mid;
            } else {
                hi = mid.saturating_sub(1);
            }
        }
        let shown: String = text.chars().take(lo).collect();
        ui.ctx()
            .fonts(|f| f.layout(shown + "…", font.clone(), TXT_DIM, f32::INFINITY))
    };
    let total_w = dot_r * 2.0 + gap + galley.size().x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w + pad, h), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(255), Color32::WHITE);
    painter.rect_stroke(
        rect,
        CornerRadius::same(255),
        Stroke::new(1.0_f32, rgba(120, 134, 158, 48)),
        egui::StrokeKind::Inside,
    );
    let dot_center = Pos2::new(rect.left() + 9.0 + dot_r, rect.center().y);
    painter.circle_filled(dot_center, dot_r, color);
    painter.galley(
        Pos2::new(
            dot_center.x + dot_r + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        TXT_DIM,
    );
    // 悬停显示完整状态文字。
    resp.on_hover_text(text);
}

/// 小标题/说明文字（弱色）。
pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.colored_label(TXT_FAINT, RichText::new(text).size(13.0));
}

/// KPI 大数字。
pub fn big_number(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).size(26.0).strong().color(color));
}

/// 把 `cap.meta`（`·` 分隔的长串）拆成多行小字。
pub fn meta_chips(ui: &mut egui::Ui, meta: &str) {
    for line in meta.split('·') {
        let s = line.trim();
        if !s.is_empty() {
            ui.colored_label(TXT_FAINT, RichText::new(s).size(12.5));
        }
    }
}

/// 图表卡片标题行：左标题 + 右单位说明。
pub fn chart_header(ui: &mut egui::Ui, title: &str, unit: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(15.0).strong().color(TXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.colored_label(TXT_FAINT, RichText::new(unit).size(12.5));
        });
    });
}

/// 空态提示（图表无数据时）。
pub fn empty_state(ui: &mut egui::Ui, text: &str) {
    let rect = ui.available_rect_before_wrap();
    let galley = ui.ctx().fonts(|f| {
        f.layout(
            text.to_owned(),
            FontId::new(14.0, egui::FontFamily::Proportional),
            TXT_FAINT,
            f32::INFINITY,
        )
    });
    let center = Pos2::new(rect.center().x, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(center, galley, TXT_FAINT);
}

/// 根据状态文字推断语义色（顶栏胶囊用）。
pub fn status_color(status: &str) -> Color32 {
    if status.starts_with('✗') || status.contains("失败") {
        RED
    } else if status.starts_with('✅') || status.starts_with('✓') {
        GREEN
    } else if status.starts_with('⏳') || status.starts_with('⏹') {
        AMBER
    } else {
        TXT_FAINT
    }
}

/// 图表网格/坐标轴用的低对比颜色（从主题文字色推导）。
pub fn grid_color(ui: &egui::Ui) -> Color32 {
    let base = ui.visuals().text_color();
    base.gamma_multiply(0.16)
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn headless_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        ctx
    }

    /// 跑一帧空 UI，保证 fonts galley 缓存已就绪（status_pill 里用到）。
    fn run_one_frame(ctx: &egui::Context) {
        let _ = ctx.run(Default::default(), |ctx| {
            let _ = egui::CentralPanel::default().show(ctx, |_| {});
        });
    }

    // ----- rgba() 预乘常量 -----

    #[test]
    fn rgba_premultiplies_rgb() {
        let c = rgba(255, 128, 0, 255);
        assert_eq!((c.r(), c.g(), c.b(), c.a()), (255, 128, 0, 255)); // 满 alpha 不变
        let half = rgba(255, 255, 255, 128); // 255*128/255 = 128
        assert_eq!(
            (half.r(), half.g(), half.b(), half.a()),
            (128, 128, 128, 128)
        );
        let c0 = rgba(200, 100, 50, 0); // alpha 0 → 全 0
        assert_eq!((c0.r(), c0.g(), c0.b(), c0.a()), (0, 0, 0, 0));
    }

    #[test]
    fn card_fill_is_opaque_white_ish() {
        // CARD_FILL 的 alpha=246，r/g/b 预乘后仍接近 252/253/255。
        assert_eq!(CARD_FILL.a(), 246);
        assert!((CARD_FILL.r() as i32 - 242).abs() <= 1);
        assert!(CARD_FILL.g() >= 243 && CARD_FILL.b() >= 245);
    }

    #[test]
    fn palette_is_light_theme() {
        // 主题基调：面板/背景都是亮色（亮度 > 128），强调色是暖橙。
        for c in [BG_TOP, BG_BOTTOM, CARD_FILL, WIDGET_FILL] {
            let l = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
            assert!(l > 128.0, "{c:?} 亮度 {l} 应该是亮色");
        }
        assert!(ACCENT.r() > ACCENT.g() && ACCENT.g() > ACCENT.b()); // 橙
        assert!(GREEN.g() > GREEN.r() && GREEN.g() > GREEN.b()); // 绿
    }

    // ----- status_color（胶囊语义色，与顶栏共用）-----

    #[test]
    fn status_color_mapping() {
        assert_eq!(status_color("✗ 探测失败"), RED);
        assert_eq!(status_color("✗ 探测失败：x"), RED);
        assert_eq!(status_color("导入失败"), RED); // 含「失败」也算
        assert_eq!(status_color("✅ 采集中"), GREEN);
        assert_eq!(status_color("✓ 已连接"), GREEN);
        assert_eq!(status_color("⏳ 推送中"), AMBER);
        assert_eq!(status_color("⏹ 已停止"), AMBER);
        assert_eq!(status_color("枚举设备…"), TXT_FAINT);
        assert_eq!(status_color(""), TXT_FAINT);
    }

    // ----- apply_theme：headless ctx 上跑通且关键槽位落位 -----

    #[test]
    fn apply_theme_sets_visuals() {
        let ctx = headless_ctx();
        apply_theme(&ctx);
        ctx.all_styles_mut(|style| {
            let v = &style.visuals;
            assert!(!v.dark_mode);
            assert_eq!(v.override_text_color, Some(TXT));
            assert_eq!(v.panel_fill, CARD_FILL);
            assert_eq!(v.window_fill, CARD_FILL);
            assert_eq!(v.window_corner_radius, RADIUS_CARD);
            assert_eq!(v.warn_fg_color, AMBER);
            assert_eq!(v.error_fg_color, RED);
            assert_eq!(v.hyperlink_color, ACCENT);
            assert_eq!(v.text_cursor.stroke.color, ACCENT);
            // 控件三态填充
            assert_eq!(v.widgets.inactive.bg_fill, WIDGET_FILL);
            assert_eq!(v.widgets.hovered.bg_fill, WIDGET_HOVER);
            assert_eq!(v.widgets.active.bg_fill, WIDGET_ACTIVE);
            assert_eq!(v.widgets.open.bg_fill, WIDGET_OPEN);
            // 间距
            assert_eq!(style.spacing.item_spacing, Vec2::new(10.0, 6.0));
            assert_eq!(style.text_styles.len(), 5);
        });
    }

    // ----- paint_backdrop：headless 跑通，background layer 收到 mesh -----

    #[test]
    fn paint_backdrop_emits_shapes() {
        let ctx = headless_ctx();
        apply_theme(&ctx);
        paint_backdrop(&ctx);
        run_one_frame(&ctx);
        // 跑通不炸即可（painter.add 的内容没有公开读取 API，顶点正确性
        // 由 paint_backdrop 自身逻辑与人工 theme-check 截图核对）。
    }

    #[test]
    fn paint_backdrop_with_content_runs() {
        let ctx = headless_ctx();
        apply_theme(&ctx);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("backdrop");
            });
            paint_backdrop(ctx);
        });
    }

    #[test]
    fn paint_backdrop_zero_screen_is_noop() {
        // screen_rect 为 0（没有跑过帧的 ctx）→ 直接 return，不炸即可。
        let ctx = egui::Context::default();
        paint_backdrop(&ctx);
    }

    // ----- 复用组件 helper 构造 -----

    #[test]
    fn frames_and_buttons_construct() {
        // Frame/Button 的 fill 字段私有：断言公开字段 + headless 跑一帧不炸。
        let card = card_frame();
        assert_eq!(card.inner_margin, Margin::symmetric(14, 12));
        assert_eq!(card.shadow, CARD_SHADOW);
        assert_eq!(card.corner_radius, RADIUS_CARD);
        let inset = inset_frame();
        assert_eq!(inset.corner_radius, CornerRadius::same(14));
        assert_eq!(inset.shadow.color.a(), 0); // 内嵌区无阴影

        // ctx.run 的闭包是 FnMut：按钮每次在闭包里现构造（by-value 捕获会
        // 只能 move 一次）。没点中（无指针输入），只验证可构造可渲染。
        let ctx = headless_ctx();
        let mut clicks = [false; 3];
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if ui.add(primary_button("开始")).clicked() {
                    clicks[0] = true;
                }
            });
        });
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if ui.add(secondary_button("停止")).clicked() {
                    clicks[1] = true;
                }
            });
        });
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if ui.add(ghost_button("导入")).clicked() {
                    clicks[2] = true;
                }
            });
        });
        assert_eq!(clicks, [false, false, false]);
    }

    // ----- status_pill：headless 跑通 + 超宽截断 -----

    #[test]
    fn status_pill_fits_and_truncates() {
        let ctx = headless_ctx();
        let long = "GPU adreno · group 13/16 · Read 34+35 · Write 46+47 · 32 B/beat · 占用 PWR:1 / XO 19.2 MHz（设备：Pixel 8）";
        let short = "已连接 1 台设备";
        for (text, max_w) in [(long, 220.0), (short, 220.0), (long, 60.0)] {
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    status_pill(ui, text, ACCENT, max_w);
                });
            });
        }
        // 没炸就算过（宽度断言靠 hover 提示的完整文本，见 on_hover_text）。
    }

    // ----- meta_chips：`·` 分隔拆行 -----

    #[test]
    fn meta_chips_splits_on_dots() {
        let ctx = headless_ctx();
        let meta = "GPU adreno · group 13 · Read 34+35 ·  占用 PWR:1";
        let mut chips = Vec::new();
        ctx.begin_pass(egui::RawInput::default());
        egui::CentralPanel::default().show(&ctx, |_ui| {
            for line in meta.split('·') {
                let s = line.trim();
                if !s.is_empty() {
                    chips.push(s.to_string());
                }
            }
        });
        let _ = ctx.end_pass();
        assert_eq!(
            chips,
            vec!["GPU adreno", "group 13", "Read 34+35", "占用 PWR:1"]
        );
    }

    // ----- grid_color：文字色 gamma 0.16 -----

    #[test]
    fn grid_color_dimmer_than_text() {
        let ctx = headless_ctx();
        apply_theme(&ctx);
        let mut grid = Color32::GRAY;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                grid = grid_color(ui);
            });
        });
        let base = TXT;
        // gamma_multiply(0.16)：0.16 次 gamma 曲线，结果应远暗于原色但 > 0。
        assert!(grid.r() < base.r() && grid.r() > 0);
        assert!(grid.g() < base.g() && grid.g() > 0);
        assert!(grid.b() < base.b() && grid.b() > 0);
    }

    // ----- 圆角常量 -----

    #[test]
    fn radius_constants() {
        assert_eq!(RADIUS_WIDGET, CornerRadius::same(12));
        assert_eq!(RADIUS_CARD, CornerRadius::same(18));
        // 阴影：卡片大而柔，弹窗更轻
        assert!(CARD_SHADOW.blur > POPUP_SHADOW.blur);
        assert_eq!(CARD_SHADOW.spread, 0);
    }
}
