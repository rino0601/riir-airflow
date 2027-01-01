from airflow.dag_processing.bundles.base import BaseDagBundle
from airflow.sdk import DAG, importers


class BundleImporter(importers.AbstractDagImporter[importers.FileDagDefinition]):
    supported_extensions = ["sample"]

    def can_handle(self, definition):
        return True

    def list_dag_definitions(self, bundle, *, safe_mode=True):
        assert isinstance(bundle, BaseDagBundle)
        assert not bundle.supports_versioning
        assert bundle.get_current_version() is None
        assert bundle.refresh() is None
        for source in ("owned.min.mjs", "unowned.mjs"):
            yield importers.DagImportError(source, "routing failure")
        yield importers.FilesystemDagDefinition(bundle.path / "extra.sample")

    def import_definition(self, definition, bundle):
        return importers.DagImportResult(
            definition,
            dags=[DAG(f"{bundle.name}_extra", schedule=None)],
            warnings=[
                importers.DagImportWarning(
                    "extra.sample", "check field", "sample:field"
                ),
                importers.DagImportWarning("extra.sample", "ignored", "UserWarning"),
            ]
            if (bundle.path / "extra.sample").read_text()
            else [],
        )

    def get_source_code(self, definition, dag_id=None):
        return importers.DagSourceCode(f"source of {dag_id}", "text")
