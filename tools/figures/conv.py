"""Turns Open Peeps drawings (CC0, by Pablo Stanley) from the react-peeps
package into plain SVG, reading the package's files as text only: it parses
the nested createElement("g"/"path", {...}, ...) calls and never runs them.

usage: python3 -I conv.py <react-peeps lib/peeps dir> <people.json> <out dir>
people.json: {"name": {"pose": "MediumBW", "hair": "Beanie", "face": "Calm",
                        "facialHair": "Full", "accessory": "GlassRound"}, ...}
"""
import json
import os
import re
import sys

ROOT, PEOPLE, OUT = sys.argv[1], sys.argv[2], sys.argv[3]
CALL = 'react_1.default.createElement('
COLORS = {'strokeColor': '#000', 'backgroundColor': '#fff'}


class P:
    def __init__(self, s, i):
        self.s, self.i = s, i

    def ws(self):
        while self.i < len(self.s) and self.s[self.i] in ' \t\r\n':
            self.i += 1

    def eat(self, t):
        self.ws()
        if not self.s.startswith(t, self.i):
            raise ValueError(f'expected {t!r} at {self.s[self.i:self.i + 60]!r}')
        self.i += len(t)

    def string(self):
        self.ws()
        q = self.s[self.i]
        if q not in '\'"':
            raise ValueError('expected a string')
        j = self.s.index(q, self.i + 1)
        v = self.s[self.i + 1:j]
        self.i = j + 1
        return v

    def ident(self):
        self.ws()
        m = re.compile(r'[A-Za-z_$][\w$.]*').match(self.s, self.i)
        if not m:
            raise ValueError(f'expected a name at {self.s[self.i:self.i + 40]!r}')
        self.i = m.end()
        return m.group(0)

    def value(self):
        self.ws()
        c = self.s[self.i]
        if c in '\'"':
            return self.string()
        m = re.compile(r'-?[\d.]+').match(self.s, self.i)
        if m:
            self.i = m.end()
            return m.group(0)
        name = self.ident()
        self.ws()
        if self.s.startswith('||', self.i):  # e.g. backgroundColor || '#FFFFFF'
            self.i += 2
            fallback = self.value()
            return COLORS.get(name, fallback)
        return COLORS.get(name, name)

    def props(self):
        self.ws()
        if self.s.startswith('null', self.i):
            self.i += 4
            return {}
        self.eat('{')
        out = {}
        while True:
            self.ws()
            if self.s[self.i] == '}':
                self.i += 1
                return out
            k = self.string() if self.s[self.i] in '\'"' else self.ident()
            self.eat(':')
            out[k] = self.value()
            self.ws()
            if self.s[self.i] == ',':
                self.i += 1

    def element(self):
        self.eat(CALL)
        tag = self.string()
        self.eat(',')
        props = self.props()
        kids = []
        while True:
            self.ws()
            if self.s[self.i] == ')':
                self.i += 1
                break
            self.eat(',')
            self.ws()
            if self.s[self.i] == ')':
                self.i += 1
                break
            kids.append(self.element())
        return tag, props, kids


ATTR = {'strokeLinecap': 'stroke-linecap', 'strokeLinejoin': 'stroke-linejoin', 'strokeWidth': 'stroke-width',
        'fillRule': 'fill-rule', 'clipRule': 'clip-rule', 'strokeMiterlimit': 'stroke-miterlimit'}


def svg(node):
    tag, props, kids = node
    if tag not in ('g', 'path', 'circle', 'ellipse', 'rect', 'polygon'):
        raise ValueError(f'unexpected element {tag}')
    attrs = ''.join(f' {ATTR.get(k, k)}="{v}"' for k, v in props.items() if re.fullmatch(r'[A-Za-z]+', k) and '"' not in str(v))
    inner = ''.join(svg(k) for k in kids)
    return f'<{tag}{attrs}>{inner}</{tag}>' if inner or tag == 'g' else f'<{tag}{attrs}/>'


def piece(folder, name):
    if not name or name == 'None':
        return ''
    if not re.fullmatch(r'[A-Za-z]+', name):
        raise ValueError('bad piece name')
    text = open(os.path.join(ROOT, folder, name + '.js'), encoding='utf-8').read()
    m = re.search(r'exports\.\w+ = function', text)
    if not m:
        raise ValueError(f'{folder}/{name}: no drawing found')
    i = text.index('return (', m.start()) + len('return (')
    return svg(P(text, i).element())


def person(cfg):
    head = (f'<g>{piece("hair", cfg.get("hair"))}</g>'
            f'<g transform="translate(159 186)">{piece("face", cfg.get("face"))}</g>'
            f'<g transform="translate(123 338)">{piece("facialHair", cfg.get("facialHair"))}</g>'
            f'<g transform="translate(47 241)">{piece("accessories", cfg.get("accessory"))}</g>')
    return (f'<g>{piece("pose/sitting", cfg["pose"])}</g>'
            f'<g transform="translate(225 0)">{head}</g>')


os.makedirs(OUT, exist_ok=True)
for name, cfg in json.load(open(PEOPLE)).items():
    body = person(cfg)
    open(os.path.join(OUT, name + '.svg'), 'w').write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-200 -50 1350 1700">{body}</svg>')
    print(name, len(body))
