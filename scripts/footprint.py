"""Measure release binaries on a dedicated Xvfb display, without a user profile."""

import argparse
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import time

from baseline import fields


METRICS = {
    'release_bytes': 'Release (unstripped)',
    'stripped_bytes': 'Stripped',
    'rss_bytes': 'Idle RSS',
    'pss_bytes': 'Idle PSS',
    'peak_bytes': 'Peak RSS',
    'startup_ms': 'Startup',
}


def launch(binary):
    with tempfile.TemporaryDirectory() as home:
        env = dict(HOME=home, XDG_RUNTIME_DIR=home, PATH=os.defpath, LANG='C.UTF-8',
                   DISPLAY=os.environ['DISPLAY'], XAUTHORITY=os.environ['XAUTHORITY'])
        start = time.monotonic()
        with subprocess.Popen([binary], env=env, cwd=home, stdout=subprocess.DEVNULL) as child:
            try:
                while True:
                    if child.poll() is not None:
                        raise RuntimeError(f'{binary.name} exited before mapping a window')
                    # Xvfb has no window manager or other clients on this display.
                    windows = subprocess.run(['xdotool', 'search', '--onlyvisible', '--maxdepth',
                                              '1', '--name', '.'], stdout=subprocess.PIPE, timeout=5)
                    if windows.returncode == 0 and windows.stdout:
                        break
                    if time.monotonic() - start > 30:
                        raise TimeoutError(f'{binary.name} did not map a window')
                    time.sleep(0.005)
                startup = (time.monotonic() - start) * 1000
                time.sleep(3)
                proc = Path('/proc') / str(child.pid)
                memory = fields(proc / 'smaps_rollup')
                status = fields(proc / 'status')
                return dict(startup_ms=startup, rss_bytes=int(memory['Rss'].split()[0]) * 1024,
                            pss_bytes=int(memory['Pss'].split()[0]) * 1024,
                            peak_bytes=int(status['VmHWM'].split()[0]) * 1024)
            finally:
                child.kill()


def measure(binary):
    with tempfile.TemporaryDirectory() as directory:
        stripped = Path(directory) / binary.name
        subprocess.run(['strip', '-o', stripped, binary], check=True)
        runs = [launch(stripped) for _ in range(3)]
        result = {key: median(run[key] for run in runs) for key in runs[0]}
        result['peak_bytes'] = max(run['peak_bytes'] for run in runs)
        result.update(release_bytes=binary.stat().st_size, stripped_bytes=stripped.stat().st_size)
        return result


def summary(current, base):
    print('## Linux release footprint\n')
    print('Fresh login window under Xvfb. Startup to visible window; idle after 3 s. '
          'Median of three launches, maximum peak RSS. No regression thresholds.\n')
    print('| Binary | Metric | Default branch | Current | Change |')
    print('|---|---|---:|---:|---:|')
    for name in sorted(current.keys() | base.keys()):
        for key, label in METRICS.items():
            old = base.get(name, {}).get(key)
            new = current.get(name, {}).get(key)
            scale, unit = (1, 'ms') if key.endswith('_ms') else (1024**2, 'MiB')
            before = '—' if old is None else f'{old / scale:.2f} {unit}'
            after = '—' if new is None else f'{new / scale:.2f} {unit}'
            change = '—'
            if old and new is not None:
                change = f'{(new - old) / scale:+.2f} {unit} ({(new - old) / old:+.2%})'
            print(f'| `{name}` | {label} | {before} | {after} | {change} |')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('binaries', nargs='+', type=Path)
    parser.add_argument('--base', type=Path)
    args = parser.parse_args()
    current = {binary.name: measure(binary) for binary in args.binaries}
    args.output.write_text(json.dumps(current, indent=2) + '\n')
    summary(current, json.loads(args.base.read_text()) if args.base else {})
