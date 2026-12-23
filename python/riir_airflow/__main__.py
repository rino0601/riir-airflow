import sys
from pathlib import Path

from riir_airflow._lowlevel import cli_entry


def cli_app() -> None:
    try:
        cli_entry(sys.argv[1:], Path(sys.argv[0]).name)
    except ModuleNotFoundError as error:
        if error.name not in {
            "airflow",
            "attr",
            "attrs",
            "dateutil",
            "jinja2",
            "jwt",
            "pendulum",
            "pluggy",
            "starlette",
            "upath",
            "wrapt",
        }:
            raise
        raise SystemExit(
            f"{error}. Install Python compatibility libraries and Apache Airflow "
            "with uv add 'riir-airflow[compat,api-server]'"
        ) from None


if __name__ == "__main__":
    cli_app()
