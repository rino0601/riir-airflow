import os
from pathlib import Path

from airflow.dag_processing.bundles.base import BaseDagBundle, BundleVersion


class ExternalBundle(BaseDagBundle):
    def __init__(self, *, source, versioned, **kwargs):
        super().__init__(**kwargs)
        self.source = Path(source)
        self.supports_versioning = versioned
        self.current = None

    @property
    def path(self):
        return self.base_dir / "dags"

    def initialize(self):
        self.path.mkdir(parents=True, exist_ok=True)
        super().initialize()

    def refresh(self):
        assert self.is_initialized
        with self.lock():
            revision = self.source.read_text()
            if revision == "offline":
                raise RuntimeError("source unavailable")
            self.current = BundleVersion(revision, {"revision": revision})
            (self.path / "probe.py").write_text(
                f'from airflow.sdk import DAG\ndag = DAG("{self.name}", schedule=None)\n'
            )

    def get_current_version(self):
        return self.current if self.supports_versioning else None


class TaskBundle(ExternalBundle):
    @property
    def path(self):
        return self.base_dir / (self.version or str(os.getpid()))

    def initialize(self):
        super().initialize()
        if self.version == "one" and self.version_data == {"revision": "one"}:
            (self.path / "manual.py").write_bytes(self.source.read_bytes())

    def refresh(self):
        self.current = BundleVersion("one", {"revision": "one"})
        (self.path / "manual.py").write_bytes(self.source.read_bytes())
