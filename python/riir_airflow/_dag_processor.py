"""Internal worker for one refresh of configured local DAG bundles."""

from riir_airflow import _bootstrap, _lowlevel

if __name__ == "__main__":
    _bootstrap.activate()
    from airflow.configuration import conf

    database = _lowlevel._sqlite_path(
        conf.get("database", "sql_alchemy_conn"), "DAG processor"
    )
    _lowlevel._prepare_local_bundle(str(database), None)
