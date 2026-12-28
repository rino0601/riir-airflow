# 현재 아키텍처

`riir-airflow serve`는 PyO3를 통해 Rust Axum 리스너를 시작합니다. Axum은
`/health` 같은 네이티브 경로를 먼저 처리하고, Apache Airflow 배포 패키지가
설치되어 있으면 `/airflow`와 그 하위 경로를 같은 프로세스의 ASGI 앱에 전달합니다.
Airflow가 설치되어 있지 않으면 해당 fallback 요청에 설치 안내 503 응답을 반환합니다.

```text
riir-airflow serve → PyO3 → Axum
                             ├─ /health, 메서드 오류, 리디렉션 → Rust
                             └─ /airflow (Airflow 설치 시) → PyO3 → ASGI 브리지 → Airflow
```

## CLI에서 서버 시작까지

패키지의 `riir-airflow` 명령과 `python -m riir_airflow`는 모두
`riir_airflow.__main__:cli_app`을 거쳐 PyO3의 `cli_entry`로 들어갑니다. Python
모듈은 인자와 프로그램 이름만 전달하고, Rust의 clap 파서가 명령과 도움말을
처리한 뒤 `Subcommand` 값에 따라 실행합니다. Rust에서 읽은 `RIIR_MODE`와
`RIIR_SERVE` 위에 명령줄 옵션을 적용합니다.

- `show`는 해석된 모드를 Rust에서 형식화해 표준 출력에 씁니다.
- `serve`는 해석된 모드와 포트로 Axum 서버를 시작합니다. 지원하지 않는 모드에는
  안내 메시지를 출력하고 서버를 시작하지 않습니다.
- `scheduler-status`는 기존 Airflow SQLite 메타데이터를 Rust에서 읽어 상태
  건수를 JSON으로 출력합니다.

| 모드 | 기본 포트 |
| --- | --- |
| `dev` | 8080 |
| `prod` | 80 |

`--mode`는 기본 포트 같은 배포 프로필만 선택하며 다른 서버 구현을 선택하지 않습니다.
`serve`는 모드와 무관하게 Axum 서버를 시작하고, Apache Airflow 배포 패키지가 설치되어 있으면
`/airflow` fallback을 활성화합니다. `serve --port PORT`로 포트를 지정할 수 있습니다.
환경 변수 목록은 [CLI와 설정](../reference/cli-and-configuration.md)을 참고하세요.

## Airflow Python API

### 목표 구조

