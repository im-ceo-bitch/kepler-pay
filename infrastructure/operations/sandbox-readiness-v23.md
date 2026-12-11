# Private single-node Sandbox readiness and recovery

Never install these units in production. The protected GitHub installation
workflow is unchanged. The existing PostgreSQL restore and monitoring runbooks
remain separate and mandatory. Do not expose sandbox routes publicly.

## Recurring worker
Provision the dedicated private sandbox OS account and directory
`/var/lib/spyderpay-sandbox` (0700). Run the private API under an account that
can access the same private files (the reference configuration uses the same
account; no shared public filesystem). Set both absolute database paths in
that directory. Provision the PG runtime login with existing limited grants,
not the migration owner. Place the worker environment in
`/etc/spyderpay/sandbox-worker.env` (root-owned, 0600); use the existing sandbox
flags and card/bank keys. No live provider credentials or backup key.

Run `python -m spyderpay_core.postgres.autopay_worker` manually in the private
test environment first. Check PG preflight, identities and traffic gate.
Only after that succeeds, install the two sandbox-autopay systemd units and
explicitly enable the timer. Inspect service status and journal, alert on
failed ticks or excessive due backlog. The unit is a deployment template,
not an installed or verified service. Existing dispatch remains manually
coordinated by its independent authorized roles; no automatic bank dispatch
or cross-role privilege escalation introduced.

## Snapshot drill (offline, private sandbox only)
1. Stop API, worker timer and any other writers; confirm they are stopped.
2. Pause the virtual bank via `tools.risk_admin pause --ticket DRILL-001`.
3. Use a private 0700 directory on an encrypted volume. Set the independent
   sandbox backup key in the operator's secret environment, never the API.
4. Run `python -m tools.sandbox_recovery backup /private/snapshots/snapshot-001 --offline`.
   Store the returned manifest SHA-256 in a separate trusted record. Keep the
   card/bank keys and backup key outside the snapshot. Archive retention and
   access control are operator responsibilities.
5. Run `python -m tools.sandbox_recovery restore-drill /private/drills/drill-001 --source /private/snapshots/snapshot-001 --expected-digest SHA256_FROM_TRUSTED_RECORD --offline`.
   Verify the report and the paused state. The destination must not exist.
   Never point the API or scheduler at the drill or remove its guard marker.
6. Keep the original instance stopped if any integrity check fails. Do not
   restore an old DB into the live path or resume from an old copy. PG and
   external settlement evidence must be reconciled independently. Resume the
   original instance only via the authorized existing incident process.

## Acceptance
`python -m tools.foundation_lab` runs only isolated disposable fixtures.
`python -m tools.release_acceptance` reports actual automated gate statuses.
Passes do not imply licensing, partner certification, PCI compliance, actual
availability or commercial launch readiness. Run PG E2E only against a
separate disposable database. Production and external acceptance are blocked.
