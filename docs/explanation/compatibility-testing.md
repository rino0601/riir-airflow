# 호환성 테스트 설계

Airflow **3.4.0**의 공개 인터페이스와 동작 호환성을 검증하는 목표 테스트 설계입니다.

## 검증 대상

목표는 동일한 원본 DAG를 Apache Airflow와 RIIR 실행 환경에서 각각 검증하는 것이다. RIIR 실행 환경에서는 [공개 API 치환 초기화](architecture.md#airflow-python-api)를 거쳐 포팅한 PyO3 객체를 원래 Airflow import 경로로 제공한다.

**공개 인터페이스 계약 테스트**는 Airflow 3.4.0 공개 API의 호출 및 동작 계약을 검증한다. 포팅된 심볼의 공개 import가 실제 PyO3 객체와 동일한지 확인한다. 내부 구현이 같은지는 묻지 않는다.

**차분 테스트**는 동일한 원본 DAG를 두 실행 환경에서 읽어 최종 결과, task id와 의존 그래프, DAG 직렬화 결과를 비교한다. Apache Airflow 기준 실행은 RIIR 치환의 영향을 받지 않아야 한다. DAG 실행과 직렬화가 무거워 `differential` 마커로 분리하고 기본 pytest에서는 제외한다. 별도 명령은 [호환성 테스트 실행하기](../how-to/compatibility-testing.md)에 있다.

**예제 DAG 파싱 코퍼스**는 설치된 Airflow의 `example_dags`를 입력으로 사용한다. 소스와 import를 변경하지 않고 파싱하여 Apache 쪽과 같은 DAG 집합을 등록하는지 확인하는 것이 목표다.

## 검증 범위

Airflow의 공개 인터페이스와 관측 가능한 동작만 검증한다. 내부 DB 세션, executor 및 provider fixture에 결합된 upstream 전체 테스트 스위트는 가져오지 않는다.
