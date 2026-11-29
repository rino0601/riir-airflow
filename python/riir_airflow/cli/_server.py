from riir_airflow._lowlevel import serve_http


def run_server(mode: str, port: int | None) -> bool:
    try:
        return serve_http(mode, port)
    except KeyboardInterrupt:
        # Python can deliver SIGINT after Axum has drained the listener.
        return True
    except OSError as exc:
        raise SystemExit(str(exc)) from None
