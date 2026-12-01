#!/usr/bin/env python3
"""Converts ECMA-376's presetShapeDefinitions.xml into src/documents/drawing/presets.txt.

Usage: python3 tools/preset_shapes.py presetShapeDefinitions.xml > src/documents/drawing/presets.txt

The XML ships with ECMA-376 Part 1 (also in Apache POI, poi/src/main/resources/org/apache/poi/
sl/draw/geom/). Each output line is one shape; fields are separated by '|':

    name|adjust defaults|guides|text rect|path;path;...

  adjust defaults  name=value,...            (the avLst)
  guides           name=formula;...          (the gdLst, formula tokens space-separated)
  text rect        l t r b                   (guide names or numbers)
  path             attrs:commands            attrs are w=,h=,fill=,stroke= (only when not
                                             default); commands are space-separated:
                   M x y | L x y | A wR hR stAng swAng | Q x1 y1 x y | C x1 y1 x2 y2 x y | Z
Handles, connection sites and extrusion flags are dropped: a previewer does not need them.
"""
import sys
import xml.etree.ElementTree as ET


def local(tag):
    return tag.split('}')[-1]


def kids(e, name):
    return [c for c in e if local(c.tag) == name]


def main(path):
    root = ET.parse(path).getroot()
    out = []
    for shape in root:
        name = local(shape.tag)
        av, gd, rect, paths = [], [], '', []
        for part in shape:
            t = local(part.tag)
            if t == 'avLst':
                for g in kids(part, 'gd'):
                    f = g.get('fmla').split()
                    assert f[0] == 'val' and len(f) == 2, (name, f)
                    av.append(f"{g.get('name')}={f[1]}")
            elif t == 'gdLst':
                for g in kids(part, 'gd'):
                    gd.append(f"{g.get('name')}={' '.join(g.get('fmla').split())}")
            elif t == 'rect':
                rect = ' '.join(part.get(k) for k in 'ltrb')
            elif t == 'pathLst':
                for p in kids(part, 'path'):
                    attrs = []
                    for k, default in (('w', None), ('h', None), ('fill', 'norm'), ('stroke', 'true')):
                        v = p.get(k)
                        if v is not None and v != default:
                            attrs.append(f'{k}={v}')
                    cmds = []
                    for c in p:
                        ct = local(c.tag)
                        pts = [f"{q.get('x')} {q.get('y')}" for q in kids(c, 'pt')]
                        if ct == 'moveTo':
                            cmds.append('M ' + pts[0])
                        elif ct == 'lnTo':
                            cmds.append('L ' + pts[0])
                        elif ct == 'arcTo':
                            cmds.append(f"A {c.get('wR')} {c.get('hR')} {c.get('stAng')} {c.get('swAng')}")
                        elif ct == 'quadBezTo':
                            cmds.append('Q ' + ' '.join(pts))
                        elif ct == 'cubicBezTo':
                            cmds.append('C ' + ' '.join(pts))
                        elif ct == 'close':
                            cmds.append('Z')
                        else:
                            raise ValueError((name, ct))
                    paths.append(','.join(attrs) + ':' + ' '.join(cmds))
        line = '|'.join([name, ','.join(av), ';'.join(gd), rect, ';'.join(paths)])
        assert '\n' not in line
        out.append(line)
    sys.stdout.write('\n'.join(sorted(out)) + '\n')


if __name__ == '__main__':
    main(sys.argv[1])
