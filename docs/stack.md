# Tech stack

Mode: rewrite · Legacy: legacy/ at 6cd8cb2d85cffd09b41c645304fdb8151af95f86 · Updated: 2026-12-04

## Layers

| Layer | Choice | Version and support | Hard drivers | Weighed drivers | Baseline | ADR |
| --- | --- | --- | --- | --- | --- | --- |
| Hosting and environments | Portable Docker Compose (`facerecog` + `pgvector` + Caddy `tls internal`) via Apache-2.0 Rancher Desktop or Podman Desktop on Windows 11 (WSL 2 mirrored networking + Windows Firewall rule for ports 80/443); same Compose file on Linux/macOS/VPS | Caddy `v2.11.x` (active, `github.com/caddyserver/caddy/releases`); Windows 11 25H2+ (Home/Pro to Oct 2027, Education to Oct 2028, `learn.microsoft.com`); Rancher Desktop / Podman Desktop (Apache-2.0, active) | `NFR-007`, `NFR-008` | Windows primary production target (R1 Q3); on-prem default with VPS portability (R1 Q2); solo dev (R1 Q1); zero paid commercial runtime licensing for public schools (R1 confirm) | Single Windows desktop machine (Windows 10 EOL Oct 2025; `legacy/README.md:4,33`), replaced | [0004](adr/0004-windows-first-compose-and-caddy-lan-https.md) |
| Runtime and language | Rust monolith backend + TypeScript SPA build toolchain | Rust `1.100.x` (6-week rolling stable, `releases.rs`); TypeScript `7.0.x` on Node.js `26.x` Active LTS (EOL Apr 30, 2029, `nodejs.org`) | `NFR-007`, `NFR-008` | Solo dev (R1 Q1) | Python `3.10.8` (EOL Oct 1, 2026, `devguide.python.org/versions/`; `legacy/Prerequisites/python-3.10.8-amd64.exe`), replaced | [0001](adr/0001-rust-onnx-monolith-backend.md) |
| Application framework | `axum` + `sqlx` + `ort` + Typst (PDF) + `rust_xlsxwriter` (Excel) + `csv` (CSV), serving built SPA | `axum 0.8.9`, `sqlx 0.9.1`, `typst 0.15.0`, `rust_xlsxwriter 0.105.0` (active, `crates.io`) | `NFR-001`, `NFR-005`, `NFR-007` | Solo dev (R1 Q1); standalone exports without Word COM (R1 Q5) | Direct `pyodbc` scripts + `python-docx` / `docx2pdf` / `xlsxwriter` (`legacy/query_mod.py:1`, `legacy/report_mod.py:2-7`), replaced | [0001](adr/0001-rust-onnx-monolith-backend.md) |
| Frontend | React + TypeScript SPA with Vite, Tailwind CSS + shadcn/ui, React Router, TanStack Query, and Dexie.js (`IndexedDB` offline queue) | React `19.3.x` (`react.dev`), Vite `8.4.x` (`vite.dev`), Tailwind CSS `4.3.x` (`tailwindcss.com`), shadcn/ui CLI `v4` (`shadcn.com`), React Router `7.18.x` (`reactrouter.com`), TanStack Query `5.108.x` (`tanstack.com`), Dexie.js `4.4.x` (`dexie.org`) | `NFR-002`, `NFR-004`, `NFR-007` | Desktop Chrome/Edge/Firefox + Android/iPad tablets (R1 Q4); solo dev (R1 Q1); zero paid UI tiers (R1 confirm) | Python `tkinter` + `tkcalendar` desktop windows (tied to Python 3.10 EOL; `legacy/login_app.py:1`, `legacy/generate_report.py:2-3`), replaced | [0005](adr/0005-react-vite-shadcn-dexie-spa.md) |
| Database and storage | PostgreSQL + `pgvector` in a named Docker volume + local mounted Docker volume for enrollment photos and Institution Profile logos | PostgreSQL `18` (EOL Nov 14, 2030, `postgresql.org/support/versioning/`) + `pgvector 0.8.7` (`pgvector/pgvector:0.8.7-pg18`, `github.com/pgvector/pgvector`) | `NFR-003`, `NFR-005`, `NFR-006`, `NFR-007`, `NFR-008` | Solo dev (R1 Q1); single-host simplicity (R1 Q3) | Local Microsoft SQL Server Express (2019 mainstream ended Feb 28, 2025, extended to Jan 8, 2030, `learn.microsoft.com`; `legacy/Database/seeku_database_schema.sql:1-20`) + `DataSet/` & `encodings.pickle`, replaced | [0002](adr/0002-postgres-pgvector-storage.md) |
| ML / Face recognition | `ort` (ONNX Runtime) running `YuNet 2023mar` + `AuraFace glintr100` (512-d) + `facenox/face-antispoof-onnx` 98.20 behind `FaceRecognizer` trait, fetched via `facerecog models download` | `ort 2.0.0-rc.15` (`crates.io`); MIT / Apache-2.0 file-licensed ONNX weights kept out of Git (`ADR 0003`) | `FR-004`, `FR-005`, `FR-011`, `NFR-003`, `NFR-007`, `NFR-008` | Permissive file licenses; zero GPU required (`ADR 0003`) | Hand-compiled `dlib 19.22.99` (`legacy/README.md:49`) + `mediapipe.solutions.face_mesh` (EOS Mar 1, 2023, `ai.google.dev`; `legacy/face_recog_mod.py:8,41`) + `encodings.pickle`, replaced | [0003](adr/0003-onnx-model-stack.md) |
| Identity | Standalone local `Operator` accounts with Argon2id hashes, PostgreSQL-backed `HttpOnly`/`SameSite`/`Secure` cookie sessions (30m idle Admin/Registrar, 16h Kiosk), server-side progressive lockout, RBAC presets (`Admin`/`Registrar`/`Guard`) + per-Operator toggles, password/PIN re-auth | `argon2 0.6.0`, `tower-sessions 0.15.0`, `tower-sessions-sqlx-store 0.16.0` (active, `crates.io`) | `NFR-001`, `NFR-002` | Standalone v1 with no external SSO/LDAP (R1 Q5) | Plaintext `tbl_user` passwords, hardcoded `user`/`admin` default, bypassable 15s local lockout (`legacy/query_mod.py:12-15,28`, `legacy/login_app.py:10,34`), replaced | none |
| Integrations | Browser `getUserMedia` + WebSocket frame stream (Kiosks), SSE live feed (Admin dashboard), `barcode-detector` (`zxing-wasm`) browser QR polyfill + USB keyboard-wedge input, file exports only in v1 | `barcode-detector 3.2.5`, `zxing-wasm 3.1.8` (active, MIT, `npmjs.com`) | `FR-001`, `FR-004`, `FR-008`, `FR-009`, `FR-010`, `NFR-004`, `NFR-007` | Desktop Chrome/Firefox + Android/iPad tablets (R1 Q4); standalone v1 (R1 Q5); webcam QR + USB scanner (R1 Q6) | Local OpenCV DirectShow (`cv2.CAP_DSHOW`, `legacy/face_recog_mod.py:72`), Word COM `docx2pdf` (`legacy/report_mod.py:7`), manual CSV backup (`legacy/backup_restore_mod.py:25`), replaced | none |
| Delivery | GitHub Actions CI + GHCR container images + embedded `sqlx::migrate!` startup migrations + Compose daily backup sidecars (`prodrigestivill/postgres-backup-local` + `offen/docker-volume-backup` to host folder) + Rust `tracing` & `/healthz` | GitHub Actions & GHCR (active, free container storage/bandwidth, `docs.github.com`); MIT backup sidecars (active, GitHub/Docker Hub); `tracing-subscriber 0.3.23` (`crates.io`) | `NFR-007` | Solo dev (R1 Q1); Windows primary + Linux/macOS parity (R1 Q3); zero paid tooling (R1 confirm) | Manual PyInstaller `--onefile` `.exe` (`legacy/seeku_spec.spec:13-42`), manual `.bacpac`/CSV backup (`legacy/Database/seeku_database.bacpac`), no CI/migrations/monitoring, replaced | none |
| Cutover | Greenfield launch with zero legacy SeekU database migration (`legacy/` remains read-only historical evidence) | n/a | `NFR-009` | Schools onboard rosters via consented Person Lifecycle flows (`NFR-009`) | Absent, replaced | none |

