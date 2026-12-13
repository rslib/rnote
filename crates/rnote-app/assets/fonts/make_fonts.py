"""Makes the bundled Literata files: static cuts of the official variable fonts at the optical sizes the mockup uses.

Get `Literata[opsz,wght].ttf` as roman.ttf and `Literata-Italic[opsz,wght].ttf` as italic.ttf
from https://github.com/googlefonts/literata/tree/main/fonts/variable into SRC, then run
`uv run --with fonttools python -I make_fonts.py SRC OUT`.
"""
import sys
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

src, out = sys.argv[1], sys.argv[2]
STYLE = {400: "Regular", 500: "Medium", 600: "SemiBold", 700: "Bold"}

def make(file, opsz, wght, italic, family, ps_family, tracking=0.0):
    f = TTFont(f"{src}/{file}")
    f = instantiateVariableFont(f, {"opsz": opsz, "wght": wght})
    # gpui has no letter-spacing, so the title tracking lives in the advances.
    if tracking:
        d = round(tracking * f["head"].unitsPerEm)
        hm = f["hmtx"].metrics
        for g, (adv, lsb) in hm.items():
            if adv > 0:
                hm[g] = (max(adv + d, 0), lsb)
    w = STYLE[wght]
    ribbi = wght in (400, 700)
    sub = ("Bold " if wght == 700 else "") + ("Italic" if italic else ("" if wght == 700 else "Regular"))
    sub = sub.strip() or "Regular"
    full_style = (w if wght != 400 else "") + (" Italic" if italic else "")
    full_style = full_style.strip() or "Regular"
    name = f["name"]
    name.names = [n for n in name.names if n.nameID not in (1, 2, 3, 4, 6, 16, 17, 25)]
    fam1 = family if ribbi else f"{family} {w}"
    sty2 = sub if ribbi else ("Italic" if italic else "Regular")
    ps = f"{ps_family}-{full_style.replace(' ', '')}"
    for nid, val in [(1, fam1), (2, sty2), (3, f"instance;{ps}"), (4, f"{family} {full_style}" if full_style != "Regular" else f"{family} Regular"), (6, ps)]:
        name.setName(val, nid, 3, 1, 0x409)
        name.setName(val, nid, 1, 0, 0)
    if not ribbi:
        for nid, val in [(16, family), (17, full_style)]:
            name.setName(val, nid, 3, 1, 0x409)
            name.setName(val, nid, 1, 0, 0)
    os2 = f["OS/2"]
    os2.usWeightClass = wght
    sel = os2.fsSelection & ~0b1100001
    if italic: sel |= 1
    if wght == 700: sel |= 1 << 5
    if not italic and wght == 400: sel |= 1 << 6
    os2.fsSelection = sel
    f["head"].macStyle = (1 if wght == 700 else 0) | (2 if italic else 0)
    f.save(f"{out}/{ps}.ttf")
    print(ps)

body = 17.5
make("roman.ttf", body, 400, False, "Literata", "Literata")
make("italic.ttf", body, 400, True, "Literata", "Literata")
make("roman.ttf", body, 600, False, "Literata", "Literata")
make("italic.ttf", body, 600, True, "Literata", "Literata")
make("roman.ttf", body, 700, False, "Literata", "Literata")
make("roman.ttf", 40, 600, False, "Literata Display", "LiterataDisplay", tracking=-0.022)
