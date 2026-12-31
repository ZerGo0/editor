import json
import os
import subprocess
from collections import Counter

BLOCK_BYTES = 512


def size(path):
    seen = set()
    total = 0
    for folder, folders, files in os.walk(path):
        for name in files + folders:
            info = os.lstat(os.path.join(folder, name))
            if info.st_ino not in seen:
                seen.add(info.st_ino)
                total += info.st_blocks * BLOCK_BYTES
    return total


def crate_sizes(project, target):
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    packages = json.loads(subprocess.check_output(command, cwd=project))["packages"]
    names = {}
    for package in packages:
        for alias in [package["name"], *(t["name"] for t in package["targets"] if t["kind"] == ["lib"])]:
            names[alias.replace("-", "_")] = package["name"]
    by_length = sorted(names, key=len, reverse=True)
    sizes = Counter()
    seen = set()
    for folder, _, files in os.walk(target):
        for name in files:
            path = os.path.join(folder, name)
            info = os.lstat(path)
            if info.st_ino in seen:
                continue
            seen.add(info.st_ino)
            parts = os.path.relpath(path, target).replace("-", "_").split(os.sep)
            stems = [part.removeprefix("lib") for part in reversed(parts)]
            owner = next((names[n] for s in stems for n in by_length if s == n or s.startswith((n + "_", n + "."))), "other")
            sizes[owner] += info.st_blocks * BLOCK_BYTES
    return dict(sizes.most_common())
