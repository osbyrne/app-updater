"""Verify that every package manifest declares the same SemVer version."""
import pathlib
import re
import sys

SEMVER_RE = re.compile(r'^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$')
MANIFESTS = [
    ('package.blood', re.compile(r'version:\s*"([^"]+)"')),
    ('app_updater/package.blood', re.compile(r'version:\s*"([^"]+)"')),
    ('default.nix', re.compile(r'version\s*=\s*"([^"]+)"')),
    ('bindings/rust/Cargo.toml', re.compile(r'^version\s*=\s*"([^"]+)"', re.MULTILINE)),
]


def main() -> int:
    root = pathlib.Path(__file__).resolve().parents[1]
    versions: dict[str, str] = {}
    for rel, pattern in MANIFESTS:
        text = (root / rel).read_text()
        match = pattern.search(text)
        if not match:
            print(f'Missing version in {rel}', file=sys.stderr)
            return 1
        version = match.group(1)
        if not SEMVER_RE.match(version):
            print(f'Invalid SemVer in {rel}: {version}', file=sys.stderr)
            return 1
        versions[rel] = version

    unique = set(versions.values())
    if len(unique) != 1:
        print('Version mismatch across manifests:', file=sys.stderr)
        for rel, version in versions.items():
            print(f'  {rel}: {version}', file=sys.stderr)
        return 1

    version = next(iter(unique))
    if len(sys.argv) > 1 and sys.argv[1]:
        expected_tag = f'v{version}'
        if sys.argv[1] != expected_tag:
            print(
                f'Tag {sys.argv[1]} does not match manifest version {expected_tag}',
                file=sys.stderr,
            )
            return 1

    print(version)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
