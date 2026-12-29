#!/usr/bin/env bash
set -euo pipefail

usage="usage: ./install.sh [--separate-host | --worker <host url> <code> [name] | --remove]
                    [--dry-run] [--program <file>] [--web <folder>] [-- <pairbench options>]"

die() {
    echo "$*" >&2
    exit 1
}

mode=up program='' web='' dry='' host='' code='' opts=()
while (($#)); do
    case $1 in
        --separate-host) mode=separate ;;
        --remove) mode=remove ;;
        --worker)
            (($# >= 3)) || die "$usage"
            mode=worker host=${2/#http/ws} code=$3
            shift 2
            if (($# > 1)) && [[ $2 != -* ]]; then
                opts+=(--name "$2")
                shift
            fi
            ;;
        --dry-run) dry=1 ;;
        --program) program=$(realpath "${2:?$usage}") && shift ;;
        --web) web=$(realpath "${2:?$usage}") && shift ;;
        --)
            shift
            opts+=("$@")
            break
            ;;
        -h | --help) echo "$usage" && exit ;;
        *) die "$usage" ;;
    esac
    shift
done
((EUID)) || die "Run it as yourself, it calls sudo where it has to."

root=$(cd "$(dirname "$0")" && pwd)
data=$HOME/.local/share/pairbench
bin=$HOME/.local/bin/pairbench
unit=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/pairbench.service
system_unit=/etc/systemd/system/pairbench.service
system_data=/var/lib/pairbench

run() {
    if [[ $dry ]]; then
        printf '%q ' "$@"
        echo
    else
        "$@"
    fi
}

