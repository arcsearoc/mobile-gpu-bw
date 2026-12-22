#!/usr/bin/env python3
"""mobile_gpu_bw — 主界面展示图（app-preview.png）。

按 rust-gpu-bw/src/main.rs 的真实布局 1:1 复刻：
  顶栏（标题 + 设备数 + 刷新 + 状态）
  左侧栏 280px（设备下拉 / 按钮 / 包名候选绿色高亮 / 采样间隔 / 导出导入 / meta / 日志）
  中央：GPU 占用大数字 + 30s sparkline 窄条 → meta 行 → 读写合并粉橙大图
配色同 egui dark + 界面曲线：绿=占用、粉=读、橙=写。
"""
import math, random
from PIL import Image, ImageDraw, ImageFont

S = 2  # supersample
W, H = 1080 * S, 720 * S

# ---- egui dark 配色 ----
BG        = (0x1B, 0x1E, 0x23)   # panel bg
PANEL     = (0x24, 0x28, 0x2E)   # frame group
PANEL_HI  = (0x2A, 0x2F, 0x36)
STROKE    = (0x45, 0x4A, 0x52)
GRID      = (0x31, 0x36, 0x3D)
TXT       = (0xC8, 0xCC, 0xD2)
TXT_DIM   = (0x8A, 0x90, 0x99)
GREEN     = (80, 220, 160)
PINK      = (240, 120, 170)
ORANGE    = (245, 190, 80)
SEL_BG    = (0x37, 0x3D, 0x46)

F_ZH = "/System/Library/Fonts/STHeiti Light.ttc"
F_MONO = "/System/Library/Fonts/Menlo.ttc"

def zh(sz): return ImageFont.truetype(F_ZH, sz * S, index=1)   # face1 = Heiti SC
def mono(sz): return ImageFont.truetype(F_MONO, sz * S)

img = Image.new("RGB", (W, H), BG)
d = ImageDraw.Draw(img)

# ================= 顶栏 =================
TOP = 40 * S
d.rectangle([0, 0, W, TOP], fill=PANEL)
d.line([0, TOP, W, TOP], fill=STROKE, width=S)
x = 16 * S
d.text((x, 11 * S), "GPU Bandwidth", font=zh(18), fill=TXT); x += d.textlength("GPU Bandwidth", font=zh(18)) + 14 * S
d.line([x, 12 * S, x, 28 * S], fill=STROKE, width=S); x += 14 * S
d.text((x, 13 * S), "1 台设备", font=zh(15), fill=TXT); x += d.textlength("1 台设备", font=zh(15)) + 12 * S
# 刷新按钮
bw = d.textlength("🔄 刷新设备", font=zh(15)) + 20 * S
d.rounded_rectangle([x, 7 * S, x + bw, 33 * S], radius=4 * S, fill=PANEL_HI, outline=STROKE)
d.text((x + 10 * S, 12 * S), "刷新设备", font=zh(15), fill=TXT)
# 右侧状态
status = "✓ 采集中（1000 ms）· com.ab.projectq 已在运行"
d.text((W - 16 * S - d.textlength(status, font=zh(15)), 13 * S), status, font=zh(15), fill=TXT)

# ================= 侧栏 =================
SIDE = 280 * S
d.rectangle([0, TOP, SIDE, H], fill=PANEL)
d.line([SIDE, TOP, SIDE, H], fill=STROKE, width=S)
sx = 16 * S
sy = TOP + 14 * S

def label(txt, y, f=None, color=TXT):
    d.text((sx, y), txt, font=f or zh(15), fill=color)
    return y

