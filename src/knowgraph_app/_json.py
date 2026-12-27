"""Fast JSON serialization wrapper using orjson when available with stdlib json fallback."""

from __future__ import annotations

import json
from typing import Any

try:
    import orjson as _orjson

    HAS_ORJSON = True

    def loads(data: bytes | bytearray | memoryview | str) -> Any:
        return _orjson.loads(data)

    def dumps_bytes(obj: Any, *, sort_keys: bool = False, indent: bool = False) -> bytes:
        option = 0
        if sort_keys:
            option |= _orjson.OPT_SORT_KEYS
        if indent:
            option |= _orjson.OPT_INDENT_2
        return _orjson.dumps(obj, option=option)

    def dumps_str(obj: Any, *, sort_keys: bool = False, indent: bool = False) -> str:
        return dumps_bytes(obj, sort_keys=sort_keys, indent=indent).decode("utf-8")

except ImportError:  # pragma: no cover - fallback when orjson is unavailable
    HAS_ORJSON = False

    def loads(data: bytes | bytearray | memoryview | str) -> Any:
        if isinstance(data, memoryview):
            data = data.tobytes().decode("utf-8")
        elif isinstance(data, (bytes, bytearray)):
            data = data.decode("utf-8")
        return json.loads(data)

    def dumps_bytes(obj: Any, *, sort_keys: bool = False, indent: bool = False) -> bytes:
        return dumps_str(obj, sort_keys=sort_keys, indent=indent).encode("utf-8")

    def dumps_str(obj: Any, *, sort_keys: bool = False, indent: bool = False) -> str:
        if indent:
            return json.dumps(obj, ensure_ascii=False, sort_keys=sort_keys, indent=2)
        return json.dumps(obj, ensure_ascii=False, sort_keys=sort_keys, separators=(",", ":"))
