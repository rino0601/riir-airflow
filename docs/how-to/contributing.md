# 기여하기

기여하려면 포크한 저장소를 체크아웃한 뒤 개발 환경을 만들고, 커밋 훅의 검사를 통과시키면 됩니다. 자세한 배경은 [git 훅과 `--hook-command`](../explanation/hook-command.md)에 있습니다.

## 1. 개발 환경 만들기

```sh
mise install
mise run setup
```

uv가 Python 3.13과 의존성을 관리하고, mise가 uv의 가상환경을 자동으로 생성·활성화합니다. mise가 관리하는 prek이 git 커밋 훅을 설치합니다. 기존 worktree의 훅 런처를 갱신할 때도 `mise run setup`을 실행합니다.

## 2. 코드 수정 후 커밋과 PR

```sh
git add .
git commit -m "설명 있는 커밋 메시지"
git push
```

prek 커밋 훅이 파일 검사, `mise run format`, `mise run check-code`, `mise run build`를 순서대로 실행합니다. 별도로 전체 검사를 실행할 필요는 없습니다.

훅이 실패하거나 포매터가 파일을 수정하면 커밋이 중단됩니다. 원인을 수정하고 변경 내용을 확인한 뒤 다시 스테이징하여 커밋하세요. 훅을 우회하지 마세요.

`mise run check`는 포맷·prek 설정·Ruff·Clippy 검사 후 확장 모듈을 빌드하고, 일반 및 차분 pytest를 한 세션에서 실행한 뒤 Zensical을 빌드합니다. PR 및 main CI에서 이 명령을 실행합니다. 이어서 `mise run examples:basic -- --no-sync`로 테스트에서 설치한 wheel을 그대로 검증합니다.

원래 기여 안내는 [.github/CONTRIBUTING.md](https://github.com/rino0601/riir-airflow/blob/main/.github/CONTRIBUTING.md)에도 있습니다. 문서 사이트는 Zensical로 빌드되므로 일반 Markdown을 사용하세요.
