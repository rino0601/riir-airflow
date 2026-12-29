import os
import subprocess
import sys

import pytest


@pytest.mark.parametrize("native", [False, True])
def test_public_auth_manager_contract(tmp_path, migrated_db_factory, native):
    env = dict(
        os.environ,
        AIRFLOW_HOME=str(tmp_path),
        AIRFLOW__CORE__EXECUTOR="LocalExecutor",
        AIRFLOW__DATABASE__SQL_ALCHEMY_CONN=f"sqlite:///{tmp_path / 'airflow.db'}",
        AIRFLOW__CORE__SIMPLE_AUTH_MANAGER_ALL_ADMINS="False",
        AIRFLOW__API_AUTH__JWT_SECRET="test-signing-key-for-base-auth-manager" * 2,
    )
    migrated_db_factory.prepare(tmp_path, env)
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import asyncio
import inspect
import sys
import warnings

if sys.argv[1] == "True":
    from riir_airflow import _bootstrap

    _bootstrap.activate()

from airflow.api_fastapi.auth.managers import base_auth_manager
from airflow.api_fastapi.auth.managers.base_auth_manager import (
    BaseAuthManager, COOKIE_NAME_JWT_TOKEN, ExtendedResourceMethod, ResourceMethod,
)
from airflow.api_fastapi.auth.managers.models.resource_details import AccessView, AssetDetails
from airflow.api_fastapi.auth.managers.simple.simple_auth_manager import SimpleAuthManager
from airflow.api_fastapi.auth.managers.simple.user import SimpleAuthManagerUser
from airflow.models.asset import AssetModel
from airflow.models.team import Team
from airflow.models.variable import Variable
from airflow.utils.session import create_session
from jwt import InvalidTokenError

assert BaseAuthManager is base_auth_manager.BaseAuthManager
assert BaseAuthManager.__module__ == base_auth_manager.__name__
assert issubclass(SimpleAuthManager, BaseAuthManager)
assert inspect.iscoroutinefunction(BaseAuthManager.get_user_from_token)
assert COOKIE_NAME_JWT_TOKEN == "_token"
assert tuple(ResourceMethod) == ("GET", "POST", "PUT", "DELETE")
assert str(ExtendedResourceMethod.MENU) == "MENU"

class PartialManager(BaseAuthManager):
    serialize_user = SimpleAuthManager.serialize_user
    get_url_login = SimpleAuthManager.get_url_login
    is_authorized_configuration = SimpleAuthManager.is_authorized_configuration
    is_authorized_connection = SimpleAuthManager.is_authorized_connection
    is_authorized_asset = SimpleAuthManager.is_authorized_asset
    is_authorized_asset_alias = SimpleAuthManager.is_authorized_asset_alias
    is_authorized_pool = SimpleAuthManager.is_authorized_pool
    is_authorized_variable = SimpleAuthManager.is_authorized_variable
    is_authorized_view = SimpleAuthManager.is_authorized_view
    is_authorized_custom_view = SimpleAuthManager.is_authorized_custom_view
    filter_authorized_menu_items = SimpleAuthManager.filter_authorized_menu_items

class MissingDeserializer(PartialManager):
    is_authorized_dag = SimpleAuthManager.is_authorized_dag

class MissingDagAuthorization(PartialManager):
    deserialize_user = SimpleAuthManager.deserialize_user

class CompleteManager(MissingDeserializer):
    deserialize_user = SimpleAuthManager.deserialize_user

CompleteManager()
for manager_type in (BaseAuthManager, MissingDeserializer, MissingDagAuthorization):
    try:
        manager_type()
    except TypeError:
        pass
    else:
        raise AssertionError(f"{manager_type} was instantiated")

viewer = SimpleAuthManagerUser(username="viewer", role="viewer")
operator = SimpleAuthManagerUser(username="operator", role="op", teams=["blue"])
manager = SimpleAuthManager()

assert manager.batch_is_authorized_dag([{"method": ResourceMethod.GET}], user=viewer)
assert not manager.batch_is_authorized_dag(
    [{"method": "GET"}, {"method": "POST"}, {}], user=viewer
)
assert not manager.batch_is_authorized_connection([{"method": "GET"}], user=viewer)
assert manager.batch_is_authorized_connection([{"method": "GET"}], user=operator)
assert manager.filter_authorized_dag_ids(dag_ids={"a", "b"}, user=viewer) == {"a", "b"}
assert manager.filter_authorized_dag_ids(dag_ids={"a"}, user=viewer, method="PUT") == set()
assets = [AssetDetails(id="1", name="first", uri="first"), AssetDetails()]
assert manager.filter_authorized_assets(assets=assets, user=viewer) == {"1"}
assert manager.filter_authorized_assets(assets=assets, user=viewer, method="DELETE") == set()
assert manager.authorize_view(access_view=AccessView.AUDIT_LOGS_ALL, user=viewer) is False

class LegacyViewManager(SimpleAuthManager):
    def is_authorized_view(self, *, access_view, user):
        if access_view == AccessView.AUDIT_LOGS_ALL:
            raise KeyError(access_view)
        return user.get_id() == viewer.get_id()

with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    legacy = LegacyViewManager()
    assert legacy.authorize_view(access_view=AccessView.AUDIT_LOGS_ALL, user=viewer) is False
assert any("cannot map" in str(warning.message) for warning in caught)

class AssetScopedManager(SimpleAuthManager):
    def filter_authorized_assets(self, *, assets, user, method="GET"):
        return {asset.id for asset in assets if asset.uri == "visible"}

with create_session() as session:
    session.add_all([Team(name="blue"), Team(name="red")])
    session.flush()
    session.add_all([
        Variable(key="shared-variable", val="test"),
        Variable(key="blue-variable", val="test", team_name="blue"),
        Variable(key="red-variable", val="test", team_name="red"),
    ])
    session.flush()
    allowed_variables = {"shared-variable", "blue-variable"}
    assert manager.get_authorized_variables(user=operator, session=session) == allowed_variables
    assert manager.get_authorized_variables(user=viewer, session=session) == set()
    assert manager.get_authorized_teams(user=operator, session=session) == {"blue"}
    visible = AssetModel(uri="visible")
    session.add_all([visible, AssetModel(uri="hidden")])
    session.flush()
    assert BaseAuthManager.get_authorized_assets(
        AssetScopedManager(), user=viewer, session=session
    ) == {visible.id}
assert manager.get_authorized_variables(user=operator) == allowed_variables

async def token_round_trip():
    token = manager.generate_api_jwt(viewer)
    assert (await manager.get_user_from_token(token)).get_id() == viewer.get_id()
    await asyncio.to_thread(manager.revoke_token, token)
    try:
        await manager.get_user_from_token(token)
    except InvalidTokenError:
        pass
    else:
        raise AssertionError("revoked token accepted")

asyncio.run(token_round_trip())
""",
            str(native),
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
