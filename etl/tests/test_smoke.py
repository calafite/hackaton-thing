import importlib


def test_modules_importable() -> None:
    for name in [
        "etl.pipeline",
        "etl.oracle",
        "etl.sources.ssp_sp",
        "etl.sources.dadoscrimesp",
        "etl.sources.synthetic",
    ]:
        assert importlib.import_module(name) is not None
