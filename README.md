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

## Installation and HTTP server

- `uv add riir-airflow` installs the CLI without external Python runtime dependencies. Run `riir-airflow serve` for the loopback `/health` endpoint.
- `uv add 'riir-airflow[compat]'` installs Python DAG and provider compatibility libraries without Apache Airflow.
- `uv add 'riir-airflow[compat,api-server]'` also installs Apache Airflow. The same listener serves the UI, API, authentication, and API docs (`/airflow/docs`) under `/airflow` in both modes.

The listener accepts `serve --port PORT`. It uses one HTTP/1 port; WebSockets,
HTTP/2, and automatic reload are outside its support scope.

[Architecture and fallback routing](./docs/explanation/architecture.md)
