"""生成远程串流控制台 Windows 11 Fluent 2 风格几何分层应用图标。

设计语言：Microsoft Fluent Design System 2（对齐 Windows 11 设置 / Phone Link / PowerToys）
- 透明画布直接承载物理分层硬件剪影，彻底摒弃黑底圆角方框、发光晕染与星芒
- 后层：沉稳石板蓝桌面主机显示器（含温和斜向材质折面与极简支架）
- 前层：右下角叠放的 Fluent 晴空蓝手持终端（带克制接触投影与居中圆角串流播放三角）
- 在深色（#202020）与浅色（#f3f3f3）Windows 11 任务栏/桌面上均具备清晰辨识度
- icon.ico 严格输出 16/32/48px 标准 32bpp BMP(DIB) + 256px PNG，防止桌面图标变白

用法：python -I tools/gen_icons.py
"""
from __future__ import annotations

import io
import math
import struct
import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "src-tauri" / "icons"
PUBLIC = ROOT / "public"


def make_linear_gradient(
    size: int,
    c0: tuple[int, int, int],
    c1: tuple[int, int, int],
    x0: float = 0.0,
    y0: float = 0.0,
    x1: float = 1.0,
    y1: float = 1.0,
) -> Image.Image:
    """生成平滑线性渐变 RGB 图（先在 128 级计算后双线性放大，速度快且零色带）。"""
    g = 128
    base = Image.new("RGB", (g, g))
    px = base.load()
    dx = x1 - x0
    dy = y1 - y0
    denom = dx * dx + dy * dy
    if denom < 1e-6:
        denom = 1.0
    for iy in range(g):
        ny = iy / (g - 1)
        for ix in range(g):
            nx = ix / (g - 1)
            t = ((nx - x0) * dx + (ny - y0) * dy) / denom
            t = 0.0 if t < 0.0 else (1.0 if t > 1.0 else t)
            px[ix, iy] = (
                int(round(c0[0] + (c1[0] - c0[0]) * t)),
                int(round(c0[1] + (c1[1] - c0[1]) * t)),
                int(round(c0[2] + (c1[2] - c0[2]) * t)),
            )
    return base.resize((size, size), Image.BICUBIC)


def paste_masked(dst: Image.Image, fill_rgb: Image.Image | tuple[int, int, int], mask: Image.Image, opacity: float = 1.0) -> None:
    if opacity < 1.0:
        mask = mask.point(lambda a: int(round(a * opacity)))
    if isinstance(fill_rgb, tuple):
        layer = Image.new("RGBA", dst.size, (*fill_rgb, 255))
    else:
        layer = fill_rgb.convert("RGBA")
    layer.putalpha(mask)
    dst.alpha_composite(layer)


def rounded_rect_mask(size: int, box: tuple[float, float, float, float], radius: float) -> Image.Image:
    m = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(m)
    x0, y0, x1, y1 = [round(v * size) for v in box]
    r = max(1, round(radius * size))
    d.rounded_rectangle([x0, y0, x1, y1], radius=r, fill=255)
    return m


def rounded_triangle_mask(
    size: int,
    pts: list[tuple[float, float]],
    corner_r: float,
) -> Image.Image:
    """绘制圆角三角形蒙版（用内缩多边形 + 顶角圆盘 + 粗边组合，几何精准干净）。"""
    m = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(m)
    abs_pts = [(p[0] * size, p[1] * size) for p in pts]
    r = max(1.0, corner_r * size)

    # 计算内缩顶点（沿着角平分线向内缩，保证圆角外切原始三角形）
    inset_pts: list[tuple[float, float]] = []
    n = len(abs_pts)
    for i in range(n):
        p_prev = abs_pts[(i - 1) % n]
        p_curr = abs_pts[i]
        p_next = abs_pts[(i + 1) % n]
        v1 = (p_prev[0] - p_curr[0], p_prev[1] - p_curr[1])
        v2 = (p_next[0] - p_curr[0], p_next[1] - p_curr[1])
        l1 = math.hypot(*v1)
        l2 = math.hypot(*v2)
        u1 = (v1[0] / l1, v1[1] / l1)
        u2 = (v2[0] / l2, v2[1] / l2)
        bis = (u1[0] + u2[0], u1[1] + u2[1])
        lb = math.hypot(*bis)
        cos_a = max(-0.99, min(0.99, u1[0] * u2[0] + u1[1] * u2[1]))
        sin_half = math.sqrt(max(0.01, (1.0 - cos_a) * 0.5))
        dist = r / sin_half
        inset_pts.append((p_curr[0] + bis[0] / lb * dist, p_curr[1] + bis[1] / lb * dist))

    # 绘制圆角多边形：中心三角形 + 三个圆角圆 + 三条圆角连接四边形
    d.polygon(inset_pts, fill=255)
    for cx, cy in inset_pts:
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=255)
    for i in range(n):
        a = inset_pts[i]
        b = inset_pts[(i + 1) % n]
        ex, ey = b[0] - a[0], b[1] - a[1]
        el = math.hypot(ex, ey)
        if el < 1e-4:
            continue
        nx, ny = -ey / el * r, ex / el * r
        d.polygon(
            [
                (a[0] + nx, a[1] + ny),
                (b[0] + nx, b[1] + ny),
                (b[0] - nx, b[1] - ny),
                (a[0] - nx, a[1] - ny),
            ],
            fill=255,
        )
    return m


