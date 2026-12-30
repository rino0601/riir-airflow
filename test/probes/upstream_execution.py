import atexit
import json
import sys
from collections import Counter
from importlib.metadata import distribution
from pathlib import Path


def start_profile():
    sources = {}
    for package in ("apache-airflow-core", "apache-airflow-task-sdk"):
        files = distribution(package).files
        paths = {
            str(file.locate()): str(file)
            for file in files or ()
            if file.suffix == ".py" and file.parts[0] == "airflow"
        }
        if not paths:
            raise RuntimeError(f"No Python source files recorded for {package}")
        sources.update(paths)

    counts = Counter()

    def profile(frame, event, arg):
        if event == "call":
            source = sources.get(frame.f_code.co_filename)
            if source is not None:
                counts[source] += 1

    def finish(metric_path, mode):
        active = sys.getprofile() is profile
        sys.setprofile(None)
        if not active:
            raise RuntimeError("DAG probe profiler was disabled")
        result = {
            "file_count": len(counts),
            "call_events": counts.total(),
            "files": counts,
        }
        Path(metric_path).with_suffix(f".{mode}.json").write_text(json.dumps(result))

    atexit.register(sys.setprofile, None)
    sys.setprofile(profile)
    return finish