## Candidates

### Hosting and environments

| Candidate | Cross-platform Compose (`NFR-007`) | LAN HTTPS for `getUserMedia` (`NFR-007`) | Windows primary (R1 Q3) | Zero paid license for public schools (R1 confirm) | Solo-dev ops (R1 Q1) | Outcome |
| --- | --- | --- | --- | --- | --- | --- |
| Portable Compose + Caddy `v2.11` via Rancher Desktop / Podman Desktop (Windows 11 WSL 2 mirrored networking) | meets (`rancherdesktop.io`, `podman-desktop.io`) | meets: Caddy `tls internal` + local root CA on Windows/Android/iOS (`caddyserver.com`, `learn.microsoft.com`) | meets: WSL 2 mirrored mode + Firewall rule (`learn.microsoft.com`) | meets: Apache-2.0 (`rancherdesktop.io`, `podman-desktop.io`) | meets: single `compose.yaml` across Windows/Linux/macOS | chosen (D2) |
| Docker Desktop on Windows + Caddy `v2.11` | meets (`docs.docker.com`) | meets (`caddyserver.com`) | meets (`docs.docker.com`) | fails: paid subscription required for government entities (DepEd public schools/SUCs) and ≥250-staff orgs (`docs.docker.com/subscription/desktop-license/`) | meets | out |
| Native Windows binary (`facerecog.exe` + Caddy for Windows) + native Windows PostgreSQL | fails: diverges from Compose workflow (`NFR-007`, `ADR 0002`) | meets (`caddyserver.com`) | meets, but `pgvector` requires manual Visual Studio C++ `nmake` build (`github.com/pgvector/pgvector`) | meets | fails: two separate Windows/Linux runbooks & manual `pgvector` rebuilds | out (fallback path per D2) |
| Nginx `1.30.8` / `1.31.10` for Windows | meets in Linux container | meets, requires manual cert generation | weaker natively: Nginx for Windows is officially beta (`nginx.org`) | meets | weaker: manual TLS/renewal config vs Caddy `tls internal` | out |

