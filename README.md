# SpyderPay Core 0.48.0 — Native P2P sandbox candidate

Private payment core with immutable double-entry ledger, signed v3 service API,
OIDC transaction authorization, sandbox banking, compliance review, consent and
reviewed statement batches. Durable single-issue dispatch, runtime preflight, merchant fee accounting, internal chargebacks, signed POS invoice preview, and backup/restore verification added.
No live money, bank connections, production activation or security certification.

## Installation
Existing permanent `.github/workflows/spyderpay-unpack.yml` remains unchanged.
Upload only `spyderpay-core-update-v048.zip` to the repository root. The workflow
selects the newest cumulative ZIP, installs dependencies and runs required tests
before applying the archive. Workflows cannot be modified by an update ZIP.

## Local checks
Python 3.11+, PostgreSQL 16. Install `.[dev]`. Run:
`python -m pytest -q tests --ignore=tests/postgres` and
`python -m unittest discover -s scripts/security_gate -v`.
With disposable PostgreSQL and `SPYDERPAY_TEST_PG_DSN`, run
`python -m pytest -q tests/postgres`. Never target a production database.
Migration and DB privilege scripts must be run by a separate owner/admin.

## Docs
- `docs/RELEASE_V07_RU.md`: fees, chargebacks, POS and recovery.
- `docs/RELEASE_V06_RU.md`: current release and limitations.
- `docs/API_V06_RU.md`: private dispatch API.
- `docs/RELEASE_V05_RU.md`: implementation, migration and remaining gaps.
- `docs/API_V5_RU.md`: new private API.
- `docs/API_V3_RU.md`, `docs/API_V4_BANK_RU.md`: prior security/bank contracts
  (v5 overrides direct statement ingestion and requires compliance/consent).
- `infrastructure/operations/staging-runbook.md`: block 3 start.

- `docs/RELEASE_V07_R1_RU.md`: durable sandbox rail and offline reconciliation; outstanding partner acceptance gates.

- `docs/RELEASE_V08_RU.md`: amount refunds, schema 8 and block 2 acceptance checklist.

## Block 3 — infrastructure and controls
- `docs/RELEASE_V09_RU.md`: release scope, evidence and mandatory acceptance gates.
- `docs/CARD_PROTOCOL_V09_RU.md`: card possession and merchant POS API, no financial authority.
- `infrastructure/operations/production-acceptance-v09.md`: staging deployment, incident stop, external signing, backup/restore and HA requirements.
- `integrations/merchant-sdk/merchant.mjs`: merchant API client using supplied OIDC access token. Test with `node --test integrations/merchant-sdk/merchant.test.mjs`.
- `infrastructure/systemd/`: hardened Linux API and separate encrypted backup timer; requires real service accounts and credentials.
- `tools/staging_probe.py`: bounded loopback read-only readiness smoke test. Not a production load test.

## Block 3 v0.10
- `docs/RELEASE_V10_RU.md` and `infrastructure/operations/acceptance-v10.md`: current delivery and mandatory acceptance.
- `python -m tools.release_acceptance`: reports actual results, does not enable production.
- `python -m spyderpay_core.postgres.ops.merchant_gui`: private POS (external IdP token agent + `.[terminal]` + Tk).

## Finalization v0.11
- `docs/RELEASE_V11_RU.md`: provider evidence, cross-account risk, receipt, restore drill, mobile SDK.
- `integrations/wallet-ios/README.md`: Swift Package and reference NFC transport.
- `python -m spyderpay_core.postgres.ops.restore_drill --help`: isolated restore tool.

## Wallet integration v0.12
- `docs/RELEASE_V12_RU.md`: owner-scoped activity, payment/transfer recovery, mobile API contract and acceptance gates.
- The matching Wallet update is installed separately in kepler-spider. No real-money activation.

## Partner integration v0.13
- `docs/RELEASE_V13_RU.md`: scope, integration contract and external gates.
- `integrations/merchant-sdk/partner.mjs`: private mTLS/HMAC order SDK.
- `spyderpay_core/postgres/http_sandbox_rail.py`: sandbox reference transport; not an actual bank protocol.

## Foundation 01 — Universal Banking Protocol v0.14
- `docs/RELEASE_V14_RU.md`: routing policy, deployment contract and limitations.
- `spyderpay_core/postgres/banking_gateway.py`: sandbox-only tenant/provider registry, capability selection, pinned dispatch/recovery and evidence ingress.
- New workers use `DispatchWorker(..., gateway=...)`; existing mapping remains compatible. No live Payme adapter or UI in this release.

