// gen_logo.rs — 纯代码生成 mobile_gpu_bw logo（无第三方依赖，手写 PNG）。
// 用法: cargo run --manifest-path scripts/gen-logo/Cargo.toml  （或 rustc 直接编）
// 图案: 深色圆角底 + GPU 芯片轮廓(引脚) + 三条带宽波形(绿/粉/橙,同 egui 界面配色)。
use std::fs;
use std::io::Write;

const BG: (u8, u8, u8) = (0x1b, 0x1e, 0x23); // egui 深色面板底
const CHIP: (u8, u8, u8) = (0x3a, 0x40, 0x4a); // 芯片边框
const DIE: (u8, u8, u8) = (0x26, 0x2b, 0x33); // 芯片内核底
const GREEN: (u8, u8, u8) = (80, 220, 160); // busy 曲线色
const PINK: (u8, u8, u8) = (240, 120, 170); // read 曲线色
const ORANGE: (u8, u8, u8) = (245, 190, 80); // write 曲线色

fn render(size: u32) -> Vec<u8> {
    let s = size as f64;
    let mut img = vec![0u8; (size * size * 4) as usize];
    let px = |img: &mut Vec<u8>, x: i64, y: i64, c: (u8, u8, u8), a: f64| {
        if x < 0 || y < 0 || (x as u32) >= size || (y as u32) >= size { return; }
        let i = ((y as u32 * size + x as u32) * 4) as usize;
        // 简单 alpha 混合（a: 0..1）
        img[i] = (img[i] as f64 * (1.0 - a) + c.0 as f64 * a) as u8;
        img[i + 1] = (img[i + 1] as f64 * (1.0 - a) + c.1 as f64 * a) as u8;
        img[i + 2] = (img[i + 2] as f64 * (1.0 - a) + c.2 as f64 * a) as u8;
        img[i + 3] = 255;
    };

    // 圆角矩形底（占满画布，圆角 18%）
    let r = s * 0.18;
    for y in 0..size as i64 {
        for x in 0..size as i64 {
            let fx = x as f64 + 0.5;
            let fy = y as f64 + 0.5;
            // SDF 圆角矩形
            let cx = s / 2.0;
            let dx = (fx - cx).abs() - (cx - r);
            let dy = (fy - cx).abs() - (cx - r);
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.min(0.0).max(dy.min(0.0)) - r;
            let a = (-d / 1.5).clamp(0.0, 1.0); // 边缘抗锯齿
            px(&mut img, x, y, BG, a);
        }
    }

    // GPU 芯片：外框 + 内核 + 上下左右引脚
    let chip = (s * 0.30, s * 0.30, s * 0.70, s * 0.70); // x0,y0,x1,y1
    let bw = s * 0.02; // 边框宽
    let pin_w = s * 0.045;
    let pin_h = s * 0.06;
    for i in 0..5 {
        let t = (i as f64 + 0.5) / 5.0;
        let pc = chip.0 + (chip.2 - chip.0) * t;
        // 上引脚
        for dy in 0..(pin_h * s / s) as i64 {
            for dx in -(pin_w / 2.0) as i64..(pin_w / 2.0) as i64 {
                px(&mut img, pc as i64 + dx, (chip.1 - pin_h) as i64 + dy, CHIP, 1.0);
            }
        }
        // 下引脚
        for dy in 0..pin_h as i64 {
            for dx in -(pin_w / 2.0) as i64..(pin_w / 2.0) as i64 {
                px(&mut img, pc as i64 + dx, chip.3 as i64 + dy - 1, CHIP, 1.0);
            }
        }
    }
    // 外框（四条边）
    for y in chip.1 as i64..chip.3 as i64 {
        for x in chip.0 as i64..chip.2 as i64 {
            let edge = (x - chip.0 as i64) < (bw as i64)
                || (chip.2 as i64 - x) <= (bw as i64)
                || (y - chip.1 as i64) < (bw as i64)
                || (chip.3 as i64 - y) <= (bw as i64);
            if edge { px(&mut img, x, y, CHIP, 1.0); }
        }
    }
    // 内核底
    for y in chip.1 as i64..chip.3 as i64 {
        for x in chip.0 as i64..chip.2 as i64 {
            px(&mut img, x, y, DIE, 0.55);
        }
    }

    // 三条带宽波形（正弦叠加，画在内核区域）
    let wave = |img: &mut Vec<u8>, color: (u8, u8, u8), phase: f64, amp: f64, ybase: f64| {
        let x0 = chip.0 + bw * 2.0;
        let x1 = chip.2 - bw * 2.0;
        for x in x0 as i64..x1 as i64 {
            let t = (x as f64 - x0) / (x1 - x0);
            let y = ybase + amp * ((t * 4.0 * std::f64::consts::PI + phase).sin())
                + amp * 0.35 * ((t * 9.0 * std::f64::consts::PI + phase * 1.7).sin());
            let thick = s * 0.018;
            for dy in -thick as i64..=thick as i64 {
                let a = 1.0 - (dy as f64 / thick).abs();
                px(img, x, y as i64 + dy, color, a.clamp(0.0, 1.0));
            }
        }
    };
    wave(&mut img, GREEN, 0.0, s * 0.035, s * 0.42);
    wave(&mut img, PINK, 2.1, s * 0.030, s * 0.50);
    wave(&mut img, ORANGE, 4.2, s * 0.030, s * 0.58);

    img
}

