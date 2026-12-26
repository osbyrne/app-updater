# Swap a verified bundle staged in the system temporary directory into target after the host exits.
set -eu
pid=$1
dir=$2
target=$3
opener=${4:-/usr/bin/open}
max_wait=${5:-300}

cleanup() {
    /bin/rm -rf "$dir" 2>/dev/null || {
        /usr/bin/chflags -RP nouchg "$dir" 2>/dev/null || true
        /bin/chmod -RP u+w "$dir" 2>/dev/null || true
        /bin/rm -rf "$dir" 2>/dev/null || true
    }
}

trap '' HUP
trap 'exit 1' INT TERM
trap cleanup EXIT

i=0
while kill -0 "$pid" 2>/dev/null; do
    i=$((i + 1))
    if [ "$i" -ge "$max_wait" ]; then
        exit 1
    fi
    sleep 0.1
done

/bin/mv "$target" "$dir/previous.app"
if ! /bin/mv "$dir/new.app" "$target" || ! "$opener" "$target"; then
    if [ -e "$target" ]; then
        /bin/mv "$target" "$dir/failed.app" || /bin/rm -rf "$target" || true
    fi
    if [ -e "$dir/previous.app" ]; then
        /bin/mv "$dir/previous.app" "$target" || true
        "$opener" "$target" || true
    fi
    exit 1
fi
