# CLI와 설정

## 명령

| 이름 | 엔트리 포인트 | 설명 |
| --- | --- | --- |
| `riir-airflow` | `riir_airflow.__main__:cli_app` | 최상위 CLI입니다. |
| `riir-airflow --version` | Rust CLI 파서 | 설치된 버전을 출력합니다. |
| `riir-airflow show` | Rust CLI (`Subcommand::Show`) | 해석된 `RIIR_MODE` 값을 출력합니다. |
| `riir-airflow serve` | Rust Axum 서버 | `127.0.0.1`에서 단일 HTTP 리스너를 열고 `/health`는 Rust가 처리합니다. 기본 포트는 `dev`에서 8080, `prod`에서 80입니다. |
| `riir-airflow dags list [--local] [-o json]` | Rust CLI / Airflow DagBag | 현재 설정으로 로컬 DAG를 파싱하여 ID와 파일 경로를 출력합니다. |
| `riir-airflow dags list-import-errors [--local] [-o json]` | Rust CLI / Airflow DagBag | 로컬 DAG 파싱 오류와 파일 경로를 출력합니다. |
| `riir-airflow scheduler` | Rust 스케줄러 | Airflow 설정의 SQLite DB에서 DAG 실행을 생성하고 태스크를 한 번에 하나씩 실행합니다. |
| `riir-airflow scheduler-status --database PATH` | Rust SQLite 조회 | 기존 Airflow 3.4 SQLite 메타데이터의 스케줄링 상태별 건수를 JSON으로 출력합니다. |

`scheduler-status`는 단일 호스트의 SQLite 파일 경로를 받아 읽기 전용으로 엽니다.
한 스냅샷에서 `queued` 및 `running` DAG run과 현재 작업 집합에 속한 미완료 태스크 인스턴스를 집계합니다.
`task_instances`에는 `scheduled`, `queued`, `running`, `up_for_retry`, `restarting`,
`up_for_reschedule`, `deferred`, `awaiting_input` 건수가 포함됩니다.
상태가 SQL `NULL`인 태스크 인스턴스는 `no_state`로 집계합니다. 각 상태에 해당하는 행이 없으면 건수는 `0`입니다.

두 DAG 명령은 현재 로컬 파싱만 지원하며 기본 출력은 table, JSON 출력은 `-o json`입니다.
파싱 오류가 한 건이라도 있으면 종료 코드는 1입니다. DAG는 실행하지 않으며 메타데이터 DB에서 목록을 조회하지 않습니다.

최상위 `--mode` 옵션은 `dev`/`prod` 배포 프로필만 선택하며, 실행 경로는 바꾸지 않습니다.
없으면 `RIIR_MODE`(기본값 `dev`)를 사용합니다.

`serve --port PORT`로 포트를 바꿀 수 있습니다. Apache Airflow 배포 패키지가 설치되어 있으면
Axum이 `/airflow`와 그 하위 경로를 같은 프로세스의 Airflow 앱으로 전달합니다.
설치되어 있지 않으면 해당 요청에 503과 `uv add 'riir-airflow[compat,api-server]'` 안내 HTML을 반환합니다.
UI, API, 인증과 API 문서(`/airflow/docs`)는 설치된 Airflow가 제공합니다.
단일 HTTP/1 포트를 사용하며 WebSocket과 자동 리로드는 지원 범위 밖입니다.

설치한 Python 환경에서는 `python -m riir_airflow`로 같은 하위 명령과 옵션을 사용할 수 있습니다.

## 네이티브 스케줄러 실행

Linux 단일 호스트에서 Airflow 3.4.0의 파일 기반 SQLite DB와 같은 DAG 폴더를
모든 프로세스가 사용하도록 설정합니다. 실행 API 서버와 스케줄러에는 동일한
`AIRFLOW__API_AUTH__JWT_SECRET`을 설정합니다. 예제 DAG 로드를 끄고
일반적인 cron 또는 timedelta 일정과 `all_success` 의존성을 쓰는 DAG를 준비합니다.

```sh
export AIRFLOW__CORE__LOAD_EXAMPLES=False
export AIRFLOW__CORE__EXECUTION_API_SERVER_URL=http://127.0.0.1:8080/execution/
airflow db migrate
airflow dag-processor --num-runs 1
airflow dags unpause my_dag
airflow api-server --apps execution --port 8080
```

