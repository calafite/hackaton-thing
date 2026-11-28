"""MIP gap oracle: solves downsampled instances to optimality via
scipy.optimize.milp (HiGHS) to bound the heuristic gap. Offline tool only —
never in the request path.
"""

from __future__ import annotations


def main() -> int:
    raise NotImplementedError("etl.oracle: scaffold only")


if __name__ == "__main__":
    raise SystemExit(main())
