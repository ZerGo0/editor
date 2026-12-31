import json
import math
import statistics

MEGABYTE = 1024 * 1024
TOP_CRATES = 5
MISSING = "not measured"


def p95(values):
    return sorted(values)[math.ceil(len(values) * 0.95) - 1]


class Report:
    def __init__(self, out):
        self.results = {f.stem: json.loads(f.read_text()) for f in sorted(out.glob("*.json"))}
        self.rows = []

    def values(self, *path):
        found = self.results
        for key in path:
            found = found.get(key) if isinstance(found, dict) else None
        if found is None:
            return []
        return found if isinstance(found, list) else [found]

    def row(self, title, unit, coffee, go=(), limit=None, than_go=False, scale=1.0):
        coffee, go = ([v / scale for v in values] for values in (coffee, go))
        cells = [title, *self.cells(coffee, unit), *self.cells(go, unit)]
        verdict = ""
        if than_go and coffee and go:
            limit = statistics.median(go)
        if limit is not None:
            measured = MISSING if not coffee else None
            value = statistics.median(coffee) if than_go and coffee else p95(coffee) if coffee else 0
            verdict = measured or ("pass" if (value <= limit if than_go else value < limit) else "FAIL")
        elif than_go:
            verdict = "no Go number"
        self.rows.append(cells + [verdict])

    @staticmethod
    def cells(values, unit):
        if not values:
            return ["-", "-"]
        return [f"{statistics.median(values):.2f} {unit}", f"{p95(values):.2f} {unit}" if len(values) > 1 else "-"]

    def latency(self):
        for file, lines in (("small", "1,000"), ("large", "1,000,000")):
            name = f"latency-{file}"
            for key, title, limit in (
                ("key_1", "Key to frame, 1 cursor", 8),
                ("key_100", "Key to frame, 100 cursors", None),
                ("scroll", "Scroll to frame", 8),
            ):
                self.row(f"{title}, {lines} lines", "ms", self.values(name, key), limit=limit)
            self.row(f"Open, {lines} lines", "ms", self.values(name, "open_ms"))
            self.row(f"Events without a frame in 1 s, {lines} lines", "", self.values(name, "missed"))

    def launches(self):
        coffee, go = (lambda key: self.values("launch-coffee", key)), (lambda key: self.values("launch-go", key))
        self.row("Start to first finished frame", "ms", coffee("first_frame_ms"), limit=500)
        self.row("Start to window on screen", "ms", coffee("window_ms"), go("window_ms"))
        self.row("Memory idle, 1,000 lines", "MB", coffee("memory"), go("memory"), than_go=True, scale=MEGABYTE)
        large = coffee("large_memory"), go("large_memory")
        self.row("Memory, 1,000,000 lines", "MB", *large, than_go=True, scale=MEGABYTE)
        self.row("Idle CPU over 10 s", "%", coffee("idle_cpu"), go("idle_cpu"), limit=1)

    def builds(self):
        go = lambda key: self.values("build-go", key)
        self.row("App size", "MB", self.values("bundle", "app_size"), go("app_size"), than_go=True, scale=MEGABYTE)
        for profile in ("debug", "release"):
            rust = lambda key: self.values("build-coffee", profile, key)
            go_time, go_folder = (go("clean_s"), go("folder")) if profile == "release" else ((), ())
            self.row(f"Clean {profile} build", "s", rust("clean_s"), go_time)
            self.row(f"Incremental {profile} build", "s", rust("incremental_s"))
            compared = profile == "release"
            folder = rust("folder")
            self.row(f"Build folder, {profile}", "MB", folder, go_folder, than_go=compared, scale=MEGABYTE)

    def crates(self):
        lines = []
        for profile in ("debug", "release"):
            sizes = self.results.get("build-coffee", {}).get(profile, {}).get("crates", {})
            top = [f"{name} {size / MEGABYTE:.1f} MB" for name, size in list(sizes.items())[:TOP_CRATES]]
            lines.append(f"- {profile}: {', '.join(top) or MISSING}")
        return lines

    def markdown(self, machine):
        self.latency()
        self.launches()
        self.builds()
        head = ["Measure", "Coffee median", "Coffee p95", "Go median", "Go p95", "Pass mark"]
        table = [head, ["---"] * len(head), *self.rows]
        lines = ["## Coffee editor spike", "", machine, ""]
        lines += [f"| {' | '.join(row)} |" for row in table]
        if "build-go" not in self.results:
            lines += ["", "The Go app was skipped: it did not build in this job."]
        lines += ["", "### Crates that use the most space in the build folder", "", *self.crates()]
        return "\n".join(lines) + "\n"