## Foundation 02 — Sandbox Infrastructure v0.15
- `docs/RELEASE_V15_RU.md`: virtual bank fixtures, acceptance and external limitations.
- `python -m tools.virtual_bank_lab`: isolated offline bank-side acceptance.
- `python -m tools.payme_sandbox_probe --external-sandbox create`: opt-in public Payme test checkout probe; never ledger evidence. No real cards. External acceptance unverified.

## Foundation 03 — Card Management v0.16
- `docs/RELEASE_V16_RU.md`: synthetic card linking, OTP, primary/revoke, simulated 3DS; no payment authority.
- `python -m tools.bank_card_lab demo`: local offline card acceptance.
- Optional private `/v3/cards/bank` routes and matching Swift SDK, disabled by default. No real card data or SMS; never enable on a hardened runtime.

## Foundation 04 — Money Movement v0.17
- `docs/RELEASE_V17_RU.md`: synthetic P2P, bank funding consent, integration and acceptance gates.
- `python -m tools.money_movement_lab`: offline fixture transfer and funding confirmation (not PostgreSQL settlement).
- Private `/v3/sandbox/movement` routes, disabled by default; no real-money activation.

## Foundation 05 — Payment Engine v0.18
- `docs/RELEASE_V18_RU.md`: virtual card checkout, merchant balance, partial/full refunds and non-fiscal receipts; existing PG wallet/QR unchanged.
- `python -m tools.payment_lab`: offline card payment and refund reconciliation.
- Private `/v3/sandbox/payments` routes are opt-in, require existing movement sandbox, disabled in hardened runtime. Swift SDK updated. No production or public Checkout.

## Block 06 — Autopay Engine (0.19.0)
- Fixed-price recurring consent, local execution, bounded retries, shared card payment limits and balance replay. Disabled by default.
- `docs/RELEASE_V19_RU.md`: contracts, private worker, limitations.
- `python -m tools.autopay_lab`: controlled-clock virtual bank acceptance.

## Block 07 — Services Infrastructure (0.20.0)
- `docs/RELEASE_V20_RU.md`: synthetic service catalogue, billing, debt, templates and recurring payments.
- `python -m tools.services_lab`: isolated local payment and debt reconciliation.

## Block 08 — Business & Partners (0.21.0)
- `docs/RELEASE_V21_RU.md`: business profile, stores, desks, scoped partner grants, test checkout preview and signed event feed.
- `python -m tools.business_lab`: offline partner order, card payment, partial refund and report.
- `SPYDERPAY_BUSINESS_SANDBOX=yes` enables private test-only routes; disabled in hardened mode. The existing ledger and merchant API remain separate. No outbound webhooks, production settlement or real money.

## Block 09 — Security & Compliance (0.22.0)

Private virtual-bank cross-channel risk limits, persistent outgoing card freeze,
local emergency stop, HMAC decision journal and operator CLI. See
`docs/RELEASE_V22_RU.md`. No production compliance certification.

## Block 10 — Production Readiness (0.23.0)
- `docs/RELEASE_V23_RU.md`: sandbox acceptance and explicit commercial blockers.
- `python -m tools.foundation_lab`: isolated offline financial flow, concurrent retry and authenticated restore tests.
- `python -m tools.sandbox_recovery --help`: offline dual SQLite snapshot and isolated drill; never an active restore.
- `infrastructure/systemd/spyderpay-sandbox-autopay.{service,timer}`: optional private single-node scheduler, not installed automatically.
- `infrastructure/operations/sandbox-readiness-v23.md`: operator instructions and boundaries.

## Rust Migration R01 (0.24.0)
`infrastructure/rust` is a separate Cargo Workspace (domain, storage, API).
The Rust process is loopback-only, test-only and exposes health checks only.
`/health/ready` always fails closed; `/health/db` separately probes schema v9
using a dedicated restricted test role. Python remains the only payment runtime.
See `docs/RELEASE_V24_RU.md` for setup, boundaries, checks and R02 scope.
Run `make rust-check`, `make rust-test` and `make rust-pg` (disposable DB only).
The optional CI workflow is a reviewed-install template, not active on ZIP apply.

