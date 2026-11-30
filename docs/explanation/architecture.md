# 현재 아키텍처

riir-airflow의 Python CLI는 하나의 HTTP 실행 경로를 제공합니다.
`riir-airflow serve`는 PyO3를 통해 Rust Axum 리스너를 시작하고, Rust 라우트가
처리하지 않는 요청은 같은 프로세스의 호환 ASGI 앱으로 전달합니다. 호환 앱에서
Apache Airflow는 별도의 웹 애플리케이션으로 마운트되며 DAG, 메타데이터, 인증,
UI와 Airflow API를 관리합니다.

```text
riir-airflow serve → PyO3 → Axum
                             ├─ /health, 메서드 오류, 리디렉션 → Rust
                             └─ 미매칭 HTTP 경로 → PyO3 → 호환 ASGI 앱
                                                    ├─ /openapi.json, /docs, /redoc
                                                    └─ /airflow/* → Airflow 앱의 라우터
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

| 모드 | 기본 포트 | ASGI 앱에서 같은 모드를 읽었을 때 |
| --- | --- | --- |
| `dev` | 8080 | riir 라우트만 등록 |
| `prod` | 80 | riir 라우트와 `/airflow` 마운트 등록 |

`--mode`는 이 표와 같은 배포 프로필만 선택하며 다른 서버 구현을 선택하지 않습니다.
예를 들어 초기화된 Airflow 환경에서 `riir-airflow --mode prod serve`를 실행하면
지정된 포트에서 시작하고 `/airflow`를 마운트합니다. `serve --port PORT`로 포트를
지정할 수 있습니다. 환경 변수 목록은
[CLI와 설정](../reference/cli-and-configuration.md)을 참고하세요.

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

명시적 활성화 경계는 네 가지다. `riir_airflow.__main__.cli_app`은 CLI 명령보다 먼저, `riir_airflow._core.compat_app.create_app`은 Airflow 앱 마운트보다 먼저 호출한다. `riir_airflow.scheduler`는 모듈 상단의 Airflow import보다 먼저 호출한다. `src/executor.rs`의 `SUPERVISOR_ENTRYPOINT`는 Rust가 새 Python 인터프리터를 `-c`로 시작할 때 `_task_runtime` import보다 먼저 호출하며, `_task_runtime` 자체도 직접 import되는 경로를 위해 같은 함수를 호출한다. 반복 호출은 무효화된다.

RIIR 태스크 감독 프로세스가 Linux에서 `fork`로 시작하는 upstream 태스크 프로세스는 등록 상태를 상속한다. RIIR가 직접 새 인터프리터를 시작하는 경로는 위 `-c` 경계로 덮는다. Airflow 감독 프로세스가 `posix_spawn`으로 시작하는 자식은 macOS에서만 사용하고, 현재 네이티브 스케줄러는 `sys.platform != "linux"`이면 upstream 구현으로 위임하므로 지원 범위가 아니다.

현재 `_lowlevel.airflow_module_replacements()`는 `airflow.utils.state`와 `airflow.sdk.bases.timetable`을 등록한다. Rust가 만든 실제 PyO3 모듈 객체가 여섯 상태 enum과 `State`의 상수·집합·색상 변환 계약 전체를 제공하며, `JobState`는 원래 모듈과 같이 `airflow.jobs.job`의 객체를 deprecation 경고와 함께 돌려준다. timetable 모듈은 서브클래스 가능한 `BaseTimetable`과 기본 스케줄·활성 실행 제한·asset/partition 플래그, 기본 `validate()`를 제공한다. Airflow의 slotted `CronMixin`과 attrs 서브클래스가 함께 동작하도록 관리형 인스턴스 dict를 가진 Rust 네이티브 heap 타입을 사용한다. upstream 상태 enum이나 timetable 클래스를 재노출하거나 개별 심볼을 패치하지 않는다. #107 모듈 작업 순서의 최우선 모듈인 `airflow.sdk.api.datamodels._generated`는 890줄의 생성된 pydantic 모델이라 아직 포팅하지 않았다. 완성되지 않은 모듈이나 부분 심볼은 등록하지 않고 upstream 구현으로 남긴다.

최종 치환 범위는 공식 문서에 정의된 모든 Python 공개 API다. Task SDK, DAG·Task·Context, decorator, operator·sensor·hook, Asset, Connection·Variable·XCom, exception·state와 trigger·timetable·listener·plugin·executor·DAG importer·secrets backend·auth manager 등 공개 확장 계약을 포함한다. Provider 자체를 일괄 포팅하거나 비공개 내부 API를 동일하게 구현할 필요는 없다. REST API와 CLI는 별도의 실행 경계에서 포팅한다.

독립적인 RIIR 공개 API 계층이나 import 경로 이름을 맞추기 위한 Python 래퍼는 두지 않는다.

## riir HTTP 요청 처리

Axum은 루프백 주소에서 HTTP/1 요청을 받습니다. Maturin이 빌드하는
`riir_airflow._lowlevel`은 `src/lib.rs`의 PyO3 확장 모듈이며, Python과 Rust가
같은 인터프리터에서 이 모듈을 통해 HTTP 응답을 주고받습니다.

| 경로 | 처리 |
| --- | --- |
| `GET /health` | Rust가 JSON 본문 `{"status":"healthy"}`, 상태 코드 200, 미디어 타입을 반환합니다. Airflow나 DB 상태를 조회하지 않습니다. |
| `/openapi.json`, `/docs`, `/docs/oauth2-redirect`, `/redoc` | 호환 앱이 패키지에 들어 있는 스키마와 API 문서 HTML을 제공합니다. 스키마와 UI 페이지는 ASGI `root_path`를 반영합니다. |

Rust 라우터가 먼저 실행되므로 `/health`의 메서드 불일치(405), 핸들러 오류,
슬래시 리디렉션은 Rust 응답으로 끝납니다. 나머지 경로는 호환 앱으로 전달되며,
호환 앱에서 경로를 찾지 못하면 그 앱의 404를 반환합니다.

호환 앱은 같은 프로세스의 장수명 Python asyncio 루프에서 실행됩니다. Axum이
단일 HTTP 리스너를 소유하고 HTTP/1 요청·응답 스트리밍과 연결 종료를 처리합니다.
WebSocket, HTTP/2, 자동 리로드는 지원 범위 밖입니다. 종료 시 Axum은 진행 중인
요청을 마친 뒤 ASGI 앱의 lifespan을 종료합니다.

Airflow API를 단계적으로 이전하려면 호환 응답을 차분 테스트에 고정한 뒤
Axum에 해당 경로와 메서드를 등록합니다. 새 Rust 라우트가 먼저 실행되므로
기존 인증, 상태 코드, 헤더 및 본문을 비교하세요. 같은 경로의 다른 메서드도
확인하세요. Rust 경로가 일치하면 메서드 불일치 응답도 Axum에서 결정됩니다.

## Airflow 초기화와 하위 라우팅

호환 앱을 만들 때 Rust의 `airflow_mount_path`가 마운트 경로를 결정합니다.
CLI의 `dev` 모드는 마운트를 생략하고 `prod` 모드는 `/airflow`를 사용합니다.
이 초기화 경로에서는 `AIRFLOW_HOME/standalone_admin_password.txt`의 존재를 확인합니다.
파일이 없으면 Airflow DB를 초기화합니다. FAB 인증 관리자를 쓰는 환경에서는
FAB 관리자도 생성합니다. 이후 `cached_app()`으로 Airflow 앱을 얻습니다.

Airflow 3의 FastAPI 앱은 Starlette 기반이므로 그대로 마운트합니다. 초기화 코드에는
이전 Airflow의 Flask 앱을 불러오는 경로도 있으며, 이 WSGI 앱은
`a2wsgi.WSGIMiddleware`로 감싸 ASGI로 연결합니다.

Starlette의 마운트는 일치한 `/airflow` 접두사를 ASGI `root_path`에 더해 하위 앱으로
요청을 전달합니다. 하위 라우터는 마운트 기준 경로를 처리합니다. 예를 들어
`/airflow/api/v2/dags`는 Airflow의 `/api/v2/dags` 라우트로 전달됩니다.
Airflow는 자체 UI와 API, 그리고 `/execution` 하위 앱의 라우팅을 담당합니다.
인증이나 URL 생성에 사용하는 설정도 Airflow 앱이 관리합니다.

이 서버 시작 경로는 Airflow 웹 앱을 초기화합니다. 스케줄러 프로세스는 따로 시작해야 하며,
저장소의 개발 설정에 지정된 Python `AsgiExecutor`는 Airflow가 선택할 수 있는
실행기입니다. 태스크 명령을 큐에 담고 처리할 때 서브프로세스로 순차 실행합니다.

## 실제 Airflow HTTP 차분 검증

`mise run test-differential`은 개발 의존성으로 고정한 Airflow 3.4.0을 임시
`AIRFLOW_HOME`과 SQLite에서 실행합니다. 기본 Axum 리스너에서 SimpleAuthManager
로그인으로 받은 JWT를 사용해 DAG API, 인증 실패, Swagger 문서의 마운트 접두사,
URL 인코딩된 쿼리, 리디렉션과 404를 검증합니다. JSON은 디코딩해 비교하고 나머지
본문은 바이트로 비교합니다. 서버 이름, Date와 연결·전송 프레이밍 헤더는
리스너마다 달라 제외합니다. 로그인 JWT와 그 응답의 Content-Length는 발급 시각에
따라 달라 제외합니다. 선택한 응답 헤더는 같은 이름의 모든 값을 순서대로 보존합니다.
별도의 브리지 테스트가 두 개의 Set-Cookie를 보내는 앱으로 중복 헤더를 검증합니다.
