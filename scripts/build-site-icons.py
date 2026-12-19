#!/usr/bin/env python3
"""Генерация иконок сайта ViLauncher (docs/) из мастер-изображения assets/icon.png.

Запуск (из корня репозитория):
    python scripts/build-site-icons.py          # favicon.ico, apple-touch-icon.png, icon-64.png
    python scripts/build-site-icons.py --og     # дополнительно пересобрать og-cover.png (нужен шрифт Inter или Open Sans)

Зависимость: Pillow (pip install pillow). В package.json ничего не добавляется, на сборку лаунчера скрипт не влияет.

Правила:
  * мастер-файл assets/icon.png только читается и никогда не перезаписывается (его же использует лаунчер);
  * каждый вариант строится из мастера, а не из другого уменьшенного варианта;
  * размеры больше размера мастера не создаются (никакого апскейла);
  * og-cover.png собирается только с флагом --og: результат зависит от установленного шрифта,
    поэтому обычный запуск его не трогает, а готовый файл лежит в репозитории.
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "assets" / "icon.png"
OUT = ROOT / "docs" / "assets"

# Палитра сайта (docs/css/styles.css)
BG = (10, 14, 19)         # --bg
TEXT = (232, 238, 245)    # --text
MUTED = (154, 168, 184)   # --muted
ACCENT = (46, 230, 166)   # --accent
ACCENT_2 = (25, 182, 201) # --accent-2
LINE = (36, 50, 69)       # сетка hero

OG_SIZE = (1200, 630)
OG_TITLE_PARTS = ("Vi", "Launcher")           # как в шапке сайта: Vi<b>Launcher</b>
OG_TAGLINE = "Лаунчер для серверов ViPok"     # из <title> страницы

FONT_CANDIDATES_BOLD = [
    "/usr/share/fonts/opentype/inter/Inter-ExtraBold.otf",
    "/usr/share/fonts/opentype/inter/Inter-Bold.otf",
    "C:/Windows/Fonts/segoeuib.ttf",
    "/usr/share/fonts/truetype/google-fonts/ofl/opensans/OpenSans[wdth,wght].ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
]
FONT_CANDIDATES_REGULAR = [
    "/usr/share/fonts/opentype/inter/Inter-Medium.otf",
    "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
    "C:/Windows/Fonts/segoeui.ttf",
    "/usr/share/fonts/truetype/google-fonts/ofl/opensans/OpenSans[wdth,wght].ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
]


def load_master() -> Image.Image:
    if not SRC.is_file():
        sys.exit(f"Нет мастер-изображения: {SRC.relative_to(ROOT)}")
    with SRC.open("rb") as f:
        if f.read(8) != b"\x89PNG\r\n\x1a\n":
            sys.exit(f"{SRC.relative_to(ROOT)} не является PNG-файлом")
    im = Image.open(SRC)
    im.load()
    if im.width != im.height:
        sys.exit(f"Мастер должен быть квадратным, сейчас {im.size}")
    return im.convert("RGBA")


def resize(master: Image.Image, size: int) -> Image.Image:
    """Lanczos; Pillow сам считает RGBA в премультиплицированном виде — без тёмной каймы по краю."""
    if size > master.width:
        sys.exit(f"Запрошен размер {size}px больше мастера ({master.width}px) — апскейл запрещён")
    return master.resize((size, size), Image.Resampling.LANCZOS)


def save_png(im: Image.Image, name: str) -> Path:
    path = OUT / name
    im.save(path, format="PNG", optimize=True)
    return path


def build_favicon_ico(master: Image.Image) -> Path:
    # 16/32 — вкладка (1x/2x), 48 — требование Google к размеру значка в поиске (кратно 48).
    path = OUT / "favicon.ico"
    master.save(path, format="ICO", sizes=[(16, 16), (32, 32), (48, 48)])
    return path


def build_apple_touch(master: Image.Image) -> Path:
    # iOS не поддерживает прозрачность (залил бы чёрным) и сам скругляет углы: непрозрачный фон сайта + поля ~12%.
    canvas = Image.new("RGBA", (180, 180), BG + (255,))
    logo = resize(master, 136)
    canvas.alpha_composite(logo, ((180 - 136) // 2, (180 - 136) // 2))
    return save_png(canvas.convert("RGB"), "apple-touch-icon.png")


def build_header_icon(master: Image.Image) -> Path:
    # Шапка сайта показывает иконку 32×32 CSS-пикселя; 64px — для экранов 2x. С прозрачностью.
    return save_png(resize(master, 64), "icon-64.png")


def find_font(candidates: list[str], size: int) -> ImageFont.FreeTypeFont:
    for p in candidates:
        if Path(p).is_file():
            return ImageFont.truetype(p, size)
    sys.exit("Не найден подходящий шрифт с кириллицей для og-cover.png (Inter / Segoe UI / Open Sans / DejaVu Sans).")


def glow(size, center, radii, color, alpha):
    layer = Image.new("RGBA", size, color + (0,))
    mask = Image.new("L", size, 0)
    cx, cy = center
    rx, ry = radii
    ImageDraw.Draw(mask).ellipse((cx - rx, cy - ry, cx + rx, cy + ry), fill=int(255 * alpha))
    mask = mask.filter(ImageFilter.GaussianBlur(min(rx, ry) * 0.55))
    layer.putalpha(mask)
    return layer


def build_og(master: Image.Image) -> Path:
    w, h = OG_SIZE
    img = Image.new("RGBA", OG_SIZE, BG + (255,))

    # фон в стиле hero сайта: две мягкие подсветки и сетка 44px, гаснущая книзу
    grid = Image.new("RGBA", OG_SIZE, (0, 0, 0, 0))
    gd = ImageDraw.Draw(grid)
    a = int(255 * 0.35)
    for x in range(0, w, 44):
        gd.line([(x, 0), (x, h)], fill=LINE + (a,), width=1)
    for y in range(0, h, 44):
        gd.line([(0, y), (w, y)], fill=LINE + (a,), width=1)
    fade = Image.linear_gradient("L").resize((w, h))            # 0 сверху → 255 снизу
    fade = fade.point(lambda v: max(0, 255 - int(v * 1.7)))     # плотная сетка сверху, пропадает к ~60%
    grid.putalpha(Image.composite(grid.getchannel("A"), Image.new("L", OG_SIZE, 0), fade))
    img.alpha_composite(glow(OG_SIZE, (180, 120), (520, 300), ACCENT, 0.20))
    img.alpha_composite(glow(OG_SIZE, (1090, 210), (460, 320), ACCENT_2, 0.18))
    img.alpha_composite(grid)

    # логотип 1:1 (256px = размер мастера, без увеличения), слева, по центру по вертикали
    icon_px = master.width
    ix, iy = 124, (h - icon_px) // 2
    img.alpha_composite(master, (ix, iy))

    # текст справа: «Vi» светлым, «Launcher» акцентным — как в шапке сайта
    title_font = find_font(FONT_CANDIDATES_BOLD, 118)
    tag_font = find_font(FONT_CANDIDATES_REGULAR, 40)
    d = ImageDraw.Draw(img)
    tx = ix + icon_px + 64
    vi, rest = OG_TITLE_PARTS
    ascent, descent = title_font.getmetrics()
    block_h = (ascent + descent) + 22 + 48
    ty = (h - block_h) // 2
    d.text((tx, ty), vi, font=title_font, fill=TEXT)
    d.text((tx + d.textlength(vi, font=title_font), ty), rest, font=title_font, fill=ACCENT)
    d.text((tx + 4, ty + ascent + descent + 12), OG_TAGLINE, font=tag_font, fill=MUTED)

    return save_png(img.convert("RGB"), "og-cover.png")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--og", action="store_true", help="пересобрать также docs/assets/og-cover.png")
    args = ap.parse_args()

    master = load_master()
    OUT.mkdir(parents=True, exist_ok=True)
    made = [build_favicon_ico(master), build_apple_touch(master), build_header_icon(master)]
    if args.og:
        made.append(build_og(master))
    for p in made:
        print(f"{p.relative_to(ROOT)}  {p.stat().st_size} B")


if __name__ == "__main__":
    main()