## Rust Migration R02 (0.25.0)
Isolated Rust ledger and virtual-bank reference: checked whole-UZS postings,
replay audit, idempotency, route selection and evidence matching. Separate
PostgreSQL event-log lab (`spyderpay_rust_lab`, fixed synthetic tenant), not the
existing `sp_*` schema. Python remains the sole API/payment runtime; Rust HTTP
financial routes are still blocked. See `docs/RELEASE_V25_RU.md` for limits,
reference vectors, and separate lab setup. `make rust-r02-vectors` checks the
Python source vector; `make rust-test` and `make rust-ledger-pg` run Rust tests
on a machine with Cargo and, for the latter, a fresh PostgreSQL lab database.

## Rust Migration R03 (0.26.0)

Private `spyderpay-domain::cards_payments::CardLab` adds a synthetic card,
P2P and merchant payment/refund state machine over the same double-entry
Ledger implementation. It uses a fresh isolated in-memory bank, not the R02
PostgreSQL event journal or Python's database. The HTTP API remains health-only.
`make rust-r03-vectors` replays actual Python reference scenarios; `make rust-r03-test`
requires Cargo and executes the Rust comparison and adversarial tests.
See `docs/RELEASE_V26_RU.md` for scope, limitations and verification status.

## Rust Migration R04 (0.27.0)

`cards_payments::recurring_business` extends the isolated R03 CardLab with
bounded OTP-confirmed recurring mandates, UTC calendar scheduling, service
billing and debt checks, saved accounts, merchant desks, scoped partner orders,
HMAC-signed event snapshots and reports. All money movements use the R03 ledger
and shared card limits. The sandbox remains memory-only; no HTTP money routes,
durable worker or external providers. Python remains the active runtime.
`make rust-r04-vectors` replays Python scenarios; `make rust-r04-test` runs the
Rust integration tests (requires Cargo). See `docs/RELEASE_V27_RU.md`.

## Rust Migration R05 (0.28.0)

Изолированная лаборатория: операторская остановка, заморозка underlying account,
HMAC-журнал решений, ограниченный worker tick, подписанные неизменяемые снимки
и явное восстановление по внешнему Anchor. `make rust-r05-test`.
См. [RELEASE_V28_RU](docs/RELEASE_V28_RU.md). Rust runtime не переключён;
компиляция Rust не подтверждена. Снимки содержат синтетические секреты и требуют
защищённого хранения, не являются промышленным PostgreSQL-реестром.

## Rust Migration R06 (0.29.0) — acceptance candidate, NOT cutover

R06 adds a dedicated PostgreSQL checkpoint store for the private CardLab and a transactional worker tick with expected-anchor concurrency control. The HTTP server remains diagnostics-only; `/health/migration` explicitly reports that cutover is prohibited. The Python runtime remains unchanged and authoritative. See [R06 release and acceptance](docs/RELEASE_V29_RU.md). The ZIP workflow cannot install `.github` changes; review and separately install the example Rust workflow to obtain actual build results.

## T01 — reproducible Rust build gate (0.30.0)

See [T01 acceptance instructions](docs/RELEASE_V30_RU.md). Rust is pinned to 1.93.1; a tested Cargo.lock must be committed before locked acceptance. The protected ZIP installer cannot install the separate GitHub Actions workflow. Python remains the only active payment runtime. Real money and Rust cutover remain disabled.

## T02 — normalized Rust financial journal (0.31.0)

See [T02 release](docs/RELEASE_V31_RU.md). The isolated Rust runtime now requires schema version 2. Signed state, append-only journal and head commit atomically. Rust CI must pass before use; no live migration or cutover is authorized.

## T03 — local Rust API (0.32.0)
See `docs/RELEASE_V32_RU.md`. Default shadow API and Python runtime remain unchanged. The optional Rust lab executable is loopback-only and does not implement production authentication or full Swift SDK v3 compatibility.

## T04 — Rust Security (0.33.0)

See `docs/RELEASE_V33_RU.md`. Lab sessions now require an explicit expiration, role checks, bounded request admission and operator-only offline controls. No OIDC, external KYC or production activation. Existing Python API and Swift SDK are unchanged.

## T05 — Rust Banking (0.34.0)

See `docs/RELEASE_V34_RU.md`. Operator-only synthetic bank instructions, status and reconciliation now share the CardLab ledger. Optional in-process autopay worker uses the same transaction/anchor lock as HTTP commands. No external payment adapter or live cutover. Rust acceptance remains mandatory.

