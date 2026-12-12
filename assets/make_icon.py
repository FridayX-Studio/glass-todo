"""Draws icon C (liquid drop) exactly like mockup/icons.html, at 4x, then scales down."""
import sys, numpy as np
from PIL import Image

out = sys.argv[1]
S = 1024; k = S / 256
y, x = (np.mgrid[0:S, 0:S] + 0.5) / k  # coordinates in the 256 design space

def lerp_stops(t, stops):
    t = np.clip(t, 0, 1)
    ts = [s[0] for s in stops]
    return np.stack([np.interp(t, ts, [s[1][i] for s in stops]) for i in range(len(stops[0][1]))], -1)

def over(dst, rgb, a):
    a = a[..., None]
    dst[..., :3] = rgb * a + dst[..., :3] * (1 - a)
    dst[..., 3:] = a + dst[..., 3:] * (1 - a)

def coverage(d):  # signed distance (design px, negative inside) -> antialiased coverage
    return np.clip(0.5 - d * k, 0, 1)

def hexc(h): return np.array([int(h[i:i+2], 16) / 255 for i in (1, 3, 5)])

img = np.zeros((S, S, 4))
# rounded square 8..248, radius 56
qx = np.abs(x - 128) - (120 - 56); qy = np.abs(y - 128) - (120 - 56)
sq = np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) + np.minimum(np.maximum(qx, qy), 0) - 56
inside = coverage(sq)

base = lerp_stops(((x - 8) + (y - 8)) / 480, [(0, hexc('#1c1c2e')), (1, hexc('#0b0b14'))])
layer = base.copy()
for cx, cy, col, op in [(.25, .3, '#ff5f57', .9), (.8, .35, '#0a84ff', .95), (.5, .9, '#bf5af2', .95)]:
    d = np.hypot(x - (8 + cx * 240), y - (8 + cy * 240)) / 144
    a = np.clip(1 - d, 0, 1) * op
    layer = hexc(col) * a[..., None] + layer * (1 - a[..., None])
over(img, layer, inside)

white = np.ones(3)
# glass drop
dd = np.hypot(x - 128, y - 128) - 78
g = lerp_stops(np.hypot(x - (50 + .38 * 156), y - (50 + .32 * 156)) / 124.8, [(0, [.5]), (.55, [.14]), (1, [.05])])[..., 0]
over(img, white, g * coverage(dd))
# rim
t = ((x - 51.5) + (y - 51.5)) / 306
rim = lerp_stops(t, [(0, [.95]), (.5, [.1]), (1, [.55])])[..., 0]
over(img, white, rim * coverage(np.abs(np.hypot(x - 128, y - 128) - 76.5) - 1.5))
# check mark
def seg(ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    tt = np.clip(((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy), 0, 1)
    return np.hypot(x - (ax + dx * tt), y - (ay + dy * tt))
d = np.minimum(seg(92, 130, 117, 155), seg(117, 155, 166, 104)) - 8
over(img, white, coverage(d))

# premultiplied -> straight alpha, then 8-bit
a = img[..., 3:]
rgb = np.where(a > 0, img[..., :3] / np.maximum(a, 1e-6), 0)
full = Image.fromarray((np.concatenate([rgb, a], -1) * 255 + .5).astype(np.uint8), 'RGBA')

sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
imgs = {n: full.resize((n, n), Image.LANCZOS) for n in sizes}
imgs[256].save(f'{out}/icon.png')
imgs[32].save(f'{out}/tray.png')
imgs[256].save(f'{out}/icon.ico', sizes=[(n, n) for n in sizes], append_images=[imgs[n] for n in sizes])
print('ok')