def draw_fluent_icon(canvas_size: int, simple: bool) -> Image.Image:
    """绘制高超采样 Windows 11 Fluent 分层硬件图标。"""
    s = canvas_size
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))

    # ==================== 1. 后层：桌面主机显示器支架 ====================
    # 支架立柱与底座（经典 Fluent 金属石板灰蓝，低调精致）
    neck_box = (0.375, 0.655, 0.505, 0.775)
    neck_mask = rounded_rect_mask(s, neck_box, 0.018)
    neck_grad = make_linear_gradient(s, (78, 97, 122), (54, 70, 92), 0.44, 0.65, 0.44, 0.78)
    paste_masked(img, neck_grad, neck_mask)

    base_box = (0.245, 0.755, 0.635, 0.818)
    base_mask = rounded_rect_mask(s, base_box, 0.032)
    base_grad = make_linear_gradient(s, (118, 138, 166), (76, 94, 118), 0.25, 0.75, 0.63, 0.82)
    paste_masked(img, base_grad, base_mask)

    # 支架底部极克制环境落影（非发光，真实物理接地）
    if not simple:
        base_hi_mask = rounded_rect_mask(s, (0.255, 0.757, 0.625, 0.770), 0.01)
        paste_masked(img, (220, 232, 248), base_hi_mask, opacity=0.22)

    # ==================== 2. 后层：桌面主机显示器主体 ====================
    mon_outer = (0.065, 0.115, 0.815, 0.680)
    mon_r = 0.072 if not simple else 0.078
    mon_outer_mask = rounded_rect_mask(s, mon_outer, mon_r)

    # 外框采用 Fluent 精密深石板金属色（比纯黑更有层次，在深色任务栏和浅色桌面都清晰）
    bezel_grad = make_linear_gradient(s, (66, 86, 112), (37, 51, 71), 0.08, 0.12, 0.80, 0.68)
    paste_masked(img, bezel_grad, mon_outer_mask)

    # 内屏区域（经典 Microsoft Fluent Azure 蓝）
    pad = 0.036 if not simple else 0.044
    mon_inner = (mon_outer[0] + pad, mon_outer[1] + pad, mon_outer[2] - pad, mon_outer[3] - pad)
    inner_r = max(0.032, mon_r - pad * 0.68)
    mon_inner_mask = rounded_rect_mask(s, mon_inner, inner_r)

    screen_grad = make_linear_gradient(s, (34, 146, 242), (10, 88, 178), 0.10, 0.15, 0.78, 0.65)
    paste_masked(img, screen_grad, mon_inner_mask)

    # Fluent 风格克制斜向折面（纯几何轻提亮，模仿官方 Win11 壁纸/远程桌面质感，零发光）
    facet_mask = Image.new("L", (s, s), 0)
    fd = ImageDraw.Draw(facet_mask)
    fd.polygon(
        [
            (round(0.08 * s), round(0.12 * s)),
            (round(0.64 * s), round(0.12 * s)),
            (round(0.32 * s), round(0.68 * s)),
            (round(0.08 * s), round(0.68 * s)),
        ],
        fill=255,
    )
    facet_clipped = ImageChops.multiply(facet_mask, mon_inner_mask)
    facet_grad = make_linear_gradient(s, (124, 206, 255), (34, 146, 242), 0.10, 0.14, 0.56, 0.62)
    paste_masked(img, facet_grad, facet_clipped, opacity=0.34)

    # 桌面屏幕内极简抽象窗口提示（仅大尺寸可见，克制表达「桌面画面」）
    if not simple:
        win1 = rounded_rect_mask(s, (0.165, 0.225, 0.455, 0.410), 0.026)
        paste_masked(img, (255, 255, 255), ImageChops.multiply(win1, mon_inner_mask), opacity=0.22)
        win2 = rounded_rect_mask(s, (0.165, 0.450, 0.375, 0.545), 0.022)
        paste_masked(img, (255, 255, 255), ImageChops.multiply(win2, mon_inner_mask), opacity=0.14)

    # 显示器外框顶边 1px 级别微高光（Fluent 实体厚度细节）
    if not simple:
        outer_rim = Image.new("L", (s, s), 0)
        od = ImageDraw.Draw(outer_rim)
        x0, y0, x1, y1 = [round(v * s) for v in mon_outer]
        od.rounded_rectangle([x0, y0, x1, y1], radius=round(mon_r * s), outline=255, width=max(2, round(0.006 * s)))
        rim_grad_mask = Image.new("L", (s, s), 0)
        rgd = ImageDraw.Draw(rim_grad_mask)
        rgd.rectangle([0, 0, s, round(0.36 * s)], fill=255)
        paste_masked(img, (215, 232, 250), ImageChops.multiply(outer_rim, rim_grad_mask), opacity=0.32)

    # ==================== 3. 层间接触投影（前层手持端投射到后层显示器） ====================
    phone_box = (0.525, 0.320, 0.935, 0.895) if not simple else (0.500, 0.305, 0.945, 0.905)
    phone_r = 0.088 if not simple else 0.095
    phone_mask = rounded_rect_mask(s, phone_box, phone_r)

    shadow_shift = (round(-0.022 * s), round(0.024 * s))
    sh_mask = Image.new("L", (s, s), 0)
    sh_mask.paste(phone_mask, shadow_shift)
    sh_mask = sh_mask.filter(ImageFilter.GaussianBlur(radius=max(2.0, 0.036 * s)))
    # 投影柔和地落在显示器与支架上，边缘自然衰减
    back_union = ImageChops.lighter(mon_outer_mask, ImageChops.lighter(neck_mask, base_mask))
    sh_on_back = ImageChops.multiply(sh_mask, back_union)
    paste_masked(img, (5, 16, 36), sh_on_back, opacity=0.44)
    # 极淡的外部接地影
    if not simple:
        paste_masked(img, (5, 16, 36), sh_mask, opacity=0.14)

    # ==================== 4. 前层：Fluent 晴空蓝手持/平板客户端 ====================
    phone_grad = make_linear_gradient(s, (108, 226, 255), (20, 138, 230), 0.54, 0.32, 0.92, 0.90)
    paste_masked(img, phone_grad, phone_mask)

    # 前层左上方柔和玻璃材质斜面（无刺眼发光，纯正 Fluent 材质分层）
    p_facet = Image.new("L", (s, s), 0)
    pfd = ImageDraw.Draw(p_facet)
    pfd.polygon(
        [
            (round(0.50 * s), round(0.30 * s)),
            (round(0.95 * s), round(0.30 * s)),
            (round(0.95 * s), round(0.52 * s)),
            (round(0.50 * s), round(0.68 * s)),
        ],
        fill=255,
    )
    paste_masked(img, (220, 248, 255), ImageChops.multiply(p_facet, phone_mask), opacity=0.18)

    # 前层精细边线（顶部微亮 + 底部微深，增强层次与浅色背景分离度）
    p_rim = Image.new("L", (s, s), 0)
    prd = ImageDraw.Draw(p_rim)
    px0, py0, px1, py1 = [round(v * s) for v in phone_box]
    prd.rounded_rectangle([px0, py0, px1, py1], radius=round(phone_r * s), outline=255, width=max(2, round(0.008 * s)))
    paste_masked(img, (255, 255, 255), ImageChops.multiply(p_rim, phone_mask), opacity=0.35)

    # 居中纯白圆角串流播放三角（清晰直观、小尺寸依然锋利）
    cx = (phone_box[0] + phone_box[2]) * 0.5 + 0.012
    cy = (phone_box[1] + phone_box[3]) * 0.5 - (0.015 if not simple else 0.0)
    tw = 0.118 if not simple else 0.135
    th = 0.128 if not simple else 0.145
    tri_pts = [
        (cx - tw * 0.72, cy - th),
        (cx - tw * 0.72, cy + th),
        (cx + tw * 0.98, cy),
    ]
    tri_mask = rounded_triangle_mask(s, tri_pts, corner_r=0.022 if not simple else 0.025)

    # 播放三角极克制投影，增强白三角在亮青色底上的清晰度
    tri_sh = Image.new("L", (s, s), 0)
    tri_sh.paste(tri_mask, (0, round(0.012 * s)))
    tri_sh = tri_sh.filter(ImageFilter.GaussianBlur(radius=max(1.5, 0.014 * s)))
    paste_masked(img, (6, 56, 118), ImageChops.multiply(tri_sh, phone_mask), opacity=0.30)
    paste_masked(img, (255, 255, 255), tri_mask, opacity=0.98)

    # 手持端底部极简指示条（仅大尺寸）
    if not simple:
        bar = rounded_rect_mask(s, (0.675, 0.828, 0.785, 0.848), 0.010)
        paste_masked(img, (255, 255, 255), bar, opacity=0.55)

    return img


