# 호환성 테스트 설계

이 프로젝트의 1단계 목표는 "Airflow의 공개 인터페이스를 준수하는지 확인하는 테스트"입니다. Apache Airflow의 테스트 스위트를 그대로 가져오지 않고 세 가지 관측 지점을 직접 만들었습니다. 기준 버전은 Airflow **3.4.0**입니다.

## 세 종류의 테스트

목표는 동일한 원본 DAG를 Apache Airflow와 RIIR 실행 환경에서 각각 검증하는 것이다. RIIR 실행 환경에서는 [공개 API 치환 초기화](architecture.md#airflow-python-api)를 거쳐 포팅한 PyO3 객체를 원래 Airflow import 경로로 제공한다.

**공개 인터페이스 계약 테스트**는 Airflow 3.4.0 공개 API의 호출 및 동작 계약을 검증한다. 포팅된 심볼의 공개 import가 실제 PyO3 객체와 동일한지 확인한다. 내부 구현이 같은지는 묻지 않는다.

**차분 테스트**는 동일한 원본 DAG를 두 실행 환경에서 읽어 최종 결과, task id와 의존 그래프, DAG 직렬화 결과를 비교한다. Apache Airflow 기준 실행은 RIIR 치환의 영향을 받지 않아야 한다. DAG 실행과 직렬화가 무거워 `differential` 마커로 분리하고 기본 pytest에서는 제외한다. 별도 명령은 [호환성 테스트 실행하기](../how-to/compatibility-testing.md)에 있다.

**예제 DAG 파싱 코퍼스**는 설치된 Airflow의 `example_dags`를 입력으로 사용한다. 소스와 import를 변경하지 않고 파싱하여 Apache 쪽과 같은 DAG 집합을 등록하는지 확인하는 것이 목표다.

## Airflow 자체 테스트를 쓰지 않는 이유

Apache Airflow 소스 저장소는 약 825 MB이고, 설치된 3.4.0 wheel에는 `tests/`가 없고 `example_dags/`만 들어 있습니다. 전체 테스트를 vendor링하거나 서브모듈로 넣는 것은 이 저장소의 목적에 맞지 않습니다.

Airflow 3.x 테스트는 `airflow-core/tests`, `task-sdk/tests` 등에 흩어져 있으며 내부 DB 세션, executor, provider fixture에 강하게 결합돼 있습니다. 그런 테스트를 그대로 통과시키려면 내부 구조까지 Airflow와 동일하게 유지해야 하는데, 이는 이 프로젝트의 목표인 내부 단순화와 Rust화에 정면으로 충돌합니다. 그래서 공개 경계에서 관측하는 테스트만 유지합니다.

## 현재 테스트와 전환

현재 계약 테스트는 `riir_airflow.decorators`의 재노출 객체를 확인하고, 예제 DAG와 차분 테스트는 공개 import를 RIIR shim 경로로 치환한다. 이는 기존 구현의 검증 방식이며 목표 구조는 아니다.

진입점 치환이 도입되면 경로 이름 맞추기용 shim과 테스트의 문자열 치환을 제거한다. 미포팅 심볼은 upstream 구현을 유지하되, 포팅된 심볼은 PyO3 객체에 직접 연결되었는지 검증한다.