`my_dag`를 실제 DAG ID로 바꾸고, 서버가 준비되면 같은 환경의 다른 터미널에서
`riir-airflow scheduler`를 실행합니다. DAG 파일이 변경되면 DAG processor로
다시 직렬화합니다. 같은 DB에 Airflow 스케줄러를 함께 실행하지 마세요.
Ctrl+C 또는 SIGTERM을 보내면 실행 중인 태스크의 종료를 기다린 후 종료합니다.
에셋 기반 실행, 동적 태스크 매핑 등 지원 범위를 벗어난 실행을 만나면 오류로
종료합니다. Python 스케줄러로 자동 전환하지 않습니다.

## 설정

명령줄 옵션, 환경 변수, 기본값 순으로 설정을 적용합니다. 환경 변수 이름과
`RIIR_SERVE`의 JSON 필드 이름은 대소문자를 구분하지 않습니다.

| 환경 변수 | 기본값 | 타입 | 설명 |
| --- | --- | --- | --- |
| `RIIR_MODE` | `dev` | 문자열 | 실행 모드. `dev` 또는 `prod`를 사용합니다. |
| `RIIR_SERVE` | `{}` | JSON 객체 | `serve`의 `port`를 지정합니다. 예를 들어 `{"port":8081}`을 사용할 수 있습니다. |

명령줄 `--port`는 `RIIR_SERVE`의 값보다 우선합니다.
`--port null` 또는 JSON의 `"port":null`은 모드의 기본 포트를 선택합니다.

Rust CLI가 해석한 모드를 출력과 서버 실행에 직접 사용합니다.

기본 설치(`uv add riir-airflow`)는 외부 Python 런타임 의존성 없이
`--version`, `show`, `scheduler-status`와 `serve`의 `/health`를 지원합니다.
Python DAG와 Provider 호환 라이브러리만 추가하려면 `uv add 'riir-airflow[compat]'`를
실행합니다. 이 구성에는 Apache Airflow가 포함되지 않습니다.
`dags list`, `dags list-import-errors` 또는 Airflow UI/API가 필요하면 두 extra를 함께 설치합니다.

```sh
uv add 'riir-airflow[compat,api-server]'
```

## Airflow 환경 변수

`mise run configure`가 생성하는 `.env`에 다음 값이 기록됩니다.

| 이름 | 값 |
| --- | --- |
| `SQLALCHEMY_SILENCE_UBER_WARNING` | `1` |
| `AIRFLOW_HOME` | `.venv/airflow` |
| `AIRFLOW__LOGGING__LOGGING_LEVEL` | `INFO` |
| `AIRFLOW__CORE__DAGS_FOLDER` | `.venv/dags` |
| `AIRFLOW__CORE__LOAD_EXAMPLES` | `False` |
| `AIRFLOW__WEBSERVER__EXPOSE_CONFIG` | `True` |

## 개발 명령

| 명령 | 동작 |
| --- | --- |
| `mise run setup` | `uv sync --locked --inexact --no-install-project`, `.env` 생성, 파일 검사·포맷·코드 검사·wheel 빌드용 prek 훅 설치 |
| `mise run check-code` | Python 호환 경로·의존성·PyO3 호출 경계, 포맷·prek 설정·Ruff·Clippy 검사 (커밋 훅 및 CI) |
| `mise run check` | 코드 검사, wheel 빌드 및 설치, 전체 pytest 단일 세션, Zensical 빌드 (CI) |
| `mise run build` | `target/wheels`에 wheel 빌드 (커밋 훅) |
| `mise run format` | Python `ruff format .`, Rust `cargo fmt --all` |
| `mise run format-check` | Python `ruff format --check .`, Rust `cargo fmt --all -- --check` (파일 수정 없음) |
| `mise run lint` | `ruff check` |
| `mise run lint-fix` | `ruff check --fix` |
| `mise run test` | wheel 빌드 및 설치 후 pytest 실행 |
| `mise run test-differential` | 같은 절차로 차분 테스트만 실행 |
| `mise run examples:basic` | Airflow 공식 예제 DAG 목록 및 import 오류를 비교 (CI에서는 `-- --no-sync`로 테스트에서 설치한 wheel 재사용) |
| `mise run docs` | `zensical serve` |
| `mise run docs-check` | `zensical build` |
| `mise run run` | setup 후 프로젝트를 동기화하고 애플리케이션 실행 |
| `mise run clean` | 로컬 캐시와 Airflow 상태 정리 |
| `mise run clean-hard` | 캐시 정리 후 가상환경 재생성 |

## 버전

| 도구 | 버전 | 관리 주체 |
| --- | --- | --- |
| Python | 3.13 | uv (`UV_PYTHON`) |
| uv | 0.13.9 | mise |
| prek | 0.5.11 | mise |
| Rust | 1.100.0 | mise |
| pyo3 | 0.30.1 | Cargo |
| Apache Airflow | 3.4 이상 | uv (`uv.lock`) |