### Runtime and language

| Candidate | Cross-platform single binary (`NFR-007`) | CPU latency ≤ 500 ms (`NFR-008`) | Solo dev (R1 Q1) | Support lifecycle | Outcome |
| --- | --- | --- | --- | --- | --- |
| Rust `1.100.x` + TypeScript `7.0.x` (Node.js `26.x` LTS build) | meets (`ADR 0001`) | meets: native `ort` bindings without GIL (`ADR 0001`, `ADR 0003`) | meets (R1 Q1) | meets: rolling 6-week Rust (`releases.rs`); Node 26 LTS to Apr 30, 2029 (`nodejs.org`) | chosen |
| Python 3.12+ + FastAPI + `onnxruntime` | weaker: venv/runtime dependencies (`ADR 0001`) | meets for ONNX C++ core, heavier memory/GIL overhead (`ADR 0001`) | meets | meets (`devguide.python.org/versions/`) | out (`ADR 0001`) |
| Legacy Python 3.10.8 | fails (`NFR-007`) | fails with `dlib` (`ADR 0003`) | n/a | fails: EOL Oct 1, 2026 (`devguide.python.org/versions/`) | out |

### Application framework

| Candidate | Monolith HTTP/WS/SSE + SPA (`NFR-007`) | Compile-time SQL & auditability (`NFR-005`) | Standalone PDF/Excel/CSV (R1 Q5) | Support | Outcome |
| --- | --- | --- | --- | --- | --- |
| `axum 0.8.9` + `sqlx 0.9.1` + `typst 0.15.0` + `rust_xlsxwriter 0.105.0` + `csv` | meets (`ADR 0001`, `crates.io`) | meets (`sqlx.dev`) | meets: zero Word/LibreOffice dependency (`typst.app`, `crates.io`) | meets (`crates.io`) | chosen |
| Actix-web + Diesel | meets | meets, heavier macro/sync friction with async `ort` | meets | meets | out (`ADR 0001`) |
| Legacy `pyodbc` + `python-docx` + `docx2pdf` | fails (`NFR-007`) | fails (`NFR-005`) | fails: requires Windows MS Word COM (`legacy/report_mod.py:7`) | fails: Python 3.10 EOL | out |

### Frontend

| Candidate | Desktop Chrome/Firefox + Android/iPad (`NFR-007`, R1 Q4) | Zero-PII `IndexedDB` offline queue (`NFR-004`, `FR-010`) | Fullscreen Kiosk + Admin UX | Zero paid UI tiers (R1 confirm) | Outcome |
| --- | --- | --- | --- | --- | --- |
| React `19.3` + Vite `8.4` + Tailwind CSS `v4` + shadcn/ui + React Router `v7` + TanStack Query `v5` + Dexie.js `v4` | meets (`react.dev`, `vite.dev`, `tailwindcss.com`) | meets: typed `IndexedDB` transactions (`dexie.org`) | meets: owned components, full Kiosk styling control (`shadcn.com`) | meets: MIT/permissive OSS | chosen |
| React `19.3` + Vite `8.4` + Mantine `v9` + React Router `v7` + TanStack Query `v5` + Dexie.js `v4` | meets (`mantine.dev`) | meets (`dexie.org`) | meets, more opinionated styling for custom Kiosk | meets: MIT (`mantine.dev`) | not chosen |
| React `19.3` + Vite `8.4` + MUI `v9` + TanStack Router `v1` + TanStack Query `v5` + `idb` | meets (`mui.com`) | meets | heavier Material styling for fullscreen Kiosk | weaker: MUI X Pro/Premium data grids require paid commercial license (`mui.com`) | out |
| Legacy Python `tkinter` + `tkcalendar` | fails: desktop-only (`NFR-007`) | fails (`FR-010`) | fails | meets, but tied to Python 3.10 EOL (`devguide.python.org`) | out |

