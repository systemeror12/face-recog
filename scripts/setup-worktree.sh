#!/usr/bin/env bash
# Prepares a linked git worktree for parallel development. Safe to rerun.
#
# Each worktree gets its own disposable PostgreSQL 18 + pgvector Docker
# container bound to a unique localhost port, its own .env with isolated
# DATABASE_URL / TEST_DATABASE_URL, and its own APP_PORT / WEB_PORT so
# parallel workers never collide on ports, roles, schemas, or test data.
#
# T3 Code runs this on worktree creation: bash scripts/setup-worktree.sh
set -euo pipefail

worktree=$(git rev-parse --show-toplevel)
main=$(git worktree list --porcelain | sed -n '1s/^worktree //p')
cd "$worktree"

if [[ "$worktree" == "$main" ]]; then
  echo "Run this in a linked worktree, not the main checkout." >&2
  exit 1
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "Docker CLI not found. Install Docker Engine, Rancher Desktop, or Podman Desktop first." >&2
  exit 1
fi

slug=$(basename "$worktree" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-+//; s/-+$//' | cut -c1-40)
if [[ -z "$slug" ]]; then
  slug=$(printf '%s' "$worktree" | cksum | awk '{print "wt-" $1}')
fi

pg_image="${FACERECOG_PG_IMAGE:-pgvector/pgvector:0.8.7-pg18}"
container="facerecog-wt-${slug}-pg"
db_user="postgres"
db_pass="postgres"
dev_db="facerecog_dev"
test_db="facerecog_test"

# Seed .env from the main checkout if missing, then backfill missing keys from .env.example.
if [[ ! -f .env ]]; then
  if [[ -f "$main/.env" ]]; then
    cp "$main/.env" .env
  else
    : > .env
  fi
fi

if [[ -f .env.example ]]; then
  grep -E '^[A-Z0-9_]+=' .env.example | while IFS= read -r line; do
    key="${line%%=*}"
    grep -qE "^${key}=" .env || echo "$line" >> .env
  done
fi

env_get() {
  sed -nE "s/^$1=//p" .env | tail -n 1 | tr -d '\r'
}

set_env() {
  local key="$1"
  local value="$2"
  if grep -qE "^${key}=" .env; then
    sed -i -E "s#^${key}=.*#${key}=${value}#" .env
  else
    echo "${key}=${value}" >> .env
  fi
}

# Gather ports claimed by other linked worktrees and currently bound localhost TCP ports.
claimed_ports=$(
  {
    git worktree list --porcelain | sed -n 's/^worktree //p' | grep -vxF "$worktree" | while IFS= read -r other; do
      if [[ -f "$other/.env" ]]; then
        sed -nE 's/^(POSTGRES_PORT|APP_PORT|WEB_PORT)=([0-9]+)$/\2/p' "$other/.env" 2>/dev/null || true
      fi
    done
    if command -v ss >/dev/null 2>&1; then
      ss -tlnH 2>/dev/null | awk '{print $4}' | sed -nE 's/.*:([0-9]+)$/\1/p' || true
    fi
  } | sort -u
)

port_in_use() {
  local p="$1"
  grep -qxF "$p" <<<"$claimed_ports"
}

existing_pg_port=$(env_get POSTGRES_PORT || true)
existing_app_port=$(env_get APP_PORT || true)
existing_web_port=$(env_get WEB_PORT || true)

container_running_port=""
if docker inspect "$container" >/dev/null 2>&1; then
  container_running_port=$(docker inspect --format '{{(index (index .HostConfig.PortBindings "5432/tcp") 0).HostPort}}' "$container" 2>/dev/null || true)
fi

is_worktree_port() {
  local p="$1"
  [[ "$p" =~ ^[0-9]+$ ]] && (( p >= 20000 && p <= 65000 ))
}

if [[ -n "$container_running_port" ]] && is_worktree_port "$container_running_port"; then
  pg_port="$container_running_port"
  if is_worktree_port "$existing_app_port"; then
    app_port="$existing_app_port"
  else
    app_port=$((pg_port + 1))
  fi
  if is_worktree_port "$existing_web_port"; then
    web_port="$existing_web_port"
  else
    web_port=$((pg_port + 2))
  fi
elif is_worktree_port "$existing_pg_port" && ! port_in_use "$existing_pg_port"; then
  pg_port="$existing_pg_port"
  if is_worktree_port "$existing_app_port" && ! port_in_use "$existing_app_port"; then
    app_port="$existing_app_port"
  else
    app_port=$((pg_port + 1))
  fi
  if is_worktree_port "$existing_web_port" && ! port_in_use "$existing_web_port"; then
    web_port="$existing_web_port"
  else
    web_port=$((pg_port + 2))
  fi
else
  slot=$(($(printf '%s' "$slug" | cksum | awk '{print $1}') % 500))
  pg_port=""
  for _ in $(seq 1 500); do
    cand_pg=$((25000 + slot * 10))
    cand_app=$((cand_pg + 1))
    cand_web=$((cand_pg + 2))
    if ! port_in_use "$cand_pg" && ! port_in_use "$cand_app" && ! port_in_use "$cand_web"; then
      pg_port="$cand_pg"
      app_port="$cand_app"
      web_port="$cand_web"
      break
    fi
    slot=$(((slot + 1) % 500))
  done
  if [[ -z "$pg_port" ]]; then
    echo "Could not allocate free ports for worktree ${slug}." >&2
    exit 1
  fi
fi

# Start or reuse the worktree's disposable PostgreSQL + pgvector container.
if docker inspect "$container" >/dev/null 2>&1; then
  state=$(docker inspect --format '{{.State.Status}}' "$container")
  if [[ "$state" != "running" ]]; then
    docker start "$container" >/dev/null
  fi
else
  docker run -d \
    --name "$container" \
    --label "com.facerecog.worktree=true" \
    --label "com.facerecog.worktree.path=${worktree}" \
    --label "com.facerecog.worktree.slug=${slug}" \
    -e "POSTGRES_USER=${db_user}" \
    -e "POSTGRES_PASSWORD=${db_pass}" \
    -e "POSTGRES_DB=${dev_db}" \
    -p "127.0.0.1:${pg_port}:5432" \
    "$pg_image" \
    postgres -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null
fi

ready=false
for _ in $(seq 1 60); do
  if docker exec "$container" pg_isready -U "$db_user" -d "$dev_db" >/dev/null 2>&1; then
    ready=true
    break
  fi
  sleep 0.5
done

if ! $ready; then
  echo "Disposable PostgreSQL container ${container} did not become ready in time." >&2
  docker logs --tail 25 "$container" >&2 || true
  exit 1
fi

if ! docker exec "$container" psql -U "$db_user" -d postgres -tAc \
  "SELECT 1 FROM pg_database WHERE datname = '${test_db}'" | grep -q 1; then
  docker exec "$container" psql -U "$db_user" -d postgres -v ON_ERROR_STOP=1 -c \
    "CREATE DATABASE \"${test_db}\"" >/dev/null
fi

docker exec "$container" psql -U "$db_user" -d "$dev_db" -v ON_ERROR_STOP=1 -c \
  "CREATE EXTENSION IF NOT EXISTS vector" >/dev/null
docker exec "$container" psql -U "$db_user" -d "$test_db" -v ON_ERROR_STOP=1 -c \
  "CREATE EXTENSION IF NOT EXISTS vector" >/dev/null

set_env POSTGRES_HOST "127.0.0.1"
set_env POSTGRES_PORT "${pg_port}"
set_env POSTGRES_USER "${db_user}"
set_env POSTGRES_PASSWORD "${db_pass}"
set_env POSTGRES_DB "${dev_db}"
set_env DATABASE_URL "postgres://${db_user}:${db_pass}@127.0.0.1:${pg_port}/${dev_db}"
set_env TEST_DATABASE_URL "postgres://${db_user}:${db_pass}@127.0.0.1:${pg_port}/${test_db}"
set_env APP_PORT "${app_port}"
set_env WEB_PORT "${web_port}"
set_env BIND_ADDR "127.0.0.1:${app_port}"
set_env WORKTREE_PG_CONTAINER "${container}"

# Install SPA dependencies when a web package exists in this worktree.
web_dir=""
for candidate in web frontend; do
  if [[ -f "${candidate}/package.json" ]]; then
    web_dir="$candidate"
    break
  fi
done

if [[ -n "$web_dir" ]]; then
  (
    cd "$web_dir"
    if [[ -f pnpm-lock.yaml ]]; then
      pnpm install --frozen-lockfile
    elif [[ -f yarn.lock ]]; then
      yarn install --immutable
    elif [[ -f package-lock.json ]]; then
      npm ci
    elif command -v pnpm >/dev/null 2>&1; then
      pnpm install
    else
      npm install
    fi
  )
fi

echo "Worktree ready: container ${container} (${pg_image}), databases ${dev_db} & ${test_db} on 127.0.0.1:${pg_port}, ports app ${app_port}, web ${web_port}"
