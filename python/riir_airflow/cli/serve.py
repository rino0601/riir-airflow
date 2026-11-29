from dataclasses import dataclass

from riir_airflow.cli._server import run_server
from riir_airflow.configuration import get_settings

INVALID_MODE = "Invalid parameter. Use 'prod' or 'dev'."


@dataclass
class Serve:
    port: int | None = None

    def _run_server(self, mode: str, port: int | None) -> None:
        if not run_server(mode, port):
            print(INVALID_MODE)

    def cli_cmd(self) -> None:
        self._run_server(get_settings().mode, self.port)
