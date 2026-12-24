# Changelog

## 0.1.0

- First version, from PostRight's spend layer. Written, not compiled.
- Refuses what that layer allowed: a zero estimate on a priced route; qualification by a
  caller-supplied instant; release of an `in_flight` reservation; price, allowance, safety-factor
  and acknowledgement writes without `Host::authorize`; a ceiling whose arithmetic overflows.
