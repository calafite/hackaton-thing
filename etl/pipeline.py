"""ETL entry point: SSP-SP / dadoscrimesp sources -> instance artefact.

Produces the versioned instance JSON consumed by solver-api/CLI, per
schemas/instance.v1.schema.json. Falls back to etl.sources.synthetic
(loudly) when real data is unavailable.
"""

from __future__ import annotations


def main() -> int:
    raise NotImplementedError("etl.pipeline: scaffold only")


if __name__ == "__main__":
    raise SystemExit(main())
