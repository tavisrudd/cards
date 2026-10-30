#!/usr/bin/env python3
"""Compare c/pere pairs through the first complete populated terminal frame."""
import argparse
import fcntl
import hashlib
import itertools
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import statistics
import struct
import subprocess
import tempfile
import termios
import time

CSI = re.compile(rb'\x1b\[[0-?]*[ -/]*[@-~]')
BEGIN, END = b'\x1b[?2026h', b'\x1b[?2026l'


def observe(binary, viewer, root, width, marker, core, directory):
    bindir = directory / 'bin'
    bindir.mkdir(exist_ok=True)
    pere = bindir / 'pere'
    pere.unlink(missing_ok=True)
    pere.symlink_to(viewer)
    env = dict(os.environ, PATH=str(bindir) + os.pathsep + os.environ['PATH'],
               TERM='xterm-256color')
    # Stable default faces make the terminal comparison independent of a live theme.
    faces = directory / 'faces.toml'
    faces.write_text('# Built-in defaults for the retained startup comparison.\n')
    env['PERE_FACES'] = str(faces)
    env.pop('LD_PRELOAD', None)
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, width, 0, 0))
    argv = ['taskset', '-c', str(core), str(binary), '--root', str(root), 'list']
    start = time.perf_counter_ns()
    process = subprocess.Popen(argv, stdin=slave, stdout=slave, stderr=slave,
                               cwd=root, env=env, start_new_session=True)
    os.close(slave)
    incoming = bytearray()
    frame = None
    try:
        while time.perf_counter_ns() - start < 10_000_000_000:
            if process.poll() is not None:
                break
            if not select.select([master], [], [], 0.05)[0]:
                continue
            chunk = os.read(master, 65536)
            if b'\x1b[6n' in chunk:
                os.write(master, b'\x1b[1;1R')
            incoming.extend(chunk)
            while END in incoming:
                end = incoming.index(END) + len(END)
                rendered = bytes(incoming[:end])
                del incoming[:end]
                begin = rendered.find(BEGIN)
                if begin < 0:
                    continue
                rendered = CSI.sub(b'', rendered[begin:])
                if marker.encode() in rendered:
                    elapsed = (time.perf_counter_ns() - start) / 1_000_000
                    frame = rendered
                    break
            if frame is not None:
                break
        if frame is None:
            raise RuntimeError(f'No populated frame at width {width}: {bytes(incoming)!r}')
        os.write(master, b'q')
        process.wait(timeout=3)
        if process.returncode:
            raise RuntimeError(f'Viewer exited {process.returncode}')
        return {'startup_ms': elapsed, 'frame_sha256': hashlib.sha256(frame).hexdigest(),
                'argv': argv, 'load': os.getloadavg()}
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
        os.close(master)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('control-c', 'candidate-c', 'control-pere', 'candidate-pere', 'receipt'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--root', type=Path, default=Path.cwd())
    parser.add_argument('--marker', required=True,
                        help='A card label visible in the first frame at both widths')
    parser.add_argument('--widths', default='120,54')
    parser.add_argument('--rounds', type=int, default=12)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    pairs = {'control': (args.control_c.resolve(), args.control_ov.resolve()),
             'candidate': (args.candidate_c.resolve(), args.candidate_ov.resolve()),
             'null': (args.control_c.resolve(), args.control_ov.resolve())}
    rows, summary = [], {}
    orders = list(itertools.permutations(pairs))
    with tempfile.TemporaryDirectory(prefix='c-startup-ab-') as temporary:
        for width in map(int, args.widths.split(',')):
            expected = None
            for number in range(-1, args.rounds):
                for arm in orders[number % len(orders)]:
                    row = observe(*pairs[arm], args.root.resolve(), width, args.marker,
                                  args.cpu, Path(temporary))
                    if expected is None:
                        expected = row['frame_sha256']
                    if row['frame_sha256'] != expected:
                        raise RuntimeError(f'First-frame mismatch: width {width}, {arm}')
                    if number >= 0:
                        rows.append(dict(row, arm=arm, width=width, round=number))
            batches = [{r['arm']: r['startup_ms'] for r in rows
                        if r['width'] == width and r['round'] == number}
                       for number in range(args.rounds)]
            summary[width] = {
                arm: {'median_ms': statistics.median(batch[arm] for batch in batches),
                      'min_ms': min(batch[arm] for batch in batches),
                      'max_ms': max(batch[arm] for batch in batches)} for arm in pairs}
            summary[width]['candidate_ratio'] = statistics.median(
                batch['candidate'] / batch['control'] for batch in batches)
            summary[width]['null_ratio'] = statistics.median(
                batch['null'] / batch['control'] for batch in batches)
    receipt = {'summary': summary, 'rows': rows, 'core': args.cpu,
               'root': str(args.root.resolve()), 'marker': args.marker,
               'binary_sha256': {str(p): hashlib.sha256(p.read_bytes()).hexdigest()
                                 for pair in pairs.values() for p in pair}}
    args.receipt.write_text(json.dumps(receipt, indent=2) + '\n')
    print(json.dumps(summary, indent=2))


if __name__ == '__main__':
    main()
