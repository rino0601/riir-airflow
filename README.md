# riir-airflow

> [!CAUTION]
> This project is very^3 early stages of development.
> Among the things listed in the document, there are far more things that haven't been done than have been done.

Rewrite airflow in rust. it might be help to simplify to operate airflow.

[KOREAN(한국어)](./README.ko.md)

> [!NOTE]
> maintainer's mother tongue is Korean. so Korean README.md is accurate than English.

## Goal

- (nearly) drop-in-replacement for apache-airflow
- simplify architecture
- simplify python dependency
- simplify DAG deploy

## DAG compatibility (target)

Existing DAGs, providers, and plugins keep their original Airflow imports:

```python
from airflow.sdk import dag, task
```

At RIIR startup, ported [Airflow 3.4.0 Python public APIs](https://airflow.apache.org/docs/apache-airflow/3.4.0/public-airflow-interface.html) will be bound directly to PyO3 objects under the original Airflow import paths. Unported APIs will continue to use Apache Airflow. No source rewriting or parallel RIIR public API is required in the target design.

See [architecture](./docs/explanation/architecture.md#airflow-python-api) for the target design.

## Examples

Run `mise run examples:basic` to compare the installed Apache Airflow example DAGs with RIIR using the local DAG CLI. See [basic](examples/basic/README.md).

## Serve

Install `riir-airflow` and run `riir-airflow serve`. The Rust Axum listener
serves `/health` on loopback and delegates every other HTTP path to the
compatibility ASGI app in the same process. The compatibility app serves riir
API docs in both modes and mounts Airflow UI, API, and authentication at
`/airflow` in prod. The default wheel includes the runtime dependencies, so
no extra is needed.

The listener accepts `serve --port PORT`. It uses one HTTP/1 port; WebSockets,
HTTP/2, and automatic reload are outside its support scope.

[Architecture and fallback routing](./docs/explanation/architecture.md)
