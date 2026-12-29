default:
    @just --list

web:
    cd web && npm ci && npm run build

up *args:
    cargo run -p pairbench -- up {{args}}

install *args:
    ./install.sh {{args}}

pair *args:
    cargo run -p pairbench -- pair {{args}}

pair-worker *args:
    cargo run -p pairbench -- pair-worker {{args}}

desktop *args:
    cargo run -p pairbench-desktop -- {{args}}

check:
    cargo clippy --workspace --all-targets -- -D warnings
    cd web && npm run check

test:
    cargo test --workspace

measure:
    cargo test --release -p pairbench --test link -- --ignored --nocapture
    cargo run --release -p pairbench-desktop -- --measure
