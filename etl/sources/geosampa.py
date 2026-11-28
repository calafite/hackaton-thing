"""GeoSampa / IPVS socio-territorial vulnerability layer — NOT yet wired.

Integration point for the IPVS (Indice Paulista de Vulnerabilidade Social)
extract. Until the layer lands, the pipeline emits vulnerability_norm = 0.0
and logs a loud degradation warning; the composite demand remains driven by
weighted crimes, population density and the circulation proxy.
"""

from __future__ import annotations

import logging

import geopandas as gpd

log = logging.getLogger(__name__)


def load_vulnerability() -> gpd.GeoDataFrame | None:
    log.warning(
        "GeoSampa/IPVS vulnerability layer not wired — emitting "
        "vulnerability_norm = 0.0 for all microzones (degraded D_i context)"
    )
    return None
