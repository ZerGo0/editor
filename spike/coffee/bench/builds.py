import os
import plistlib
import shutil
import subprocess
import time
from pathlib import Path

import disk

BINARY = "coffee-editor"
RUNS = 5
GO_BUILD_TIMEOUT = 900
PROFILES = {"debug": [], "release": ["--release"]}


def timed(command, cwd, env=None, timeout=None):
    start = time.time()
    subprocess.run(command, cwd=cwd, check=True, env=env, timeout=timeout)
    return time.time() - start


def rust(project):
    target = project / "target"
    changed = project / "app" / "src" / "editor" / "paint.rs"
    subprocess.run(["cargo", "fetch", "--locked"], cwd=project, check=True)
    result = {}
    for profile, flags in PROFILES.items():
        command = ["cargo", "build", "--locked", *flags]
        clean = []
        for _ in range(RUNS):
            shutil.rmtree(target, ignore_errors=True)
            clean.append(timed(command, project))
        result[profile] = {
            "clean_s": clean,
            "folder": disk.size(target),
            "crates": disk.crate_sizes(project, target),
        }
        incremental = []
        for _ in range(RUNS):
            os.utime(changed)
            incremental.append(timed(command, project))
        result[profile]["incremental_s"] = incremental
    return result


def bundle(project, out):
    app = out / "Coffee Editor.app"
    shutil.rmtree(app, ignore_errors=True)
    programs = app / "Contents" / "MacOS"
    programs.mkdir(parents=True)
    shutil.copy2(project / "target" / "release" / BINARY, programs / BINARY)
    info = {
        "CFBundleExecutable": BINARY,
        "CFBundleIdentifier": "com.zergo0.editor.coffee-spike",
        "CFBundleName": "Coffee Editor",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": "0.1.0",
        "LSMinimumSystemVersion": "14.0",
        "NSHighResolutionCapable": True,
    }
    (app / "Contents" / "Info.plist").write_bytes(plistlib.dumps(info))
    subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
    return app, {"app_size": disk.size(app), "binary_size": (programs / BINARY).stat().st_size}


def go(repository, out):
    cache = out / "go-cache"
    build = repository / "build"
    env = {**os.environ, "GOCACHE": str(cache)}
    seconds = timed(["go", "tool", "mygo", "build"], repository, env, GO_BUILD_TIMEOUT)
    app = next(Path(build).glob("darwin-*/Editor.app"))
    return app, {"clean_s": [seconds], "folder": disk.size(cache) + disk.size(build), "app_size": disk.size(app)}
