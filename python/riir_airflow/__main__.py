import sys
from pathlib import Path

from riir_airflow._lowlevel import cli_entry


def cli_app() -> None:
    cli_entry(sys.argv[1:], Path(sys.argv[0]).name)


if __name__ == "__main__":
    cli_app()