def bmp_frame(img: Image.Image) -> bytes:
    """标准 32bpp BGRA BMP(DIB) + 1bpp AND 蒙版（兼容 Windows Explorer 所有缩略图模式）。"""
    w, h = img.size
    img = img.convert("RGBA")
    header = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    px = img.load()
    xor = bytearray()
    for y in range(h - 1, -1, -1):
        for x in range(w):
            r, g, b, a = px[x, y]
            xor += bytes((b, g, r, a))
    row_bytes = ((w + 31) // 32) * 4
    andmask = bytearray()
    for y in range(h - 1, -1, -1):
        row = bytearray(row_bytes)
        for x in range(w):
            if px[x, y][3] == 0:
                row[x // 8] |= 0x80 >> (x % 8)
        andmask += row
    data = header + bytes(xor) + bytes(andmask)
    size_image = len(xor) + len(andmask)
    data = data[:20] + struct.pack("<I", size_image) + data[24:]
    return data


def png_bytes(img: Image.Image) -> bytes:
    buf = io.BytesIO()
    img.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


def write_ico(path: Path, frames: list[tuple[int, bytes]]) -> None:
    count = len(frames)
    out = bytearray(struct.pack("<HHH", 0, 1, count))
    offset = 6 + 16 * count
    entries = bytearray()
    blobs = bytearray()
    for size, blob in frames:
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), offset)
        blobs += blob
        offset += len(blob)
    path.write_bytes(bytes(out + entries + blobs))


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    PUBLIC.mkdir(parents=True, exist_ok=True)

    hi = draw_fluent_icon(1024, simple=False)
    lo = draw_fluent_icon(512, simple=True)

    sizes = {
        512: hi.resize((512, 512), Image.LANCZOS),
        256: hi.resize((256, 256), Image.LANCZOS),
        128: hi.resize((128, 128), Image.LANCZOS),
        48: hi.resize((48, 48), Image.LANCZOS),
        32: lo.resize((32, 32), Image.LANCZOS).filter(ImageFilter.UnsharpMask(radius=0.5, percent=38, threshold=0)),
        16: lo.resize((16, 16), Image.LANCZOS).filter(ImageFilter.UnsharpMask(radius=0.45, percent=45, threshold=0)),
    }

    sizes[512].save(OUT / "icon.png", optimize=True)
    sizes[128].save(OUT / "128x128.png", optimize=True)
    sizes[128].save(PUBLIC / "app-icon.png", optimize=True)
    sizes[32].save(OUT / "32x32.png", optimize=True)
    sizes[32].save(OUT / "tray.png", optimize=True)

    write_ico(
        OUT / "icon.ico",
        [
            (16, bmp_frame(sizes[16])),
            (32, bmp_frame(sizes[32])),
            (48, bmp_frame(sizes[48])),
            (256, png_bytes(sizes[256])),
        ],
    )

    ico = Image.open(OUT / "icon.ico")
    print("ico sizes:", sorted(ico.info.get("sizes", [])))
    for f in sorted(OUT.iterdir()):
        print(f"{f.name}: {f.stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