### Database and storage

| Candidate | Relational + 512-d HNSW (`NFR-003`, `NFR-008`) | Automated photo purge (`NFR-006`) | Windows WSL 2 I/O & ops (R1 Q3) | Support lifecycle | Outcome |
| --- | --- | --- | --- | --- | --- |
| PostgreSQL `18` + `pgvector 0.8.7` (named Docker volume) + local mounted Docker volume for photos/logos | meets (`ADR 0002`, `github.com/pgvector/pgvector`) | meets: backend deletes UUID photo files atomically with DB purge | meets: named volume stays on WSL 2 `ext4` (`docs.docker.com`); zero extra storage daemon | meets: supported to Nov 14, 2030 (`postgresql.org/support/versioning/`) | chosen |
| PostgreSQL `19` + `pgvector 0.8.7` + local Docker volume | meets (`github.com/pgvector/pgvector`) | meets | meets | meets (~Nov 2031, `postgresql.org`), but `.0` released Nov 2026 carries early-adoption risk | not chosen |
| PostgreSQL `18` + self-hosted S3 (Garage / SeaweedFS; MinIO CE archived early 2026) | meets | meets | fails solo-dev simplicity: extra distributed storage daemon on single school host (MinIO CE archived/unmaintained) | meets for Garage/SeaweedFS; fails for MinIO CE | out |
| Legacy SQL Server Express + `DataSet/` & `encodings.pickle` | fails: Windows-only, flat pickle drift (`ADR 0002`, `NFR-003`) | fails (`NFR-006`) | fails (`NFR-007`) | SQL Server 2019 mainstream ended Feb 28, 2025 (`learn.microsoft.com`) | out |

### ML / Face recognition

| Candidate | CPU-only ≤ 500 ms p95 (`NFR-008`) | Passive anti-spoofing (`FR-005`) | 512-d schema (`NFR-003`) | Permissive file license (`ADR 0003`) | Outcome |
| --- | --- | --- | --- | --- | --- |
| `ort 2.0.0-rc.15` + `YuNet 2023mar` + `AuraFace glintr100` + `facenox 98.20` | meets: ~5.7 ms detect + ~130 ms match+antispoof (`ADR 0003`) | meets (`ADR 0003`) | meets: `vector(512)` (`ADR 0003`) | meets: MIT / Apache-2.0 file licenses, caveats documented in `MODELS.md` (`ADR 0003`) | chosen |
| InsightFace (`SCRFD` + `w600k_r50`) | meets | separate model needed | meets | fails: non-commercial weight restriction (`ADR 0003`) | out |
| Legacy `dlib 19.22.99` + `mediapipe.solutions.face_mesh` | fails: Windows `.whl` build + slow 3s dwell (`legacy/README.md:49`) | fails: zero anti-spoofing (`FR-005`) | fails: 128-d (`ADR 0003`) | fails: `mediapipe.solutions` EOS Mar 1, 2023 (`ai.google.dev`) | out |

### Identity

| Candidate | Argon2id + Postgres cookie sessions + lockout (`NFR-001`) | Kiosk RBAC & lock boundary (`NFR-002`) | Standalone v1 (R1 Q5) | Outcome |
| --- | --- | --- | --- | --- |
| Local `Operator` accounts (`argon2 0.6.0` + `tower-sessions 0.15.0` + `tower-sessions-sqlx-store 0.16.0`) | meets (`crates.io`, `NFR-001`) | meets (`NFR-002`) | meets (R1 Q5) | chosen |
| External SSO / IdP (Keycloak / Authentik / Google Workspace) | meets | adds external IdP dependency | fails: out of scope for standalone v1 (R1 Q5) | out |
| Legacy plaintext `tbl_user` + 15s local lockout | fails (`NFR-001`) | fails (`NFR-002`) | n/a | out |

### Integrations

