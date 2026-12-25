"""Build the writable Resonara tree. Never patch the checked-out engine itself."""
import base64
import hashlib
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request
import os

ROOT = Path(__file__).resolve().parents[1]
ENGINE = ROOT / "native" / "engine"
NATIVE = ROOT / "native"
OUT = ROOT / ".work"
REV = "86b261220cee014a7f0c9f3dbdaa54145153e1e8"
SHA256 = "e252d03afcdc4dcae17858d37fd8a9cd2c8fe4a41929d815f4d98b8db7ab3e2a"


def obtain(tmp):
    if (ENGINE / ".git").exists():
        rev = subprocess.check_output(["git", "-C", ENGINE, "rev-parse", "HEAD"], text=True).strip()
        if rev != REV:
            raise RuntimeError("Run git submodule update --init")
        return ENGINE
    # GitHub source ZIPs omit submodules. Fail closed if the archive changed.
    archive = Path(tmp) / "base.tar.gz"
    cache = os.environ.get("RESONARA_ARCHIVE")
    if cache:
        archive = Path(cache)
    else:
        source = subprocess.check_output(
            ["git", "config", "-f", str(ROOT / ".gitmodules"), "--get", "submodule.engine.url"],
            text=True).strip()
        if not source.startswith("https://github.com/"):
            raise RuntimeError("Expected a GitHub source URL")
        repo = source.removeprefix("https://github.com/").removesuffix(".git")
        urllib.request.urlretrieve(f"https://codeload.github.com/{repo}/tar.gz/{REV}", archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA256:
        raise RuntimeError("Wrong source archive")
    with tarfile.open(archive) as src:
        src.extractall(tmp, filter="data")
    [folder] = Path(tmp).glob(f"*-{REV}")
    return folder


def prepare():
    with tempfile.TemporaryDirectory() as tmp:
        src = obtain(tmp)
        if OUT.exists():
            shutil.rmtree(OUT)
        shutil.copytree(src, OUT, ignore=shutil.ignore_patterns(".git", ".github", "target"))
    from brand import apply
    apply(OUT)
    shutil.copyfile(NATIVE / "Cargo.toml", OUT / "Cargo.toml")
    # Run git apply outside the parent repository's index.
    for diff in sorted(NATIVE.glob("*.patch")):
        subprocess.run(["git", "apply", "--whitespace=nowarn", diff], cwd=OUT,
                       env={**os.environ, "GIT_CEILING_DIRECTORIES": str(ROOT)}, check=True)
    for extension, directory in (("png", "assets"), ("ico", "packaging/windows")):
        data = (NATIVE / f"mark.{extension}.b64").read_bytes().split()
        (OUT / directory / f"resonara.{extension}").write_bytes(
            base64.b64decode(b"".join(data), validate=True))
    for file in NATIVE.glob("*.rs"):
        shutil.copyfile(file, OUT / "src" / file.name)
    print(f"Resonara prepared in {OUT}")


if __name__ == "__main__":
    prepare()
