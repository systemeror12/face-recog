# ADR 0004: Windows-First Portable Compose Deployment with Caddy LAN HTTPS

## Context

Most target schools run Windows PCs as their primary host, yet FaceRecog also targets Linux, macOS, and optional self-hosted VPS deployments maintained by a solo developer. Browser `Kiosks` on LAN laptops and tablets (desktop Chrome/Edge/Firefox and Android/iPad tablets) require HTTPS for `getUserMedia` webcam access (`NFR-007`), while PostgreSQL `pgvector` ships no official Windows installer—requiring manual Visual Studio C++ (`nmake`) compilation on native Windows PostgreSQL. Meanwhile, Docker Desktop's subscription license prohibits free use by government entities (including public DepEd schools and state universities) and organizations with ≥ 250 employees, conflicting with FaceRecog's zero-paid-runtime goal for public schools.

## Decision

Deploy FaceRecog as a single portable Docker Compose stack (`facerecog`, `pgvector/pgvector:0.8.7-pg18`, and Caddy `v2.11` with `tls internal` for automatic LAN HTTPS) using Apache-2.0 container runtimes (**Rancher Desktop** or **Podman Desktop** configured with Windows 11 WSL 2 mirrored networking and a scripted Windows Firewall inbound rule for ports 80/443) as the primary Windows 11 production target, and native Docker Engine on Linux/VPS hosts. Verify the Windows 11 + tablet CA-trust flow during implementation via a local Windows 11 QEMU/KVM VM (with nested virtualization enabled) and benchmark ≤ 500 ms p95 CPU latency on bare metal; if Windows 11 mirrored networking or Caddy CA trust fails verification, reopen Hosting as a dedicated spike (`D2`) and evaluate an alternate Windows packaging/TLS path.

## Reason

Standardizing on Apache-2.0 Compose runtimes avoids Docker Desktop's public-school commercial license trap while preserving one identical deployment, migration, and backup runbook across Windows, Linux, and macOS for a solo developer. Bundling Caddy automates internal LAN HTTPS certificate issuance for browser webcams without maintaining manual Nginx TLS configs or relying on Nginx's beta Windows build.
