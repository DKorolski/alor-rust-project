# OI Reader Audit Compatibility

## Scope

Base: accepted IMO component campaign `461db2c`. This is a read-side evidence
compatibility patch, not a model, Gateway, collector, calendar or deadline change.

The separately qualified TLS-enabled OI collector can include two optional
HTTP-attempt audit fields: `additional_root_ca_sha256` and `failure_detail`.
The earlier consumer rejected them under `deny_unknown_fields`, even when its
exact binding, clocks, raw response, certificate and hash chain were valid.

The reader now recognizes only those two fields. A present CA digest must be
64 hexadecimal bytes; a present failure detail is limited to1024bytes. Null or
absent fields retain legacy behavior. Unknown fields and incorrect types still
fail closed. A CA fingerprint is transport audit metadata, not an OI signal,
model parameter, authorization, or substitute for qualification.

Existing attempt/certificate/raw-response hashes, native clock uncertainty,
durability cutoff, calendar/model identity and fixture quarantine are unchanged.
Snapshots preserve the original bytes, including metadata. There is no strip,
rewrite, re-sign, re-date or normalization of production evidence.

The legacy collector constructor sets both fields to None and serialization
omits them. No TLS client or producer logic is added to this source line; the
already qualified collector binary continues unchanged.

## Regression Gates

- Legacy attempt reserialization is byte-identical and emits no new fields.
- TLS metadata retains both decreasing and non-decreasing OI decisions.
- Snapshot/restart preserves the exact selected-attempt bytes without rereading
  an external store; missing historical files do not redefine a frozen decision.
- Metadata tamper without the matching certificate hash is rejected.
- Unknown keys, wrong types, malformed digests and oversized details are rejected.
- Model/calendar mismatch, late durability and offline evidence stay rejected.
- Native read-only qualification must load an existing real TLS PIT snapshot
  with its original binding; this does not admit it under a different calendar.
- Numerical kernel/config/passport identities must remain unchanged.

Fixtures live only in owned temporary qualification stores. Never create a
production qualification from a test clock or amend old snapshots for a new plan.
Do not reopen accepted Gateway G1/G2/G3 or repeat campaign-sized load testing.

## Controlled Deployment

Only a separately approved IMO numerical-worker update is in scope. Build and
preflight do not authorize installation, a restart or enabling an OI timer.
Existing Gateway V1, live, old shadow, RI, USDRUBF and the original collector
must not be changed or restarted. Merge/push and live promotion are separate.

Keep the admitted campaign plan, generation, admission, native input/model WAL,
seals and frozen context unchanged. Qualify resume on an owned consistent copy
before any service switch; never open the active generation as a second writer.

An existing operational launcher can pin the old numerical ELF in its immutable
inputs and generation claim. Do not silently overwrite that claim, admission,
old owner grant or release manifest. A controlled update must carry a separate
old-to-new artifact continuity grant and use resume only, never create/reset.
This also makes subsequent restarts deterministic without erasing audit history.

Provision a new campaign-bound OI store independently. Read permissions must be
verified from the actual model mount namespace; the model must not acquire write
access. No old snapshot may be copied/rebound into the new store. Preserve the
collector's PIT/clock/durability/cutoff and dated schedule bounds. Missing OI
must not delay AA/AB or USD, and must not receive OI-qualified clean credit.
