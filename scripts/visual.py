#!/usr/bin/env python3
"""Draw the views in visual.json before and after a change, and write a page to review them.

    scripts/visual.py                 this tree against where it left the default branch
    scripts/visual.py --base HEAD     only the changes not committed yet
    scripts/visual.py --twice         this tree against itself: any difference is an error

The base is built and drawn here too, so no pictures are kept in git. Nothing needs a display, a
graphics driver or an account. Fails when something can't be built or drawn, not when a view looks
different.
"""

import argparse
import base64
import ctypes
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from dataclasses import dataclass, field, fields
import fnmatch
import hashlib
from html import escape
from itertools import accumulate
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zlib


ROOT = Path(__file__).resolve().parent.parent
MANIFEST = 'scripts/visual.json'
SIGNATURE = b'\x89PNG\r\n\x1a\n'
# Seconds of the scene's own clock before the picture: menus and panels have finished opening.
AT = '1'
# For one view. An unoptimized build takes a few seconds.
PATIENCE = 120
STATUSES = ('failed', 'changed', 'added', 'removed', 'unchanged')


# Pictures

@dataclass
class Picture:
    """RGBA rows, top first."""
    width: int
    height: int
    rows: list

    def row(self, y, width):
        """A row as if the picture were larger, clear where it isn't."""
        row = self.rows[y] if y < self.height else b''
        return row.ljust(width * 4, b'\0')


def unfilter(kind, line, above):
    """Undoes one of PNG's five row filters for four bytes per pixel."""
    if kind == 0:
        return line
    if kind == 1:
        out = bytearray(len(line))
        for c in range(4):
            out[c::4] = bytes(v & 255 for v in accumulate(line[c::4]))
        return bytes(out)
    if kind == 2:
        return bytes((a + b) & 255 for a, b in zip(line, above))
    out = bytearray(4) + line
    above = bytes(4) + above
    if kind == 3:
        for i in range(4, len(out)):
            out[i] = (out[i] + (out[i - 4] + above[i]) // 2) & 255
    elif kind == 4:
        for i in range(4, len(out)):
            left, up, corner = out[i - 4], above[i], above[i - 4]
            a, b, c = abs(up - corner), abs(left - corner), abs(left + up - 2 * corner)
            out[i] = (out[i] + (left if a <= b and a <= c else up if b <= c else corner)) & 255
    else:
        raise ValueError(f'unknown row filter {kind}')
    return bytes(out[4:])


def decode(data):
    """Reads the kind of PNG that Rune's snapshots are: 8-bit RGBA, not interlaced."""
    if data[:8] != SIGNATURE:
        raise ValueError('not a PNG')
    at, packed, header = 8, [], None
    while at < len(data):
        size, kind = struct.unpack('>I4s', data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        if kind == b'IHDR':
            header = struct.unpack('>IIBBBBB', body)
        elif kind == b'IDAT':
            packed.append(body)
        at += size + 12
    if not header or header[2:] != (8, 6, 0, 0, 0):
        raise ValueError('not an 8-bit RGBA picture')
    width, height = header[:2]
    raw, stride = zlib.decompress(b''.join(packed)), width * 4 + 1
    if len(raw) != stride * height:
        raise ValueError('cut short')
    rows, above = [], bytes(width * 4)
    for y in range(0, len(raw), stride):
        above = unfilter(raw[y], raw[y + 1:y + stride], above)
        rows.append(above)
    return Picture(width, height, rows)


def encode(picture):
    def chunk(kind, body):
        return struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body))

    header = struct.pack('>IIBBBBB', picture.width, picture.height, 8, 6, 0, 0, 0)
    raw = b''.join(b'\0' + row for row in picture.rows)
    return SIGNATURE + chunk(b'IHDR', header) + chunk(b'IDAT', zlib.compress(raw)) + chunk(b'IEND', b'')


@dataclass
class Difference:
    pixels: int
    # Of the larger of the two sizes.
    total: int
    # Left, top, right and bottom of the area with every change.
    box: tuple


