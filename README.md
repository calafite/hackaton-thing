# YAMA

**Viaturas no lugar certo, antes de o crime acontecer.**

Na capital do Rio de Janeiro, a correlação entre onde o crime é registrado e
onde a atividade policial é registrada é de apenas 0,44. O YAMA existe para
fechar essa distância.

![Aplicação web do YAMA com um plano de 78 veículos sobre o mapa de São Paulo](docs/yama-app.png)

*Plano para 78 veículos em São Paulo: 56,2% de cobertura de risco modelada e
3,5 minutos de tempo médio de resposta modelado.*

O **YAMA** é um sistema de apoio à decisão que indica a um comando de polícia
*onde posicionar suas viaturas* para que as áreas com maior risco de crime
sejam alcançadas mais rápido. Ele lê dados históricos de criminalidade, monta
um mapa de risco da cidade e calcula a melhor posição-base para cada veículo
disponível, respeitando onde cada tipo de veículo pode circular.

É uma ferramenta de **prevenção**: posiciona os veículos antes que as
ocorrências aconteçam, deixando a frota pronta para chegar rápido onde o risco
é maior.

**O YAMA em números**

| | |
|---|---|
| **284.941** | boletins de ocorrência de São Paulo alimentam o mapa de risco |
| **8.896 áreas, 800 pontos-base** | a cidade inteira em uma única instância |
| **~1 segundo** | para planejar a cidade inteira; 0,1 segundo nas instâncias pequenas |
| **71,7%** | de cobertura de risco modelada com 120 veículos, 4% da frota de referência |
| **2,8 minutos** | de tempo médio de resposta modelado nesse mesmo plano |
| **3 tipos de veículo** | viatura, moto e equipe tática, cada um com suas regras de doutrina |
| **0 chaves de API** | só dados abertos; a mesma semente sempre produz o mesmo plano |

