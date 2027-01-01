"""Makes letters.ttf: the letters that the font of the program draws too much alike.

In Ubuntu Light the G has a short stem and no bar, so at 13 pixels GPU reads like CPU. This font holds one
letter, a G with a bar, as wide as the other one and with the same measures, and stands in front of it.
Needs fontTools: python assets/make_letters.py
"""
import math
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

# the measures of Ubuntu Light, so that no line gets higher and no word longer
EM, ASCENT, DESCENT, GAP = 1000, 932, -189, 28
WIDTH = 658


def bow(middle, radii, start, end, count):
    """Points of a round that is a little squarer than an ellipse, from one angle to another."""
    power = 2 / 2.25
    points = []
    for step in range(count + 1):
        angle = math.radians(start + (end - start) * step / count)
        c, s = math.cos(angle), math.sin(angle)
        x = math.copysign(abs(c) ** power, c)
        y = math.copysign(abs(s) ** power, s)
        points.append((middle[0] + radii[0] * x, middle[1] + radii[1] * y))
    return points


def letter_g():
    """A round body that runs into a stem on the right, and a bar from there towards the middle."""
    side, flat, stem, bar = 71, 61, 72, 70
    top_of_bar, reach, right = 364, 318, 591
    middle, outer = (386, 347), (324, 361)
    inner = (outer[0] - side, outer[1] - flat)
    edge = right - stem
    outside = bow(middle, outer, 33, 270, 48) + [(460, -11), (528, 1), (right, 20)]
    inside = [(edge, 66), (452, 53)] + bow(middle, inner, 270, 33, 48)
    hook = [(right, top_of_bar), (reach, top_of_bar), (reach, top_of_bar - bar), (edge, top_of_bar - bar)]
    return outside + hook + inside


def glyph(points):
    pen = TTGlyphPen(None)
    # the outside of a TrueType letter runs clockwise
    points = [(round(x), round(y)) for x, y in reversed(points)]
    pen.moveTo(points[0])
    for point in points[1:]:
        pen.lineTo(point)
    pen.closePath()
    return pen.glyph()


def build(path):
    font = FontBuilder(EM, isTTF=True)
    font.setupGlyphOrder([".notdef", "G"])
    font.setupCharacterMap({ord("G"): "G"})
    font.setupGlyf({".notdef": TTGlyphPen(None).glyph(), "G": glyph(letter_g())})
    left = min(x for x, _ in letter_g())
    font.setupHorizontalMetrics({".notdef": (WIDTH, 0), "G": (WIDTH, round(left))})
    font.setupHorizontalHeader(ascent=ASCENT, descent=DESCENT, lineGap=GAP)
    font.setupOS2(sTypoAscender=776, sTypoDescender=-185, sTypoLineGap=56, usWinAscent=ASCENT, usWinDescent=-DESCENT, sCapHeight=693)
    font.setupNameTable({"familyName": "Pulse Letters", "styleName": "Regular", "licenseDescription": "MIT"})
    font.setupPost(keepGlyphNames=False)
    # the same file every time
    font.font["head"].created = font.font["head"].modified = 0
    font.font.recalcTimestamp = False
    font.save(path)


if __name__ == "__main__":
    build(Path(__file__).with_name("letters.ttf"))
