# Basic: load the Apache Airflow example DAGs

From the repository root, run:

```sh
mise run examples:basic
```

The example uses the official example DAGs from the locked Apache Airflow
dependency, without copying or modifying them. It points the DAGs folder at the
installed `airflow/example_dags` package, runs the stock Airflow CLI and the
RIIR CLI in separate temporary Airflow homes, then verifies that their nonempty
DAG ID sets match exactly and neither reports import errors. The temporary
metadata database is used only for the stock CLI and is removed afterward. No
scheduler or tasks are started.

The RIIR commands demonstrated are:

```sh
export AIRFLOW__CORE__DAGS_FOLDER="$(python -c 'from importlib.metadata import distribution; print(distribution("apache-airflow").locate_file("airflow/example_dags"))')"
riir-airflow dags list --local
riir-airflow dags list-import-errors --local
```

Use `-o json` for machine-readable output. Both commands fail on import
errors; the default mode parses local files, not serialized metadata.
This demonstrates DAG loading compatibility, not task execution or a
complete Rust DAG parser.

CI runs this example after `mise run check` in the same job. The example
is not part of the commit hook.
