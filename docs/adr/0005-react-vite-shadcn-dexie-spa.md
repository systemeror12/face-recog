# ADR 0005: React 19, Vite 8, Tailwind v4 + shadcn/ui, and Dexie.js Frontend Stack

## Context

FaceRecog serves two distinct web experiences from the Rust monolith (`ADR 0001`): a fullscreen, touch-friendly `Kiosk` (with live webcam guided-zone overlays, instant auto-log confirmation, 30-second Guard Undo, `Manual Check-In` with webcam/USB QR scanning, and zero-PII `IndexedDB` offline queueing under `NFR-004` and `FR-010`) and a dense `Admin`/`Registrar` dashboard (attendance tables, compliance controls, reports, and live feeds) across desktop Chromium, Firefox, and Android/iPad tablets, maintained by a solo developer with zero paid dependencies.

## Decision

Build the React 19 (`v19.3.x`) + TypeScript SPA with **Vite 8** (`v8.4.x`), **Tailwind CSS v4** (`v4.3.x`) + **shadcn/ui** (`CLI v4`), **React Router v7** (`v7.18.x`), **TanStack Query v5** (`v5.108.x`), and **Dexie.js v4** (`v4.4.x`) for `IndexedDB` offline queueing, paired with `barcode-detector` (`zxing-wasm`) for cross-browser webcam QR decoding (`FR-009`).

## Reason

Every package is permissively licensed with zero commercial-tier UI gates (unlike MUI X Pro/Premium data grids), Rust-powered Vite 8 (Rolldown) and Tailwind v4 (Oxide) keep solo-dev builds fast, owning shadcn/ui components in-repo lets the fullscreen `Kiosk` UI be tailored without fighting opinionated framework styling, and Dexie v4 provides reliable, typed `IndexedDB` transactions for chronological offline queue replay.
