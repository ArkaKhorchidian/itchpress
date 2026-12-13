"""Render a session recorded by record.sh into the README GIF (needs Pillow and DejaVu fonts).

Output lines are reproduced exactly as captured; long waits are shown as a labeled
time-lapse with the real elapsed time. The last scene is a size-comparison chart built
from the full-day benchmark results in the README.
"""
import sys

from PIL import Image, ImageDraw, ImageFont

W, H = 1000, 560
FONT = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 19)
FONT_B = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", 19)
FONT_S = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 15)
BG, BAR, FG, DIM = (13, 17, 23), (22, 27, 34), (230, 237, 243), (139, 148, 158)
GREEN, BLUE, AMBER, GREY = (63, 185, 80), (88, 166, 255), (210, 153, 34), (72, 79, 88)
LINE_H, X0, Y0 = 28, 26, 66
TITLE = "itchpress · Nasdaq TotalView-ITCH 5.0 · one full trading day (268.7M messages)"


def parse(path):
    steps, cur = [], None
    for raw in open(path, encoding="utf-8"):
        tag, _, rest = raw.rstrip("\n").partition("\t")
        if tag == "CMD":
            cur = {"cmd": rest, "out": [], "time": 0.0}
            steps.append(cur)
        elif tag == "OUT" and cur is not None:
            cur["out"].append(rest.replace("\t", "  "))
        elif tag == "TIME" and cur is not None:
            cur["time"] = float(rest)
    return steps


def fmt_elapsed(s):
    m, s = divmod(int(round(s)), 60)
    return f"{m}m {s:02d}s" if m else f"{s}s"


def frame(lines, status=None):
    """lines: list of (segments) where segments = [(text, color, bold)]"""
    im = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(im)
    d.rectangle([0, 0, W, 40], fill=BAR)
    for i, c in enumerate([(255, 95, 86), (255, 189, 46), (39, 201, 63)]):
        d.ellipse([16 + i * 22, 14, 28 + i * 22, 26], fill=c)
    d.text((90, 11), TITLE, font=FONT_S, fill=DIM)
    y = Y0
    for segs in lines[-16:]:
        x = X0
        for text, color, bold in segs:
            f = FONT_B if bold else FONT
            d.text((x, y), text, font=f, fill=color)
            x += d.textlength(text, font=f)
        y += LINE_H
    if status:
        d.rectangle([0, H - 40, W, H], fill=BAR)
        d.text((X0, H - 30), status, font=FONT_S, fill=AMBER)
    return im


def color_out(line):
    if line == "identical":
        return [(line, GREEN, True)]
    if "msgs:" in line and "x)" in line:  # highlight the ratio
        head, _, tail = line.partition("(")
        ratio, _, rest = tail.partition(")")
        return [(head, FG, False), ("(" + ratio + ")", GREEN, True), (rest, FG, False)]
    return [(line, FG, False)]


def chart():
    rows = [  # full trading day, bytes, from the README benchmark table
        ("gzip (Nasdaq file)", 3_524_013_057, GREY),
        ("zstd -3", 3_303_738_411, GREY),
        ("zstd -19 --long", 2_749_543_675, GREY),
        ("Parquet + zstd", 2_685_689_837, GREY),
        ("itchpress", 1_285_927_404, GREEN),
    ]
    im = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(im)
    d.rectangle([0, 0, W, 40], fill=BAR)
    for i, c in enumerate([(255, 95, 86), (255, 189, 46), (39, 201, 63)]):
        d.ellipse([16 + i * 22, 14, 28 + i * 22, 26], fill=c)
    d.text((90, 11), TITLE, font=FONT_S, fill=DIM)
    d.text((X0, 66), "Compressed size of the full day (8.25 GB raw)", font=FONT_B, fill=FG)
    left, right, top = 300, W - 150, 120
    vmax = rows[0][1]
    for i, (name, v, c) in enumerate(rows):
        y = top + i * 72
        bold = c == GREEN
        d.text((X0, y + 12), name, font=FONT_B if bold else FONT, fill=GREEN if bold else FG)
        x1 = left + (right - left) * v / vmax
        d.rounded_rectangle([left, y + 6, x1, y + 44], radius=5, fill=c)
        d.text((x1 + 12, y + 14), f"{v / 1e9:.2f} GB", font=FONT_B if bold else FONT,
               fill=GREEN if bold else DIM)
    d.text((X0, H - 50), "itchpress: 6.42x, byte-exact round trip · 52-64% smaller than the rest",
           font=FONT_S, fill=DIM)
    return im


def main(log, out):
    steps = parse(log)
    frames, durs = [], []
    lines = []

    def add(im, ms):
        frames.append(im)
        durs.append(ms)

    prompt = [("$ ", GREEN, True)]
    for st in steps:
        cmd = st["cmd"]
        for i in range(0, len(cmd) + 1, 2):
            add(frame(lines + [prompt + [(cmd[:i] + "▌", FG, False)]]), 45)
        lines.append(prompt + [(cmd, FG, False)])
        add(frame(lines), 300)
        if st["time"] >= 3:
            n = 14
            for k in range(1, n + 1):
                el = st["time"] * k / n
                add(frame(lines, f"⏱  running… {fmt_elapsed(el)} elapsed   (time-lapse)"), 110)
        for o in st["out"]:
            lines.append(color_out(o))
        add(frame(lines, f"took {fmt_elapsed(st['time'])}" if st["time"] >= 3 else None), 1400)
    lines.append(prompt + [("▌", FG, False)])
    add(frame(lines), 2200)
    add(chart(), 5500)

    # one shared palette keeps colours stable across frames
    sample = Image.new("RGB", (W * 2, H))
    sample.paste(chart(), (0, 0))
    sample.paste(frames[-2], (W, 0))
    pal = sample.quantize(colors=128, method=Image.Quantize.MEDIANCUT)
    q = [f.quantize(palette=pal, dither=Image.Dither.NONE) for f in frames]
    q[0].save(out, save_all=True, append_images=q[1:], duration=durs, loop=0, disposal=1)
    print(f"{len(q)} frames, {sum(durs) / 1000:.1f}s")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
