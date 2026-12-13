#!/bin/sh
set -eu
APP_PASSWORD="$(cat /app-secret/password)"
export APP_PASSWORD
psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" <<'SQL'
\getenv app_password APP_PASSWORD
CREATE ROLE bigit_app LOGIN PASSWORD :'app_password';
SQL
unset APP_PASSWORD
