# 왜 git 훅에 `--hook-command`를 쓰는가

prek이 git shim을 만들 때 기본으로 넣는 것은 실행 파일의 절대경로입니다. mise가 관리하는 prek은 버전별 디렉터리에 설치되므로, 버전을 바꾸고 이전 버전을 삭제하면 기존 훅이 깨질 수 있습니다. `--hook-command`로 런처 명령을 지정하면 특정 버전의 경로를 훅에 기록하지 않아도 됩니다.

## 실행 시점에 도구 버전을 선택한다

`--hook-command 'mise x -- prek'`는 훅에 `exec mise x -- prek hook-impl ...`을 기록합니다. 훅이 실행되면 mise가 해당 worktree의 설정에 지정된 prek을 실행합니다. prek 자체가 uv의 가상환경이나 Python 패키지 동기화에 의존하지 않으므로 worktree마다 `.venv`에 prek을 설치할 필요도 없습니다.

개발 의존성은 `mise run setup`으로 설치하며, 확장 모듈 빌드는 기존처럼 포맷과 린트가 통과한 뒤 수행합니다. 훅의 런처가 바뀌었거나 예전 절대경로를 사용하고 있다면 `mise run setup`을 실행하세요. `--force`는 기존 훅을 새 런처로 교체하기 위한 것입니다.

## 여전히 필요한 조건

git 훅에서 mise를 찾을 수 있도록 mise가 PATH에 있어야 하며, 해당 worktree의 mise 설정을 신뢰해야 합니다. `--allow-missing-config`는 prek 설정 파일이 없을 때의 동작을 제어하며, mise 설정 또는 prek 도구가 없는 상태에서 실행을 보장하지는 않습니다.

설치 절차는 [기여하기](../how-to/contributing.md), 도구 버전은 [CLI와 설정](../reference/cli-and-configuration.md)에 정리되어 있습니다.
