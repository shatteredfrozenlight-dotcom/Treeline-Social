"""Builds the illustrated people for Voices from Open Peeps (CC0, by Pablo
Stanley), for both apps:

    apps/desktop/ui/figures.js
    apps/android/app/src/main/assets/figures.json

    python3 -I tools/figures/build.py <react-peeps lib/peeps dir>

(react-peeps on npm: `npm pack react-peeps`, then lib/peeps inside it.)
The package's files are only read as text (conv.py parses the drawing
calls); none of its code is run.

Each figure: its bounds [x, y, w, h] and its shapes as [dx, dy, kind, d]:
kind "i" is ink (dark lines and fills), "p" is paper (skin and light
clothes), which the apps light with the fire; a trailing "e" means the
shape fills even-odd (holes cut out of it).
"""
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, '..', '..'))
SRC = sys.argv[1]
TMP = os.path.join(HERE, '.out')

subprocess.run([sys.executable, '-I', os.path.join(HERE, 'conv.py'), SRC, os.path.join(HERE, 'people.json'), TMP], check=True)

NUM = re.compile(r'-?\d+\.?\d*(?:e-?\d+)?')


def short(d):
    # One decimal is plenty at the size they're drawn.
    def r(m):
        v = round(float(m.group(0)), 1)
        return ('%g' % v)
    return NUM.sub(r, d)


def flatten(svg):
    """Walks <g transform="translate(x y)"> / <path> and yields (dx, dy, kind, d)."""
    out, stack = [], [(0.0, 0.0)]
    for tok in re.finditer(r'<g\b([^>]*)>|</g>|<path\b([^>]*?)/?>', svg):
        if tok.group(0).startswith('</g'):
            stack.pop()
        elif tok.group(0).startswith('<g'):
            dx, dy = stack[-1]
            # The offset can come anywhere among the group's settings.
            m = re.search(r'transform="translate\(([-\d.]+)[ ,]+([-\d.]+)\)"', tok.group(1))
            if m:
                dx, dy = dx + float(m.group(1)), dy + float(m.group(2))
            stack.append((dx, dy))
        else:
            attrs = dict(re.findall(r'([\w-]+)="([^"]*)"', tok.group(2)))
            fill = attrs.get('fill', '#000').lower()
            if fill == 'none' or 'd' not in attrs:
                continue
            kind = 'p' if fill in ('#fff', '#ffffff', 'white') else 'i'
            # Shapes with holes cut in them (eyes, gaps) fill even-odd.
            if attrs.get('fill-rule') == 'evenodd':
                kind += 'e'
            dx, dy = stack[-1]
            # A shape can carry its own offset too.
            m = re.search(r'translate\(([-\d.e]+)[ ,]+([-\d.e]+)\)', attrs.get('transform', ''))
            if m:
                dx, dy = dx + float(m.group(1)), dy + float(m.group(2))
            out.append([round(dx, 1), round(dy, 1), kind, short(attrs['d'])])
    return out


people = json.load(open(os.path.join(HERE, 'people.json')))
# Each figure's measured bounds (from rendering it once in a browser).
boxes = json.load(open(os.path.join(HERE, 'boxes.json')))
# Where each one sits (seat point and whether they need a seat or the ground).
seats = json.load(open(os.path.join(HERE, 'seats.json')))
figs = []
for name in people:
    svg = open(os.path.join(TMP, name + '.svg')).read()
    figs.append({'box': boxes[name], 'seat': seats[name], 'p': flatten(svg)})

data = json.dumps(figs, separators=(',', ':'))
head = ('// The people around the fire in Voices: Open Peeps by Pablo Stanley\n'
        '// (CC0, free for any use), built by tools/figures/build.py. Do not edit.\n')
open(os.path.join(ROOT, 'apps/desktop/ui/figures.js'), 'w').write(head + 'const FIGURE_ART = ' + data + ';\n')
assets = os.path.join(ROOT, 'apps/android/app/src/main/assets')
os.makedirs(assets, exist_ok=True)
open(os.path.join(assets, 'figures.json'), 'w').write(data)
print(len(figs), 'figures,', len(data) // 1024, 'KB')
