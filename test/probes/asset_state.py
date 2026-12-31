import asyncio
from dataclasses import FrozenInstanceError, asdict

from riir_airflow import _bootstrap


class Rejected(ValueError):
    pass


class Backend:
    def serialize_asset_state_store_to_ref(self, *, value, key, scope):
        if key != "cursor" or value != 17:
            raise AssertionError((key, value))
        raise Rejected(scope)


def main():
    _bootstrap.activate()
    from airflow.sdk.execution_time.context import AssetStateStoreAccessor

    for identity in (
        {"name": "orders"},
        {"uri": "s3://bucket/orders"},
        {"name": "orders", "uri": "s3://bucket/orders"},
    ):
        store = AssetStateStoreAccessor(**identity)
        scopes = set()
        for asynchronous in (False, True):
            try:
                if asynchronous:
                    asyncio.run(store.aset("cursor", 17))
                else:
                    store.set("cursor", 17)
            except Rejected as error:
                (scope,) = error.args
            else:
                raise AssertionError("Worker backend rejection was lost")
            assert asdict(scope) == {
                "asset_id": None,
                "name": None,
                "uri": None,
                **identity,
            }
            scopes.add(scope)
            try:
                scope.name = "changed"
            except FrozenInstanceError:
                pass
            else:
                raise AssertionError("Mutable asset scope")
        assert len(scopes) == 1


main()
