# SpyderPay Core 0.23.0 — pre-license / cumulative blocks 1–10

Private payment core with immutable double-entry ledger, signed v3 service API,
OIDC transaction authorization, sandbox banking, compliance review, consent and
reviewed statement batches. Durable single-issue dispatch, runtime preflight, merchant fee accounting, internal chargebacks, signed POS invoice preview, and backup/restore verification added.
No live money, bank connections, production activation or security certification.

## Installation
Existing permanent `.github/workflows/spyderpay-unpack.yml` remains unchanged.
Upload only `spyderpay-core-update-v023.zip` to the repository root. The workflow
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