quoted() {
    local word
    for word; do
        word=${word//\\/\\\\}
        word=${word//\"/\\\"}
        word=${word//%/%%}
        printf ' "%s"' "${word//\$/\$\$}"
    done
}

write() {
    local file=$1
    shift
    if [[ $dry ]]; then
        echo "# $file"
        cat
    else
        "$@" tee "$file" >/dev/null
    fi
}

user_unit() {
    run mkdir -p "$(dirname "$unit")"
    # git and gh are found through the PATH of the process, not the one the program asks the shell for
    write "$unit" <<EOF
[Unit]
Description=Pairbench

[Service]
Environment="PATH=${PATH//%/%%}"
ExecStart=$(quoted "$@")
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
    run systemctl --user daemon-reload
    run systemctl --user enable --now pairbench.service
}

stop_user_unit() {
    if [[ -e $unit ]]; then
        run systemctl --user stop pairbench.service
    fi
}

build() {
    if [[ ! $program ]]; then
        run cargo build --release -p pairbench --manifest-path "$root/Cargo.toml"
        program=${CARGO_TARGET_DIR:-$root/target}/release/pairbench
    fi
    if [[ ! $web && $mode != worker ]]; then
        run npm --prefix "$root/web" ci
        run npm --prefix "$root/web" run build
        web=$root/web/dist
    fi
}

put() {
    local prefix=$1
    shift
    run "$@" install -Dm755 "$program" "$prefix/bin/pairbench"
    if [[ $web ]]; then
        run "$@" rm -rf "$prefix/share/pairbench/web"
        run "$@" install -d "$prefix/share/pairbench"
        run "$@" cp -r "$web" "$prefix/share/pairbench/web"
        run "$@" chmod -R a+rX "$prefix/share/pairbench/web"
    fi
}

# The program has no command that only pairs: the worker is started until it has saved its key.
pair_worker() {
    if [[ $dry ]]; then
        run "$bin" worker --host "$1" --code "$2" "${opts[@]}"
        echo "# stopped as soon as $data/worker/key is saved"
        return
    fi
    local key=$data/worker/key stamp pid paired=''
    stamp=$(mktemp)
    "$bin" worker --host "$1" --code "$2" "${opts[@]}" &
    pid=$!
    for _ in {1..300}; do
        [[ -s $key && $key -nt $stamp ]] && paired=1 && break
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.1
    done
    kill "$pid" 2>/dev/null || true
    wait "$pid" || true
    rm "$stamp"
    [[ $paired ]] || die "The worker was not paired."
}

linger() {
    if [[ $(loginctl show-user "$(id -un)" -p Linger 2>/dev/null) != Linger=yes ]]; then
        echo "To keep it running after you log out: loginctl enable-linger"
    fi
}

case $mode in
    up)
        [[ $dry || ! -e $system_unit ]] || die "A separate host is installed here, run ./install.sh --remove first."
        build
        stop_user_unit
        put "$HOME/.local"
        since=$(date +%s)
        user_unit "$bin" up "${opts[@]}"
        if [[ $dry ]]; then
            run journalctl --user -u pairbench.service
        else
            link=''
            for _ in {1..50}; do
                link=$(journalctl --user -u pairbench.service --since "@$since" -o cat --no-pager | sed -n 's/^Open //p' | tail -n 1) || true
                [[ $link ]] && break
                sleep 0.2
            done
            if [[ $link ]]; then
                echo "Open $link"
            else
                echo "No link yet, look at: journalctl --user -u pairbench"
            fi
        fi
        linger
        ;;
    separate)
        listen=127.0.0.1:4100
        for ((i = 0; i < ${#opts[@]} - 1; i++)); do
            [[ ${opts[i]} != --listen ]] || listen=${opts[i + 1]}
        done
        build
        bin=/usr/local/bin/pairbench
        stop_user_unit
        if [[ $dry ]] || ! id pairbench >/dev/null 2>&1; then
            run sudo useradd --system --user-group --create-home --home-dir "$system_data" --shell /usr/sbin/nologin pairbench
        fi
        put /usr/local sudo
        # Standard output has the permanent key in it, and you may read the system journal, so agents could.
        write "$system_unit" sudo <<EOF
[Unit]
Description=Pairbench host
Wants=network-online.target
After=network-online.target

[Service]
User=pairbench
StateDirectory=pairbench
StateDirectoryMode=0700
ExecStart=$(quoted "$bin" host "${opts[@]}" --data "$system_data")
StandardOutput=null
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF
        run sudo systemctl daemon-reload
        run sudo systemctl enable pairbench.service
        run sudo systemctl restart pairbench.service
        as_host=(sudo -u pairbench -H "$bin")
        if [[ $dry ]]; then
            run "${as_host[@]}" pair-worker "${opts[@]}" --data "$system_data"
            code=CODE
        else
            code=''
            for _ in {1..50}; do
                code=$("${as_host[@]}" pair-worker "${opts[@]}" --data "$system_data" 2>/dev/null | sed -n 's/.*--code //p') || true
                [[ $code ]] && break
                sleep 0.2
            done
            [[ $code ]] || die "The host gives no code, look at: journalctl -u pairbench"
        fi
        pair_worker "ws://$listen" "$code"
        user_unit "$bin" worker --host "ws://$listen" "${opts[@]}"
        run "${as_host[@]}" pair "${opts[@]}" --data "$system_data"
        linger
        ;;
    worker)
        build
        stop_user_unit
        put "$HOME/.local"
        pair_worker "$host" "$code"
        user_unit "$bin" worker --host "$host" "${opts[@]}"
        linger
        ;;
    remove)
        if [[ $dry || -e $unit ]]; then
            run systemctl --user disable --now pairbench.service
            run rm -f "$unit"
            run systemctl --user daemon-reload
        fi
        run rm -rf "$bin" "$data/web"
        if [[ $dry || -e $system_unit ]]; then
            run sudo systemctl disable --now pairbench.service
            run sudo rm -f "$system_unit"
            run sudo systemctl daemon-reload
            run sudo rm -rf /usr/local/bin/pairbench /usr/local/share/pairbench
        fi
        echo "The data stay in $data"
        if [[ -e $system_data ]]; then
            echo "The data of the separate host stay in $system_data, and the user pairbench stays."
        fi
        ;;
esac
