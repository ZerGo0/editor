import os
import statistics
import subprocess
import threading
import time

import macos

RUNS = 5
WINDOW_TIMEOUT = 60
SETTLE_SECONDS = 5
LARGE_SETTLE_SECONDS = 10
IDLE_SECONDS = 10
QUIT_TIMEOUT = 10
FIRST_FRAME = "COFFEE_FIRST_FRAME_GPU_DONE"


class App:
    def __init__(self, command):
        env = {**os.environ, "COFFEE_PROBE": "1"}
        self.start = time.time()
        self.process = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, text=True)
        self.first_frame = None
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        for line in self.process.stdout:
            if line.startswith(FIRST_FRAME):
                self.first_frame = float(line.split()[1])

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.terminate()
        try:
            self.process.wait(QUIT_TIMEOUT)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()


def measure(binary, folder):
    result = {name: [] for name in ("window_ms", "first_frame_ms", "memory", "large_memory", "idle_cpu")}
    for _ in range(RUNS):
        with App([binary, folder, folder / "small.go"]) as app:
            shown = macos.wait_for_window(app.process, WINDOW_TIMEOUT)
            result["window_ms"].append((shown - app.start) * 1000)
            time.sleep(SETTLE_SECONDS)
            if app.first_frame:
                result["first_frame_ms"].append((app.first_frame - app.start) * 1000)
            result["memory"].append(macos.footprint(app.process.pid))
            before, began = macos.cpu_seconds(app.process.pid), time.time()
            time.sleep(IDLE_SECONDS)
            used = macos.cpu_seconds(app.process.pid) - before
            result["idle_cpu"].append(used / (time.time() - began) * 100)
        with App([binary, folder, folder / "large.go"]) as app:
            macos.wait_for_window(app.process, WINDOW_TIMEOUT)
            time.sleep(LARGE_SETTLE_SECONDS)
            result["large_memory"].append(macos.footprint(app.process.pid))
        print({name: round(statistics.median(v), 2) for name, v in result.items() if v}, flush=True)
    return result
