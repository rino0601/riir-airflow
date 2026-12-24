# Only PRoot emulates hardlinks with symlinks that break when uv moves an archive.
if [[ -r /proc/self/status ]]; then
    tracer=$(awk '/^TracerPid:/ {print $2}' /proc/self/status)
    if [[ -n $tracer && -r /proc/$tracer/comm && $(<"/proc/$tracer/comm") == proot ]]; then
        export PATH="$(dirname "${BASH_SOURCE[0]}")/proot:$PATH"
    fi
fi
