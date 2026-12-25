"""Create a portable Windows ZIP. Only explicit release files are allowed."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import struct
import sys
import tomllib
from zipfile import ZipFile, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parent.parent
os.chdir(ROOT / '.work')
version = tomllib.loads(Path('Cargo.toml').read_text(encoding='utf-8'))['package']['version']
platform = sys.argv[1] if len(sys.argv) > 1 else 'x86_64-pc-windows-msvc'
metadata = json.loads(subprocess.check_output([
    'cargo', 'metadata', '--locked', '--format-version', '1', '--filter-platform', platform]))
build = Path(metadata['target_directory'])
if len(sys.argv) > 1:
    build /= platform
build /= 'release'
dist = ROOT / 'dist'
dist.mkdir(exist_ok=True)
bundle = dist / f'Resonara-Windows-x64-{version}.zip'
update = dist / 'resonara-windows-x64.exe'
shutil.copyfile(build / 'resonara.exe', update)
# Fail a release if Windows would fall back to its default process icon.
ico = Path("packaging/windows/resonara.ico").read_bytes()
exe = update.read_bytes()
for i in range(struct.unpack_from("<H", ico, 4)[0]):
    size, offset = struct.unpack_from("<II", ico, 6 + i*16 + 8)
    if size < 16 or ico[offset:offset+size] not in exe:
        raise RuntimeError(f"Missing Windows icon resource #{i}")
notices = ["Dependency sources and license notices."]
for package in metadata['packages']:
    if package['source'] is None:
        continue
    name, v = package['name'], package['version']
    source = package["source"]
    if source.startswith("registry+"):
        source = f"https://crates.io/api/v1/crates/{name}/{v}/download"
    notices.append(f"\n{name} {v} | {package['license']} | {source}")
    base = Path(package['manifest_path']).parent
    for folder in [base, base / 'fonts', base / 'src' / 'fonts', base / 'third_party' / 'fiat']:
        if not folder.is_dir():
            continue
        for file in sorted(folder.iterdir()):
            if file.is_file() and any(s in file.name.lower() for s in ['license', 'copying', 'notice', 'ofl.txt']):
                notices.extend([file.name, file.read_text(encoding='utf-8',errors='replace')])

with ZipFile(bundle, 'w', compression=ZIP_DEFLATED, compresslevel=9) as archive:
    for name in ['resonara.exe']:
        archive.write(build / name, name)
    for name in ['LICENSE', 'README.md', 'native/LICENSE-engine', 'classic/docs/ThirdParty.txt']:
        archive.write(ROOT / name, name)
    for file in [*Path("assets/fonts").glob("*LICENSE*"), Path("assets/icons/LICENSE.txt")]:
        archive.write(file, "docs/" + file.as_posix())
    archive.writestr('docs/Crates.txt', '\n'.join(notices))
with ZipFile(bundle) as archive:
    assert archive.testzip() is None
    assert archive.read('resonara.exe') == update.read_bytes()
checks = ''.join(f'{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n' for p in [bundle, update])
(dist / 'SHA256SUMS.txt').write_text(checks, encoding='ascii')
print(checks)
