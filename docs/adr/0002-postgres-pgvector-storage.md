# ADR 0002: PostgreSQL with pgvector for Relational and Embedding Storage

## Context

Legacy SeekU stored user and attendance tables in Windows-only Microsoft SQL Server Express and serialized face encodings into a flat `encodings.pickle` file on disk that operators had to manually re-encode whenever enrollment photos changed. This caused drift between database records and recognition state, broke cross-platform portability, and could not safely support concurrent Kiosks.

## Decision

Use PostgreSQL with the `pgvector` extension as the single transactional store for both relational domain data (people, attendance, operators, audit/security logs, academic metadata) and normalized face embeddings (tagged with model version), provisioned via Docker Compose for reproducible local and LAN setups.

## Reason

Storing embeddings alongside person records in PostgreSQL eliminates manual re-encoding and cache-invalidation drift, guarantees atomic updates when people are enrolled or archived, and supports indexed cosine similarity search (HNSW) that scales cleanly beyond the initial ~5k-person target. While SQLite plus an in-memory NumPy/vector index would avoid running a database container, PostgreSQL + `pgvector` provides multi-Kiosk concurrency, proper migrations (`sqlx`), and production-grade operational reliability.
