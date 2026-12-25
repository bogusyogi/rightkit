# Changelog

## 0.1.0

- First version, from PostRight's spend layer. Written, not compiled.
- Refuses what that layer allowed: a zero estimate on a priced route; qualification by a
  caller-supplied instant; release of an `in_flight` reservation; price, allowance, safety-factor
  and acknowledgement writes without `Host::authorize`; a ceiling whose arithmetic overflows;
  marking a zero hold `in_flight` once its route has a price; a currency change once anything is
  reserved in the month.
- `release_in_flight` releases an `in_flight` reservation for a stated `NotCharged` outcome only.
- A charge that arrives late is counted: on an expired or released reservation, or above a ceiling
  committed with the billed amount unknown.
- While the bill is unknown, the dispatch reports of one reservation add up, and the count is the
  larger of the ceiling and that sum. `CostStore` implementers add `dispatch_reported_micro`.
  A report for an unknown reservation is `NotFound`, even under a stored engine request id.
- Reports and shown flags are kept under the ledger's reservation id, however the caller spells it.
- A variance acknowledgement covers the forecast as well as the measured total. `CostStore` stores
  both, so the app's `variance_acks` table needs a nullable `forecast_micro` column.
