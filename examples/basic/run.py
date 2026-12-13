"""Show that RIIR can load the same example DAGs as stock Airflow."""

import json
import os
import subprocess
import sys
from importlib.metadata import distribution
from pathlib import Path
from tempfile import TemporaryDirectory

# Airflow 3.x no longer copies example DAGs into the DAGs folder; point the
# local DAG scan at the installed package instead of copying or modifying them.
EXAMPLE_DAGS = Path(distribution("apache-airflow").locate_file("airflow/example_dags"))


def environment(home: Path) -> dict[str, str]:
    home.mkdir()
    env = {
        key: value
        for key, value in os.environ.items()
        if key != "AIRFLOW_HOME"
        and key != "AIRFLOW_CONFIG"
        and not key.startswith("AIRFLOW__")
    }
    env.update(
        AIRFLOW_HOME=str(home),
        AIRFLOW__CORE__DAGS_FOLDER=str(EXAMPLE_DAGS),
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{home / 'airflow.db'}",
        AIRFLOW__LOGGING__LOGGING_LEVEL="CRITICAL",
        NO_COLOR="1",
    )
    return env


def run(module: str, args: list[str], env: dict[str, str]) -> str:
    command = [sys.executable, "-m", module, *args]
    print(f"$ {module.replace('_', '-')} {' '.join(args)}", flush=True)
    result = subprocess.run(
        command, env=env, capture_output=True, text=True, timeout=180
    )
    print(result.stdout, end="", flush=True)
    if result.stderr:
        print(result.stderr, file=sys.stderr, end="", flush=True)
    result.check_returncode()
    return result.stdout


def inspect(module: str, env: dict[str, str]) -> set[str]:
    args = ["dags", "list", "--local", "-o", "json"]
    if module == "airflow":
        args.extend(["--columns", "dag_id"])
    dags = json.loads(run(module, args, env))
    errors = json.loads(
        run(module, ["dags", "list-import-errors", "--local", "-o", "json"], env)
    )
    if errors:
        raise SystemExit(f"{module}: unexpected import errors: {errors}")
    ids = {dag["dag_id"] for dag in dags}
    if not ids:
        raise SystemExit(f"{module}: no example DAGs loaded")
    if len(ids) != len(dags):
        raise SystemExit(f"{module}: duplicate DAG IDs")
    return ids


def main() -> None:
    with TemporaryDirectory(prefix="riir-example-basic-") as temp:
        root = Path(temp)
        stock = environment(root / "stock")
        riir = environment(root / "riir")
        # Airflow's list command queries the metadata DB even with --local.
        run("airflow", ["db", "migrate"], stock)
        expected = inspect("airflow", stock)
        actual = inspect("riir_airflow", riir)
        if actual != expected:
            raise SystemExit(
                f"Missing DAGs: {sorted(expected - actual)}; "
                f"unexpected DAGs: {sorted(actual - expected)}"
            )
        print(f"Loaded all {len(actual)} example DAGs with zero import errors.")


if __name__ == "__main__":
    main()
