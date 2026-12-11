"""Cloudflare image generation with a deterministic Pillow fallback."""
import base64
import io
import os
import textwrap

import requests
from gemini_helper import HEALTH
from PIL import Image, ImageDraw, ImageFont, ImageOps

W, H = 1200, 627
STYLE = os.getenv(
    "IMAGE_STYLE",
    "modern digital illustration, clean composition, soft gradients, "
    "no text, no letters, no logos, no watermark, no real people",
)
FONT_CANDIDATES = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",  # GitHub Actions (Ubuntu)
    "C:\\Windows\\Fonts\\arialbd.ttf",                          # Windows
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",       # macOS
]


# ---------- Sources ----------
def _cloudflare(prompt):
    """Cloudflare Workers AI (free daily allowance). Needs CF_ACCOUNT_ID and CF_API_TOKEN."""
    acct, tok = os.getenv("CF_ACCOUNT_ID"), os.getenv("CF_API_TOKEN")
    if not (acct and tok):
        return None
    model = os.getenv("CF_IMAGE_MODEL", "@cf/black-forest-labs/flux-1-schnell")
    if not HEALTH.available("Cloudflare", model):
        return None
    url = f"https://api.cloudflare.com/client/v4/accounts/{acct}/ai/run/{model}"
    try:
        r = requests.post(
            url,
            headers={"Authorization": f"Bearer {tok}"},
            json={"prompt": f"{prompt}. {STYLE}"[:1900], "steps": 4},
            timeout=(2, 16), allow_redirects=False,
        )
        if r.status_code != 200:
            HEALTH.failed("Cloudflare", model, r.status_code, r.headers.get("Retry-After"))
            print(f"Cloudflare: HTTP {r.status_code}")
            return None
        data = r.json()["result"]["image"]
        print("Image from Cloudflare Workers AI")
        return Image.open(io.BytesIO(base64.b64decode(data))).convert("RGB")
    except Exception as e:
        HEALTH.failed("Cloudflare", model, None)
        print(f"Cloudflare: {type(e).__name__}")
        return None


def _ai_image(prompt):
    return _cloudflare(prompt)

def _fallback_background():
    print("Image: using gradient fallback")
    img = Image.new("RGB", (W, H))
    d = ImageDraw.Draw(img)
    top, bottom = (18, 28, 64), (96, 52, 140)
    for y in range(H):
        t = y / (H - 1)
        d.line([(0, y), (W, y)], fill=tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3)))
    # Abstract editorial artwork with a clear focal point and headline space.
    for radius in range(280, 60, -26):
        d.ellipse((W // 2 - radius, H // 2 - radius, W // 2 + radius, H // 2 + radius),
                  outline=(107, 132, 190), width=3)
    d.rounded_rectangle((510, 220, 690, 400), radius=38, fill=(28, 42, 75), outline=(255, 204, 115), width=5)
    d.line((565, 310, 590, 337, 640, 278), fill=(255, 204, 115), width=12)
    return img


# ---------- Headline overlay ----------
def _font(size):
    for path in FONT_CANDIDATES:
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            continue
    try:
        return ImageFont.load_default(size)  # Pillow >= 10.1
    except TypeError:
        return ImageFont.load_default()


def _overlay_title(img, title):
    title = " ".join(title.split())
    if len(title) > 90:
        title = title[:87].rstrip() + "..."
    img = img.convert("RGBA")

    # Dark gradient over the lower part so the text is always readable.
    shade = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shade)
    start = int(H * 0.30)
    for y in range(start, H):
        alpha = min(250, int(370 * (y - start) / (H - start)))
        sd.line([(0, y), (W, y)], fill=(0, 0, 0, alpha))
    img = Image.alpha_composite(img, shade)

    d = ImageDraw.Draw(img)
    size = 56
    font = _font(size)
    for width in range(37, 0, -1):
        lines = textwrap.wrap(title, width=width, max_lines=3, placeholder="…")
        if all(d.textlength(line, font=font) <= W - 120 for line in lines):
            break
    line_h = int(size * 1.25)
    y = H - 50 - line_h * len(lines)
    for line in lines:
        d.text((60 + 2, y + 2), line, font=font, fill=(0, 0, 0, 200))  # soft shadow
        d.text((60, y), line, font=font, fill=(255, 255, 255, 255))
        y += line_h
    return img.convert("RGB")


def ai_background(prompt):
    """AI-generated image only (no gradient fallback, no text). Returns a PIL image or None."""
    return _ai_image(prompt)


def _overlay_meme(img, captions):
    """
    Renders clean, highly engaging meme text / dialogue panels over the image.
    Supports 2-character dialogue ("AI" vs "Me") or top/bottom punchlines.
    """
    img = img.convert("RGBA")
    draw = ImageDraw.Draw(img)

    tone = captions.get("tone")
    if tone == "funny" and captions.get("line1") and captions.get("line2"):
        l1_who = (captions.get("line1_who") or "AI").upper()
        l1 = captions.get("line1")
        l2_who = (captions.get("line2_who") or "ME").upper()
        l2 = captions.get("line2")

        for speaker, line, top in ((l1_who, l1, True), (l2_who, l2, False)):
            font = _font(42)
            width = min(48, len(line))
            while width > 1:
                lines = textwrap.wrap(line, width=width)
                if all(draw.textlength(part, font=font) <= W - 96 for part in lines):
                    break
                width -= 1
            height = 52 + 50 * len(lines)
            y = 0 if top else img.height - height
            draw.rectangle((0, y, W, y + height), fill=(17, 20, 26))
            draw.text((48, y + 8), speaker, font=_font(23), fill=(255, 204, 115))
            for index, part in enumerate(lines):
                draw.text((48, y + 37 + 50 * index), part, font=font, fill="white")
    else:
        # Editorial / Punchy headline top & bottom banner
        headline = captions.get("headline", "")
        metric = captions.get("key_metric", "")
        card_w = int(W * 0.90)
        card_x = (W - card_w) // 2
        card_h = 95
        y = H - card_h - 40
        draw.rounded_rectangle([card_x, y, card_x + card_w, y + card_h], radius=16, fill=(15, 23, 42, 235), outline=(59, 130, 246, 255), width=3)
        if metric:
            draw.text((card_x + 25, y + 14), f"KEY METRIC: {metric}", font=_font(24), fill=(52, 211, 153, 255))
            draw.text((card_x + 25, y + 46), headline[:75], font=_font(32), fill=(255, 255, 255, 255))
        else:
            draw.text((card_x + 25, y + 28), headline[:75], font=_font(34), fill=(255, 255, 255, 255))

    return img.convert("RGB")


# ---------- Public function ----------
def make_image(prompt, headline=None, path="image.jpg", captions=None):
    """Returns the saved image path. headline = short text drawn on the thumbnail (optional)."""
    if captions:
        scene = captions.get("scene") or captions.get("scene_prompt")
        if scene:
            prompt = f"{scene}. Original editorial illustration, clear focal subject in the middle, no text or logos."
    img = _ai_image(prompt) or _fallback_background()
    size = (W, W) if captions and captions.get("tone") == "funny" else (W, H)
    img = ImageOps.fit(img, size, method=Image.Resampling.LANCZOS)
    if captions:
        img = _overlay_meme(img, captions)
    elif headline and os.getenv("THUMB_TEXT", "1") == "1":
        img = _overlay_title(img, headline)
    if size == (W, W):
        img = img.resize((1080, 1080), Image.Resampling.LANCZOS)
    img.save(path, "JPEG", quality=94, subsampling=0, optimize=True)
    return path
