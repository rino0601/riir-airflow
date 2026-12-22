import os
from contextlib import asynccontextmanager
from functools import partial
from importlib.metadata import version
from pathlib import Path

from riir_airflow._bootstrap import activate
from riir_airflow._core.asgi_bridge import ASGIRuntime
from starlette.applications import Starlette


def _create_app(mount_path: str) -> Starlette:
    # The replacements implement 3.4.0 internals. Later API servers can require
    # different SDK and auth manager interfaces even in patch releases.
    if version("apache-airflow") == "3.4.0":
        activate()
    from airflow.api_fastapi.app import cached_app, get_auth_manager_cls
    from airflow.api_fastapi.auth.tokens import get_signing_args
    from airflow.configuration import AIRFLOW_HOME
    from airflow.utils import db

    # Initialize signing before the execution API validates its configuration.
    get_signing_args()
    already_initialized = Path(
        os.environ.get("AIRFLOW_HOME", AIRFLOW_HOME), "standalone_admin_password.txt"
    ).exists()
    if not already_initialized:
        # Set up DB tables
        db.initdb()

        # Airflow 3 defaults to SimpleAuthManager, which creates its own
        # credentials. Keep standalone admin creation for the FAB manager.
        if any(
            base.__module__.startswith("airflow.providers.fab.auth_manager.")
            for base in get_auth_manager_cls().__mro__
        ):
            from airflow.providers.fab.auth_manager.cli_commands.utils import (
                get_application_builder,
            )

            with get_application_builder() as appbuilder:
                appbuilder.sm.create_admin_standalone()

    airflow_app = cached_app()

    # Starlette only dispatches lifespan to the outer router.
    @asynccontextmanager
    async def lifespan(_: Starlette):
        async with airflow_app.router.lifespan_context(airflow_app) as state:
            yield state

    app = Starlette(lifespan=lifespan)
    app.mount(mount_path, airflow_app)
    return app


def start_compat_runtime(mount_path: str) -> ASGIRuntime:
    return ASGIRuntime(partial(_create_app, mount_path))
