"""Sample a Linux client or capture isolated Rune reference trees."""

import argparse
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


SCENES = ('login-token', 'main', 'unread', 'switcher', 'gif', 'bench', 'bench-dms')


def fields(path):
    return dict(line.split(':', 1) for line in path.read_text().splitlines() if ':' in line)


def gpu_kib(proc):
    # Multiple descriptors can refer to one DRM client. Shared buffers may also
    # appear in process RSS; this column is not additive with CPU memory.
    clients = {}
    for fd in (proc / 'fdinfo').iterdir():
        try:
            info = fields(fd)
        except FileNotFoundError:
            continue  # Descriptor closed while sampling.
        if 'drm-client-id' not in info:
            continue
        key = (info.get('drm-pdev'), info.get('drm-driver'), info['drm-client-id'])
        resident = [v.split() for k, v in info.items() if k.startswith('drm-resident-')]
        if resident:
            clients[key] = sum(int(v[0]) * {'KiB': 1, 'MiB': 1024, 'B': 1/1024}[v[1]]
                               for v in resident if int(v[0]))
    return sum(clients.values()) if clients else None


def sample(args, writer):
    proc = Path('/proc') / str(args.pid)
    keys = ('Rss', 'Pss', 'Anonymous', 'Private_Dirty', 'Swap')
    writer.writerow(['elapsed_s', 'cpu_s', *[k.lower() + '_kib' for k in keys], 'drm_resident_kib'])
    ticks = os.sysconf('SC_CLK_TCK')
    start = time.monotonic()
    birth = None
    for i in range(args.count):
        if i:
            time.sleep(max(0, start + i * args.interval - time.monotonic()))
        stat = (proc / 'stat').read_text().rsplit(')', 1)[1].split()
        if birth is not None and stat[19] != birth:
            sys.exit('PID reused during capture')
        birth = stat[19]
        cpu = (int(stat[11]) + int(stat[12])) / ticks
        memory = fields(proc / 'smaps_rollup')
        writer.writerow([round(time.monotonic() - start, 3), cpu,
                         *[int(memory[k].split()[0]) for k in keys], gpu_kib(proc)])
        sys.stdout.flush()


def scenes(args, writer):
    args.output.mkdir(parents=True, exist_ok=False)
    writer.writerow(['scene', 'process_ms', 'tree_bytes'])
    for scene in SCENES:
        tree = (args.output / (scene + '.json')).resolve()
        with tempfile.TemporaryDirectory() as home:
            env = dict(HOME=home, XDG_CONFIG_HOME=home, XDG_CACHE_HOME=home,
                       XDG_DATA_HOME=home, PATH=os.defpath, LANG='C.UTF-8')
            start = time.monotonic()
            subprocess.run([args.binary.resolve(), '--scene', scene, '--tree', tree],
                           env=env, cwd=home, stdout=sys.stderr, timeout=30, check=True)
            elapsed = time.monotonic() - start
            if not json.loads(tree.read_bytes()):
                sys.exit(f'Empty scene: {scene}')
            writer.writerow([scene, round(elapsed * 1000, 1), tree.stat().st_size])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    live = commands.add_parser('sample')
    live.add_argument('pid', type=int)
    live.add_argument('--count', type=int, default=1)
    live.add_argument('--interval', type=float, default=1)
    live.set_defaults(run=sample)
    render = commands.add_parser('scenes')
    render.add_argument('binary', type=Path)
    render.add_argument('output', type=Path)
    render.set_defaults(run=scenes)
    args = parser.parse_args()
    args.run(args, csv.writer(sys.stdout, lineterminator='\n'))