DIM = bytes(v // 4 for v in range(256))
MARK = bytes((255, 0, 200, 255))


def difference(before, after):
    """What changed, with it marked on the dimmed new picture; None if nothing did.

    The comparison is exact. Rune draws these on the processor with fixed fonts, a fixed clock and
    its own animation time, so equal code gives equal bytes and a tolerance would only hide things.
    """
    width, height = max(before.width, after.width), max(before.height, after.height)
    pixels, rows, xs, ys = 0, [], [], []
    for y in range(height):
        old, new = before.row(y, width), after.row(y, width)
        line = bytearray(new.translate(DIM))
        line[3::4] = b'\xff' * width
        if old != new:
            pairs = zip(memoryview(old).cast('I'), memoryview(new).cast('I'))
            moved = [x for x, (a, b) in enumerate(pairs) if a != b]
            for x in moved:
                line[x * 4:x * 4 + 4] = MARK
            pixels += len(moved)
            xs += moved[0], moved[-1]
            ys.append(y)
        rows.append(bytes(line))
    if not pixels:
        return None
    box = min(xs), ys[0], max(xs) + 1, ys[-1] + 1
    return Difference(pixels, width * height, box), Picture(width, height, rows)


def compare_files(before, after, marked):
    """Compares two snapshots and writes `marked` if they differ."""
    old, new = before.read_bytes(), after.read_bytes()
    if old == new:
        return None
    found = difference(decode(old), decode(new))
    if not found:
        return None
    change, picture = found
    marked.write_bytes(encode(picture))
    return change


# Views

@dataclass
class View:
    name: str
    scene: str
    size: str
    reference: str
    # Discord's articles don't say at what scale their pictures were taken, and the layout is the same
    # at any. 1 is an ordinary screen's, where a shift of one pixel shows most, and quickest to draw.
    scale: float = 1
    theme: str = 'dark'
    # What "auto" finds the system set to.
    system: str = 'dark'
    # Of the server, channel and conversation lists: compact, default or spacious.
    density: str = 'default'
    compact_messages: bool = False
    language: str = 'en'

    def config(self):
        """Runecord's settings for the view. Everything left out has its default."""
        return ''.join(f'{key} = {json.dumps(value)}\n' for key, value in {
            'theme': self.theme,
            'nav_density': self.density,
            'compact': self.compact_messages,
            'language': self.language,
            # Dictionaries differ from one computer to the next.
            'spellcheck': False,
        }.items())

    def settings(self):
        system = f' (system {self.system})' if self.theme == 'auto' else ''
        messages = 'compact' if self.compact_messages else 'default'
        return (f'scene {self.scene}, {self.size} at {self.scale:g}x, theme {self.theme}{system}, '
                f'{self.density} density, {messages} messages, language {self.language}')


def read_views(text):
    """The views and references of a manifest, or a ValueError that says what is wrong with it."""
    manifest = json.loads(text)
    references, known = manifest['references'], {f.name for f in fields(View)}
    views = {}
    for entry in manifest['views']:
        name = entry.get('name', '(no name)')
        if extra := entry.keys() - known:
            raise ValueError(f'{name}: unknown {", ".join(sorted(extra))}')
        if missing := {'name', 'scene', 'size', 'reference'} - entry.keys():
            raise ValueError(f'{name}: no {", ".join(sorted(missing))}')
        if name in views:
            raise ValueError(f'{name}: listed twice')
        if entry['reference'] not in references:
            raise ValueError(f'{name}: no reference {entry["reference"]}')
        views[name] = View(**entry)
    return views, references


# Drawing

def install_fonts(wanted, folder):
    """Downloads the pinned fonts once, and returns a fontconfig file that knows no others.

    Text is set in Inter, which Rune brings along; these are for what Inter lacks.
    """
    files = folder / 'files'
    shutil.rmtree(files, ignore_errors=True)
    files.mkdir(parents=True)
    for font in wanted:
        package = folder / font['url'].rsplit('/', 1)[-1]
        if not package.exists():
            part = package.with_suffix('.part')
            with urllib.request.urlopen(font['url'], timeout=60) as reply, part.open('wb') as out:
                shutil.copyfileobj(reply, out)
            part.rename(package)
        found = hashlib.sha256(package.read_bytes()).hexdigest()
        if found != font['sha256']:
            sys.exit(f'{package}: its checksum is {found}, not {font["sha256"]}. Delete it to try again.')
        if 'members' not in font:
            shutil.copyfile(package, files / package.name)
            continue
        with tarfile.open(package) as archive:
            for member in font['members']:
                (files / member.rsplit('/', 1)[-1]).write_bytes(archive.extractfile(member).read())
    config = folder / 'fonts.conf'
    alias = '<alias binding="same"><family>{}</family><prefer><family>{}</family></prefer></alias>'
    generic = {'sans-serif': 'DejaVu Sans', 'monospace': 'DejaVu Sans Mono', 'emoji': 'Noto Color Emoji'}
    config.write_text(
        '<?xml version="1.0"?>\n<!DOCTYPE fontconfig SYSTEM "fonts.dtd">\n<fontconfig>\n'
        f'<dir>{escape(str(files))}</dir>\n<cachedir>{escape(str(folder / "cache"))}</cachedir>\n'
        + ''.join(alias.format(*pair) + '\n' for pair in generic.items()) + '</fontconfig>\n')
    return config


def run(binary, arguments, view, fonts):
    """Runs Runecord in an empty home, with nothing of this computer's settings or session."""
    with tempfile.TemporaryDirectory(prefix='runecord-visual-') as home:
        config = Path(home) / 'config.toml'
        config.write_text(view.config() if view else '')
        folders = ('HOME', 'TMPDIR', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME',
                   'XDG_STATE_HOME', 'XDG_RUNTIME_DIR')
        env = dict.fromkeys(folders, home) | {
            'PATH': os.defpath,
            'LD_LIBRARY_PATH': os.environ.get('LD_LIBRARY_PATH', ''),
            'LANG': 'C.UTF-8',
            'LANGUAGE': view.language if view else 'en',
            'TZ': 'UTC0',
            'RUNECORD_CONFIG': str(config),
            'FONTCONFIG_FILE': str(fonts),
            # Rune's own renderer, which needs no driver. Without one to fall back on, a view that
            # it can't draw fails instead of depending on the graphics card.
            'RUNE_CPU_FIRST': 'only',
            'WGPU_BACKEND': 'vulkan',
            'VK_DRIVER_FILES': '/dev/null',
        }
        return subprocess.run([binary, *arguments], env=env, cwd=home, timeout=PATIENCE,
                              capture_output=True, text=True, errors='replace')


def draw(binary, view, picture, fonts):
    """Draws a view, and returns why it couldn't."""
    arguments = ['--scene', view.scene, '--size', view.size, '--scale', f'{view.scale:g}',
                 '--theme', view.system, '--settle', '--at', AT, '--snap', picture]
    try:
        done = run(binary, arguments, view, fonts)
    except subprocess.TimeoutExpired:
        return f'not done after {PATIENCE} seconds'
    if done.returncode:
        how = f'signal {-done.returncode}' if done.returncode < 0 else f'exit code {done.returncode}'
        return f'{how}\n' + '\n'.join(done.stderr.strip().splitlines()[-20:])
    if not picture.exists():
        return 'no picture was written'
    return None


def draw_all(binary, views, folder, fonts):
    """Draws the views into `folder`, and returns what went wrong by view, None for nothing."""
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        errors = pool.map(lambda v: draw(binary, v, folder / f'{v.name}.png', fonts), views.values())
        return dict(zip(views, errors))


def build(tree, target, copy):
    """Builds `tree` and keeps its program as `copy`: the next build puts its own in the same place."""
    # Two trees take turns in `target`, so what an incremental build keeps would mostly fill the disk.
    env = os.environ | {'CARGO_TARGET_DIR': str(target), 'CARGO_INCREMENTAL': '0'}
    # Cargo takes both trees for the same package, and a file older than the last build for unchanged,
    # so it would hand out the other tree's program. Dependencies stay.
    if subprocess.run(['cargo', 'clean', '--locked', '-p', 'runecord'], cwd=tree, env=env).returncode:
        sys.exit(f'{tree} can not be cleaned')
    # Proves that the program is from this very build. Two equal programs wouldn't prove the opposite:
    # a change to a test or a comment makes no difference to them.
    mark = secrets.token_hex(20)
    command = ['cargo', 'rustc', '--locked', '--bin', 'runecord', '--message-format=json-render-diagnostics',
               '--', f'-Clink-arg=-Wl,--build-id=0x{mark}']
    done = subprocess.run(command, cwd=tree, env=env, stdout=subprocess.PIPE, text=True)
    if done.returncode:
        sys.exit(f'{tree} does not build')
    made = [json.loads(line).get('executable') for line in done.stdout.splitlines() if line.startswith('{')]
    shutil.copy2(next(path for path in made if path), copy)
    if bytes.fromhex(mark) not in copy.read_bytes():
        sys.exit(f'Cargo did not build {tree}, but handed out an older program')


def git(*arguments):
    return subprocess.run(['git', '-C', ROOT, *arguments], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def build_base(revision, target, copy):
    """Builds a revision in a worktree of its own, and returns its manifest, None if it has none."""
    with tempfile.TemporaryDirectory(prefix='runecord-base-') as folder:
        tree = Path(folder) / 'tree'
        try:
            git('worktree', 'add', '--detach', str(tree), revision)
            build(tree, target, copy)
            manifest = tree / MANIFEST
            return manifest.read_text() if manifest.exists() else None
        finally:
            # Git forgets a worktree that was only half made, and is still locked, once its folder is
            # gone and it is forced twice. It complains if there was none yet.
            shutil.rmtree(tree, ignore_errors=True)
            subprocess.run(['git', '-C', ROOT, 'worktree', 'remove', '--force', '--force', tree], capture_output=True)


# Judging

@dataclass
class Result:
    view: View
    status: str
    note: str = ''
    # By label, in the order to show them.
    pictures: dict = field(default_factory=dict)


def judge(before, after, old, new, out, labels=('before', 'after')):
    """What became of each view. `before` and `after` are the views by name; `old` and `new` are
    what went wrong drawing them into `out`/before and `out`/after."""
    marked = out / 'difference'
    shutil.rmtree(marked, ignore_errors=True)
    marked.mkdir(parents=True)

    def path(side, name):
        return out / side / f'{name}.png'

    drawn = [n for n in after if n in before and not old[n] and not new[n]]
    with ProcessPoolExecutor() as pool:
        found = dict(zip(drawn, pool.map(
            compare_files, *([path(s, n) for n in drawn] for s in ('before', 'after', 'difference')))))

    results = []
    for name, view in (before | after).items():
        was = {labels[0]: path('before', name)} if name in before and not old[name] else {}
        if name not in after:
            results.append(Result(view, 'removed', pictures=was))
        elif new[name]:
            results.append(Result(view, 'failed', new[name], was))
        elif not was:
            note = f'The base could not draw it: {old[name]}' if name in before else ''
            results.append(Result(view, 'added', note, {labels[1]: path('after', name)}))
        elif change := found[name]:
            left, top, right, bottom = change.box
            note = (f'{change.pixels} pixels ({change.pixels / change.total:.2%}) differ, '
                    f'between ({left}, {top}) and ({right}, {bottom}).')
            if before[name].settings() != view.settings():
                note += f' The view itself changed; it was {before[name].settings()}.'
            results.append(Result(view, 'changed', note, was | {
                labels[1]: path('after', name), 'difference': path('difference', name)}))
        else:
            results.append(Result(view, 'unchanged'))
    return sorted(results, key=lambda r: STATUSES.index(r.status))


def succeeded(results, twice):
    """Looking different is what the page is for, unless the same program drew both."""
    good = {'unchanged'} if twice else set(STATUSES) - {'failed'}
    return all(r.status in good for r in results)


# Reporting

STYLE = '''
:root { color-scheme: light dark; font: 15px/1.5 system-ui, sans-serif; }
body { margin: 2rem auto; padding: 0 1rem; max-width: 110rem; }
h2 { margin: 2.5rem 0 .25rem; text-transform: capitalize; }
h3 { margin: 2rem 0 0; }
p { margin: .25rem 0; }
pre { overflow: auto; padding: .75rem; border: 1px solid; }
small, figcaption { opacity: .75; }
.pictures { display: flex; gap: 1rem; margin-top: .75rem; overflow: auto; align-items: flex-start; }
figure { margin: 0; flex: 0 1 auto; min-width: 0; }
.full figure { flex-shrink: 0; }
img { display: block; max-width: 100%; border: 1px solid #8888; }
.full img { max-width: none; }
'''
SCRIPT = '''
for (const row of document.querySelectorAll('.pictures')) {
  row.addEventListener('click', () => row.classList.toggle('full'));
}
'''


def page(title, facts, results, references):
    """One file with everything in it, so that it can be passed around and opened offline."""
    def reference(view):
        r = references[view.reference]
        client = f'client {escape(r["client"])}' if r['client'] else 'client version unknown'
        return (f'<p><small>Discord: <a href="{escape(r["url"])}">{escape(r["title"])}</a>, '
                f'edited {r["edited"]}, read {r["read"]}, {client}. <b>Its pictures:</b> {escape(r["shows"])} '
                f'<b>Different on purpose:</b> {escape(r["differs"])}</small></p>')

    def entry(result):
        figures = ''.join(
            f'<figure><figcaption>{escape(label)}</figcaption><img alt="{escape(result.view.name)}, {escape(label)}" '
            f'src="data:image/png;base64,{base64.b64encode(path.read_bytes()).decode()}"></figure>'
            for label, path in result.pictures.items())
        note = f'<pre>{escape(result.note)}</pre>' if result.status == 'failed' else f'<p>{escape(result.note)}</p>'
        return (f'<h3 id="{escape(result.view.name)}">{escape(result.view.name)}</h3>'
                f'<p><small>{escape(result.view.settings())}</small></p>'
                f'{note if result.note else ""}{reference(result.view)}<div class="pictures">{figures}</div>')

    body = [f'<h1>{escape(title)}</h1>', *(f'<p>{escape(fact)}</p>' for fact in facts),
            f'<p>{escape(count(results))}. Click pictures to see them at full size.</p>']
    for status in STATUSES:
        of = [r for r in results if r.status == status]
        if of and status != 'unchanged':
            body += [f'<h2>{status}</h2>', *map(entry, of)]
        elif of:
            listed = ''.join(f'<li>{escape(r.view.name)} <small>{escape(r.view.settings())}</small></li>' for r in of)
            body.append(f'<h2>{status}</h2><ul>{listed}</ul>')
    return (f'<!doctype html><html lang="en"><meta charset="utf-8"><title>{escape(title)}</title>'
            f'<meta name="viewport" content="width=device-width"><style>{STYLE}</style>'
            f'<body>{"".join(body)}<script>{SCRIPT}</script></body></html>\n')


def count(results):
    tally = {s: sum(r.status == s for r in results) for s in STATUSES}
    return ', '.join(f'{n} {status}' for status, n in tally.items() if n)


def summary(title, results):
    """The outcome in Markdown, for the terminal and the workflow's summary."""
    lines = [f'### {title}', '', f'{count(results)}.', '']
    lines += [f'- {r.status}: `{r.view.name}`' for r in results if r.status != 'unchanged']
    return '\n'.join(lines).rstrip() + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--base', metavar='REVISION', help='what to compare with')
    parser.add_argument('--twice', action='store_true', help='draw this tree twice instead')
    parser.add_argument('--only', metavar='PATTERN', default='*', help="some views, like 'chat*'")
    parser.add_argument('--out', type=Path, default=ROOT / 'target/visual', help='where the page and pictures go')
    args = parser.parse_args()
    if args.base and args.twice:
        parser.error('--twice has no base')

    # Being stopped otherwise skips the cleanup that Ctrl+C gets. `nohup` ignores the second.
    for stop in (signal.SIGTERM, signal.SIGHUP):
        if signal.getsignal(stop) != signal.SIG_IGN:
            signal.signal(stop, lambda number, _: sys.exit(128 + number))

    out = args.out.resolve()
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')).resolve()
    text = (ROOT / MANIFEST).read_text()

    def chosen(text):
        views, references = read_views(text)
        return {n: v for n, v in views.items() if fnmatch.fnmatch(n, args.only)}, references

    views, references = chosen(text)
    if not views:
        parser.error(f'no view matches {args.only}')
    try:
        # As Rune loads it. Without it, symbols and emoji would quietly be missing.
        ctypes.CDLL('libfontconfig.so.1')
    except OSError:
        sys.exit('fontconfig is not installed (libfontconfig1 on Debian and Ubuntu)')
    out.mkdir(parents=True, exist_ok=True)
    fonts = install_fonts(json.loads(text)['fonts'], out / 'fonts')

    current = git('describe', '--always', '--dirty', '--abbrev=12')
    after_binary, before_binary = out / 'runecord-after', out / 'runecord-before'
    if args.twice:
        title, labels = f'{current} drawn twice', ('first', 'second')
        build(ROOT, target, after_binary)
        before_binary, before = after_binary, views
    else:
        revision = git('rev-parse', '--verify', f'{args.base}^{{commit}}') if args.base else git('merge-base', 'HEAD', 'origin/HEAD')
        title, labels = f'{revision[:12]} to {current}', ('before', 'after')
        base_text = build_base(revision, target, before_binary)
        build(ROOT, target, after_binary)
        before, old_references = chosen(base_text or text)
        references = old_references | references
        listed = run(before_binary, ['--scene', 'main', '--list-scenes'], None, fonts)
        if listed.returncode:
            sys.exit(f'The base does not list its scenes: {listed.stderr}')
        scenes = set(listed.stdout.split())
        before = {n: v for n, v in before.items() if v.scene in scenes}

    old = draw_all(before_binary, before, out / 'before', fonts)
    new = draw_all(after_binary, views, out / 'after', fonts)
    results = judge(before, views, old, new, out, labels)
    facts = ['Drawn by Rune on the processor, at noon on 24 December 2026 UTC.',
             'Fonts: Inter from Rune, ' + ', '.join(f['name'] for f in json.loads(text)['fonts']) + '.',
             'Discord\'s articles name no client version, window size or scale, so compare layout and '
             'proportions with their pictures, not pixels.']
    (out / 'index.html').write_text(page(title, facts, results, references))
    told = summary(title, results)
    print(f'{told}\n{out / "index.html"}')
    if path := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(path, 'a') as file:
            file.write(told)
    return 0 if succeeded(results, args.twice) else 1


if __name__ == '__main__':
    sys.exit(main())
