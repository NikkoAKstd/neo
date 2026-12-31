#!/bin/sh
# Lance un programme de tests avec une base PostgreSQL à lui : `neo0`, `neo1`… au lieu de `neo`, selon la place que
# cargo-nextest lui donne. Dans une même base, les migrations et les écritures de tous les tests attendent le même verrou.
#
# Usage (ci.yml) : CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER=…/scripts/pg-slot.sh ; les bases doivent exister.
if [ -n "${NEXTEST_TEST_GLOBAL_SLOT:-}" ] && [ -n "${NEO_TEST_POSTGRES_URL:-}" ]; then
    NEO_TEST_POSTGRES_URL=$(printf '%s' "$NEO_TEST_POSTGRES_URL" | sed "s|/neo?|/neo$NEXTEST_TEST_GLOBAL_SLOT?|")
    export NEO_TEST_POSTGRES_URL
fi
exec "$@"
