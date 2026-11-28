"""Cross-tier contract smoke checks. The real round-trip test (ETL writes
instance -> Rust solves -> solution validates) lands once both sides exist;
this guards the schema files themselves.
"""

import json
from pathlib import Path

SCHEMAS_DIR = Path(__file__).resolve().parent.parent / "schemas"


def test_schema_files_parse() -> None:
    for name in ("instance.v1.schema.json", "solution.v1.schema.json"):
        doc = json.loads((SCHEMAS_DIR / name).read_text())
        assert doc["$schema"], name


def test_versions_pinned() -> None:
    instance = json.loads((SCHEMAS_DIR / "instance.v1.schema.json").read_text())
    solution = json.loads((SCHEMAS_DIR / "solution.v1.schema.json").read_text())
    assert instance["properties"]["schema"]["const"] == 1
    assert solution["properties"]["schema"]["const"] == 1
