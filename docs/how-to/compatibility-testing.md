# 호환성 테스트 실행하기

기준 Airflow 버전은 **3.4.0**입니다.

## 전체 테스트

```sh
mise run test
# 또는
uv run pytest -q
```

`differential` 마커가 붙은 차분 테스트는 기본 실행에서 제외됩니다.

## 차분 테스트만 실행하기

```sh
mise run test-differential
```

이 명령은 `uv run pytest -q -m differential`과 같습니다. Executor의 실행 상태와 HTTP API 폴백 등 실제 실행 경계의 차분 테스트를 실행합니다. PR CI에서도 실행합니다.

공개 API 검증의 목표는 [호환성 테스트 설계](../explanation/compatibility-testing.md)에 있습니다.
