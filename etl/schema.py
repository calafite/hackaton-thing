"""Schema validation helpers for instance/solution artefacts."""

from __future__ import annotations

import json
from pathlib import Path

import jsonschema

SCHEMA_DIR = Path(__file__).resolve().parent.parent / "schemas"


def load_schema(name: str) -> dict:
    return json.loads((SCHEMA_DIR / name).read_text())


def validate(doc: dict, schema_name: str = "instance.v1.schema.json") -> None:
    jsonschema.validate(doc, load_schema(schema_name))
