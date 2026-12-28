#!/usr/bin/env python3
"""Makes the icon fonts and src/ui/icons.rs from the icons that the code uses.

Run it after using a new icon:

    npm pack @phosphor-icons/web   # and unpack it
    tools/icons/build.py <the unpacked folder>
"""
import pathlib
import re
import sys

from fontTools import subset

ROOT = pathlib.Path(__file__).resolve().parents[2]
source = pathlib.Path(sys.argv[1]) / "src"
code = "\n".join(p.read_text() for p in (ROOT / "src").rglob("*.rs") if p.name != "icons.rs")
out = [
    "//! Written by tools/icons/build.py. Icons of Phosphor, see",
    "//! assets/fonts/Phosphor-LICENSE.txt.",
]
for module, style, font in [
    ("icon", "regular", "Phosphor"),
    ("icon_fill", "fill", "Phosphor-Fill"),
]:
    css = (source / style / "style.css").read_text()
    known = dict(re.findall(r'\.ph-([a-z0-9-]+):before \{\s*content: "\\([0-9a-f]+)"', css))
    names = sorted(set(re.findall(rf"\b{module}::([A-Z][A-Z0-9_]*)\b", code)))
    points = {name: known[name.lower().replace("_", "-")] for name in names}
    out += ["", f"pub mod {module} {{"]
    out += [f'    pub const {name}: &str = "\\u{{{point}}}";' for name, point in points.items()]
    out += ["}"]
    options = subset.Options(layout_features=[], hinting=False, notdef_outline=True)
    face = subset.load_font(str(source / style / f"{font}.ttf"), options)
    cutter = subset.Subsetter(options)
    cutter.populate(unicodes=[int(point, 16) for point in points.values()])
    cutter.subset(face)
    subset.save_font(face, str(ROOT / "assets" / "fonts" / f"{font}.ttf"), options)
text = "\n".join(out) + "\n"
target = ROOT / "src" / "ui" / "icons.rs"
if not target.exists() or target.read_text() != text:
    target.write_text(text)