Airflow 3.4.0의 [Python 공개 API](https://airflow.apache.org/docs/apache-airflow/3.4.0/public-airflow-interface.html)를 원래 import 경로에서 제공한다. DAG, Provider, Plugin은 `airflow.*`를 그대로 사용한다. RIIR의 Python 진입점은 이들을 로딩하기 전에 `riir_airflow._bootstrap.activate()`를 호출하고, RIIR가 시작하는 별도 Python 인터프리터에도 같은 초기화를 적용한다.

```text
RIIR Python 진입점 → 공개 API 치환 초기화 → DAG / Provider / Plugin 로딩
                                               ├─ 포팅된 API → PyO3 객체
                                               └─ 미포팅 API → Apache Airflow
```

치환 단위는 모듈 전체다. Rust가 만든 PyO3 모듈 객체를 원래 Airflow 경로의 `sys.modules`와 부모 패키지 속성에 등록한다. `airflow.sdk` 같은 lazy 진입점에 캐시된 심볼은 제거해 치환된 모듈에서 다시 가져오게 한다.

```python
import importlib
import sys

from riir_airflow import _lowlevel

for path, module in _lowlevel.airflow_module_replacements().items():
    parent_name, name = path.rsplit(".", 1)
    parent = importlib.import_module(parent_name)
    sys.modules[path] = module
    setattr(parent, name, module)
```

실제 등록은 위 순서와 캐시 정리를 함께 처리하는 `activate()`가 담당한다. 같은 공개 심볼을 여러 경로에서 제공하면 동일한 객체를 연결한다. 미포팅 모듈은 upstream 구현을 그대로 사용한다. `airflow` 루트 패키지를 일괄 덮어쓰거나 Mock으로 기능을 대신하지 않는다. 일반 Apache Airflow 실행에는 영향을 주지 않으며 별도 호환 모드를 만들지 않는다.

기존 DAG와 Provider는 RIIR이 활성화된 뒤에 불러온다. 같은 Python 프로세스에서 Apache Airflow와 RIIR을 함께 사용하는 방식은 지원하지 않는다. 두 구현 간에 클래스 객체의 동일성, 컨텍스트 공유, 상호 운용성을 보장하지 않으므로 차분 테스트는 각 구현을 별도 프로세스에서 실행해 결과를 비교한다.

명시적 활성화는 Airflow가 필요한 실행 경계에서만 이루어진다. Rust CLI는 DAG 관련 명령을 실행할 때, ASGI 앱은 Airflow 3.4.0을 마운트하기 전에 활성화한다. 다른 버전의 API 서버는 SDK와 인증 관리자에서 요구하는 인터페이스가 다를 수 있어 해당 배포판의 Python 모듈을 그대로 사용한다. `src/executor.rs`의 `SUPERVISOR_ENTRYPOINT`는 Rust가 새 Python 인터프리터를 `-c`로 시작할 때 `_task_runtime` import보다 먼저 호출하며, `_task_runtime` 자체도 직접 import되는 경로를 위해 같은 함수를 호출한다. 반복 호출은 무효화된다.

RIIR 태스크 감독 프로세스가 Linux에서 `fork`로 시작하는 upstream 태스크 프로세스는 등록 상태를 상속한다. RIIR가 직접 새 인터프리터를 시작하는 경로는 위 `-c` 경계로 덮는다.

공개 API의 호환성을 위해 필요한 Python 객체는 PyO3의 안전한 API로 생성한다. 상속이나 객체 생명주기처럼 Python 런타임이 이미 담당하는 책임을 Rust에서 다시 구현하지 않는다. 이는 기존 DAG와 Provider의 상속 구조를 유지하면서 메모리 관리의 복잡성을 줄이기 위한 선택이다. 완성되지 않은 모듈은 upstream 구현으로 남긴다.

최종 치환 범위는 공식 문서에 정의된 모든 Python 공개 API다. Task SDK, DAG·Task·Context, decorator, operator·sensor·hook, Asset, Connection·Variable·XCom, exception·state와 trigger·timetable·listener·plugin·executor·DAG importer·secrets backend·auth manager 등 공개 확장 계약을 포함한다. Provider 자체를 일괄 포팅하거나 비공개 내부 API를 동일하게 구현할 필요는 없다. REST API와 CLI는 별도의 실행 경계에서 포팅한다.

독립적인 RIIR 공개 API 계층이나 import 경로 이름을 맞추기 위한 Python 래퍼는 두지 않는다.

## riir HTTP 요청 처리

Axum은 루프백 주소에서 HTTP/1 요청을 받습니다. Maturin이 빌드하는
`riir_airflow._lowlevel`은 `src/lib.rs`의 PyO3 확장 모듈이며, Python과 Rust가
같은 인터프리터에서 이 모듈을 통해 HTTP 응답을 주고받습니다.

| 경로 | 처리 |
| --- | --- |
| `GET /health` | Rust가 JSON 본문 `{"status":"healthy"}`, 상태 코드 200, 미디어 타입을 반환합니다. Airflow나 DB 상태를 조회하지 않습니다. |
| `/airflow/*` | Airflow가 설치되어 있으면 ASGI 브리지로 전달됩니다. 미설치 상태면 503과 설치 안내 HTML을 반환합니다. |
| `/airflow/docs`, `/airflow/openapi.json` | Airflow가 설치되어 있으면 Airflow가 API 문서와 스키마를 제공합니다. |

Rust 라우터가 먼저 실행되므로 `/health`의 메서드 불일치(405), 핸들러 오류,
슬래시 리디렉션은 Rust 응답으로 끝납니다. Airflow 마운트 밖에서 일치하는 경로가 없으면 Axum이 404를 반환합니다.

호환 앱은 같은 프로세스의 장수명 Python asyncio 루프에서 실행됩니다. Axum이
단일 HTTP 리스너를 소유하고 HTTP/1 요청·응답 스트리밍과 연결 종료를 처리합니다.
WebSocket, HTTP/2, 자동 리로드는 지원 범위 밖입니다. 종료 시 Axum은 진행 중인
요청을 마친 뒤 ASGI 앱의 lifespan을 종료합니다.

Airflow API를 단계적으로 이전하려면 호환 응답을 차분 테스트에 고정한 뒤
Axum에 해당 경로와 메서드를 등록합니다. 새 Rust 라우트가 먼저 실행되므로
기존 인증, 상태 코드, 헤더 및 본문을 비교하세요. 같은 경로의 다른 메서드도
확인하세요. Rust 경로가 일치하면 메서드 불일치 응답도 Axum에서 결정됩니다.

## Airflow 초기화와 하위 라우팅

Rust HTTP 서버는 `/airflow` 마운트 경로를 고정합니다. Apache Airflow 배포 패키지가
설치되어 있을 때만 `start_compat_runtime()`으로 Airflow 앱을 초기화하고 브리지를
연결합니다. 이 초기화는 실제 Airflow 런타임 초기화이므로, 설치되어 있는데 실패한
경우는 미설치 상태로 처리하지 않습니다.

이 초기화 경로에서는 `AIRFLOW_HOME/standalone_admin_password.txt`의 존재를 확인합니다.
파일이 없으면 Airflow DB를 초기화합니다. FAB 인증 관리자를 쓰는 환경에서는
FAB 관리자도 생성합니다. 이후 `cached_app()`으로 Airflow 앱을 얻습니다.

Starlette는 Airflow 3의 FastAPI 앱을 마운트하고 서버의 시작과 종료에 맞춰 하위 앱의 lifespan을 실행합니다.

Starlette의 마운트는 일치한 `/airflow` 접두사를 ASGI `root_path`에 더해 하위 앱으로
요청을 전달합니다. 하위 라우터는 마운트 기준 경로를 처리합니다. 예를 들어
`/airflow/api/v2/dags`는 Airflow의 `/api/v2/dags` 라우트로 전달됩니다.
Airflow는 자체 UI와 API, 그리고 `/execution` 하위 앱의 라우팅을 담당합니다.
인증이나 URL 생성에 사용하는 설정도 Airflow 앱이 관리합니다.

## 스케줄러와 태스크 실행

`riir-airflow scheduler`는 서버와 별도 프로세스에서 동작합니다. Rust가 SQLite
트랜잭션 안에서 DAG 실행 생성, 의존성 판정, 태스크 할당과 상태 전이를 담당합니다.
Airflow가 직렬화한 DAG와 시간표를 그대로 해석하기 위해 Python 객체 경계에서
다음 실행 정보, 의존성 그래프와 SDK 워크로드를 준비합니다. Rust 실행기는
로컬 슬롯을 확보하고 SDK 감독 프로세스를 시작합니다. 태스크는 실행 API를
사용하며 종료 시 스케줄러가 감독 프로세스를 회수합니다.
Provider의 Executor가 상속하는 `BaseExecutor`는 호환 계층에 남습니다. 스케줄러는
Executor 인스턴스를 만들지 않고 인증 모듈에서 실행 API용 토큰 생성기를 얻습니다.

## 실제 Airflow HTTP 차분 검증

`mise run test-differential`은 개발 의존성으로 고정한 Airflow 3.4.0을 임시
`AIRFLOW_HOME`과 SQLite에서 실행합니다. 기본 Axum 리스너에서 SimpleAuthManager
로그인으로 받은 JWT를 사용해 DAG API, 인증 실패, Swagger 문서의 마운트 접두사,
URL 인코딩된 쿼리, 리디렉션과 404를 검증합니다. JSON은 디코딩해 비교하고 나머지
본문은 바이트로 비교합니다. 서버 이름, Date와 연결·전송 프레이밍 헤더는
리스너마다 달라 제외합니다. 로그인 JWT와 그 응답의 Content-Length는 발급 시각에
따라 달라 제외합니다. 선택한 응답 헤더는 같은 이름의 모든 값을 순서대로 보존합니다.
별도의 브리지 테스트가 두 개의 Set-Cookie를 보내는 앱으로 중복 헤더를 검증합니다.

## DAG 파라미터와 Provider 메타데이터 검증

Rust가 DAG의 `Param`과 설치된 Provider 메타데이터의 JSON Schema 검증을 담당합니다.
Python 경계에서 검증용 JSON 값을 만들고, 검증에 성공하면 원래 Python 객체를 사용합니다.
Draft 4, 6, 7, 2019-09, 2020-12를 지원하며 `$schema`가 없으면 2020-12를 적용합니다.
Draft 3은 지원하지 않습니다. 스키마 내부 참조를 해석하며 외부 URL이나 파일을 자동으로 읽지 않습니다.

`Param.resolve()`는 기본 Airflow 환경과 같이 날짜, 시간, 이메일, IP 주소, 국제화 도메인,
정규식, 기간, UUID 형식을 검사합니다. `date-time` 등 선택적 검사기가 없는 형식은 주석으로 취급합니다.
값이 스키마에 맞지 않으면 `ParamValidationError`가 발생합니다.
`suppress_exception=True`이면 기존 값을 유지하고 `None`을 반환합니다.
JSON으로 직렬화할 수 없는 입력의 `ParamValidationError`와 잘못된 스키마 또는
해석할 수 없는 참조의 `ValueError`는 이 옵션으로 억제할 수 없습니다.

Provider 탐색에서는 설치된 Airflow의 메타데이터 스키마를 사용하고 별도의 형식 검사를 하지 않습니다.
메타데이터가 유효하지 않으면 경고를 남기고 해당 Provider를 건너뜁니다.
