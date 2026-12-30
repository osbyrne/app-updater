"""Synchronize local consumers with a tagged, pushed updater release."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
repo = 'osbyrne/app-updater'


def output(path, *args):
    return subprocess.check_output(args, cwd=path, text=True).strip()


def sync(path, app, rev, tag):
    version = tag.removeprefix('v')

    def edit(name, pattern, replacement):
        file = path / name
        content, count = re.subn(pattern, replacement, file.read_text())
        if not count:
            raise ValueError(f'No updater reference in {file}')
        file.write_text(content)

    workflow = 'release-macos' if app == 'ballpoint' else 'release'
    edit(
        f'.github/workflows/{workflow}.yml',
        repo + r'@[0-9a-f]{40}(?:\s*#\s*v[^\s]+)?',
        f'{repo}@{rev} # {tag}',
    )
    if app == 'ballpoint':
        edit(
            'crates/ballpoint-browser/Cargo.toml',
            f'({repo}",\\s*)(?:rev|tag) = "[^"]+"',
            f'\\g<1>tag = "{tag}"',
        )
        output(path, 'cargo', 'update', '-p', 'app-updater')
        return
    subprocess.run(['nix', 'flake', 'update', 'updater'], cwd=path, check=True)
    locked = json.loads((path / 'flake.lock').read_text())['nodes']['updater']['locked']
    if locked['rev'] != rev or locked['repo'] != 'app-updater':
        raise ValueError(f'Unexpected updater revision in {path}')
    if app == 'macup':
        edit(
            'Package.swift',
            f'({repo}\\.git",\\s*)(?:revision|from): "[^"]+"',
            f'\\g<1>from: "{version}"',
        )
        subprocess.run(['swift', 'package', 'resolve'], cwd=path, check=True)
    if app == 'macclean':
        vendor = path / 'blood/vendor/app_updater'
        for old in vendor.glob('*.blood'):
            if not (root / 'app_updater' / old.name).exists():
                old.unlink()
        for source in (root / 'app_updater').glob('*.blood'):
            shutil.copyfile(source, vendor / source.name)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('macclean', 'macup', 'ballpoint', 'store'):
        parser.add_argument('--' + name, type=Path, required=True)
    paths = vars(parser.parse_args())
    version = output(root, sys.executable, str(root / 'scripts/check-version.py'))
    tag = f'v{version}'
    head = output(root, 'git', 'rev-parse', 'HEAD')
    if output(root, 'git', 'ls-remote', 'origin', 'refs/heads/main').split()[0] != head:
        parser.error('Push the updater to main first')
    tag_refs = output(root, 'git', 'ls-remote', 'origin', f'refs/tags/{tag}', f'refs/tags/{tag}^{{}}')
    if head not in tag_refs.split():
        parser.error(f'Push tag {tag} at HEAD first')
    for checkout in [root, *paths.values()]:
        if output(checkout, 'git', 'status', '--porcelain'):
            parser.error(f'Commit or isolate changes in {checkout} first')
    for name, checkout in paths.items():
        sync(checkout, name, head, tag)
