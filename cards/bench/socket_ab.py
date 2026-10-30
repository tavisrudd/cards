#!/usr/bin/env python3
"""Compare retained c executables on generated pretty output, with a control null."""
import argparse
import hashlib
import itertools
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

from retained_ab import EVENTS, fixture, counters, interval


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--control', type=Path, required=True)
    parser.add_argument('--candidate', type=Path, required=True)
    parser.add_argument('--viewer', type=Path, required=True)
    parser.add_argument('--receipt', type=Path, required=True)
    args = parser.parse_args()
    core = min(os.sched_getaffinity(0))
    env = dict(os.environ, PATH=str(args.viewer.parent) + os.pathsep + os.environ['PATH'],
               CLICOLOR_FORCE='1', NO_COLOR='')
    env.pop('NO_COLOR')
    probes = {}
    for name, command in (
        ('aslr', ['setarch', os.uname().machine, '-R', 'true']),
        ('perf', ['perf', 'stat', '-x,', '-e', ','.join(EVENTS), 'true']),
    ):
        result = subprocess.run(command, capture_output=True, env=env)
        probes[name] = {'status': result.returncode, 'stderr': result.stderr.decode()}
    rows, corpus = [], []
    with tempfile.TemporaryDirectory(prefix='c-socket-ab-') as temporary:
        faces = Path(temporary) / 'faces.toml'
        faces.write_text('# Retained transport benchmark uses built-in default faces.\n')
        env['PERE_FACES'] = str(faces)
        faces_hash = hashlib.sha256(faces.read_bytes()).hexdigest()
        for length in (1, 17, 41):
            for size in (8, 16):
                root = Path(temporary) / ('x' * length) / str(size)
                corpus.append({"path_length": length, "size": size, "sha256": fixture(root, size, False)})
                for case, command in (
                    ('list', ['list', '--pretty']),
                    ('brief', ['show-brief', '125', '--pretty', '--no-links']),
                    ('full-pretty', ['show-full', '125', '--pretty']),
                    ('full-plain', ['show-full', '125', '--print']),
                ):
                    expected = None
                    orders = list(itertools.permutations(('control', 'candidate', 'null')))
                    for round_number, order in enumerate([('control', 'candidate', 'null')] + orders):
                        for arm in order:
                            binary = args.candidate if arm == 'candidate' else args.control
                            argv = ['taskset', '-c', str(core), 'env', 'PATH=' + env['PATH'], str(binary), '--root', str(root), *command]
                            if probes['aslr']['status'] == 0:
                                argv = ['setarch', os.uname().machine, '-R', *argv]
                            if probes['perf']['status'] == 0:
                                argv = ['perf', 'stat', '-x,', '-e', ','.join(EVENTS), *argv]
                            start = time.perf_counter_ns()
                            result = subprocess.run(argv, capture_output=True, env=env, timeout=30)
                            elapsed = time.perf_counter_ns() - start
                            if result.returncode:
                                raise RuntimeError(f'{argv}: {result.stderr.decode()}')
                            digest = hashlib.sha256(result.stdout).hexdigest()
                            if expected is None:
                                expected = digest
                            if digest != expected:
                                raise RuntimeError(f'output mismatch: {case}, {arm}')
                            if round_number:
                                rows.append({'case': case, 'path_length': length, 'size': size,
                                             'round': round_number, 'arm': arm, 'wall_ns': elapsed,
                                             'stdout_sha256': digest, 'load': os.getloadavg(),
                                             'counters': counters(result.stderr) if probes['perf']['status'] == 0 else None})
    summary = {}
    for case in sorted({row['case'] for row in rows}):
        ratios, nulls = [], []
        for length in (1, 17, 41):
            for size in (8, 16):
                for round_number in range(1, 7):
                    batch = {row['arm']: row['wall_ns'] for row in rows
                             if (row['case'], row['path_length'], row['size'], row['round'])
                             == (case, length, size, round_number)}
                    ratios.append(batch['candidate'] / batch['control'])
                    nulls.append(batch['null'] / batch['control'])
        summary[case] = {'wall_ratio_median': statistics.median(ratios),
                         'wall_interval': interval(ratios),
                         'null_ratio_median': statistics.median(nulls),
                         'ratio_range': [min(ratios), max(ratios)]}
    receipt = {'core': core, 'faces_sha256': faces_hash, 'corpus': corpus, 'probes': probes, 'summary': summary, 'rows': rows,
               'executables': {name: {'path': str(path), 'sha256': hashlib.sha256(path.read_bytes()).hexdigest()}
                               for name, path in [('control', args.control), ('candidate', args.candidate), ('viewer', args.viewer)]}}
    args.receipt.write_text(json.dumps(receipt, indent=2) + '\n')
    print(json.dumps({'probes': probes, 'summary': summary}, indent=2))


if __name__ == '__main__':
    main()