def combo(y, txt, w=248*S, h=30*S):
    d.rounded_rectangle([sx, y, sx + w, y + h], radius=4 * S, fill=PANEL_HI, outline=STROKE)
    d.text((sx + 10 * S, y + (h - 15 * S) // 2 - 2 * S), txt, font=zh(15), fill=TXT)
    # 下拉箭头
    ax = sx + w - 16 * S; ay = y + h // 2
    d.polygon([(ax - 4 * S, ay - 2 * S), (ax + 4 * S, ay - 2 * S), (ax, ay + 3 * S)], fill=TXT_DIM)
    return y + h

def button(y, txt, w=None):
    f = zh(15)
    bw = w or (d.textlength(txt, font=f) + 22 * S)
    d.rounded_rectangle([sx, y, sx + bw, y + 30 * S], radius=4 * S, fill=PANEL_HI, outline=STROKE)
    d.text((sx + 11 * S, y + 6 * S), txt, font=f, fill=TXT)
    return bw

d.text((sx, sy), "准备采集", font=zh(17), fill=TXT); sy += 34 * S
sy = combo(sy, "8731fd80 · GM1910") + 10 * S
b1 = button(sy, "刷新"); b2w = d.textlength("一键读取", font=zh(15)) + 22 * S
d.rounded_rectangle([sx + b1 + 8 * S, sy, sx + b1 + 8 * S + b2w, sy + 30 * S], radius=4 * S, fill=PANEL_HI, outline=STROKE)
d.text((sx + b1 + 8 * S + 11 * S, sy + 6 * S), "一键读取", font=zh(15), fill=TXT)
sy += 30 * S + 14 * S

# 包名区（下拉展开态，绿色高亮运行中应用）
d.text((sx, sy), "包名（选中即后台起采集）", font=zh(15), fill=TXT); sy += 26 * S
sy = combo(sy, "com.ab.projectq") + 6 * S
pkgs = [
    ("com.ab.projectq", True), ("com.tencent.mm", True), ("com.smile.gifmaker", False),
    ("com.miHoYo.Genshin", False), ("com.netease.cloudmusic", False),
    ("com.ss.android.ugc.aweme", True), ("com.qiyi.video", False),
]
pkgs = [("com.ab.projectq", True), ("com.ss.android.ugc.aweme", True), ("com.tencent.mm", True),
        ("com.miHoYo.GenshinImpact", False), ("com.smile.gifmaker", False),
        ("com.netease.cloudmusic", False), ("com.qiyi.video", False)]
for i, (p, run) in enumerate(pkgs):
    yy = sy + i * 27 * S
    if p == "com.ab.projectq":
        d.rectangle([sx, yy, sx + 248 * S, yy + 27 * S], fill=SEL_BG)
    col = GREEN if run else TXT_DIM
    fnt = zh(15)
    d.text((sx + 10 * S, yy + 4 * S), p, font=fnt, fill=col)
sy += len(pkgs) * 27 * S + 12 * S

d.text((sx, sy), "采样间隔", font=zh(15), fill=TXT); sy += 26 * S
sy = combo(sy, "1000") + 14 * S
# 停止 / 清空
b1 = button(sy, "停止"); 
d.rounded_rectangle([sx + b1 + 8 * S, sy, sx + b1 + 8 * S + d.textlength("清空", font=zh(15)) + 22 * S, sy + 30 * S], radius=4 * S, fill=PANEL_HI, outline=STROKE)
d.text((sx + b1 + 8 * S + 11 * S, sy + 6 * S), "清空", font=zh(15), fill=TXT)
sy += 30 * S + 8 * S
b1 = button(sy, "导出 JSON")
d.rounded_rectangle([sx + b1 + 8 * S, sy, sx + b1 + 8 * S + d.textlength("导入 JSON", font=zh(15)) + 22 * S, sy + 30 * S], radius=4 * S, fill=PANEL_HI, outline=STROKE)
d.text((sx + b1 + 8 * S + 11 * S, sy + 6 * S), "导入 JSON", font=zh(15), fill=TXT)
sy += 30 * S + 14 * S

# meta（两行小字）
d.line([sx, sy, SIDE - 16 * S, sy], fill=STROKE, width=S); sy += 12 * S
meta = "GPU adreno · group 13/16 · Read 34+35 · Write 46+47 · 32 B/beat · 占用 PWR:1 / XO 19.2 MHz（设备：adreno）"
fm = zh(13)
# 手动折行
line, lines = "", []
for ch in meta:
    if d.textlength(line + ch, font=fm) > SIDE - 32 * S:
        lines.append(line); line = ch
    else:
        line += ch
lines.append(line)
for l in lines[:3]:
    d.text((sx, sy), l, font=fm, fill=TXT_DIM); sy += 19 * S
sy += 8 * S

d.line([sx, sy, SIDE - 16 * S, sy], fill=STROKE, width=S); sy += 12 * S
d.text((sx, sy), "日志", font=zh(17), fill=TXT); sy += 30 * S
for l in ["✓ 开始采集（间隔 1000 ms）", "gpu_hwc 已推送（md5 6254c707…）"]:
    d.text((sx, sy), l, font=zh(13), fill=TXT_DIM); sy += 20 * S

# ================= 中央 =================
CX = SIDE + 16 * S
CW = W - CX - 16 * S
cy = TOP + 14 * S

# ---- 占用 Frame group ----
FRAME_H = 92 * S
d.rounded_rectangle([CX, cy, CX + CW, cy + FRAME_H], radius=6 * S, fill=PANEL, outline=STROKE)
# 左：大数字
d.text((CX + 14 * S, cy + 10 * S), "GPU 占用", font=zh(13), fill=TXT_DIM)
d.text((CX + 14 * S, cy + 28 * S), "26.2%", font=zh(24), fill=GREEN)
d.text((CX + 14 * S, cy + 64 * S), "均值 26.1% · 峰值 26.4%", font=zh(11), fill=TXT_DIM)
# 右：sparkline（Y 0-100）
SPX0 = CX + 130 * S; SPX1 = CX + CW - 14 * S
SPY0 = cy + 12 * S; SPY1 = cy + FRAME_H - 12 * S
d.rectangle([SPX0, SPY0, SPX1, SPY1], outline=GRID)
random.seed(42)
N = 300
pts = []
base = 26.0
for i in range(N):
    t = i / N
    v = base + 4.5 * math.sin(t * 9.0) + 2.5 * math.sin(t * 23.0 + 1.3) + random.uniform(-1.2, 1.2)
    if 0.42 < t < 0.47: v += 18  # 一次小尖峰
    pts.append((SPX0 + (SPX1 - SPX0) * t, SPY1 - (SPY1 - SPY0) * max(0, min(100, v)) / 100.0))
d.line(pts, fill=GREEN, width=int(1.5 * S), joint="curve")
cy += FRAME_H + 8 * S

# ---- meta 行 ----
d.text((CX, cy), "GPU adreno · group 13/16 · Read 34+35 · Write 46+47 · 32 B/beat · 占用 PWR:1 / XO 19.2 MHz（设备：adreno）", font=zh(11), fill=TXT_DIM)
cy += 22 * S

# ---- 读写大图 ----
PX0, PY0 = CX, cy
PX1, PY1 = CX + CW, H - 30 * S
YAXIS_W = 46 * S   # Y 刻度标签区
PXX0 = PX0 + YAXIS_W

# 网格 + Y 刻度（0–350 MB/s）
ymin, ymax = 0.0, 350.0
for v in range(0, 351, 50):
    yy = PY1 - (PY1 - PY0) * (v - ymin) / (ymax - ymin)
    d.line([PXX0, yy, PX1, yy], fill=GRID)
    s = str(v)
    d.text((PXX0 - 8 * S - d.textlength(s, font=zh(12)), yy - 8 * S), s, font=zh(12), fill=TXT_DIM)
# X 刻度（时间 s）
for ts in range(0, 61, 10):
    xx = PXX0 + (PX1 - PXX0) * ts / 60.0
    d.line([xx, PY0, xx, PY1], fill=GRID)
    s = f"{ts}s"
    d.text((xx - d.textlength(s, font=zh(12)) / 2, PY1 + 6 * S), s, font=zh(12), fill=TXT_DIM)

random.seed(7)
def series(scale, phase):
    out = []
    for i in range(N):
        t = i / N
        v = scale * (0.55 + 0.30 * math.sin(t * 7.0 + phase) + 0.18 * math.sin(t * 19.0 + phase * 2) + random.uniform(-0.06, 0.06))
        if 0.42 < t < 0.50: v += scale * 0.35   # 与占用尖峰同步的带宽突刺
        out.append((PXX0 + (PX1 - PXX0) * t, PY1 - (PY1 - PY0) * max(0, min(ymax, v)) / ymax))
    return out

read_s = series(280.0, 0.4)
write_s = series(190.0, 2.1)
d.line(write_s, fill=ORANGE, width=int(1.6 * S), joint="curve")
d.line(read_s, fill=PINK, width=int(1.6 * S), joint="curve")

# 图例（左上角）
lg_x, lg_y = PXX0 + 12 * S, PY0 + 10 * S
for name, col in [("读取 MB/s", PINK), ("写入 MB/s", ORANGE)]:
    d.rounded_rectangle([lg_x, lg_y, lg_x + 118 * S, lg_y + 54 * S], radius=4 * S, fill=PANEL, outline=STROKE)
    for j, (nm, c) in enumerate([("读取 MB/s", PINK), ("写入 MB/s", ORANGE)]):
        yy = lg_y + (8 + j * 20) * S
        d.ellipse([lg_x + 8 * S, yy + 3 * S, lg_x + 16 * S, yy + 11 * S], fill=c)
        d.text((lg_x + 22 * S, yy - 2 * S), nm, font=zh(13), fill=TXT)

# ---- 缩回 1x ----
img = img.resize((W // S, H // S), Image.LANCZOS)
out = "/Users/xiaohei/Documents/GitHub/GPUBandWidth/rust-gpu-bw/dist/app-preview.png"
img.save(out)
print("saved", out, img.size)