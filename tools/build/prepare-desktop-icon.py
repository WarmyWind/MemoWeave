"""Rasterize the MemoWeave (织记) White Porcelain A brand icon (exact original V5 weave on a 22% rounded porcelain tile)."""
from pathlib import Path
from PIL import Image, ImageDraw

root = Path(__file__).resolve().parents[2]

# Render at 4x supersampling (1024x1024) for razor-sharp antialiasing down to 16x16 taskbar size.
SIZE = 1024
PAD = 48  # Matches 6/128 on 128px viewBox
RADIUS = 208  # 22% rounded corners (26/128)

# 1. White Porcelain A diagonal gradient (#FFFFFF -> #F4F7FC -> #E7EEF8)
grad = Image.new('RGBA', (SIZE, SIZE), (0, 0, 0, 0))
px = grad.load()
for y in range(SIZE):
    for x in range(SIZE):
        t = min(1.0, max(0.0, (x * 0.45 + y * 0.55) / SIZE))
        if t < 0.65:
            u = t / 0.65
            r = int(255 + (244 - 255) * u)
            g = int(255 + (247 - 255) * u)
            b = int(255 + (252 - 255) * u)
        else:
            u = (t - 0.65) / 0.35
            r = int(244 + (231 - 244) * u)
            g = int(247 + (238 - 247) * u)
            b = int(252 + (248 - 252) * u)
        px[x, y] = (r, g, b, 255)

# 2. Rounded-square porcelain mask
mask = Image.new('L', (SIZE, SIZE), 0)
md = ImageDraw.Draw(mask)
md.rounded_rectangle([PAD, PAD, SIZE - PAD - 1, SIZE - PAD - 1], radius=RADIUS, fill=255)

im = Image.new('RGBA', (SIZE, SIZE), (0, 0, 0, 0))
im.paste(grad, (0, 0), mask)
d = ImageDraw.Draw(im)

# 3. Delicate porcelain inner specular highlight + outer hairline border
d.rounded_rectangle(
    [PAD + 8, PAD + 8, SIZE - PAD - 9, SIZE - PAD - 9],
    radius=RADIUS - 8,
    outline=(255, 255, 255, 242),
    width=14,
)
d.rounded_rectangle(
    [PAD, PAD, SIZE - PAD - 1, SIZE - PAD - 1],
    radius=RADIUS,
    outline=(148, 163, 184, 72),
    width=8,
)

# 4. Exact original 8-segment V5 weave (#2F5278) — completely untouched geometry & silhouette
ORIG_LINES = [
    ((7, 2), (29, 24)),
    ((2, 7), (24, 29)),
    ((2, 17), (15, 30)),
    ((17, 2), (30, 15)),
    ((25, 2), (3, 24)),
    ((30, 7), (8, 29)),
    ((30, 17), (17, 30)),
    ((15, 2), (2, 15)),
]
SCALE = 24.32  # 3.04 * 8 (matches 128px viewBox scale=3.04)
STROKE = 69    # 8.6 * 8
COLOR = (47, 82, 120, 255)

for a, b in ORIG_LINES:
    x1, y1 = 512.0 + (a[0] - 16.0) * SCALE, 512.0 + (a[1] - 16.0) * SCALE
    x2, y2 = 512.0 + (b[0] - 16.0) * SCALE, 512.0 + (b[1] - 16.0) * SCALE
    d.line((x1, y1, x2, y2), fill=COLOR, width=STROKE)

out_dir = root / 'apps/windows/src-tauri/icons'
out_dir.mkdir(parents=True, exist_ok=True)
png_256 = im.resize((256, 256), Image.Resampling.LANCZOS)
png_256.save(out_dir / 'icon.png')
im.save(
    out_dir / 'icon.ico',
    sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
)
print('White Porcelain A brand icon generated (icon.png + multi-size icon.ico)')

