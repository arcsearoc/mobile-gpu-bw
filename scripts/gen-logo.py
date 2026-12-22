#!/usr/bin/env python3
"""mobile_gpu_bw logo — Pillow 版（标准 PNG，Preview/Finder 兼容）。

图案与 scripts/gen-logo.rs 相同：深色圆角底 + GPU 芯片(引脚) + 三条带宽波形。
配色同 egui 界面曲线：绿=占用率、粉=读、橙=写。
"""
import math
from PIL import Image, ImageDraw

BG = (0x1B, 0x1E, 0x23, 255)      # egui 深色面板底
CHIP = (0x3A, 0x40, 0x4A, 255)    # 芯片边框/引脚
DIE = (0x26, 0x2B, 0x33, 255)     # 内核底
GREEN = (80, 220, 160, 255)       # busy
PINK = (240, 120, 170, 255)       # read
ORANGE = (245, 190, 80, 255)      # write

S = 1024  # 超采样基准，最后 LANCZOS 缩小


def render(size: int) -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    # 圆角矩形底（18% 圆角）
    r = int(S * 0.18)
    d.rounded_rectangle([0, 0, S - 1, S - 1], radius=r, fill=BG)

    # GPU 芯片区域
    x0, y0, x1, y1 = S * 0.30, S * 0.30, S * 0.70, S * 0.70
    bw = S * 0.02          # 边框宽
    pin_w, pin_h = S * 0.045, S * 0.06

    # 上/下引脚（各 5 根）
    for i in range(5):
        t = (i + 0.5) / 5.0
        pc = x0 + (x1 - x0) * t
        hw = pin_w / 2
        d.rectangle([pc - hw, y0 - pin_h, pc + hw, y0], fill=CHIP)          # 上
        d.rectangle([pc - hw, y1, pc + hw, y1 + pin_h], fill=CHIP)          # 下

    # 内核底（先画，再压边框）
    d.rectangle([x0, y0, x1, y1], fill=DIE)
    # 外框
    d.rectangle([x0, y0, x1, y1], outline=CHIP, width=max(2, int(bw)))

    # 三条带宽波形（正弦叠加）
    wx0, wx1 = x0 + bw * 3, x1 - bw * 3
    for color, phase, amp, ybase in [
        (GREEN, 0.0, S * 0.035, S * 0.42),
        (PINK, 2.1, S * 0.030, S * 0.50),
        (ORANGE, 4.2, S * 0.030, S * 0.58),
    ]:
        pts = []
        steps = 200
        for k in range(steps + 1):
            t = k / steps
            x = wx0 + (wx1 - wx0) * t
            y = ybase + amp * math.sin(t * 4 * math.pi + phase) \
                  + amp * 0.35 * math.sin(t * 9 * math.pi + phase * 1.7)
            pts.append((x, y))
        d.line(pts, fill=color, width=max(2, int(S * 0.018)), joint="curve")

    return img.resize((size, size), Image.LANCZOS)


if __name__ == "__main__":
    import os
    out = os.path.join(os.path.dirname(__file__), "..", "assets", "logo")
    os.makedirs(out, exist_ok=True)
    for size in (16, 32, 64, 128, 256, 512, 1024):
        p = os.path.join(out, f"logo-{size}.png")
        render(size).save(p, "PNG", optimize=True)
        print(f"✅ {p}")