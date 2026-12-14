import subprocess
import sys

import pytest


@pytest.mark.parametrize(
    "startup",
    [
        "",
        "from riir_airflow import _bootstrap\n_bootstrap.activate()",
        "from airflow.sdk import DayWindow, SegmentWindow\n"
        "from riir_airflow import _bootstrap\n_bootstrap.activate()",
    ],
    ids=["upstream", "riir", "cached-sdk"],
)
def test_partition_window_contract(startup):
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            startup
            + """

import pickle
from datetime import datetime
from enum import Enum
from inspect import signature
from typing import get_type_hints

import attrs
import pytest
from airflow.sdk import (
    DAG,
    Asset,
    DayWindow,
    FixedKeyMapper,
    HourWindow,
    MonthWindow,
    PartitionedAssetTimetable,
    QuarterWindow,
    RollupMapper,
    SegmentWindow,
    StartOfDayMapper,
    WeekWindow,
    YearWindow,
)
from airflow.sdk.definitions.partition_mappers.window import Window
from airflow.serialization.serialized_objects import DagSerialization

assert Window.expected_decoded_type is str
assert Window().direction == Window.Direction.FORWARD
assert get_type_hints(Window.__init__)["direction"] is Window.Direction
assert Window.Direction.BACKWARD == "backward"
assert pickle.loads(pickle.dumps(Window.Direction.BACKWARD)) == Window.Direction.BACKWARD

for window_cls in (HourWindow, DayWindow, WeekWindow, MonthWindow, QuarterWindow, YearWindow):
    assert issubclass(window_cls, Window)
    assert window_cls.expected_decoded_type is datetime
    assert window_cls().serialize() == {"direction": "forward"}
    window = window_cls.deserialize(data={"direction": "backward"})
    assert isinstance(window, window_cls)
    assert window.serialize() == {"direction": "backward"}
    window.direction = Window.Direction.FORWARD
    assert pickle.loads(pickle.dumps(window)).serialize() == {"direction": "forward"}

with pytest.raises(TypeError):
    Window("forward")
with pytest.raises(ValueError, match="not a valid Window.Direction"):
    Window(direction="sideways")
with pytest.raises(KeyError, match="direction"):
    Window.deserialize({})

class CustomWindow(Window):
    class Direction(str, Enum):
        FORWARD = "forward"
        BACKWARD = "backward"

assert isinstance(CustomWindow().direction, CustomWindow.Direction)
assert isinstance(CustomWindow.deserialize({"direction": "backward"}), CustomWindow)

assert signature(SegmentWindow).parameters["segments"].annotation == "Iterable[str]"
segments = SegmentWindow(segments=(key for key in ("eu", "us", "eu")))
assert isinstance(segments, Window)
assert segments.expected_decoded_type is str
assert segments == SegmentWindow(["us", "eu"])
assert segments != SegmentWindow(["us"])
assert pickle.loads(pickle.dumps(segments)) == segments
assert attrs.evolve(segments, segments=["apac"]) == SegmentWindow(["apac"])
for keys, error in [
    ([], "requires at least one segment key"),
    (["eu", ""], "empty string at index 1"),
    (["eu", 42], "got 'int' at index 1: 42"),
]:
    with pytest.raises(ValueError, match=error):
        SegmentWindow(keys)

with pytest.raises(TypeError, match="expects decoded values of type"):
    RollupMapper(upstream_mapper=FixedKeyMapper("all"), window=DayWindow())

for mapper, window, expected in [
    (FixedKeyMapper("all"), segments, {"segments": ["eu", "us"]}),
    (StartOfDayMapper(), DayWindow(direction="backward"), {"direction": "backward"}),
]:
    dag = DAG(
        dag_id="window_rollup",
        schedule=PartitionedAssetTimetable(
            assets=Asset.ref(name="source"),
            default_partition_mapper=RollupMapper(upstream_mapper=mapper, window=window),
        ),
    )
    serialized = DagSerialization.serialize_dag(dag)
    schedule = DagSerialization.deserialize_dag(serialized).timetable
    assert schedule.default_partition_mapper.window.serialize() == expected
""",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