/// 最小 PNG 编码器（RGB，无压缩过滤，store filter 0）。
fn png(size: u32, rgba: &[u8]) -> Vec<u8> {
    fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&(data.len() as u32).to_be_bytes());
        v.extend_from_slice(tag);
        v.extend_from_slice(data);
        let mut crc = vec![0u8; 4];
        // CRC32 (IEEE)
        let mut table = [0u32; 256];
        for i in 0..256 {
            let mut c = i as u32;
            for _ in 0..8 { c = if c & 1 != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 }; }
            table[i] = c;
        }
        let mut crcv = 0xffffffffu32;
        for b in tag.iter().chain(data.iter()) {
            crcv = table[((crcv ^ *b as u32) & 0xff) as usize] ^ (crcv >> 8);
        }
        crc.copy_from_slice(&(!crcv).to_be_bytes());
        v.extend_from_slice(&crc);
        v
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    // IHDR
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.extend_from_slice(&[0, 0, 0, 0]);
    out.append(&mut chunk(b"IHDR", &ihdr));
    // IDAT: zlib store（每行 filter 0 + raw bytes，无压缩）
    let mut raw = Vec::new();
    for y in 0..size {
        raw.push(0u8); // filter none
        raw.extend_from_slice(&rgba[(y * size * 4) as usize..((y + 1) * size * 4) as usize]);
    }
    let mut z = Vec::new();
    z.extend_from_slice(&[0x78, 0x01]); // zlib header (fastest)
    // store blocks ≤ 65535
    let mut off = 0;
    while off < raw.len() {
        let n = (raw.len() - off).min(65535);
        let final_block = off + n >= raw.len();
        z.push(if final_block { 1 } else { 0 });
        z.extend_from_slice(&(n as u16).to_le_bytes());
        z.extend_from_slice(&(!(n as u16)).to_le_bytes());
        z.extend_from_slice(&raw[off..off + n]);
        off += n;
    }
    // adler32
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for byte in &raw {
        a = (a + *byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&(b << 16 | a).to_be_bytes());
    out.append(&mut chunk(b"IDAT", &z));
    // IEND
    out.append(&mut chunk(b"IEND", &[]));
    out
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "assets/icons".into());
    fs::create_dir_all(&dir).unwrap();
    for size in [16u32, 32, 64, 128, 256, 512, 1024] {
        let rgba = render(size);
        let path = format!("{dir}/logo-{size}.png");
        let mut f = fs::File::create(&path).unwrap();
        f.write_all(&png(size, &rgba)).unwrap();
        println!("✅ {path}");
    }
}