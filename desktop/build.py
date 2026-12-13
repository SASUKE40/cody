"""Build and package Cody Desktop on the current platform."""

import json
import os
import platform
import plistlib
import shutil
import struct
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
OUT = ROOT / "target" / "desktop"


def run(*args):
    subprocess.run(args, check=True, cwd=HERE)


def mac_bundle(app):
    contents = app / "Contents"
    resources = contents / "Resources"
    resources.mkdir(parents=True, exist_ok=True)
    png = (HERE / "app.png").read_bytes()
    # ic10 is the 1024px PNG entry in an Apple icon file.
    icon = struct.pack(">4sI4sI", b"icns", len(png) + 16, b"ic10", len(png) + 8)
    (resources / "Cody.icns").write_bytes(icon + png)
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT
    )
    version = json.loads(metadata)["packages"][0]["version"]
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleName": "Cody",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleIdentifier": "com.github.sasuke40.cody",
        "CFBundleExecutable": "cody-desktop",
        "CFBundleIconFile": "Cody.icns",
        "CFBundlePackageType": "APPL",
        "NSHighResolutionCapable": True,
    }))
    run("codesign", "--force", "--sign", "-", contents / "MacOS" / "cody")
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--deep", "--strict", app)


def build():
    system = {"darwin": "macos", "win32": "windows", "linux": "linux"}[sys.platform]
    arch = {"AMD64": "x86_64", "aarch64": "arm64"}.get(platform.machine(), platform.machine().lower())
    stem = OUT / f"cody-desktop-{system}-{arch}"
    app = OUT / "Cody.app"
    folder = app / "Contents" / "MacOS" if system == "macos" else OUT / "bin"
    folder.mkdir(parents=True, exist_ok=True)
    ext = ".exe" if system == "windows" else ""
    engine = folder / ("cody" + ext)
    gui = folder / ("cody-desktop" + ext)
    os.environ["CGO_ENABLED"] = "0"
    run("cargo", "build", "--release", "--locked", "--target-dir", ROOT / "target")
    shutil.copy2(ROOT / "target" / "release" / engine.name, engine)
    os.environ["CODY_TEST_BIN"] = str(engine)
    # MyGo draws every window itself: the web engine's loader stays out of the binary.
    tags = "mygo_nowebview"
    run("go", "test", "-count=1", "-tags", tags, "./...")
    flags = "-s -w" + (" -H=windowsgui" if system == "windows" else "")
    run("go", "build", "-trimpath", "-tags", tags, "-ldflags", flags, "-o", gui, ".")
    archive = stem.with_suffix(".tar.gz" if system == "linux" else ".zip")
    if system == "macos":
        mac_bundle(app)
        run("ditto", "-c", "-k", "--keepParent", app, archive)
    elif system == "windows":
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as out:
            for path in (gui, engine):
                out.write(path, path.name)
    else:
        with tarfile.open(archive, "w:gz") as out:
            for path in (gui, engine):
                out.add(path, path.name)
    # Verify both executables made it into the exact archive we distribute.
    if system == "linux":
        with tarfile.open(archive) as check:
            for path in (gui, engine):
                item = check.getmember(path.name)
                if not item.mode & 0o111 or check.extractfile(item).read() != path.read_bytes():
                    raise RuntimeError(f"Invalid archive entry for {path.name}")
    else:
        with zipfile.ZipFile(archive) as check:
            for path in (gui, engine):
                name = path.relative_to(OUT).as_posix() if system == "macos" else path.name
                if check.read(name) != path.read_bytes():
                    raise RuntimeError(f"Invalid archive entry for {name}")
    print(archive)


if __name__ == "__main__":
    build()
