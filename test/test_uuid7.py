import re

from riir_airflow import _lowlevel


def test_uuid7_hex_format_and_order():
    values = [_lowlevel.uuid7_hex() for _ in range(32)]
    assert all(re.fullmatch(r"[0-9a-f]{32}", value) for value in values)
    assert all(value[12] == "7" for value in values)
    assert all(value[16] in "89ab" for value in values)
    assert values == sorted(values)
    assert len(set(values)) == len(values)
