"""Gera nitido.ico e nitido-64.png. Uso: python assets/gerar_icone.py (precisa de Pillow).
O desenho e um "i" agudo no meio de duas barras de medidor: voz nitida entre o som ao redor."""
from pathlib import Path
from PIL import Image, ImageDraw
AMARELO, TINTA = (255, 209, 26, 255), (20, 23, 26, 255)
AQUI = Path(__file__).parent

def desenha(n):
    k = 8
    s = n * k
    im = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    # nos tamanhos pequenos, tudo cai em pixels inteiros para nao borrar
    q = lambda v: max(1, round(v * n)) * k
    m = 0 if n <= 24 else q(0.03)
    d.rounded_rectangle([m, m, s - 1 - m, s - 1 - m], radius=0.23 * s, fill=AMARELO)
    w = q(0.125)
    if (n * k - w) % (2 * k): w += k  # centraliza a haste no pixel
    x = (s - w) // 2
    def barra(x0, y0, y1): d.rounded_rectangle([x0, y0, x0 + w - 1, y1 - 1], radius=w / 2, fill=TINTA)
    base = s - q(0.2)
    barra(x, q(0.42), base)
    g = q(0.115)
    meio = (q(0.42) + base) // 2
    h = q(0.105)
    barra(x - g - w, meio - h, meio + h)
    barra(x + g + w, meio - h, meio + h)
    # acento
    r = w / 2
    a, b = (s / 2 - 0.01 * s, 0.315 * s), (s / 2 + 0.125 * s, 0.19 * s)
    d.line([a, b], fill=TINTA, width=int(w))
    for p in (a, b): d.ellipse([p[0] - r, p[1] - r, p[0] + r, p[1] + r], fill=TINTA)
    return im.resize((n, n), Image.LANCZOS)

if __name__ == "__main__":
    tam = [16, 20, 24, 32, 40, 48, 64, 256]
    ims = [desenha(n) for n in tam]
    ims[-1].save(AQUI / "nitido.ico", sizes=[(n, n) for n in tam], append_images=ims[:-1])
    desenha(64).save(AQUI / "nitido-64.png", optimize=True)