## T06 — migration acceptance candidate (0.35.0)
- `docs/RELEASE_V35_RU.md`: acceptance boundary and remaining migration work.
- `python -m tools.rust_migration_status`: static route inventory and server language share; no promotion authority.
- Updated Rust CI requires four PostgreSQL scenarios, including the isolated HTTP test. Replace the installed `.github/workflows/spyderpay-rust.yml` manually with `infrastructure/rust/ci/rust-foundation.yml.example`.
- Rust build, full v3 parity and migration of live/reference data remain unverified. Python remains the serving runtime; real-money and Rust cutover are disabled.

## Native Core 01 — Foundation (0.36.0)
- `docs/RELEASE_V36_RU.md`: consolidated connection policy, real release-binary smoke gate and unresolved compiler prerequisite.
- Replace `.github/workflows/spyderpay-rust.yml` with `infrastructure/rust/ci/rust-foundation.yml.example` separately.
- No runtime cutover; Python API remains authoritative.

## Native Core 02 — Financial Ledger (0.37.0)
- `docs/RELEASE_V37_RU.md`: direct v9 transfer port, differential CI and remaining gates.

## Native Core 03 — Banking & Card Processing (0.38.0)
- `docs/RELEASE_V38_RU.md`: synthetic card processing directly on the native PostgreSQL ledger, mandatory bank E2E and independent balance verification. No public API or real bank activation.

## Native Core 04 — Payment & Autopay (0.39.0)
- `docs/RELEASE_V39_RU.md`: synthetic merchant checkout, partial refunds, signed recurring consent, bounded due processing on v9 ledger. Separate seventh PostgreSQL CI scenario. No public API, QR protocol, or production activation.

## Native Core 05 — Services, Business & Partners (0.40.0)

Private native PostgreSQL fixture for seven service categories, accounts, derived debt,
customer templates, one-time service payments, stores, desks, orders, refund-aware
reports and signed desk-scoped event polling. Uses NativePayment and NativeLedger;
no second balance store. No public HTTP adapter, network webhooks or real money.
See `docs/RELEASE_V40_RU.md`. Install the updated workflow separately and require
locked Cargo + PostgreSQL acceptance before exposing this module or changing runtime.

## Native Core 06 — Security & Compliance (0.41.0)

See [release notes](docs/RELEASE_V41_RU.md). The private native security contour authenticates synthetic sessions and checks existing v9 compliance records in the transfer transaction. No OIDC, live KYC or public API is enabled. Python remains authoritative.

## Native Core 07 — Unified Runtime (0.42.0)
See [release notes](docs/RELEASE_V42_RU.md). Native synthetic runtime is opt-in, loopback only. Only the account-directory response matches a v3 shape; v3 writes stay disabled.

## Native Core 08 — Final Acceptance (0.43.0)
See [release notes](docs/RELEASE_V43_RU.md). This is not 1.0.0: the native candidate remains loopback-only, Python v3 stays authoritative, and no cutover or real money is authorized.

## CI repair revision 0.43.0-r1
See `docs/RELEASE_V43_R1_RU.md`. Candidate Cargo.lock from GitHub run 131927406720 is committed unchanged; repeat the full diagnostics workflow with locked dependencies. No runtime cutover.

### 0.44.0 — Native Customer Recovery

Четыре дополнительных маршрута v3 для истории, чеков, разрешения и отмены переводов в изолированном Rust runtime. См. [RELEASE_V44_RU.md](docs/RELEASE_V44_RU.md). Полный переход runtime не разрешён.

### 0.45.0 — Native Identity & Transaction Authorization (synthetic)

Native account transfers now require a transaction-bound approval in the disposable runtime. A trusted operator issues a single-use, random proof out of band; the same customer session must confirm it before execution. This is **not** production MFA or OIDC. Existing v3 mutations stay closed. See `docs/RELEASE_V45_RU.md` for protocol and limitations.

### 0.46.0 — Complete Financial API (synthetic candidate)

25 additional v3 method/path candidates expose customer reads, non-debit preparations, and restrictive metadata updates on the existing native sandbox. See [release notes](docs/RELEASE_V46_RU.md). No new debit/approval/resume route or production MFA is enabled. Python remains authoritative. The existing CI scenario now checks preparation/cancellation without ledger postings; actual locked Rust and PostgreSQL acceptance remain required.

### 0.47.0 — Native Runtime
Independent Rust-only sandbox service and opt-in metadata maintenance. See `docs/RELEASE_V47_RU.md`. No production cutover or automatic debit authority.

### 0.48.0 — Native P2P

See `docs/RELEASE_V48_RU.md`. Native-only synthetic card authorization and settlement; v3 monetary execution remains blocked.
