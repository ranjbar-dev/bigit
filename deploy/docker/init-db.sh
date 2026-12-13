#!/bin/sh
set -eu
export APP_PASSWORD="$(cat /app-secret/password)"
psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" <<'SQL'
\getenv app_password APP_PASSWORD
CREATE ROLE bigit_app LOGIN PASSWORD :'app_password';
SQL
unset APP_PASSWORD
