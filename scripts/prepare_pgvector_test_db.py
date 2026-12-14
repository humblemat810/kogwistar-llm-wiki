#!/usr/bin/env python3
"""Prepare and verify a PostgreSQL database with the pgvector extension."""

from __future__ import annotations

import argparse
import json
import os
from dataclasses import dataclass


@dataclass(frozen=True)
class PgVectorProbe:
    server_version: str
    extension_version: str
    vector_distance: float


def normalize_dsn(dsn: str) -> str:
    from sqlalchemy.engine import make_url

    url = make_url(dsn)
    if url.drivername in {"postgres", "postgresql"}:
        url = url.set(drivername="postgresql+psycopg")
    return url.render_as_string(hide_password=False)


def prepare_database(dsn: str) -> PgVectorProbe:
    from sqlalchemy import create_engine, text

    engine = create_engine(normalize_dsn(dsn), pool_pre_ping=True)
    try:
        with engine.begin() as connection:
            server_version = str(
                connection.execute(text("SHOW server_version")).scalar_one()
            )
            connection.execute(text("CREATE EXTENSION IF NOT EXISTS vector"))
            extension_version = str(
                connection.execute(
                    text(
                        "SELECT extversion FROM pg_extension "
                        "WHERE extname = 'vector'"
                    )
                ).scalar_one()
            )
            connection.execute(
                text(
                    "CREATE TEMP TABLE kogwistar_pgvector_probe "
                    "(id integer primary key, embedding vector(3)) ON COMMIT DROP"
                )
            )
            connection.execute(
                text(
                    "INSERT INTO kogwistar_pgvector_probe (id, embedding) "
                    "VALUES (1, CAST(:embedding AS vector))"
                ),
                {"embedding": "[1,0,0]"},
            )
            vector_distance = float(
                connection.execute(
                    text(
                        "SELECT embedding <=> CAST(:embedding AS vector) "
                        "FROM kogwistar_pgvector_probe WHERE id = 1"
                    ),
                    {"embedding": "[1,0,0]"},
                ).scalar_one()
            )
    finally:
        engine.dispose()

    if vector_distance > 1e-9:
        raise RuntimeError(
            f"pgvector probe returned unexpected distance: {vector_distance}"
        )
    return PgVectorProbe(
        server_version=server_version,
        extension_version=extension_version,
        vector_distance=vector_distance,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dsn",
        default=os.getenv("LLM_WIKI_TEST_PG_DSN")
        or os.getenv("KOGWISTAR_TEST_PG_DSN"),
        help="PostgreSQL DSN; defaults to LLM_WIKI_TEST_PG_DSN or KOGWISTAR_TEST_PG_DSN",
    )
    args = parser.parse_args()
    if not args.dsn:
        parser.error(
            "a DSN is required via --dsn, LLM_WIKI_TEST_PG_DSN, "
            "or KOGWISTAR_TEST_PG_DSN"
        )

    probe = prepare_database(args.dsn)
    print(
        json.dumps(
            {
                "server_version": probe.server_version,
                "extension_version": probe.extension_version,
                "vector_distance": probe.vector_distance,
            },
            sort_keys=True,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