| Candidate | Chrome/Firefox/Android/iPad QR (`FR-009`, R1 Q4, R1 Q6) | Offline Kiosk QR (`FR-010`) | Live Admin feed (`FR-008`) | Standalone v1 (R1 Q5) | Outcome |
| --- | --- | --- | --- | --- | --- |
| `barcode-detector 3.2.5` (`zxing-wasm 3.1.8`) + USB keyboard-wedge + SSE (Admin) + WebSocket (Kiosk) | meets: native `BarcodeDetector` where available, WASM fallback for Firefox & iPad Safari (`developer.mozilla.org`, `caniuse.com`, `npmjs.com`) | meets: runs client-side in browser | meets: lightweight auto-reconnecting SSE + bidirectional WS for Kiosk | meets (R1 Q5) | chosen |
| Browser-native `BarcodeDetector` API only + WebSockets everywhere | fails: unsupported in Firefox and Safari/iOS (`developer.mozilla.org`, `caniuse.com`) | meets on Chrome/Android only | meets | meets | out |
| Server-side QR decoding in Rust over WebSocket | meets online only | fails: breaks when Kiosk goes offline (`FR-010`) | meets | meets | out |

### Delivery

| Candidate | Solo-dev automation (R1 Q1) | Windows + Linux parity (R1 Q3) | Zero paid tooling (R1 confirm) | Safe DB & photo backups | Outcome |
| --- | --- | --- | --- | --- | --- |
| GitHub Actions + GHCR + `sqlx::migrate!` on startup + Compose backup sidecars (`postgres-backup-local` + `docker-volume-backup`) + `tracing` / `/healthz` | meets: tag pushes build & publish images; auto-migrations on boot | meets: identical Compose update & backup workflow on Windows and Linux | meets: free public CI & GHCR container images (`docs.github.com`); MIT backup sidecars | meets: logical `pg_dump` + volume archive to host folder | chosen |
| Manual local Docker builds + Windows Task Scheduler backup scripts + manual CLI migrations | fails: manual release & migration drift | fails: splits Windows Task Scheduler vs Linux cron | meets | weaker: error-prone manual setup | out |
| Legacy PyInstaller `.exe` + manual `.bacpac`/CSV backup | fails: no CI/migrations (`legacy/seeku_spec.spec`) | fails: Windows-only | meets | fails: manual UI exports only (`legacy/backup_restore_mod.py`) | out |

### Cutover

| Candidate | Zero legacy DB migration (`NFR-009`) | Consent compliance (`NFR-003`) | Outcome |
| --- | --- | --- | --- |
| Greenfield launch (new consented onboarding; `legacy/` read-only evidence) | meets (`NFR-009`) | meets (`NFR-003`) | chosen |
| Automated SQL Server → PostgreSQL migration + `DataSet/` import | fails (`NFR-009`) | fails: legacy photos lack `Consent Records` (`NFR-003`) | out |

## Decisions

- **D1 (Research):** Statutory retention periods and disposition workflows for `Attendance Records` and `Audit Log` under DepEd, NAP/COA, and NPC RA 10173 schedules (`NFR-006`).
  - **Resolved:** Retain `Attendance Records` and `Audit Log` with no automatic deletion in v1. Under RA 9470, DepEd's Records Disposition Schedule (2 years for SF2) and NAP's General Records Disposition Schedule (1 year after posting and COA post-audit for Personnel DTRs) prohibit public schools from destroying public records without written NAP Form No. 3 clearance (and never during pending audits/cases); NPC Circular No. 2023-06 §29 requires retaining security/audit logs longer than operational logs and preserving them during incidents. Defer an Admin-initiated, audited export-and-dispose workflow to a future version. *(Follow up in `requirements` to mark `docs/requirements/campus-attendance.md` D1 resolved.)*
- **D2 (Research):** Verify Windows 11 Compose + WSL 2 mirrored networking + Caddy `v2.11` `tls internal` root CA trust for LAN Kiosk laptops and tablets (`NFR-007`, `NFR-008`).
  - **Resolved:** Lock in Hosting as chosen now (Windows 11 primary via Apache-2.0 Rancher Desktop / Podman Desktop + WSL 2 mirrored networking + scripted Windows Firewall rule for ports 80/443 + one-time Caddy root CA trust guide). Verify end-to-end during normal implementation testing in the local Windows 11 QEMU/KVM VM (AMD Ryzen 7 5700G, `kvm_amd` `nested=1`, `OVMF`) and confirm the ≤ 500 ms p95 CPU latency benchmark on bare metal. **Fallback:** if the Windows 11 Compose + mirrored-networking / Caddy CA setup fails verification, reopen Hosting as a dedicated spike (Option B) and fall back to an alternate Windows packaging/TLS path.