**Quer ver funcionando?** Leva poucos minutos: [suba o solver e a aplicação
web](#como-rodar-tudo-do-zero), escolha um conjunto de dados e gere um plano
no mapa.

---

## 1. O que é o projeto

Uma aplicação em três camadas:

| Camada | Pasta | O que faz |
|---|---|---|
| **Solver** (Rust) | `solver/` | O motor de otimização e sua API HTTP / linha de comando. Toda a lógica de posicionamento fica aqui. |
| **Pipeline de dados** (Python) | `etl/` | Transforma boletins de ocorrência e dados de mapa em uma *instância*: um arquivo JSON que descreve áreas, demanda, pontos-base candidatos e tempos de deslocamento. |
| **Aplicação web** (React) | `web/` | Permite escolher um conjunto de dados, informar quantos veículos de cada tipo existem, rodar o solver e ler o resultado em um mapa, em linguagem simples. |

As três camadas se comunicam por contratos JSON versionados em `schemas/`. O
modelo formal e as regras de doutrina estão especificados em `ARCHITECTURE.md`
e em `specs/`.

**O que o solver decide**

- **Para onde vai cada veículo.** Cada viatura padrão, moto e equipe tática é
  atribuída a um ponto-base.
- **Quanto cada veículo adicional ajuda.** Uma curva de dimensionamento mostra
  a cobertura para cada tamanho de frota, onde os ganhos começam a diminuir e
  a menor frota que atende às metas de serviço.
- **Como reagir quando veículos ficam ocupados.** O `/rebalance` propõe um
  pequeno número de realocações para cobrir a lacuna deixada por unidades
  empenhadas em ocorrências.

**Regras que ele sempre respeita**

- Zonas proibidas: um tipo de veículo nunca é colocado onde não é permitido
  (por exemplo, só equipes táticas entram em áreas de alto risco armado, e
  apenas em duplas; os demais veículos cobrem essas áreas a partir do
  perímetro).
- Limites de frota por tipo: nunca usa mais veículos de um tipo do que existem.
- Limites de capacidade por ponto-base e por distrito.
- Equidade entre distritos: cada distrito tem uma meta mínima de cobertura,
  de modo que o plano não pode simplesmente concentrar todos os veículos no
  centro da cidade.

## 2. Impacto

O problema que o YAMA enfrenta é o descompasso entre onde o crime acontece e
onde o esforço policial é aplicado.

- **O descompasso é mensurável.** Com os dados abertos do ISP do Rio de
  Janeiro (`etl/isp_map.py`, mapa em `maps/isp-crime-police.html`), a
  correlação de postos entre crimes registrados e atividade policial
  registrada é de cerca de 0,65 no estado e de apenas cerca de 0,44 na
  capital.
- **O posicionamento muda os resultados no modelo.** Na instância de São
  Paulo (8.896 áreas, 800 pontos-base candidatos, 284.941 boletins de
  ocorrência sem duplicatas), posicionar uma frota de 120 veículos
  resulta em 71,7% de cobertura de risco modelada, com tempo médio de resposta
  modelado de 2,8 minutos. Com uma frota enxuta em relação à de referência
  (3.000 veículos), o modelo amplia o alcance de cada veículo, de cerca de
  800 m para cerca de 1,6 km.
- **Torna as escolhas visíveis.** Um comandante consegue ver o que um veículo
  a mais acrescenta, quais distritos precisam de reforço e o que acontece
  quando unidades ficam indisponíveis.

## 3. Como inova

- **Dois modelos clássicos de localização combinados.** Máxima cobertura
  (cobrir o máximo possível de demanda) mais um termo de p-mediana (manter
  baixo o tempo de resposta ponderado pela demanda), em vez de apenas um
  deles.
- **Cobertura que enfraquece com o tempo de deslocamento.** Um veículo não
  cobre um raio fixo. Seu efeito sobre uma área diminui suavemente com o tempo
  de deslocamento, e vários veículos que alcançam a mesma área se somam com
  retornos decrescentes.
- **Doutrina policial como restrição rígida.** Níveis de acesso por zona,
  contenção pelo perímetro de enclaves de alto risco, pareamento obrigatório
  de equipes táticas e capacidade por ponto são impostos pelo solver, não
  deixados para o operador.
- **Frotas mistas com limites reais.** Cada tipo de veículo tem sua própria
  velocidade, alcance, regras de acesso e quantidade disponível.
- **Alcance que depende do tamanho da frota.** Com menos veículos, cada um
  patrulha uma área maior, ao custo de deslocamentos mais longos; com mais
  veículos, cada um se concentra em uma área menor. O alcance é escalado por
  `raiz(frota de referência / frota informada)`, limitado entre 0,5× e 2×.
- **Mais de um veículo onde a demanda exige.** Em áreas densas e com muito
  crime, um único veículo cobre uma parcela menor da demanda, então o solver
  empilha veículos no mesmo ponto-base quando isso compensa. A capacidade de
  cada ponto-base (2 a 4 veículos) acompanha a demanda ao redor.
- **Equidade embutida.** Mínimos por distrito e um termo para o distrito pior
  atendido impedem que o plano otimize a média às custas da periferia.
- **Usa a frota inteira.** Todo veículo disponível é posicionado enquanto
  ainda acrescenta cobertura; o ponto de retornos decrescentes é informado
  apenas como referência.
- **Hora do dia.** Janelas de horário opcionais alteram demanda, níveis de
  zona e tempos de deslocamento por turno.
- **Rápido o bastante para ser interativo.** A instância completa de São Paulo
  é resolvida em cerca de um segundo; instâncias pequenas, em cerca de 0,1
  segundo. A mesma semente sempre produz a mesma resposta.
- **Explica a si mesmo.** A aplicação web descreve cada número em linguagem
  simples.

## 4. Como seria aplicado na vida real

1. **Antes do turno**, a equipe de planejamento carrega o conjunto de dados da
   cidade, informa quantos veículos de cada tipo estão disponíveis naquela
   noite, escolhe um perfil (estável, equilibrado, resposta mais rápida) e
   gera o plano.
2. **A saída** é uma lista de atribuições de veículo a ponto-base, um mapa de
   cobertura, a cobertura de cada distrito comparada à meta e a curva de
   dimensionamento da frota.
3. **Durante o turno**, quando unidades ficam empenhadas, o `/rebalance`
   sugere no máximo algumas realocações curtas, e só quando o ganho compensa
   o custo de mover.
4. **Para orçamento**, a curva de dimensionamento responde "de quantos
   veículos precisamos para atingir as metas?" e "o que cada veículo a mais
   acrescenta?".

## 5. Ferramentas, modelos e APIs utilizados

**Linguagens e frameworks**

| Área | Ferramentas |
|---|---|
| Solver | Rust (edição 2024), `serde` / `serde_json`, `rand` + `rand_chacha` (aleatoriedade com semente), `thiserror`, `axum` + `tokio` (HTTP), `clap` (linha de comando), `tracing` (logs) |
| Pipeline de dados | Python 3.11+, `pandas`, `geopandas`, `h3`, `scipy`, `pyarrow`, `python-calamine`, `openpyxl`, `requests`, `jsonschema`; `osmnx` opcional; `pytest`, `ruff` |
| Web | React 18, TypeScript, Vite 6, MapLibre GL JS, `h3-js` |

**Modelos matemáticos**

- Problema de Localização de Máxima Cobertura (Church & ReVelle, 1974) com
  cobertura probabilística e saturante.
- p-mediana (tempo de resposta ponderado pela demanda).
- Decaimento logístico da cobertura com o tempo de deslocamento, por tipo de
  veículo.
- Termos de equidade: pisos de cobertura por distrito e um termo para o
  distrito pior atendido (maximin).
- Busca: construção gulosa, busca local por trocas de Teitz–Bart e busca
  local iterada com semente; melhor melhoria gulosa para o rebalanceamento.
- Demanda: contagem de crimes ponderada por gravidade em hexágonos H3,
  comprimida por logaritmo e escalada por densidade populacional e circulação.

**Modelos de IA.** A aplicação em si não usa nenhum modelo de aprendizado de
máquina nem de linguagem. O assistente dentro da aplicação é baseado em
regras. Agentes de programação com IA foram usados para ajudar a escrever o
código.

**Fontes de dados e serviços externos**

| Fonte | Uso |
|---|---|
| Exportação de boletins de ocorrência da SSP-SP (`SPDadosCriminais_2026.xlsx`) | Ocorrências georreferenciadas de São Paulo |
| dadoscrimesp (áreas de delegacias + população do Censo 2022) | Polígonos dos distritos e população |
| Dados abertos do ISP-RJ (`ispdados.rj.gov.br`) | Análise de crime versus atividade policial no Rio |
| GeoSampa / IBGE Censo 2022 | Camadas de contexto para o conjunto de dados em hexágonos (`etl/hex_dataset.py`) |
| OpenStreetMap via `osmnx` (opcional) | Pontos-base ajustados às vias, tempos de deslocamento por via |
| Blocos vetoriais do OpenFreeMap | Mapa-base da aplicação web (sem chave de API) |
| Uber H3 | Grade hexagonal das áreas |

**API HTTP do solver** (servida pelo `solver-api`, também sob o prefixo `/api`)

| Método | Caminho | Finalidade |
|---|---|---|
| GET | `/healthz` | Verificação de disponibilidade |
| GET | `/instances` | Nomes dos arquivos de instância disponíveis |
| GET | `/instances/{ref}` | Uma instância em JSON |
| POST | `/plan` | Posiciona a frota e devolve a curva de dimensionamento |
| POST | `/rebalance` | Propõe realocações para um dado estado da frota |

Os erros têm sempre o formato `{"error": {"code": "...", "message": "..."}}`.

---

## Como rodar tudo do zero

### Pré-requisitos

| Ferramenta | Versão | Necessária para |
|---|---|---|
| Git | qualquer versão recente | Clonar o repositório |
| Toolchain do Rust (`rustup`, `cargo`) | 1.85 ou mais nova (edição 2024) | Solver |
| Node.js + npm | Node 20 ou mais novo | Aplicação web |
| Python | 3.11 ou mais novo | Pipeline de dados e seus testes (opcional para apenas rodar a aplicação) |

É preciso acesso à internet para baixar os pacotes e, em execução, para os
blocos do mapa. Os arquivos de instância necessários para rodar a aplicação já
estão no repositório (`data/processed/`), então o pipeline de dados é
opcional.

**Nenhuma variável de ambiente, chave de API ou conta precisa ser
configurada** para rodar e testar o projeto. As variáveis opcionais estão em
[Configuração](#configuração).

Se o Rust não estiver instalado, instale-o com o `rustup`
(<https://rustup.rs>).

### 1. Clonar

```bash
git clone --depth 1 https://github.com/calafite/hackaton-thing.git
cd hackaton-thing
```

O `--depth 1` é opcional; ele só evita baixar o histórico (o repositório inclui
os conjuntos de dados, cerca de 200 MB; o clone leva um ou dois minutos).

### 2. Compilar e iniciar o solver

```bash
cd solver
cargo build --release -p solver-api
./target/release/solver --port 8080 --instances-dir ../data/processed
```

Deixe-o rodando. Verifique em outro terminal:

```bash
curl http://127.0.0.1:8080/healthz        # {"status":"ok"}
```

### 3. Instalar e iniciar a aplicação web

```bash
cd web
npm install
npm run dev
```

Abra <http://localhost:5173>. O painel da esquerda deve indicar que o serviço
de planejamento em Rust está conectado. Escolha um conjunto de dados de
exemplo, ajuste os veículos disponíveis por tipo e gere um plano.

Se o solver não estiver acessível, a aplicação web recorre a um pequeno solver
de demonstração no navegador e identifica os resultados como demonstração.

### 4. Roteiro de teste

Com o solver e a aplicação web rodando, em <http://localhost:5173>:

1. Em **1. Escolha os dados da cidade**, selecione *São Paulo · amostra dia
   todo*. O painel mostra quantas áreas, locais de patrulhamento e setores o
   conjunto contém.
2. Em **2. Defina suas prioridades**, confira o indicador *Serviço de
   planejamento Rust conectado*, mantenha o perfil *Equilibrado* e os veículos
   sugeridos.
3. Clique em **Criar plano de patrulhamento**. O mapa mostra onde cada veículo
   fica, e **3. O que seu plano significa** traz a cobertura de risco, o tempo
   médio de resposta, a situação de cada setor e a curva de dimensionamento.
4. Mude a quantidade de veículos de algum tipo ou o perfil e gere o plano de
   novo para comparar. Com a mesma semente, o mesmo pedido devolve sempre o
   mesmo plano.
5. Para a cidade inteira (8.896 áreas), selecione *servidor: instance* na
   mesma lista e gere o plano; leva cerca de um segundo e, com os 120
   veículos padrão, resulta em 71,7% de cobertura de risco modelada.
6. No painel **Assistente**, experimente "explique a solução" ou "piores
   setores".
7. Opcional: encerre o solver e recarregue a página. A aplicação passa a
   indicar *Modo de demonstração* e usa o solver reduzido do navegador.

Para testar só a API, sem a aplicação web, use o exemplo de `curl` em
[Usando o solver diretamente](#usando-o-solver-diretamente); a resposta
esperada começa com `{"schema":1,"recommended_p":20,...`.

### 5. (Opcional) Reconstruir os dados

```bash
python3 -m venv .venv
.venv/bin/pip install -e ".[dev]"          # acrescente ",osm" dentro dos colchetes para roteamento via OSM
.venv/bin/python -m etl.pipeline --shift all --routing haversine \
    --out data/processed/instance.json --small-out data/processed/instance.small.json
.venv/bin/python -m etl.pipeline --shift night --routing haversine \
    --out data/processed/instance.night.json --small-out data/processed/instance.night.small.json
```

A exportação bruta da SSP-SP (`data/raw/SPDadosCriminais_2026.xlsx`, cerca de
134 MB) não está no repositório porque ultrapassa o limite de tamanho de
arquivo do GitHub. Baixe-a no portal de dados abertos da SSP-SP e coloque-a
nesse caminho. Se o arquivo estiver ausente, o pipeline avisa de forma clara e
gera uma instância sintética no lugar.

Para usar os novos arquivos como exemplos na web, copie os dois arquivos
`*.small.json` para `web/public/examples/`.

### 6. (Opcional) Rodar os testes

```bash
cd solver && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
.venv/bin/pytest -q && .venv/bin/ruff check etl tests-contract
npm --prefix web run lint && npm --prefix web run build
```

Alguns testes do solver leem `data/processed/instance.small.json`; eles são
pulados ou falham se esse arquivo estiver ausente.

---

## Configuração

### Variáveis de ambiente

| Variável | Camada | Padrão | Significado |
|---|---|---|---|
| `VITE_API_BASE` | Web (em build/desenvolvimento) | `/api` | URL base da API do solver. Com o padrão, o servidor de desenvolvimento redireciona `/api` para `http://localhost:8080`. Em um site publicado, defina a URL pública do solver, por exemplo `https://solver.example.org`. |
| `RUST_LOG` | Solver | `info` | Nível/filtro de log do solver (`debug`, `warn`, `solver_api=debug`, ...). |

Nenhuma chave de API ou segredo é necessário.

Exemplo de build de produção da aplicação web:

```bash
VITE_API_BASE=https://solver.example.org npm --prefix web run build   # saída em web/dist
```

### Opções do solver (parâmetros de linha de comando)

| Parâmetro | Padrão | Significado |
|---|---|---|
| `--port` | `8080` | Porta de escuta |
| `--host` | `127.0.0.1` | Endereço de escuta; use `0.0.0.0` para aceitar conexões externas |
| `--instances-dir` | `../data/processed` | Pasta com instâncias `<nome>.json` que as requisições podem referenciar pelo nome |

Se você mudar a porta do solver, mude também o destino do proxy em
`web/vite.config.ts` ou defina `VITE_API_BASE`.

### Opções de planejamento (por requisição)

| Campo | Significado |
|---|---|
| `preset` | `stable_low_move`, `balanced` (padrão) ou `max_response` |
| `p_max` | Maior frota total a considerar |
| `fleet_pool` | Veículos disponíveis por tipo; substitui o `available_units` da instância |
| `busy_units` | Unidades já empenhadas; contam na frota, mas não geram cobertura |
| `sla` | Substitui as metas de cobertura, tempo de resposta e ponto de retornos decrescentes |
| `time_window` / `hour_of_day` | Seleciona uma janela de horário, se a instância as definir |
| `solver` | `algo` (`greedy`, `swap`, `ils`), `seed`, `budget_ms` |

Ajustes avançados em `overrides`: `workload_beta` (quanto a demanda alta reduz
a cobertura de um veículo sozinho; `0` desliga), `reach_scale_min`,
`reach_scale_max` e `reference_fleet_size` (frota em que vale o alcance do
catálogo; substitui `metadata.reference_fleet_size` da instância).

Os tamanhos de frota usados pelo pipeline de dados são definidos em
`etl/config.py` (`FLEET_COUNTS`, `FLEET_COUNTS_SMALL`), assim como a frota de referência
(`REFERENCE_FLEET_SIZE`) e o alcance de cada tipo de veículo (`UNIT_CATALOG`).
Ajuste-os aos dados da sua corporação.

---

## Usando o solver diretamente

**HTTP**

```bash
curl -X POST http://127.0.0.1:8080/plan -H 'content-type: application/json' -d '{
  "schema": 1,
  "instance_ref": "instance.small",
  "p_max": 20,
  "preset": "balanced",
  "fleet_pool": {"StandardPatrol": 14, "MotoPatrol": 4, "TacticalUnit": 2}
}'
```

**Linha de comando**

```bash
cd solver
./target/release/solver plan --instance ../data/processed/instance.small.json \
    --p-max 20 --algo ils --budget 200ms --seed 1
./target/release/solver rebalance --instance ../data/processed/instance.small.json \
    --state fleet_state.json --preset balanced      # fleet_state.json é um arquivo fornecido por você
```

O `--state` aceita uma requisição de rebalanceamento, um objeto com uma lista
`units` ou uma lista simples de estados das unidades; rode
`solver rebalance --help` para ver os detalhes.

---

## Guia do código

```
solver/                     Workspace Rust
  solver-core/              Biblioteca pura: sem E/S, sem globais, aleatoriedade com semente
    src/model/              Tipos que espelham os esquemas JSON (instância, plano, rebalanceamento, perfis)
    src/problem.rs          Valida uma instância e a indexa: demanda por área,
                            cobertura de cada área a partir de cada ponto-base por tipo de veículo
    src/eval/               Função objetivo e avaliação incremental de um posicionamento
    src/solvers/            Construção gulosa, busca local por trocas, busca local iterada
    src/plan.rs             /plan: resolução da frota, curva de dimensionamento, recomendação, resumo
    src/rebalance.rs        /rebalance: realocações sob regras contra movimentação excessiva
    src/error.rs            Tipo de erro com códigos estáveis
    tests/                  Testes de contrato, doutrina, determinismo e força bruta
  solver-api/               Binário `solver`
    src/server.rs           Rotas HTTP, CORS, limites de requisição, execuções limitadas em threads de trabalho
    src/store.rs            Carrega e mantém em cache os arquivos de instância por nome
    src/cli.rs              Subcomandos `serve`, `plan`, `rebalance`
    src/error.rs            Converte erros do solver em status HTTP
etl/                        Pipeline de dados em Python
  pipeline.py               Entrada por linha de comando: dados brutos -> JSON de instância
  build.py                  Monta microzonas, pontos-base, tempos de deslocamento e variantes reduzidas
  config.py                 Pesos de gravidade, catálogo de veículos, tamanhos de frota, constantes de roteamento
  schema.py                 Valida a saída contra schemas/
  sources/                  Leitores: ssp_sp, dadoscrimesp, osm, geosampa, synthetic
  hex_dataset.py            Conjunto de dados de crimes na grade H3 resolução 8 de São Paulo
  hex_travel.py             Matrizes de tempo e distância por via nessa grade
  isp_map.py                Gera o mapa de crime versus atividade policial do Rio
  oracle.py                 Referência de solução exata
web/                        Aplicação React
  src/App.tsx               Estado da página: conjunto de dados, formulário, plano
  src/components/           LeftPanel (entradas + resultados), MapView, CurveChart, ChatPanel
  src/api.ts                Chamadas à API do solver
  src/localSolver.ts        Alternativa de demonstração no navegador, usada só quando o solver está inacessível
  src/schemaCheck.ts        Verifica um conjunto de dados enviado antes do uso
  src/displayLabels.ts      Rótulos e resumos exibidos ao usuário
  src/types.ts              Espelhos em TypeScript dos contratos JSON
  public/examples/          Instâncias de exemplo distribuídas com o site
schemas/                    Esquemas JSON: instância, requisição/resposta de plano e de rebalanceamento
specs/                      Especificações detalhadas de modelo, doutrina, dimensionamento, realocação e API
tests-contract/             Testes dos esquemas, incluindo os exemplos de specs/06
data/raw/                   Arquivos de origem (exportações brutas grandes não são versionadas)
data/processed/             Instâncias geradas e conjuntos de dados derivados
maps/                       Mapa independente da análise do Rio
ARCHITECTURE.md             Modelo formal, visão geral do sistema, decisões de projeto, referências
AGENTS.md                   Convenções e comandos para contribuidores e agentes de programação
```

**Como uma requisição de plano percorre o sistema**

1. A aplicação web envia `POST /api/plan` com o conjunto de dados (ou seu
   nome), os veículos disponíveis por tipo e o perfil escolhido.
2. O `solver-api` interpreta a requisição, carrega a instância e executa a
   resolução em uma thread de trabalho.
3. O `solver-core` valida a instância, calcula demanda e cobertura, posiciona
   a frota e monta a curva de dimensionamento.
4. A resposta traz as atribuições, a cobertura por distrito, a curva e um
   resumo em linguagem simples. A aplicação web desenha tudo no mapa.

**Formato da instância em resumo** (`schemas/instance.v1.schema.json`)

| Seção | Conteúdo |
|---|---|
| `unit_catalog` | Tipos de veículo: alcance, classe de velocidade, zonas permitidas, regra de pareamento, `available_units` |
| `regions` | Distritos com cobertura mínima e capacidade |
| `microzones` | Áreas H3 com crime ponderado, população, circulação e nível de zona |
| `base_points` | Posições candidatas com tipos de veículo permitidos e capacidade |
| `travel_pb_to_cell`, `travel_pb_to_pb` | Minutos de deslocamento de carro e de moto |
| `time_windows` (opcional) | Turnos com demanda e multiplicadores de deslocamento próprios |

---

## Solução de problemas

| Sintoma | Solução |
|---|---|
| A aplicação web mostra modo de demonstração | Inicie o solver na porta 8080 e reinicie o `npm run dev`. |
| `instance_not_found` | O nome precisa corresponder a um arquivo em `--instances-dir`, sem separadores de caminho. |
| Porta já em uso | Passe outro `--port` ao solver, ou use `npm run dev -- --port 5174`. |
| Mapa em branco | O mapa-base precisa de acesso à internet para `tiles.openfreemap.org`. |
| O `cargo` rejeita a edição 2024 | Atualize o Rust: `rustup update stable`. |
