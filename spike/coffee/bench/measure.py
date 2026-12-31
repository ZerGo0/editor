import argparse
import json
import platform
import subprocess
from pathlib import Path

import builds
import fixtures
import launches
from report import Report

PROJECT = Path(__file__).resolve().parent.parent
REPOSITORY = PROJECT.parent.parent
OUT = PROJECT / "out"
FIXTURES = OUT / "fixtures"
SHOTS = OUT / "screenshots"
LATENCY_RUNS = 5
BENCH_TIMEOUT = 300
COFFEE_APP = OUT / "Coffee Editor.app" / "Contents" / "MacOS" / builds.BINARY


def store(name, result):
    (OUT / f"{name}.json").write_text(json.dumps(result))


def bench(name, out, file):
    command = [COFFEE_APP, "--bench", name, out, FIXTURES, FIXTURES / file]
    return subprocess.run(command, timeout=BENCH_TIMEOUT)


def build():
    store("build-coffee", builds.rust(PROJECT))


def bundle():
    _, result = builds.bundle(PROJECT, OUT)
    store("bundle", result)


def checks():
    out = OUT / "checks.txt"
    out.unlink(missing_ok=True)
    finished = bench("checks", out, "check.go")
    print(out.read_text() if out.exists() else "The checks wrote no results.")
    finished.check_returncode()


def screenshots():
    SHOTS.mkdir(exist_ok=True)
    finished = [bench("shots", SHOTS, "small.go"), bench("large-shot", SHOTS, "large.go")]
    for process in finished:
        process.check_returncode()


def latency():
    for file in ("small", "large"):
        merged = {}
        for run in range(LATENCY_RUNS):
            out = OUT / f"latency-{file}-{run}.run"
            bench("latency", out, f"{file}.go").check_returncode()
            for key, value in json.loads(out.read_text()).items():
                merged.setdefault(key, []).extend(value if isinstance(value, list) else [value])
        store(f"latency-{file}", merged)


def launch():
    store("launch-coffee", launches.measure(COFFEE_APP, FIXTURES))


def go():
    app, result = builds.go(REPOSITORY, OUT)
    store("build-go", result)
    store("launch-go", launches.measure(app / "Contents" / "MacOS" / "Editor", FIXTURES))


def table():
    cpu = subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip()
    text = Report(OUT).markdown(f"{cpu}, macOS {platform.mac_ver()[0]}")
    results = OUT / "checks.txt"
    if results.exists():
        lines = (line.split("\t") for line in results.read_text().splitlines())
        text += "\n### Checks in the real app\n\n" + "".join(f"- {mark}: {name} {why}\n" for mark, name, why in lines)
    (OUT / "results.md").write_text(text)
    print(text)


COMMANDS = {f.__name__: f for f in (build, bundle, checks, screenshots, latency, launch, go, table)}


def main():
    parser = argparse.ArgumentParser(description="Measure the Coffee editor spike on macOS.")
    parser.add_argument("command", choices=COMMANDS)
    command = parser.parse_args().command
    OUT.mkdir(exist_ok=True)
    if not FIXTURES.exists():
        fixtures.create(FIXTURES)
    COMMANDS[command]()


if __name__ == "__main__":
    main()
